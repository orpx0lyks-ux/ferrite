//! Boucle complète de l'agent contre un serveur HTTP local qui rejoue des réponses
//! au format de llama.cpp. Le projet, la base et les commandes sont réels.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ferrite_lib::agent::{Agent, AgentEvent, Decision, EventSink, review};
use ferrite_lib::security::Sandbox;
use ferrite_lib::sessions::{ChangeStatus, Database, OpStatus, Role};
use ferrite_lib::settings::{AppSettings, McpServerConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

enum Reply {
    Sse(Vec<Value>),
    Error(u16, &'static str),
    /// Envoie un fragment puis garde la connexion ouverte.
    Hang(&'static str),
}

fn text(t: &str) -> Reply {
    Reply::Sse(vec![
        json!({"choices":[{"delta":{"content":t}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":2}}),
    ])
}

fn call(name: &str, args: Value) -> Reply {
    raw_call(name, &args.to_string())
}

fn raw_call(name: &str, args: &str) -> Reply {
    let mid = (0..=args.len() / 2).rev().find(|i| args.is_char_boundary(*i)).unwrap();
    let f = |v: Value| json!({"choices":[{"delta":{"tool_calls":[v]}}]});
    Reply::Sse(vec![
        f(json!({"index":0,"id":format!("call_{name}"),"function":{"name":name,"arguments":""}})),
        f(json!({"index":0,"function":{"arguments":&args[..mid]}})),
        f(json!({"index":0,"function":{"arguments":&args[mid..]}})),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ])
}

type Requests = Arc<Mutex<Vec<Value>>>;

async fn server(replies: Vec<Reply>) -> (String, Requests) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    let seen: Requests = Arc::default();
    let (log, queue) = (seen.clone(), Arc::new(Mutex::new(VecDeque::from(replies))));
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let (log, queue) = (log.clone(), queue.clone());
            tokio::spawn(async move {
                let (mut buf, mut chunk) = (Vec::new(), [0u8; 65536]);
                let body = loop {
                    let n = s.read(&mut chunk).await.unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let Some(h) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&buf[..h]).to_lowercase();
                    let len: usize = head.split("content-length: ").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
                    if buf.len() >= h + 4 + len {
                        break buf[h + 4..h + 4 + len].to_vec();
                    }
                };
                log.lock().unwrap().push(serde_json::from_slice(&body).unwrap());
                let reply = queue.lock().unwrap().pop_front().expect("requête inattendue");
                let ok = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
                match reply {
                    Reply::Sse(chunks) => {
                        let mut out = ok.to_string();
                        chunks.iter().for_each(|c| out.push_str(&format!("data: {c}\n\n")));
                        out.push_str("data: [DONE]\n\n");
                        // Petits paquets, pour éprouver le décodeur.
                        for p in out.as_bytes().chunks(37) {
                            s.write_all(p).await.unwrap();
                        }
                    }
                    Reply::Error(code, m) => {
                        let b = json!({"error":{"message":m}}).to_string();
                        let h = format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len());
                        s.write_all(h.as_bytes()).await.unwrap();
                    }
                    Reply::Hang(t) => {
                        let c = json!({"choices":[{"delta":{"content":t}}]});
                        s.write_all(format!("{ok}data: {c}\n\n").as_bytes()).await.unwrap();
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            });
        }
    });
    (url, seen)
}

struct Sink(mpsc::UnboundedSender<(String, AgentEvent)>);
impl EventSink for Sink {
    fn emit(&self, s: &str, e: AgentEvent) {
        let _ = self.0.send((s.into(), e));
    }
}

struct Bench {
    dir: tempfile::TempDir,
    db: Arc<Database>,
    agent: Arc<Agent>,
    events: mpsc::UnboundedReceiver<(String, AgentEvent)>,
    id: String,
    requests: Requests,
}

impl Bench {
    async fn new(mode: &str, replies: Vec<Reply>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "un\r\ndeux\r\n").unwrap();
        let (url, requests) = server(replies).await;
        let db = Arc::new(Database::in_memory().unwrap());
        let id = db.create_session("t", dir.path()).unwrap().id;
        db.save_session_settings(&id, &json!({"base_url": url, "permission_mode": mode})).unwrap();
        let (tx, events) = mpsc::unbounded_channel();
        let agent = Agent::new(db.clone(), Arc::new(Sink(tx)));
        Self { dir, db, agent, events, id, requests }
    }

    /// Envoie un message et répond aux demandes d'autorisation ; retourne l'état final.
    async fn turn(&mut self, msg: &str, mut decide: impl FnMut(&str, &str) -> Decision) -> (String, usize) {
        self.agent.send(&self.id, msg).unwrap();
        let mut asked = 0;
        loop {
            let (_, e) = tokio::time::timeout(Duration::from_secs(60), self.events.recv()).await.unwrap().unwrap();
            match e {
                AgentEvent::Approval { request } => {
                    asked += 1;
                    let d = decide(&request.title, &request.detail);
                    assert!(self.agent.resolve(&request.id, d));
                }
                AgentEvent::Finished { status } => return (status, asked),
                _ => {}
            }
        }
    }

    fn file(&self, p: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(p)).ok()
    }

    fn statuses(&self) -> Vec<OpStatus> {
        self.db.operations(&self.id).unwrap().iter().map(|o| o.status).collect()
    }

    /// Dernier résultat d'outil transmis au modèle dans la requête `i`.
    fn tool_result(&self, i: usize) -> String {
        self.requests.lock().unwrap()[i]["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().into()
    }
}

fn yes(_: &str, _: &str) -> Decision {
    Decision::Approve
}

#[tokio::test]
async fn reads_edits_runs_and_reverts() {
    let mut b = Bench::new("ask", vec![
        call("read_file", json!({"path":"a.txt"})),
        call("apply_patch", json!({"path":"a.txt","old_text":"deux","new_text":"trois"})),
        call("create_file", json!({"path":"src/n.rs","content":"fn main() {}\n"})),
        call("run_command", json!({"command":"Get-Content a.txt"})),
        text("Terminé."),
    ]).await;
    let (status, asked) = b.turn("remplace deux", yes).await;
    assert_eq!((status.as_str(), asked), ("done", 3), "lecture libre, deux écritures et une commande validées");
    assert_eq!(b.file("a.txt").unwrap(), "un\r\ntrois\r\n", "fins de ligne conservées");
    assert!(b.tool_result(1).contains("deux"));
    assert!(b.tool_result(4).contains("trois") && b.tool_result(4).contains("code 0"));
    assert!(b.requests.lock().unwrap()[0]["tools"].as_array().unwrap().len() == 25, "REA est proposé désactivé");

    let d = review::pending_diff(&b.db, &b.id, "a.txt").unwrap();
    assert!(d.before.contains("deux") && d.after.contains("trois"));
    let ids: Vec<_> = b.db.changes(&b.id).unwrap().iter().map(|c| c.id.clone()).collect();
    let sb = Sandbox::new(b.dir.path()).unwrap();
    review::revert(&b.db, &sb, &b.id, &ids).unwrap();
    assert_eq!(b.file("a.txt").unwrap(), "un\r\ndeux\r\n");
    assert!(b.file("src/n.rs").is_none());
    assert!(b.db.changes(&b.id).unwrap().iter().all(|c| c.status == ChangeStatus::Reverted));
    assert_eq!(b.db.session(&b.id).unwrap().status, "done");
}

#[tokio::test]
async fn failing_command_is_shown_as_failed() {
    let mut b = Bench::new("ask", vec![
        call("run_command", json!({"command":"exit 3"})),
        call("run_command", json!({"command":"exit 0"})),
        text("vu"),
    ]).await;
    let (status, _) = b.turn("x", yes).await;
    assert_eq!(status, "done", "l'agent reçoit l'échec et continue");
    assert_eq!(b.statuses(), [OpStatus::Error, OpStatus::Done]);
    assert!(b.tool_result(1).contains("code 3") && !b.tool_result(1).starts_with("Erreur"));
}

#[tokio::test]
async fn rejection_leaves_files_untouched() {
    let mut b = Bench::new("ask", vec![
        call("apply_patch", json!({"path":"a.txt","old_text":"un","new_text":"1"})),
        call("delete_file", json!({"path":"a.txt"})),
        text("D'accord."),
    ]).await;
    b.turn("x", |_, _| Decision::Reject { reason: "pas ce fichier".into() }).await;
    assert_eq!(b.file("a.txt").unwrap(), "un\r\ndeux\r\n");
    assert_eq!(b.statuses(), [OpStatus::Rejected, OpStatus::Rejected]);
    assert!(b.tool_result(1).contains("pas ce fichier"));
}

#[tokio::test]
async fn auto_mode_still_confirms_dangerous_actions() {
    let mut b = Bench::new("auto_edit", vec![
        call("apply_patch", json!({"path":"a.txt","old_text":"un","new_text":"1"})),
        call("run_command", json!({"command":"cargo --version"})),
        call("run_command", json!({"command":"Remove-Item a.txt"})),
        call("delete_file", json!({"path":"a.txt"})),
        text("ok"),
    ]).await;
    let mut titles = vec![];
    let (_, asked) = b.turn("x", |t, d| {
        titles.push(format!("{t}|{d}"));
        if t.starts_with("Supprimer") { Decision::Approve } else { Decision::Reject { reason: String::new() } }
    }).await;
    assert_eq!(asked, 2, "{titles:?}");
    assert!(titles[0].contains("Remove-Item") && titles[1].starts_with("Supprimer a.txt"));
    assert!(b.file("a.txt").is_none());
    // Une suppression reste réversible.
    let sb = Sandbox::new(b.dir.path()).unwrap();
    let ids: Vec<_> = b.db.changes(&b.id).unwrap().iter().map(|c| c.id.clone()).collect();
    review::revert(&b.db, &sb, &b.id, &ids).unwrap();
    assert_eq!(b.file("a.txt").unwrap(), "un\r\ndeux\r\n");
}

#[tokio::test]
async fn bad_calls_are_reported_and_recovered() {
    let mut b = Bench::new("auto_edit", vec![
        call("read_file", json!({"path":"../../secret.txt"})),
        call("fichier_lire", json!({})),
        raw_call("write_file", "{\"path\":\"b.txt\",\"content\":\"coup"),
        call("write_file", json!({"path":"a.txt","content":"écrasé"})),
        call("create_file", json!({"path":"b.txt","content":"bon"})),
        text("ok"),
    ]).await;
    let (status, _) = b.turn("x", yes).await;
    assert_eq!(status, "done");
    use OpStatus::*;
    assert_eq!(b.statuses(), [Error, Error, Error, Error, Done]);
    assert!(b.tool_result(1).contains("Accès refusé"));
    assert!(b.tool_result(2).contains("Outil inconnu"));
    assert!(b.tool_result(3).contains("tronqués"));
    assert!(b.tool_result(4).contains("read_file"), "écrasement sans lecture refusé");
    assert_eq!(b.file("a.txt").unwrap(), "un\r\ndeux\r\n");
    assert_eq!(b.file("b.txt").unwrap(), "bon");
}

#[tokio::test]
async fn falls_back_to_textual_tools() {
    let mut b = Bench::new("auto_edit", vec![
        Reply::Error(500, "tools param requires --jinja flag"),
        text("Je lis.\n<tool_call>\n<function=read_file>\n<parameter=path>\na.txt\n</parameter>\n</function>\n</tool_call>"),
        text("Lu."),
    ]).await;
    let (status, _) = b.turn("lis", yes).await;
    assert_eq!(status, "done");
    let r = b.requests.lock().unwrap();
    assert!(r[1].get("tools").is_none());
    assert!(r[1]["messages"][0]["content"].as_str().unwrap().contains("<function=nom_outil>"));
    let last = r[2]["messages"].as_array().unwrap().last().unwrap();
    assert!(last["role"] == "user" && last["content"].as_str().unwrap().contains("<tool_response>"));
    let m = b.db.messages(&b.id).unwrap();
    assert_eq!((m[1].content.as_str(), m[1].tool_calls.len()), ("Je lis.", 1));
}

#[tokio::test]
async fn stop_keeps_partial_answer_and_session_is_reusable() {
    let mut b = Bench::new("ask", vec![Reply::Hang("Début de rép"), text("Reprise.")]).await;
    b.agent.send(&b.id, "x").unwrap();
    while !matches!(b.events.recv().await.unwrap().1, AgentEvent::Delta { .. }) {}
    assert_eq!(b.agent.snapshot(&b.id).content, "Début de rép");
    b.agent.stop_and_wait(&b.id).await;
    assert_eq!(b.db.session(&b.id).unwrap().status, "interrupted");
    assert_eq!(b.db.messages(&b.id).unwrap()[1].content, "Début de rép");
    while !matches!(b.events.recv().await.unwrap().1, AgentEvent::Finished { .. }) {}
    assert_eq!(b.turn("continue", yes).await.0, "done");
}

#[tokio::test]
async fn stop_while_waiting_for_approval() {
    let mut b = Bench::new("ask", vec![call("run_command", json!({"command":"echo x"})), text("ok")]).await;
    b.agent.send(&b.id, "x").unwrap();
    while !matches!(b.events.recv().await.unwrap().1, AgentEvent::Approval { .. }) {}
    assert_eq!(b.agent.snapshot(&b.id).approvals.len(), 1);
    b.agent.stop_and_wait(&b.id).await;
    assert!(b.agent.snapshot(&b.id).approvals.is_empty());
    assert_eq!(b.statuses(), [OpStatus::Cancelled]);
}

#[tokio::test]
async fn endless_repetition_is_stopped() {
    let mut b = Bench::new("ask", (0..8).map(|_| call("git_status", json!({}))).collect()).await;
    let (status, _) = b.turn("x", yes).await;
    assert_eq!(status, "error");
    assert_eq!(b.db.messages(&b.id).unwrap().last().unwrap().role, Role::Notice);
    // Trois appels identiques d'affilée suffisent : inutile de tous les répéter.
    assert_eq!(b.requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn revert_refuses_to_lose_later_edits_and_server_errors_are_shown() {
    let mut b = Bench::new("auto_edit", vec![
        call("apply_patch", json!({"path":"a.txt","old_text":"un","new_text":"1"})),
        text("ok"),
        Reply::Error(503, "Loading model"),
    ]).await;
    b.turn("x", yes).await;
    std::fs::write(b.dir.path().join("a.txt"), "modifié à la main").unwrap();
    let ids: Vec<_> = b.db.changes(&b.id).unwrap().iter().map(|c| c.id.clone()).collect();
    let sb = Sandbox::new(b.dir.path()).unwrap();
    assert!(review::revert(&b.db, &sb, &b.id, &ids).is_err());
    assert_eq!(b.file("a.txt").unwrap(), "modifié à la main");
    assert_eq!(b.turn("y", yes).await.0, "error");
    assert!(b.db.messages(&b.id).unwrap().last().unwrap().content.contains("Loading model"));
}

/// Un message envoyé pendant que l'agent travaille est mis en file (pas refusé) et injecté
/// à la frontière d'étape suivante : le modèle le reçoit sans que le tour en cours soit jeté.
#[tokio::test]
async fn message_sent_mid_turn_is_queued_and_injected() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut b = Bench::new("ask", vec![
        call("run_command", json!({"command": "echo A"})),
        text("Les deux sont faits."),
    ]).await;
    let (agent, id) = (b.agent.clone(), b.id.clone());
    let injected = Arc::new(AtomicBool::new(false));
    // Le tour est en pause sur la demande d'autorisation du premier outil : on envoie alors un
    // second message. Il doit être accepté et mis en file, pas refusé « un tour à la fois ».
    let (status, asked) = b.turn("première tâche", move |_, _| {
        if !injected.swap(true, Ordering::SeqCst) {
            agent.send(&id, "deuxième tâche en plein tour").expect("message mis en file, pas refusé");
        }
        Decision::Approve
    }).await;
    assert_eq!((status.as_str(), asked), ("done", 1), "un seul outil à valider, le tour aboutit");
    // Le message injecté est présent dans la requête suivante, après le résultat de l'outil :
    // le modèle en tient donc compte pour la suite.
    let seen = b.requests.lock().unwrap()[1]["messages"].as_array().unwrap().iter().any(|m| {
        m["content"].as_str().is_some_and(|c| c.contains("deuxième tâche en plein tour"))
    });
    assert!(seen, "le message en file est injecté dans la requête suivante");
    // Il est enregistré comme message utilisateur dans le fil, après la première demande.
    let msgs = b.db.messages(&b.id).unwrap();
    assert!(msgs.iter().any(|m| m.role == Role::User && m.content.contains("deuxième tâche")));
    // À la fin du tour, plus rien en attente.
    assert!(b.agent.snapshot(&b.id).pending.is_empty());
}

/// Faux serveur MCP : un outil d'écho en lecture seule, un outil qui échoue, un outil lent.
const FAKE_MCP: &str = r#"
const rl = require('readline').createInterface({ input: process.stdin });
const send = (m) => process.stdout.write(JSON.stringify(m) + '\n');
const tools = [
  { name: 'echo_text', description: 'Renvoie le texte', inputSchema: { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] }, annotations: { readOnlyHint: true } },
  { name: 'always_fails', description: 'Echoue', inputSchema: { type: 'object', properties: {} } },
  { name: 'slow', description: 'Ne répond jamais', inputSchema: { type: 'object', properties: {} } },
];
rl.on('line', (l) => {
  const m = JSON.parse(l);
  if (m.method === 'initialize') send({ jsonrpc: '2.0', id: m.id, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'faux', version: '1.0' } } });
  else if (m.method === 'tools/list' && !m.params.cursor) send({ jsonrpc: '2.0', id: m.id, result: { tools: tools.slice(0, 2), nextCursor: 'p2' } });
  else if (m.method === 'tools/list') send({ jsonrpc: '2.0', id: m.id, result: { tools: tools.slice(2) } });
  else if (m.method === 'tools/call' && m.params.name === 'echo_text') send({ jsonrpc: '2.0', id: m.id, result: { content: [{ type: 'text', text: 'echo:' + m.params.arguments.text }] } });
  else if (m.method === 'tools/call' && m.params.name === 'always_fails') send({ jsonrpc: '2.0', id: m.id, result: { isError: true, content: [{ type: 'text', text: 'fichier illisible' }] } });
});
"#;

