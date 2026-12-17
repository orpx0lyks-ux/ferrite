//! Détection du type de projet, de ses commandes et de ses dépendances.

use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::security::Sandbox;

#[derive(Debug, Clone, Serialize)]
pub struct ProjectType {
    pub kind: &'static str,
    /// Fichier qui a permis la détection.
    pub marker: String,
    /// Dossier relatif où lancer les commandes (`.` pour la racine).
    pub dir: String,
    pub build: Option<String>,
    pub test: Option<String>,
}

/// Examine la racine, puis ses sous-dossiers directs si rien n'y est trouvé.
pub fn detect(sb: &Sandbox) -> Vec<ProjectType> {
    let mut out = detect_dir(sb, sb.root());
    if out.is_empty() {
        let mut dirs: Vec<_> = std::fs::read_dir(sb.root())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .filter(|p| !p.file_name().is_some_and(|n| crate::filesystem::explorer::is_noise(&n.to_string_lossy())))
            .collect();
        dirs.sort();
        out = dirs.iter().flat_map(|d| detect_dir(sb, d)).collect();
    }
    out
}

fn detect_dir(sb: &Sandbox, dir: &Path) -> Vec<ProjectType> {
    let names: Vec<String> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
    let has = |n: &str| names.iter().any(|x| x.eq_ignore_ascii_case(n));
    let ext = |e: &str| names.iter().find(|x| x.to_lowercase().ends_with(e)).cloned();
    let rel = if dir == sb.root() { ".".to_string() } else { sb.rel(dir) };
    let mut out = Vec::new();
    let mut add = |kind, marker: &str, build: Option<&str>, test: Option<&str>| {
        out.push(ProjectType {
            kind,
            marker: marker.into(),
            dir: rel.clone(),
            build: build.map(Into::into),
            test: test.map(Into::into),
        })
    };
    if has("Cargo.toml") {
        add("Rust (Cargo)", "Cargo.toml", Some("cargo build"), Some("cargo test"));
    }
    if has("package.json") {
        let pkg: Value = std::fs::read_to_string(dir.join("package.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let script = |n: &str| pkg["scripts"][n].is_string();
        let kind = if has("tsconfig.json") { "Node.js (TypeScript)" } else { "Node.js (JavaScript)" };
        add(kind, "package.json", script("build").then_some("npm run build"), script("test").then_some("npm test"));
    }
    if let Some(m) = ext(".sln").or_else(|| ext(".slnx")).or_else(|| ext(".csproj")) {
        add("C# (.NET)", &m, Some("dotnet build"), Some("dotnet test"));
    }
    if has("CMakeLists.txt") {
        add(
            "C/C++ (CMake)",
            "CMakeLists.txt",
            Some(if has("build") { "cmake --build build" } else { "cmake -S . -B build && cmake --build build" }),
            Some("ctest --test-dir build --output-on-failure"),
        );
    }
    if let Some(m) = ["pyproject.toml", "requirements.txt", "setup.py"].into_iter().find(|m| has(m)) {
        add("Python", m, None, Some("python -m pytest"));
    }
    if has("go.mod") {
        add("Go", "go.mod", Some("go build ./..."), Some("go test ./..."));
    }
    out
}

/// Dépendances déclarées, par manifeste.
pub fn dependencies(sb: &Sandbox) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let manifests = crate::filesystem::explorer::walk(sb.root())
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| e.into_path());
    for path in manifests {
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let deps = match name.as_str() {
            "cargo.toml" => cargo_deps(&text),
            "package.json" => npm_deps(&text),
            "pyproject.toml" => pyproject_deps(&text),
            "requirements.txt" => lines(&text, |l| !l.starts_with(['#', '-'])),
            "go.mod" => lines(&text, |l| l.contains(" v") && !l.starts_with("//")),
            n if n.ends_with(".csproj") => attr_pairs(&text, "PackageReference"),
            "cmakelists.txt" => lines(&text, |l| l.to_lowercase().starts_with("find_package")),
            _ => continue,
        };
        out.push((sb.rel(&path), deps));
        if out.len() >= 40 {
            break;
        }
    }
    out
}

fn lines(text: &str, keep: impl Fn(&str) -> bool) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && keep(l)).map(Into::into).collect()
}

