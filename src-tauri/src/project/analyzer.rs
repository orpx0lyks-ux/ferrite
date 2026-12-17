//! Analyse syntaxique via tree-sitter : symboles, définitions, références, erreurs.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use tree_sitter::{Language, Node, Parser, Tree};

use crate::error::{AppError, Result};
use crate::filesystem::{explorer::walk, reader};
use crate::security::Sandbox;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Cpp,
    CSharp,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
}

impl Lang {
    pub fn from_path(p: &Path) -> Option<Self> {
        Some(match p.extension()?.to_str()?.to_lowercase().as_str() {
            "rs" => Self::Rust,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hxx" | "inl" => Self::Cpp,
            "cs" => Self::CSharp,
            "py" | "pyi" => Self::Python,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            _ => return None,
        })
    }

    fn grammar(self) -> Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Self::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        }
    }

    /// Même famille : une définition C# n'intéresse pas un symbole Rust.
    fn related(self, other: Self) -> bool {
        let web = |l| matches!(l, Self::JavaScript | Self::TypeScript | Self::Tsx);
        self == other || (web(self) && web(other))
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub kind: &'static str,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    /// Première ligne de la déclaration.
    pub signature: String,
    pub depth: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Location {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub length: usize,
    pub text: String,
}

fn parse(lang: Lang, src: &str) -> Result<Tree> {
    let mut p = Parser::new();
    p.set_language(&lang.grammar()).map_err(|e| AppError::msg(format!("Grammaire incompatible : {e}")))?;
    p.parse(src, None).ok_or_else(|| AppError::msg("Analyse syntaxique impossible"))
}

/// Parcours en profondeur itératif : un fichier très imbriqué ne doit pas épuiser la pile.
fn visit<'t>(tree: &'t Tree, mut f: impl FnMut(Node<'t>, usize)) {
    let mut cursor = tree.walk();
    let mut depth = 0;
    loop {
        f(cursor.node(), depth);
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
            depth -= 1;
        }
    }
}

fn definition<'t>(lang: Lang, n: Node<'t>) -> Option<(&'static str, Node<'t>)> {
    let named = |kind| n.child_by_field_name("name").map(|x| (kind, x));
    match (lang, n.kind()) {
        (Lang::Rust, k) => match k {
            "function_item" | "function_signature_item" => named("fonction"),
            "struct_item" | "union_item" => named("structure"),
            "enum_item" => named("énumération"),
            "enum_variant" => named("variante"),
            "trait_item" => named("trait"),
            "mod_item" => named("module"),
            "const_item" | "static_item" => named("constante"),
            "type_item" => named("type"),
            "macro_definition" => named("macro"),
            "field_declaration" => named("champ"),
            "impl_item" => n.child_by_field_name("type").map(|t| ("impl", t)),
            _ => None,
        },
        (Lang::Cpp, k) => match k {
            "function_definition" => declarator(n).map(|d| ("fonction", d)),
            // Une structure sans corps est une simple mention du type.
            "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier" => {
                n.child_by_field_name("body").and_then(|_| named("type"))
            }
            "namespace_definition" => named("espace de noms"),
            "preproc_def" | "preproc_function_def" => named("macro"),
            "type_definition" => declarator(n).map(|d| ("type", d)),
            _ => None,
        },
        (Lang::CSharp, k) => match k {
            "class_declaration" | "record_declaration" | "struct_declaration" => named("classe"),
            "interface_declaration" => named("interface"),
            "enum_declaration" => named("énumération"),
            "method_declaration" | "constructor_declaration" | "local_function_statement" => named("méthode"),
            "property_declaration" => named("propriété"),
            "namespace_declaration" | "file_scoped_namespace_declaration" => named("espace de noms"),
            _ => None,
        },
        (Lang::Python, k) => match k {
            "function_definition" => named("fonction"),
            "class_definition" => named("classe"),
            _ => None,
        },
        (Lang::JavaScript | Lang::TypeScript | Lang::Tsx, k) => match k {
            "function_declaration" | "generator_function_declaration" | "function_signature" => named("fonction"),
            "class_declaration" | "abstract_class_declaration" => named("classe"),
            "method_definition" => named("méthode"),
            "interface_declaration" => named("interface"),
            "type_alias_declaration" => named("type"),
            "enum_declaration" => named("énumération"),
            "variable_declarator" => {
                let function = n
                    .child_by_field_name("value")
                    .is_some_and(|v| matches!(v.kind(), "arrow_function" | "function_expression" | "class"));
                let top = n
                    .parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|g| matches!(g.kind(), "program" | "export_statement"));
                if function { named("fonction") } else if top { named("constante") } else { None }
            }
            _ => None,
        },
    }
}