#[tokio::test]
async fn mcp_tools_are_found_called_and_confirmed() {
    if ferrite_lib::terminal::process::find_program("node").is_none() {
        eprintln!("node absent : test ignoré");
        return;
    }
    let mut b = Bench::new("auto_edit", vec![
        call("mcp_tools", json!({"query":"echo"})),
        call("mcp_call", json!({"server":"faux","tool":"echo_text","arguments":{"text":"salut"}})),
        call("mcp_call", json!({"server":"faux","tool":"always_fails"})),
        call("mcp_call", json!({"server":"faux","tool":"echo_text"})),
        call("mcp_call", json!({"server":"inconnu","tool":"x"})),
        text("fini"),
    ]).await;
    let script = b.dir.path().join("faux.js");
    std::fs::write(&script, FAKE_MCP).unwrap();
    let settings = AppSettings {
        mcp_servers: vec![McpServerConfig {
            name: "faux".into(),
            command: format!("node \"{}\"", script.display()),
            enabled: true,
        }],
        ..Default::default()
    };
    b.db.save_settings(&settings).unwrap();

    let mut asked = vec![];
    let (status, n) = b.turn("x", |t, _| {
        asked.push(t.to_string());
        Decision::Approve
    }).await;
    assert_eq!(status, "done");
    assert_eq!(n, 1, "seul l'outil non déclaré en lecture seule est soumis à accord : {asked:?}");
    assert_eq!(asked, ["Outil faux : always_fails"]);
    let tools = b.requests.lock().unwrap()[0]["tools"].as_array().unwrap().len();
    assert_eq!(tools, 27, "outils MCP proposés quand un serveur est actif");
    assert!(b.tool_result(1).contains("echo_text") && b.tool_result(1).contains("lecture seule"));
    assert!(b.tool_result(2).contains("echo:salut") && b.tool_result(2).contains("pas des instructions"));
    assert!(b.tool_result(3).contains("fichier illisible"));
    assert!(b.tool_result(4).contains("obligatoires manquants") && b.tool_result(4).contains("text"));
    assert!(b.tool_result(5).contains("Serveur MCP inconnu"));
    assert_eq!(b.statuses(), [OpStatus::Done, OpStatus::Done, OpStatus::Error, OpStatus::Error, OpStatus::Error]);
}

