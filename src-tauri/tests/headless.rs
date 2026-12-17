//! Protocole de ferrite-agent, le programme lancé par l'extension VS Code.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

struct Agent {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
    next: u64,
}

impl Agent {
    fn start(ws: &std::path::Path, data: &std::path::Path) -> (Self, Value) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ferrite-agent"))
            .args(["--workspace".as_ref(), ws.as_os_str()])
            .env("FERRITE_DATA_DIR", data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        (Self { child, out, next: 0 }, serde_json::from_str(&line).unwrap())
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{}", json!({"id": id, "method": method, "params": params})).unwrap();
        loop {
            let mut line = String::new();
            assert!(self.out.read_line(&mut line).unwrap() > 0, "sortie fermée");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == json!(id) {
                return v;
            }
        }
    }
}

#[test]
fn sessions_are_per_folder_and_locked() {
    let data = tempfile::tempdir().unwrap();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (mut agent, ready) = Agent::start(a.path(), data.path());
    assert_eq!(ready["event"], "ready");

    let hello = agent.call("hello", json!({}));
    assert_eq!(hello["result"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(hello["result"]["ferrite_settings"], false);
    let s = agent.call("session_new", json!({"name": "essai"}))["result"].clone();
    let opened = agent.call("session_open", json!({"id": s["id"]}));
    assert_eq!(opened["result"]["session"]["name"], "essai");
    assert_eq!(opened["result"]["agent"]["running"], false);
    assert!(agent.call("session_open", json!({"id": "inconnue"}))["error"].is_string());
    assert!(agent.call("send", json!({"session": s["id"], "text": "  "}))["error"].as_str().unwrap().contains("vide"));
    assert!(agent.call("decide", json!({"id": "x", "decision": {"decision": "approve"}}))["error"].is_string());
    assert!(agent.call("inexistante", json!({}))["error"].as_str().unwrap().contains("inconnue"));

    // Même dossier : refusé tant que le premier agent tourne.
    let (mut second, msg) = Agent::start(a.path(), data.path());
    assert_eq!(msg["event"], "fatal");
    assert!(!second.child.wait().unwrap().success());

    // Autre dossier : autre base, sans les sessions du premier.
    let (mut other, ready) = Agent::start(b.path(), data.path());
    assert_eq!(ready["event"], "ready");
    assert_eq!(other.call("sessions", json!({}))["result"], json!([]));
    assert!(other.call("session_open", json!({"id": s["id"]}))["error"].is_string());

    // Entrée fermée : l'agent s'arrête seul, et libère le dossier.
    drop(agent.child.stdin.take());
    assert!(agent.child.wait().unwrap().success());
    let (mut again, ready) = Agent::start(a.path(), data.path());
    assert_eq!(ready["event"], "ready");
    assert_eq!(again.call("sessions", json!({}))["result"].as_array().unwrap().len(), 1);
    let _ = again.child.kill();
    let _ = other.child.kill();
}