/// Descend dans les déclarateurs C++ (`*`, `&`, `Classe::methode`…) jusqu'au nom.
fn declarator(n: Node) -> Option<Node> {
    let mut d = n.child_by_field_name("declarator")?;
    loop {
        if matches!(d.kind(), "identifier" | "field_identifier" | "type_identifier" | "destructor_name" | "operator_name") {
            return Some(d);
        }
        let next = d.child_by_field_name("declarator").or_else(|| d.child_by_field_name("name"));
        d = next.or_else(|| d.named_child(0))?;
    }
}

fn symbols_of(lang: Lang, src: &str, tree: &Tree) -> Vec<Symbol> {
    let mut out: Vec<Symbol> = Vec::new();
    visit(tree, |n, _| {
        let Some((kind, name)) = definition(lang, n) else { return };
        let (start, end) = (name.start_position(), n.end_position());
        let depth = out.iter().filter(|s| s.end_line > end.row && kind != "espace de noms").count();
        out.push(Symbol {
            name: src[name.byte_range()].into(),
            kind,
            line: start.row + 1,
            column: utf16_col(src, name.start_byte()),
            end_line: end.row + 1,
            signature: src[n.start_byte()..].lines().next().unwrap_or("").trim().chars().take(160).collect(),
            depth,
        });
    });
    out
}

fn utf16_col(src: &str, byte: usize) -> usize {
    let start = src[..byte].rfind('\n').map_or(0, |i| i + 1);
    src[start..byte].encode_utf16().count() + 1
}

#[derive(Debug, Serialize)]
pub struct Analysis {
    pub symbols: Vec<Symbol>,
    /// Erreurs de syntaxe : (ligne, extrait).
    pub syntax_errors: Vec<(usize, String)>,
    pub lines: usize,
}

pub fn analyze(path: &Path) -> Result<Analysis> {
    let lang = Lang::from_path(path)
        .ok_or_else(|| AppError::msg("Analyse disponible pour Rust, C/C++, C#, Python, JavaScript et TypeScript"))?;
    let src = reader::read_text(path)?.content;
    let tree = parse(lang, &src)?;
    let mut syntax_errors = Vec::new();
    if tree.root_node().has_error() {
        visit(&tree, |n, _| {
            if (n.is_error() || n.is_missing()) && syntax_errors.len() < 20 {
                let text = src[n.start_byte()..].lines().next().unwrap_or("").chars().take(120).collect();
                syntax_errors.push((n.start_position().row + 1, text));
            }
        });
    }
    Ok(Analysis { symbols: symbols_of(lang, &src, &tree), syntax_errors, lines: src.lines().count() })
}

fn valid_symbol(s: &str) -> Result<&str> {
    let s = s.trim().rsplit("::").next().unwrap_or("").rsplit('.').next().unwrap_or("");
    if s.is_empty() || !s.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$') {
        return Err(AppError::msg("Symbole invalide : indiquer un identifiant simple"));
    }
    Ok(s)
}

/// Parcourt les fichiers analysables contenant `symbol`.
fn scan(sb: &Sandbox, symbol: &str, like: Option<Lang>, mut f: impl FnMut(Lang, &str, String, &Tree) -> bool) {
    for e in walk(sb.root()).flatten() {
        let Some(lang) = Lang::from_path(e.path()) else { continue };
        if like.is_some_and(|l| !l.related(lang)) || e.metadata().is_ok_and(|m| m.len() > 2_000_000) {
            continue;
        }
        let Ok(file) = reader::read_text(e.path()) else { continue };
        if !file.content.contains(symbol) {
            continue;
        }
        let Ok(tree) = parse(lang, &file.content) else { continue };
        if !f(lang, &file.content, sb.rel(e.path()), &tree) {
            return;
        }
    }
}