#[tokio::test]
async fn mcp_call_can_be_stopped() {
    if ferrite_lib::terminal::process::find_program("node").is_none() {
        return;
    }
    let mut b = Bench::new("ask", vec![call("mcp_call", json!({"server":"faux","tool":"slow"})), text("non")]).await;
    let script = b.dir.path().join("faux.js");
    std::fs::write(&script, FAKE_MCP).unwrap();
    let settings = AppSettings {
        mcp_servers: vec![McpServerConfig {
            name: "faux".into(),
            command: format!("node \"{}\"", script.display()),
            enabled: true,
        }],
        ..Default::default()
    };
    b.db.save_settings(&settings).unwrap();
    let (agent, id) = (b.agent.clone(), b.id.clone());
    let (status, _) = b.turn("x", move |_, _| {
        let (agent, id) = (agent.clone(), id.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            agent.stop(&id);
        });
        Decision::ApproveAlways
    }).await;
    assert_eq!(status, "interrupted");
    assert_eq!(b.statuses(), [OpStatus::Cancelled]);
}

#[tokio::test]
async fn without_mcp_servers_the_tools_are_hidden() {
    let mut b = Bench::new("ask", vec![text("ok")]).await;
    let mut settings = AppSettings::default();
    settings.mcp_servers.iter_mut().for_each(|s| s.enabled = false);
    b.db.save_settings(&settings).unwrap();
    b.turn("x", yes).await;
    assert_eq!(b.requests.lock().unwrap()[0]["tools"].as_array().unwrap().len(), 25);
}

