//! Déclaration, lecture et validation des appels d'outils.
//!
//! Le modèle n'est jamais supposé respecter le format : les appels arrivent par l'API
//! native, en XML façon Qwen3-Coder ou en JSON façon Hermes, parfois abîmés. Tout est
//! ramené à un [`ToolCall`] conforme au schéma, ou à une erreur explicite renvoyée au
//! modèle pour qu'il se corrige.

use std::sync::LazyLock;

use serde_json::{Map, Value, json};

use super::streaming::RawToolCall;
use crate::sessions::{ToolCall, new_id};

/// (nom, type, description, obligatoire)
type Param = (&'static str, &'static str, &'static str, bool);
/// (nom, description, paramètres)
type Spec = (&'static str, &'static str, &'static [Param]);

const PATH: Param = ("path", "string", "Chemin relatif à la racine du projet", true);

const TOOLS: &[Spec] = &[
    (
        "read_file",
        "Lit un fichier texte, en entier ou entre deux lignes.",
        &[
            PATH,
            ("start_line", "integer", "Première ligne (1 par défaut)", false),
            ("end_line", "integer", "Dernière ligne incluse", false),
        ],
    ),
    (
        "write_file",
        "Remplace tout le contenu d'un fichier (le crée s'il n'existe pas). Lire d'abord un fichier existant.",
        &[PATH, ("content", "string", "Contenu complet du fichier", true)],
    ),
    (
        "create_file",
        "Crée un nouveau fichier. Échoue s'il existe déjà.",
        &[PATH, ("content", "string", "Contenu complet du fichier", true)],
    ),
    ("delete_file", "Supprime un fichier ou un dossier vide, après confirmation de l'utilisateur.", &[PATH]),
    (
        "rename_file",
        "Renomme ou déplace un fichier ou un dossier.",
        &[PATH, ("new_path", "string", "Nouveau chemin relatif", true)],
    ),
    (
        "list_directory",
        "Liste le contenu d'un dossier.",
        &[("path", "string", "Dossier relatif (racine par défaut)", false)],
    ),
    (
        "search_files",
        "Cherche des fichiers par nom ou motif, par exemple « *.rs » ou « src/**/mod.rs ».",
        &[("pattern", "string", "Partie du nom ou motif glob", true)],
    ),
    (
        "search_in_files",
        "Cherche un texte ou une expression régulière dans les fichiers du projet.",
        &[
            ("query", "string", "Texte recherché", true),
            ("regex", "boolean", "Interpréter query comme une expression régulière", false),
            ("case_sensitive", "boolean", "Respecter la casse", false),
            ("glob", "string", "Limiter aux fichiers correspondants, par exemple « *.ts »", false),
        ],
    ),
    (
        "inspect_project",
        "Vue d'ensemble : type de projet, commandes de compilation et de test, liste des fichiers.",
        &[],
    ),
    ("detect_project_type", "Détecte les types de projet et leurs commandes.", &[]),
    ("inspect_dependencies", "Liste les dépendances déclarées dans les manifestes.", &[]),
    ("analyze_code", "Analyse syntaxique d'un fichier : symboles avec leurs lignes et erreurs de syntaxe.", &[PATH]),
    (
        "find_references",
        "Trouve les définitions et utilisations d'un symbole dans tout le projet.",
        &[("symbol", "string", "Identifiant exact (fonction, type, variable…)", true)],
    ),
    (
        "apply_patch",
        "Modifie un fichier existant. Donner old_text et new_text (recommandé), ou un diff unifié dans patch.",
        &[
            PATH,
            ("old_text", "string", "Passage exact à remplacer, unique dans le fichier", false),
            ("new_text", "string", "Texte de remplacement (vide pour supprimer)", false),
            ("replace_all", "boolean", "Remplacer toutes les occurrences", false),
            ("patch", "string", "Diff unifié avec des sections @@", false),
        ],
    ),
    ("get_file_diff", "Montre les modifications d'un fichier depuis le début de la session.", &[PATH]),
    (
        "run_command",
        "Exécute une commande PowerShell non interactive dans le projet, après autorisation.",
        &[
            ("command", "string", "Ligne de commande", true),
            ("dir", "string", "Sous-dossier d'exécution", false),
            ("timeout_s", "integer", "Délai maximal en secondes", false),
        ],
    ),
    (
        "build_project",
        "Compile le projet avec la commande détectée et résume les erreurs.",
        &[("dir", "string", "Sous-projet à compiler", false)],
    ),
    (
        "run_tests",
        "Lance les tests du projet avec la commande détectée et résume les échecs.",
        &[("dir", "string", "Sous-projet à tester", false)],
    ),
    (
        "inspect_build_errors",
        "Détaille les erreurs de la dernière commande exécutée, avec le code concerné.",
        &[],
    ),
    ("git_status", "État du dépôt : branche et fichiers modifiés.", &[]),
    (
        "git_diff",
        "Différences non validées, pour un fichier ou tout le projet.",
        &[
            ("path", "string", "Fichier ou dossier", false),
            ("staged", "boolean", "Différences déjà indexées", false),
        ],
    ),
    ("git_log", "Derniers commits.", &[("limit", "integer", "Nombre de commits (20 par défaut)", false)]),
    (
        "git_commit",
        "Crée un commit, après confirmation. Sans paths, valide toutes les modifications du projet.",
        &[
            ("message", "string", "Message de commit", true),
            ("paths", "array", "Fichiers à inclure", false),
        ],
    ),
    (
        "process",
        "Programmes en arrière-plan : serveur de développement, application à tester. action = start (lance \
         `command` sous le nom `name`), output (dernières lignes de sortie), stop, list. Ils restent actifs \
         entre deux demandes. Pour piloter ensuite la fenêtre d'une application Tauri ou Electron avec l'outil \
         page, lancer avec inspect=true (Electron : ajouter --remote-debugging-port=$env:FERRITE_INSPECT_PORT).",
        &[
            ("action", "string", "start, output, stop ou list", true),
            ("name", "string", "Nom court du processus, par exemple « web » ou « app »", false),
            ("command", "string", "Commande PowerShell (start), par exemple « npm run dev »", false),
            ("dir", "string", "Dossier relatif où lancer la commande (défaut : racine)", false),
            ("wait_for", "string", "start : attendre ce texte dans la sortie, ou cette adresse http qui répond", false),
            ("inspect", "boolean", "start : rendre la fenêtre de l'application pilotable par l'outil page", false),
            ("lines", "integer", "output : nombre de lignes (défaut 60)", false),
        ],
    ),
    (
        "page",
        "Teste une interface comme un utilisateur, dans le navigateur de test ou la fenêtre d'une application \
         lancée avec inspect. action = open (aller à `url`), snapshot (lire la page : texte et éléments \
         numérotés [e12], erreurs de console), click (`ref` ou `text`), type (écrire `text` dans le champ `ref`, \
         `submit` pour Entrée), key (`key` : Enter, Tab, Escape, ArrowDown, Ctrl+S…), wait (attendre que `text` \
         apparaisse, ou disparaisse avec `gone`), close. Chaque action rend la page à jour. `open` accepte aussi une adresse web publique \
         (documentation, résultat de web_search) ; le premier accès à un site demande l'accord de l'utilisateur.",
        &[
            ("action", "string", "open, snapshot, click, type, key, wait ou close", true),
            ("target", "string", "« browser » (défaut) ou le nom d'un processus lancé avec inspect", false),
            ("url", "string", "open : adresse, par exemple http://localhost:5173", false),
            ("ref", "string", "Repère d'un élément lu par snapshot, par exemple e12", false),
            ("text", "string", "type : texte à écrire ; click : texte de l'élément ; wait : texte attendu", false),
            ("key", "string", "key : touche ou combinaison", false),
            ("submit", "boolean", "type : appuyer sur Entrée après la saisie", false),
            ("gone", "boolean", "wait : attendre la disparition du texte", false),
            ("timeout_s", "integer", "wait : délai en secondes (défaut 10)", false),
        ],
    ),
    (
        "web_search",
        "Cherche sur le web dans le navigateur de test et renvoie les meilleurs résultats (titre, adresse, \
         extrait). Utile pour la documentation, les messages d'erreur, les versions de bibliothèques. \
         Ensuite, lire une page avec « page open <adresse> ». La première recherche demande l'accord de \
         l'utilisateur pour aller sur le web.",
        &[
            ("query", "string", "Ce qu'il faut chercher", true),
            ("count", "integer", "Nombre de résultats (défaut 8, max 15)", false),
        ],
    ),
    (
        "mcp_tools",
        "Cherche parmi les outils des serveurs MCP externes (par exemple REA, ingénierie inverse). Donne leur \
         description et leurs paramètres. À utiliser avant mcp_call.",
        &[
            ("query", "string", "Mots-clés, par exemple « decompile function » ; vide pour tout lister", false),
            ("server", "string", "Limiter à un serveur", false),
        ],
    ),
    (
        "mcp_call",
        "Appelle un outil d'un serveur MCP externe, après autorisation. Les chemins de fichiers doivent être absolus.",
        &[
            ("server", "string", "Nom du serveur, tel que donné par mcp_tools", true),
            ("tool", "string", "Nom exact de l'outil", true),
            ("arguments", "object", "Arguments conformes au schéma de l'outil", false),
        ],
    ),
];

/// Outils réservés aux serveurs MCP, retirés quand aucun n'est activé.
pub fn is_mcp(name: &str) -> bool {
    name.starts_with("mcp_")
}

/// Noms de paramètres que les modèles confondent avec les nôtres.
const ALIASES: &[(&str, &[&str])] = &[
    ("path", &["file_path", "filepath", "filename", "file", "directory", "target_file"]),
    ("content", &["contents", "text", "file_content"]),
    ("new_path", &["destination", "new_name", "to"]),
    ("old_text", &["old_string", "old_str", "search"]),
    ("new_text", &["new_string", "new_str", "replace"]),
    ("patch", &["diff"]),
    ("command", &["cmd"]),
    ("dir", &["cwd", "workdir", "working_directory", "path"]),
    ("query", &["pattern", "text", "search"]),
    ("pattern", &["query", "name", "glob"]),
    ("symbol", &["name", "identifier"]),
    ("message", &["commit_message"]),
    ("timeout_s", &["timeout"]),
];

/// Définitions proposées au modèle, sans les outils MCP s'il n'y a aucun serveur.
pub fn definitions_for(mcp: bool) -> Value {
    let all = definitions().as_array().cloned().unwrap_or_default();
    Value::Array(all.into_iter().filter(|t| mcp || !is_mcp(t["function"]["name"].as_str().unwrap_or(""))).collect())
}

/// Définitions au format `tools` de l'API OpenAI.
pub fn definitions() -> &'static Value {
    static DEFS: LazyLock<Value> = LazyLock::new(|| {
        TOOLS
            .iter()
            .map(|(name, desc, params)| {
                let props: Map<String, Value> = params
                    .iter()
                    .map(|(n, ty, d, _)| {
                        let mut p = json!({"type": ty, "description": d});
                        if *ty == "array" {
                            p["items"] = json!({"type": "string"});
                        }
                        if *ty == "object" {
                            p["additionalProperties"] = json!(true);
                        }
                        (n.to_string(), p)
                    })
                    .collect();
                let required: Vec<_> = params.iter().filter(|p| p.3).map(|p| p.0).collect();
                json!({"type": "function", "function": {"name": name, "description": desc,
                    "parameters": {"type": "object", "properties": props, "required": required}}})
            })
            .collect()
    });
    &DEFS
}

/// Extrait les appels écrits en texte. Retourne le texte restant et les appels.
pub fn extract_text_calls(content: &str) -> (String, Vec<RawToolCall>) {
    let start = ["<tool_call>", "<function="]
        .iter()
        .filter_map(|m| content.match_indices(m).map(|(i, _)| i).find(|&i| !in_code_fence(content, i)))
        .min();
    let Some(start) = start else { return (content.to_string(), vec![]) };
    let (text, block) = content.split_at(start);
    let mut calls = Vec::new();
    if block.contains("<function=") {
        // Les contenus de fichiers peuvent eux-mêmes contenir « <function= » : seuls
        // ceux placés en début de ligne et portant un nom connu ouvrent un appel.
        let opens: Vec<usize> = block
            .match_indices("<function=")
            .map(|(i, _)| i)
            .filter(|&i| {
                let name = block[i + 10..].split(['>', '\n']).next().unwrap_or("").trim();
                starts_line(&block[..i]) && (i < 40 || TOOLS.iter().any(|t| t.0 == name))
            })
            .collect();
        for (n, &i) in opens.iter().enumerate() {
            let end = opens.get(n + 1).copied().unwrap_or(block.len());
            calls.push(parse_xml_call(&block[i + 10..end]));
        }
    } else {
        for part in block.split("<tool_call>").skip(1) {
            let body = part.split("</tool_call>").next().unwrap_or("").trim();
            let v = parse_json(body).unwrap_or_default();
            let args = v.get("arguments").or_else(|| v.get("parameters")).cloned().unwrap_or(json!({}));
            calls.push(RawToolCall {
                id: String::new(),
                name: v["name"].as_str().unwrap_or("").into(),
                arguments: if v.is_null() { body.into() } else { args.to_string() },
            });
        }
    }
    (text.trim_end().to_string(), calls)
}

fn starts_line(before: &str) -> bool {
    let b = before.trim_end_matches([' ', '\t', '\r']);
    b.is_empty() || b.ends_with(['\n', '>'])
}

fn in_code_fence(s: &str, at: usize) -> bool {
    s[..at].lines().filter(|l| l.trim_start().starts_with("```")).count() % 2 == 1
}

/// Lit `nom>\n<parameter=a>\n…\n</parameter>\n</function>`.
fn parse_xml_call(s: &str) -> RawToolCall {
    let (name, body) = s.split_once('>').unwrap_or((s, ""));
    let name = name.trim().to_string();
    let (body, complete) = match body.rfind("</function>") {
        Some(i) => (&body[..i], true),
        None => (body, false),
    };
    let known = TOOLS.iter().find(|t| t.0 == name).map(|t| t.2);
    // Idem : seul un paramètre connu de l'outil ouvre une nouvelle valeur.
    let opens: Vec<(usize, &str)> = body
        .match_indices("<parameter=")
        .filter_map(|(i, _)| Some((i, body[i + 11..].split_once('>')?.0)))
        .filter(|(i, p)| {
            starts_line(&body[..*i]) && known.is_none_or(|k| k.iter().any(|k| k.0 == *p || is_alias(k.0, p)))
        })
        .collect();
    let mut args = Map::new();
    for (n, (i, p)) in opens.iter().enumerate() {
        let end = opens.get(n + 1).map_or(body.len(), |o| o.0);
        let raw = &body[i + 11 + p.len() + 1..end];
        let value = raw.rfind("</parameter>").map_or(raw.trim_end(), |e| &raw[..e]);
        let value = value.strip_prefix("\r\n").or_else(|| value.strip_prefix('\n')).unwrap_or(value);
        let value = value.strip_suffix('\n').map(|v| v.strip_suffix('\r').unwrap_or(v)).unwrap_or(value);
        args.insert(p.trim().into(), Value::String(value.into()));
    }
    let json = Value::Object(args).to_string();
    // Sans balise fermante, l'appel a été coupé : arguments rendus volontairement illisibles.
    RawToolCall { id: String::new(), name, arguments: if complete { json } else { json[..json.len() - 1].into() } }
}

/// Analyse JSON tolérant les défauts courants : bloc Markdown, retours à la ligne bruts
/// dans les chaînes, virgules finales, double encodage. Un objet tronqué reste une erreur.
pub fn parse_json(s: &str) -> Option<Value> {
    let s = s.trim();
    let s = s.strip_prefix("```json").or_else(|| s.strip_prefix("```")).unwrap_or(s);
    let s = s.strip_suffix("```").unwrap_or(s).trim();
    let v = serde_json::from_str::<Value>(s).or_else(|_| serde_json::from_str(&repair(s))).ok()?;
    match &v {
        Value::String(inner) if inner.trim_start().starts_with('{') => parse_json(inner),
        _ => Some(v),
    }
}

fn repair(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let (mut in_str, mut chars) = (false, s.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                in_str = !in_str;
                out.push(c);
            }
            '\\' if in_str => match chars.next() {
                Some(n) if "\"\\/bfnrtu".contains(n) => out.extend([c, n]),
                // « \d » ou « src\app » non échappés.
                Some(n) => out.extend(['\\', '\\', n]),
                None => out.push(c),
            },
            '\n' if in_str => out.push_str("\\n"),
            '\r' if in_str => out.push_str("\\r"),
            '\t' if in_str => out.push_str("\\t"),
            ',' if !in_str => {
                let mut ahead = chars.clone();
                if !matches!(ahead.find(|c| !c.is_whitespace()), Some('}' | ']')) {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn is_alias(canonical: &str, name: &str) -> bool {
    ALIASES.iter().any(|(c, a)| *c == canonical && a.contains(&name))
}

/// Valide un appel. L'appel est toujours retourné, avec un motif d'erreur éventuel.
pub fn validate(raw: RawToolCall) -> (ToolCall, Result<(), String>) {
    let id = if raw.id.is_empty() { new_id() } else { raw.id };
    // « functions.read_file » et variantes.
    let name = raw.name.trim().rsplit(['.', ':']).next().unwrap_or("").to_string();
    let mut call = ToolCall { id, name, arguments: json!({}) };
    let Some((_, _, params)) = TOOLS.iter().find(|t| t.0 == call.name) else {
        let names: Vec<_> = TOOLS.iter().map(|t| t.0).collect();
        let error = format!("Outil inconnu « {} ». Outils disponibles : {}", call.name, names.join(", "));
        return (call, Err(error));
    };
    let text = if raw.arguments.trim().is_empty() { "{}" } else { &raw.arguments };
    let Some(Value::Object(given)) = parse_json(text) else {
        let error = "Arguments illisibles ou tronqués : renvoyer l'appel complet. Pour un contenu long, créer le \
                     fichier en plusieurs étapes plus courtes.";
        return (call, Err(error.into()));
    };
    let mut args = Map::new();
    let mut errors = Vec::new();
    for (name, ty, _, required) in *params {
        let alias = |(k, _): &(&String, &Value)| is_alias(name, k) && !params.iter().any(|p| p.0 == k.as_str());
        let value = given.get(*name).or_else(|| given.iter().find(alias).map(|(_, v)| v)).filter(|v| !v.is_null());
        match value {
            Some(v) => match coerce(v, ty) {
                Some(v) => drop(args.insert(name.to_string(), v)),
                None => errors.push(format!("« {name} » doit être de type {ty}")),
            },
            None if *required => errors.push(format!("paramètre obligatoire manquant : « {name} »")),
            None => {}
        }
    }
    call.arguments = Value::Object(args);
    let result = if errors.is_empty() {
        Ok(())
    } else {
        let expected: Vec<_> =
            params.iter().map(|p| format!("{}: {}{}", p.0, p.1, if p.3 { "" } else { " (facultatif)" })).collect();
        Err(format!("Appel invalide de {} : {}. Attendu : {}", call.name, errors.join(" ; "), expected.join(", ")))
    };
    (call, result)
}

fn coerce(v: &Value, ty: &str) -> Option<Value> {
    Some(match (ty, v) {
        ("string", Value::String(_)) | ("boolean", Value::Bool(_)) => v.clone(),
        ("string", Value::Number(_) | Value::Bool(_)) => Value::String(v.to_string()),
        // Contenu d'un fichier JSON fourni comme objet au lieu d'une chaîne.
        ("string", Value::Object(_)) => Value::String(serde_json::to_string_pretty(v).ok()?),
        ("integer", Value::Number(n)) => json!(n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?),
        ("integer", Value::String(s)) => json!(s.trim().parse::<i64>().ok()?),
        ("boolean", Value::String(s)) => match s.trim().to_lowercase().as_str() {
            "true" | "1" => json!(true),
            "false" | "0" | "" => json!(false),
            _ => return None,
        },
        ("object", Value::Object(_)) => v.clone(),
        ("object", Value::String(s)) if s.trim().is_empty() => json!({}),
        ("object", Value::String(s)) => match parse_json(s)? {
            o @ Value::Object(_) => o,
            _ => return None,
        },
        ("array", Value::Array(a)) => json!(a.iter().map(|v| v.as_str()).collect::<Option<Vec<_>>>()?),
        ("array", Value::String(s)) => match parse_json(s) {
            Some(Value::Array(a)) => return coerce(&Value::Array(a), ty),
            _ => json!(s.split([',', '\n']).map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>()),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(name: &str, args: &str) -> RawToolCall {
        RawToolCall { id: "i".into(), name: name.into(), arguments: args.into() }
    }

    #[test]
    fn qwen_xml_calls() {
        let t = "Je regarde.\n<tool_call>\n<function=apply_patch>\n<parameter=path>\nsrc/a.rs\n</parameter>\n\
                 <parameter=old_text>\n    let x = \"<b>\";\n\n</parameter>\n<parameter=new_text>\n\n</parameter>\n\
                 </function>\n</tool_call>\n<function=git_status>\n</function>";
        let (text, calls) = extract_text_calls(t);
        assert_eq!(text, "Je regarde.");
        assert_eq!(calls.len(), 2);
        let (c, r) = validate(calls[0].clone());
        r.unwrap();
        assert_eq!(c.arguments["old_text"], "    let x = \"<b>\";\n");
        assert_eq!(c.arguments["new_text"], "");
        assert_eq!(validate(calls[1].clone()).0.name, "git_status");
    }

    #[test]
    fn truncated_call_is_never_executed() {
        let t = "<tool_call>\n<function=write_file>\n<parameter=path>\na\n</parameter>\n<parameter=content>\nmoitié";
        let (_, calls) = extract_text_calls(t);
        assert!(validate(calls[0].clone()).1.is_err());
        assert!(validate(raw("write_file", r#"{"path":"a","content":"moit"#)).1.is_err());
    }

    #[test]
    fn markers_inside_values_and_fences() {
        let t = "<tool_call>\n<function=write_file>\n<parameter=path>\na.md\n</parameter>\n<parameter=content>\n\
                 x </parameter> y\n<parameter=inconnu>\n</parameter>\n</function>\n</tool_call>";
        let (_, calls) = extract_text_calls(t);
        let c = validate(calls[0].clone()).0;
        assert_eq!(c.arguments["content"], "x </parameter> y\n<parameter=inconnu>");
        let doc = "Exemple :\n```\n<tool_call>\n<function=git_status>\n</function>\n```\nfin";
        assert_eq!(extract_text_calls(doc), (doc.to_string(), vec![]));
    }

    #[test]
    fn hermes_json_calls() {
        let t = "<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\",}}\n</tool_call>";
        let (_, c) = extract_text_calls(t);
        assert_eq!(validate(c[0].clone()).0.arguments["path"], "a");
    }

    #[test]
    fn repairs_coerces_and_explains() {
        let (c, r) = validate(raw("functions.read_file", "{\"file_path\": \"src\\a.rs\", \"start_line\": \"3\",}"));
        r.unwrap();
        assert_eq!((c.arguments["path"].as_str(), c.arguments["start_line"].as_i64()), (Some("src\\a.rs"), Some(3)));
        let (c, r) = validate(raw("write_file", "{\"path\":\"a.json\",\"content\":{\"k\":1}}"));
        r.unwrap();
        assert!(c.arguments["content"].as_str().unwrap().contains("\"k\": 1"));
        let (c, _) = validate(raw("write_file", "{\"path\":\"a\",\"content\":\"l1\nl2\"}"));
        assert_eq!(c.arguments["content"], "l1\nl2");
        let (c, _) = validate(raw("read_file", "\"{\\\"path\\\":\\\"z\\\"}\""));
        assert_eq!(c.arguments["path"], "z");
        assert!(validate(raw("read_file", "{}")).1.unwrap_err().contains("path"));
        assert!(validate(raw("read_file", "{\"path\":\"a\",\"start_line\":\"x\"}")).1.is_err());
        assert!(validate(raw("launch", "{}")).1.unwrap_err().contains("read_file"));
        validate(raw("git_status", "")).1.unwrap();
        let (c, _) = validate(raw("git_commit", r#"{"message":"m","paths":"a, b"}"#));
        assert_eq!(c.arguments["paths"], json!(["a", "b"]));
        assert_eq!(definitions().as_array().unwrap().len(), 28);
        assert_eq!(definitions_for(false).as_array().unwrap().len(), 26);
    }
}
