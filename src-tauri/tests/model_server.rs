//! Démarrage réel de llama-server. Ignoré par défaut : il faut llama-server et un petit modèle
//! (FERRITE_TEST_GGUF), ainsi qu'un port libre.

use ferrite_lib::model_server::{ModelServer, ServerState};
use ferrite_lib::settings::AppSettings;

#[tokio::test]
#[ignore]
async fn starts_llama_server_and_stops_it() {
    let gguf = std::env::var("FERRITE_TEST_GGUF").expect("FERRITE_TEST_GGUF");
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut s = AppSettings::default();
    s.ai.base_url = format!("http://127.0.0.1:{port}/v1");
    s.ai.context_size = 4096;
    s.model_file = gguf;
    let m = ModelServer::new(dir.path());
    let t = std::time::Instant::now();
    let state = m.ensure(&s, false).await;
    eprintln!("{state:?} en {:?}", t.elapsed());
    assert!(matches!(state, ServerState::Ready { .. }), "{state:?}\n{}", std::fs::read_to_string(m.log_path()).unwrap_or_default());
    let models: serde_json::Value =
        reqwest::get(format!("http://127.0.0.1:{port}/v1/models")).await.unwrap().json().await.unwrap();
    assert_eq!(models["data"][0]["id"], s.ai.model, "alias annoncé au client");
    let log = std::fs::read_to_string(m.log_path()).unwrap();
    eprintln!("CUDA : {}", log.lines().find(|l| l.contains("CUDA")).unwrap_or("absent"));
    // Déjà en marche : rien de plus n'est lancé.
    assert!(matches!(m.ensure(&s, false).await, ServerState::Ready { .. }));
    m.stop();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err(), "serveur arrêté");
}