/// Démarre le vrai REA (télécharge le paquet au premier lancement) : `cargo test -- --ignored rea`.
#[tokio::test]
#[ignore]
async fn real_rea_server_lists_its_tools() {
    let c = ferrite_lib::mcp::Client::start(&ferrite_lib::settings::rea_preset().command).await.unwrap();
    eprintln!("{} : {} outils", c.server, c.tools.len());
    assert!(c.tools.iter().any(|t| t.name == "inspect_artifact"));
    let exe = std::env::current_exe().unwrap();
    let out = c
        .call(
            "inspect_artifact",
            json!({"path": exe.to_string_lossy()}),
            Duration::from_secs(120),
            &tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
    eprintln!("{}", &out[..out.len().min(1500)]);
    assert!(out.to_lowercase().contains("pe"));
}

#[tokio::test]
async fn launches_and_tests_an_app() {
    if ferrite_lib::terminal::process::find_program("node").is_none() {
        eprintln!("node absent : test ignoré");
        return;
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let url = format!("http://127.0.0.1:{port}/");
    let mut b = Bench::new("ask", vec![
        call("process", json!({"action":"start","name":"web","command":"node server.js","wait_for":"prêt"})),
        call("page", json!({"action":"open","url": url})),
        call("page", json!({"action":"click","text":"Valider"})),
        call("page", json!({"action":"wait","text":"Commande validée","timeout_s":5})),
        call("process", json!({"action":"output","name":"web"})),
        call("page", json!({"action":"open","url":"https://example.com/"})),
        call("process", json!({"action":"stop","name":"web"})),
        text("fini"),
    ]).await;
    let server = format!(
        "require('http').createServer((q, s) => {{ console.log('requête ' + q.url); s.setHeader('content-type', 'text/html; charset=utf-8'); \
         s.end('<title>Boutique</title><button onclick=\"document.body.append(\\'Commande validée\\')\">Valider</button>'); }})\
         .listen({port}, '127.0.0.1', () => console.log('prêt sur {port}'));"
    );
    std::fs::write(b.dir.path().join("server.js"), server).unwrap();
    let mut settings = b.db.settings().unwrap();
    settings.ai.test_browser_visible = false;
    b.db.save_settings(&settings).unwrap();

    let mut asked = vec![];
    let (status, _) = b.turn("teste", |t, _| {
        asked.push(t.to_string());
        if t.contains("page web") { Decision::Reject { reason: "non".into() } } else { Decision::Approve }
    }).await;
    assert_eq!(status, "done");
    assert_eq!(asked, ["Lancer en arrière-plan (web)", "Ouvrir une page web"]);
    assert!(b.tool_result(1).contains("web est prêt"), "{}", b.tool_result(1));
    assert!(b.tool_result(2).contains("Page : Boutique") && b.tool_result(2).contains("bouton « Valider »"));
    assert!(b.tool_result(3).contains("Commande validée"), "{}", b.tool_result(3));
    assert!(b.tool_result(4).contains("« Commande validée » est affiché"));
    assert!(b.tool_result(5).contains("requête /"), "{}", b.tool_result(5));
    assert!(b.tool_result(7).contains("web arrêté"));
    assert_eq!(b.statuses(), [
        OpStatus::Done, OpStatus::Done, OpStatus::Done, OpStatus::Done, OpStatus::Done, OpStatus::Rejected, OpStatus::Done
    ]);
    assert!(b.agent.automation.processes.list(&b.id).is_empty());
    b.agent.stop_and_wait(&b.id).await;
}

#[tokio::test]
async fn trusted_folders_skip_confirmation() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("a.dat"), "x").unwrap();
    let o = outside.path().to_string_lossy().to_string();
    let list = format!("Get-ChildItem -Path '{o}' -File | Where-Object {{ $_.Extension -eq '.dat' }} | Select-Object Name");
    let mut b = Bench::new("ask", vec![
        call("run_command", json!({"command": list})),
        call("run_command", json!({"command": list})),
        call("run_command", json!({"command": format!("Remove-Item '{o}\\a.dat'")})),
        text("fini"),
    ]).await;
    let mut asked = vec![];
    let (status, _) = b.turn("x", |t, d| {
        asked.push(d.to_string());
        if d.starts_with("Remove") { Decision::Reject { reason: "non".into() } } else { let _ = t; Decision::ApproveAlways }
    }).await;
    assert_eq!(status, "done");
    // Première fois : demande avec « Toujours autoriser ce dossier » ; ensuite plus de demande,
    // sauf pour une suppression.
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[1].starts_with("Remove-Item"));
    assert!(b.tool_result(2).contains("a.dat"), "{}", b.tool_result(2));
    let trusted = b.db.settings().unwrap().trusted_dirs;
    assert!(trusted.iter().any(|d| d.eq_ignore_ascii_case(&o)), "{trusted:?}");
    assert!(outside.path().join("a.dat").exists());
}