fn location(src: &str, path: &str, start: usize, len: usize) -> Location {
    let line = src[..start].matches('\n').count();
    Location {
        path: path.into(),
        line: line + 1,
        column: utf16_col(src, start),
        length: src[start..start + len].encode_utf16().count(),
        text: src.lines().nth(line).unwrap_or("").trim().chars().take(200).collect(),
    }
}

/// Définitions d'un symbole ; `from` restreint à la même famille de langages.
pub fn find_definitions(sb: &Sandbox, symbol: &str, from: Option<&Path>) -> Result<Vec<Location>> {
    let symbol = valid_symbol(symbol)?;
    let mut out = Vec::new();
    scan(sb, symbol, from.and_then(Lang::from_path), |lang, src, path, tree| {
        visit(tree, |n, _| {
            if let Some((kind, name)) = definition(lang, n)
                && kind != "impl"
                && &src[name.byte_range()] == symbol
            {
                out.push(location(src, &path, name.start_byte(), symbol.len()));
            }
        });
        out.len() < 100
    });
    Ok(out)
}

/// Occurrences d'un identifiant, hors commentaires et chaînes.
pub fn find_references(sb: &Sandbox, symbol: &str, limit: usize) -> Result<Vec<Location>> {
    let symbol = valid_symbol(symbol)?;
    let mut out = Vec::new();
    scan(sb, symbol, None, |_, src, path, tree| {
        visit(tree, |n, _| {
            if n.child_count() == 0 && n.kind().contains("identifier") && &src[n.byte_range()] == symbol {
                out.push(location(src, &path, n.start_byte(), symbol.len()));
            }
        });
        out.len() < limit
    });
    out.truncate(limit);
    Ok(out)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Diagnostic {
    pub severity: &'static str,
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub message: String,
}

/// Extrait les diagnostics des sorties rustc/cargo, MSVC, .NET, tsc, GCC/Clang et Python.
pub fn parse_diagnostics(output: &str) -> Vec<Diagnostic> {
    static RUST_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(error|warning)(\[\w+\])?: (.+)$").unwrap());
    static RUST_LOC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*--> (.+?):(\d+):(\d+)").unwrap());
    static PANIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"panicked at (.+?):(\d+):(\d+):?$").unwrap());
    static PAREN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\s*(?:\d+>)?\s*(.+?)\((\d+)(?:,(\d+))?[^)]*\)\s*: (?:fatal )?(error|warning) (.+)$").unwrap()
    });
    static COLON: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^((?:[A-Za-z]:)?[^:\s][^:]*):(\d+):(?:(\d+):?)?\s*(?:-\s*)?(?:fatal )?(error|warning)\s*:?\s*(.+)$").unwrap()
    });
    static PY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*File "(.+?)", line (\d+)"#).unwrap());

    let lines: Vec<&str> = output.lines().collect();
    let mut out: Vec<Diagnostic> = Vec::new();
    let mut push = |sev: &str, path: &str, line: &str, col: &str, message: String| {
        let d = Diagnostic {
            severity: if sev == "warning" { "warning" } else { "error" },
            path: path.replace('\\', "/"),
            line: line.parse().unwrap_or(0),
            column: col.parse().unwrap_or(0),
            message,
        };
        if !out.contains(&d) {
            out.push(d);
        }
    };
    for (i, l) in lines.iter().enumerate() {
        if let Some(h) = RUST_HEAD.captures(l) {
            if let Some(c) = lines[i + 1..].iter().take(3).find_map(|n| RUST_LOC.captures(n)) {
                let code = h.get(2).map_or("", |m| m.as_str());
                push(&h[1], &c[1], &c[2], &c[3], format!("{code} {}", &h[3]).trim().into());
            }
        } else if let Some(c) = PANIC.captures(l) {
            push("error", &c[1], &c[2], &c[3], format!("panic : {}", lines.get(i + 1).unwrap_or(&"")));
        } else if let Some(c) = PAREN.captures(l) {
            push(&c[4], &c[1], &c[2], c.get(3).map_or("0", |m| m.as_str()), c[5].into());
        } else if let Some(c) = COLON.captures(l) {
            push(&c[4], &c[1], &c[2], c.get(3).map_or("0", |m| m.as_str()), c[5].into());
        } else if let Some(c) = PY.captures(l) {
            let next = lines[i + 1..].iter().find(|n| !n.starts_with(' ') && !n.is_empty());
            push("error", &c[1], &c[2], "0", next.unwrap_or(&"exception").to_string());
        }
    }
    out.sort_by_key(|d| d.severity == "warning");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_definitions_references_across_languages() {
        let d = tempfile::tempdir().unwrap();
        let files = [
            ("a.rs", "/// Widget\npub struct Widget { id: u32 }\nimpl Widget {\n    pub fn make() -> Self { let s = \"Widget\"; todo!() }\n}\n"),
            ("b.rs", "fn é() { /* Widget */ let w = Widget::make(); }\n"),
            ("c.cpp", "namespace n { class Widget { public: int *run(); }; }\nint *n::Widget::run() { return 0; }\n"),
            ("d.cs", "class Service { public int Run() { return 1; } }"),
            ("e.py", "class P:\n    def go(self):\n        pass\n"),
            ("f.ts", "export const load = async (x: number) => x;\ninterface Opt { a: string }\n"),
            ("g.tsx", "export function App() { return <div>{load(1)}</div>; }\n"),
            ("h.js", "class K { m() {} }\n"),
        ];
        for (n, c) in files {
            std::fs::write(d.path().join(n), c).unwrap();
        }
        let sb = Sandbox::new(d.path()).unwrap();
        let names = |f: &str| -> Vec<String> {
            let a = analyze(&sb.root().join(f)).unwrap();
            assert!(a.syntax_errors.is_empty(), "{f} {:?}", a.syntax_errors);
            a.symbols.into_iter().map(|s| s.name).collect()
        };
        assert_eq!(names("a.rs"), ["Widget", "id", "Widget", "make"]);
        assert_eq!(names("c.cpp"), ["n", "Widget", "run"]);
        assert_eq!(names("d.cs"), ["Service", "Run"]);
        assert_eq!(names("e.py"), ["P", "go"]);
        assert_eq!(names("f.ts"), ["load", "Opt"]);
        assert_eq!(names("g.tsx"), ["App"]);
        assert_eq!(names("h.js"), ["K", "m"]);

        let defs = find_definitions(&sb, "Widget", Some(Path::new("b.rs"))).unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!((defs[0].path.as_str(), defs[0].line, defs[0].column), ("a.rs", 2, 12));
        assert_eq!(find_definitions(&sb, "load", Some(Path::new("g.tsx"))).unwrap()[0].path, "f.ts");
        let refs = find_references(&sb, "Widget", 100).unwrap();
        assert_eq!(refs.iter().filter(|r| r.path.ends_with(".rs")).count(), 3, "{refs:?}");
        assert!(find_references(&sb, "a b", 10).is_err());

        std::fs::write(d.path().join("bad.rs"), "fn x( {\n").unwrap();
        assert!(!analyze(&sb.root().join("bad.rs")).unwrap().syntax_errors.is_empty());
    }

    #[test]
    fn diagnostics_from_common_tools() {
        let out = "warning: unused variable: `x`\n  --> src\\main.rs:3:9\n   |\n\
                   error[E0425]: cannot find value `y`\n   --> src/lib.rs:10:5\n\
                   thread 'tests::t' (12) panicked at src/lib.rs:20:9:\nassertion failed\n\
                   C:\\p\\a.cpp(12,5): error C2065: 'z': undeclared identifier\n\
                   src/x.ts(4,2): error TS2304: Cannot find name 'q'.\n\
                   main.c:7:3: error: expected ';'\n\
                   Traceback (most recent call last):\n  File \"t.py\", line 2, in <module>\n    f()\nValueError: non\n";
        let d = parse_diagnostics(out);
        let got: Vec<_> = d.iter().map(|d| (d.path.as_str(), d.line)).collect();
        assert_eq!(
            got,
            [("src/lib.rs", 10), ("src/lib.rs", 20), ("C:/p/a.cpp", 12), ("src/x.ts", 4), ("main.c", 7), ("t.py", 2), ("src/main.rs", 3)]
        );
        assert_eq!(d[0].message, "[E0425] cannot find value `y`");
        assert_eq!(d[5].message, "ValueError: non");
    }
}