fn toml_version(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => s.clone(),
        toml::Value::Table(t) => ["version", "path", "git", "workspace"]
            .iter()
            .find_map(|k| t.get(*k).map(|v| format!("{k} {}", v.as_str().map(Into::into).unwrap_or(v.to_string()))))
            .unwrap_or_default(),
        v => v.to_string(),
    }
}

fn cargo_deps(text: &str) -> Vec<String> {
    let Ok(doc) = text.parse::<toml::Table>() else { return vec!["(Cargo.toml invalide)".into()] };
    let mut out = Vec::new();
    for (section, label) in [("dependencies", ""), ("dev-dependencies", " [dev]"), ("build-dependencies", " [build]")] {
        let workspace = doc.get("workspace").and_then(|w| w.get(section));
        for t in [doc.get(section), workspace].into_iter().flatten().filter_map(|v| v.as_table()) {
            out.extend(t.iter().map(|(k, v)| format!("{k} {}{label}", toml_version(v))));
        }
    }
    out
}

fn npm_deps(text: &str) -> Vec<String> {
    let Ok(doc) = serde_json::from_str::<Value>(text) else { return vec!["(package.json invalide)".into()] };
    [("dependencies", ""), ("devDependencies", " [dev]")]
        .into_iter()
        .flat_map(|(s, label)| {
            let deps = doc[s].as_object().cloned().unwrap_or_default();
            deps.into_iter().map(move |(k, v)| format!("{k} {}{label}", v.as_str().unwrap_or("")))
        })
        .collect()
}

fn pyproject_deps(text: &str) -> Vec<String> {
    let Ok(doc) = text.parse::<toml::Table>() else { return vec!["(pyproject.toml invalide)".into()] };
    let list = doc.get("project").and_then(|p| p.get("dependencies")).and_then(|d| d.as_array());
    let poetry = doc
        .get("tool")
        .and_then(|t| t.get("poetry"))
        .and_then(|p| p.get("dependencies"))
        .and_then(|d| d.as_table())
        .map(|t| t.iter().map(|(k, v)| format!("{k} {}", toml_version(v))).collect::<Vec<_>>());
    list.map(|l| l.iter().filter_map(|v| v.as_str().map(Into::into)).collect()).or(poetry).unwrap_or_default()
}

fn attr_pairs(text: &str, tag: &str) -> Vec<String> {
    let attr = |s: &str, name: &str| s.split(&format!("{name}=\"")).nth(1).and_then(|r| r.split('"').next().map(String::from));
    text.split(&format!("<{tag}"))
        .skip(1)
        .map(|s| s.split('>').next().unwrap_or(""))
        .filter_map(|s| Some(format!("{} {}", attr(s, "Include")?, attr(s, "Version").unwrap_or_default())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_types_commands_and_dependencies() {
        let d = tempfile::tempdir().unwrap();
        let w = |p: &str, c: &str| {
            let p = d.path().join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, c).unwrap();
        };
        let sb = Sandbox::new(d.path()).unwrap();
        assert!(detect(&sb).is_empty());
        w("core/Cargo.toml", "[package]\nname='x'\n[dependencies]\nserde = { version = '1', features = [] }\n[dev-dependencies]\ntempfile='3'");
        let t = detect(&sb);
        assert_eq!((t[0].dir.as_str(), t[0].test.as_deref()), ("core", Some("cargo test")));
        w("package.json", r#"{"scripts":{"build":"x"},"dependencies":{"react":"^19"}}"#);
        w("App.csproj", r#"<Project><ItemGroup><PackageReference Include="Serilog" Version="4.0" /></ItemGroup></Project>"#);
        let t = detect(&sb);
        assert_eq!(t.iter().map(|t| t.kind).collect::<Vec<_>>(), ["Node.js (JavaScript)", "C# (.NET)"]);
        assert_eq!((t[0].build.as_deref(), t[0].test.as_deref()), (Some("npm run build"), None));
        let deps: std::collections::HashMap<_, _> = dependencies(&sb).into_iter().collect();
        assert_eq!(deps["core/Cargo.toml"], ["serde version 1", "tempfile 3 [dev]"]);
        assert_eq!(deps["package.json"], ["react ^19"]);
        assert_eq!(deps["App.csproj"], ["Serilog 4.0"]);
    }
}