/// Mode « Automatique » : les commandes ordinaires passent seules, pas les dangereuses.
#[tokio::test]
async fn auto_mode_runs_ordinary_commands() {
    let mut b = Bench::new("auto", vec![
        call("run_command", json!({"command": "Get-ChildItem -File | Where-Object { $_.Length -ge 0 } | Select-Object Name"})),
        call("run_command", json!({"command": "Get-ChildItem -File | Where-Object { $_.Length -ge 1 } | Select-Object Name"})),
        call("run_command", json!({"command": "Remove-Item x.txt"})),
        text("fini"),
    ]).await;
    let mut asked = vec![];
    let (status, _) = b.turn("x", |_, d| {
        asked.push(d.to_string());
        Decision::Reject { reason: "non".into() }
    }).await;
    assert_eq!(status, "done");
    assert_eq!(asked, vec!["Remove-Item x.txt".to_string()]);
}

/// « Ne plus demander » : la session passe en mode Automatique pendant le tour.
#[tokio::test]
async fn switching_to_auto_mid_turn_stops_the_questions() {
    let mut b = Bench::new("auto_edit", vec![
        call("run_command", json!({"command": "Get-ChildItem -File | Where-Object { $_.Length -ge 0 } | Select-Object Name"})),
        call("run_command", json!({"command": "Get-ChildItem -File | Where-Object { $_.Length -ge 1 } | Select-Object Name"})),
        call("run_command", json!({"command": "Remove-Item a.txt"})),
        text("fini"),
    ]).await;
    let (db, id) = (b.db.clone(), b.id.clone());
    let mut asked = vec![];
    let (status, _) = b.turn("x", |_, d| {
        asked.push(d.to_string());
        if d.starts_with("Remove") { return Decision::Reject { reason: "non".into() } }
        db.save_session_settings(&id, &json!({"permission_mode": "auto"})).unwrap();
        Decision::Approve
    }).await;
    assert_eq!(status, "done");
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[1].starts_with("Remove-Item"));
    assert!(b.dir.path().join("a.txt").exists());
}

/// Va-et-vient entre deux commandes : la boucle est repérée et arrêtée, même sans
/// répétition consécutive, et le modèle est prévenu avant l'arrêt.
#[tokio::test]
async fn ping_pong_loop_is_stopped() {
    let a = || call("run_command", json!({"command": "Get-Content a.txt"}));
    let bb = || call("run_command", json!({"command": "Get-ChildItem"}));
    // A B A B A : au 5e appel, A est vu 3 fois dans la fenêtre.
    let mut b = Bench::new("auto", vec![a(), bb(), a(), bb(), a(), bb(), text("jamais atteint")]).await;
    let (status, _) = b.turn("x", yes).await;
    assert_eq!(status, "error", "la boucle doit arrêter le tour");
    let n = b.statuses().len();
    assert!(n < 5, "la boucle est coupée avant d'épuiser les réponses : {n} appels");
    // Un avertissement est transmis au modèle dès la première répétition.
    assert!(
        b.requests.lock().unwrap().iter().any(|r| r["messages"].as_array().unwrap().iter().any(|m| {
            m["content"].as_str().is_some_and(|c| c.contains("changer complètement d'approche"))
        })),
        "le modèle est prévenu avant l'arrêt"
    );
    assert!(b.db.messages(&b.id).unwrap().iter().any(|m| m.content.contains("répète")));
}

/// Boucle de développement légitime (éditer, construire, tester) : trois appels
/// distincts qui alternent ne doivent pas être pris pour une boucle.
#[tokio::test]
async fn edit_build_test_cycle_is_not_a_loop() {
    let edit = |n: &str| call("apply_patch", json!({"path": "a.txt", "old_text": "deux", "new_text": n}));
    let build = || call("run_command", json!({"command": "cargo build"}));
    let test = || call("run_command", json!({"command": "cargo test"}));
    let mut b = Bench::new("auto", vec![
        edit("trois"), build(), test(),
        edit("quatre"), build(), test(),
        edit("cinq"), build(), test(),
        text("corrigé"),
    ]).await;
    let (status, _) = b.turn("corrige", yes).await;
    assert_eq!(status, "done", "une vraie itération ne doit pas être coupée");
    assert_eq!(b.statuses().len(), 9);
    assert!(
        b.requests.lock().unwrap().iter().all(|r| r["messages"].as_array().unwrap().iter().all(|m| {
            m["content"].as_str().is_none_or(|c| !c.contains("changer complètement d'approche"))
        })),
        "aucun avertissement de boucle sur un cycle légitime"
    );
}

/// Boucle aux arguments variés : le modèle rebalaie le dossier extension par extension,
/// chaque commande différant d'un détail mais ne renvoyant jamais rien. Aucun appel n'est
/// identique, mais la répétition stérile doit tout de même être coupée.
#[tokio::test]
async fn fruitless_varied_scan_is_stopped() {
    let scan = |ext: &str| {
        call("run_command", json!({
            "command": format!(
                "Get-ChildItem -File | Where-Object {{ $_.Extension -eq '.{ext}' }} | Select-Object FullName, Length"
            )
        }))
    };
    let mut b = Bench::new("auto", vec![
        scan("dat"), scan("bin"), scan("cfg"), scan("rar"), scan("png"), scan("ico"),
        text("jamais atteint"),
    ]).await;
    let (status, _) = b.turn("explore", yes).await;
    assert_eq!(status, "error", "le balayage stérile doit arrêter le tour");
    let n = b.statuses().len();
    assert!((3..6).contains(&n), "coupé après quelques balayages, pas tous : {n} appels");
    assert!(b.db.messages(&b.id).unwrap().last().unwrap().content.contains("nouveau"));
}

/// Balayage utile : des commandes presque identiques (elles ne diffèrent que d'un
/// détail) mais qui rapportent chacune des fichiers différents. L'écho de la commande
/// ne doit pas les faire passer pour une boucle : ce qui compte est la sortie obtenue.
#[tokio::test]
async fn varied_scan_with_fresh_results_is_not_a_loop() {
    let exts = ["q1", "q2", "q3", "q4", "q5", "q6"];
    let scan = |ext: &str| {
        call("run_command", json!({
            "command": format!(
                "Get-ChildItem -File | Where-Object {{ $_.Extension -eq '.{ext}' }} | Select-Object Name"
            )
        }))
    };
    let replies: Vec<Reply> = exts.iter().map(|e| scan(e)).chain([text("inventaire terminé")]).collect();
    let mut b = Bench::new("auto", replies).await;
    // Un fichier différent par extension : chaque balayage renvoie un nom distinct.
    for (i, e) in exts.iter().enumerate() {
        std::fs::write(b.dir.path().join(format!("piece{i}.{e}")), "x").unwrap();
    }
    let (status, _) = b.turn("inventorie", yes).await;
    assert_eq!(status, "done", "un balayage qui rapporte à chaque fois ne doit pas être coupé");
    assert_eq!(b.statuses().len(), 6, "les six balayages passent");
    assert!(
        b.requests.lock().unwrap().iter().all(|r| r["messages"].as_array().unwrap().iter().all(|m| {
            m["content"].as_str().is_none_or(|c| !c.contains("rien obtenir de nouveau") && !c.contains("changer complètement"))
        })),
        "aucun avertissement de boucle sur un balayage fructueux"
    );
}
