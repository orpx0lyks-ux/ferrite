//! Lancement de processus et pilotage d'une page réelle dans Edge (sans fenêtre).

use std::time::Duration;

use ferrite_lib::automation::Automation;
use ferrite_lib::automation::processes::Readiness;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

const PAGE: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>Essai</title></head><body>
<h1>Accueil</h1>
<label for="nom">Nom</label> <input id="nom">
<button id="go">Saluer</button>
<p id="out"></p>
<div style="cursor:pointer" onclick="document.getElementById('out').textContent='Carte ouverte'">Carte cliquable</div>
<div style="display:none">texte caché</div>
<script>
document.getElementById('go').onclick = () => {
  document.getElementById('out').textContent = 'Bonjour ' + document.getElementById('nom').value;
};
document.getElementById('nom').addEventListener('keydown', (e) => { if (e.key === 'Enter') document.getElementById('out').textContent = 'Entrée reçue'; });
console.error('erreur de démonstration');
fetch('/absent');
</script></body></html>"#;

async fn serve() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let (status, body) =
                    if req.starts_with("GET / ") { ("200 OK", PAGE) } else { ("404 Not Found", "absent") };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    port
}

#[tokio::test]
async fn drives_a_real_page() {
    let port = serve().await;
    let a = Automation::default();
    let page = a.page("s", "browser", false, false).await.unwrap();
    page.navigate(&format!("http://127.0.0.1:{port}/")).await.unwrap();
    let snap = page.snapshot().await.unwrap();
    assert!(snap.contains("Page : Essai"), "{snap}");
    assert!(snap.contains("# Accueil"));
    assert!(snap.contains("champ « Nom » (vide)"), "{snap}");
    assert_eq!(snap.matches("404").count(), 1, "erreurs sans doublon : {snap}");
    assert!(snap.contains("bouton « Saluer »"));
    assert!(snap.contains("élément cliquable « Carte cliquable »"), "{snap}");
    assert!(!snap.contains("texte caché"));
    assert!(snap.contains("erreur de démonstration"), "erreurs de console relevées : {snap}");
    assert!(snap.contains("HTTP 404"), "{snap}");

    let field = page.find_by_text("Nom").await.ok();
    let field = match field {
        Some(f) => f,
        None => snap.lines().find(|l| l.contains("champ « Nom »")).unwrap()[1..].split(']').next().unwrap().to_string(),
    };
    page.fill(&field, "Ada").await.unwrap();
    let button = page.find_by_text("Saluer").await.unwrap();
    page.click(&button).await.unwrap();
    assert!(page.wait_text("Bonjour Ada", false, Duration::from_secs(5)).await.unwrap());
    // Les repères restent valables d'une lecture à l'autre, et la saisie est visible.
    let again = page.snapshot().await.unwrap();
    assert!(again.contains(&format!("[{field}] champ « Nom » = « Ada »")), "{again}");
    assert!(!again.contains("erreur de démonstration"), "erreurs déjà signalées");

    page.fill(&field, "").await.unwrap();
    page.key("Enter").await.unwrap();
    assert!(page.wait_text("Entrée reçue", false, Duration::from_secs(5)).await.unwrap());
    page.click(&page.find_by_text("Carte cliquable").await.unwrap()).await.unwrap();
    assert!(page.wait_text("Carte ouverte", false, Duration::from_secs(5)).await.unwrap());
    assert!(!page.wait_text("Inexistant", false, Duration::from_millis(500)).await.unwrap());
    assert!(page.click("e999").await.unwrap_err().to_string().contains("snapshot"));
    assert!(page.key("Ctrl+Truc").await.is_err());

    assert!(a.close_browser("s").await);
}

#[tokio::test]
async fn background_processes_start_wait_and_stop() {
    let a = Automation::default();
    let dir = tempfile::tempdir().unwrap();
    let c = CancellationToken::new();
    let s = a
        .processes
        .start("s", "srv", "Write-Output 'démarrage'; Start-Sleep 1; Write-Output 'prêt sur 1234'; Start-Sleep 60", dir.path(), (false, false), "prêt", Duration::from_secs(20), &c)
        .await
        .unwrap();
    assert!(matches!(s.ready, Readiness::Ready));
    assert!(a.processes.get("s", "srv").unwrap().running);
    assert!(a.processes.output("s", "srv", 10).unwrap().contains("démarrage"));
    // Même nom tant qu'il tourne : refusé.
    assert!(a.processes.start("s", "srv", "echo x", dir.path(), (false, false), "", Duration::from_secs(5), &c).await.is_err());
    let stopped = a.processes.stop("s", "srv").await.unwrap();
    assert!(!stopped.running);
    assert!(a.processes.get("s", "srv").is_none());

    // Un programme qui échoue tout de suite est signalé comme arrêté.
    let e = a.processes.start("s", "bad", "Write-Output 'oups'; exit 4", dir.path(), (false, false), "jamais", Duration::from_secs(20), &c).await.unwrap();
    assert!(matches!(e.ready, Readiness::Exited));
    let info = a.processes.get("s", "bad").unwrap();
    assert_eq!((info.running, info.exit_code), (false, Some(4)));

    // Attente d'une adresse HTTP qui ne répond jamais : délai dépassé, processus laissé actif.
    let t = a.processes.start("s", "lent", "Start-Sleep 60", dir.path(), (true, false), "http://127.0.0.1:9/", Duration::from_secs(2), &c).await.unwrap();
    assert!(matches!(t.ready, Readiness::TimedOut));
    assert!(t.info.inspect_port.is_some());
    a.close_session("s").await;
    assert!(a.processes.list("s").is_empty());
}

/// Application Tauri réelle (Ferrite lui-même), lancée sur le bureau virtuel de l'agent puis
/// pilotée. `FERRITE_TEST_TAURI_EXE` : chemin de ferrite.exe.
#[tokio::test]
#[ignore]
async fn drives_a_real_tauri_app_on_the_agent_desktop() {
    let exe = std::env::var("FERRITE_TEST_TAURI_EXE").expect("FERRITE_TEST_TAURI_EXE");
    let a = Automation::default();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().display();
    let cmd = format!(
        "$env:FERRITE_DATA_DIR='{d}\\data'; $env:WEBVIEW2_USER_DATA_FOLDER='{d}\\wv'; & '{exe}'"
    );
    let c = CancellationToken::new();
    let s = a.processes.start("s", "app", &cmd, dir.path(), (true, true), "", Duration::from_secs(5), &c).await.unwrap();
    assert!(s.info.running, "{:?}", a.processes.output("s", "app", 20));
    let page = a.page("s", "app", true, true).await.unwrap();
    page.wait_text("Ferrite", false, Duration::from_secs(30)).await.unwrap();
    let snap = page.snapshot().await.unwrap();
    println!("{snap}");
    assert!(snap.contains("Ferrite"), "{snap}");
    // La fenêtre est sur le bureau de l'agent, pas sur celui de l'utilisateur.
    let hwnd = ferrite_test_window(s.info.pid);
    println!("fenêtres sur le bureau affiché : {hwnd:?}");
    assert_eq!(hwnd, 0, "aucune fenêtre de l'application ne doit rester sur le bureau affiché");
    // Pilotable sur l'autre bureau : un clic ouvre les paramètres.
    tokio::time::sleep(Duration::from_secs(1)).await;
    page.click(&page.find_by_text("Paramètres").await.unwrap()).await.unwrap();
    assert!(page.wait_text("Serveur du modèle", false, Duration::from_secs(10)).await.unwrap());
    eprintln!("ÉTAPE clic réussi sur le bureau de l'agent");
    a.close_session("s").await;
    eprintln!("ÉTAPE session fermée");
    ferrite_lib::automation::desktop::release();
    eprintln!("ÉTAPE bureau supprimé");
}

/// Nombre de fenêtres visibles de l'arbre de `pid` sur le bureau affiché.
fn ferrite_test_window(pid: u32) -> usize {
    ferrite_lib::automation::desktop::outside_agent_desktop(pid)
}


/// Essai manuel d'arrêt brutal : application Tauri lancée par le shell de l'agent et navigateur
/// de test visible, puis `abort`. Le contrôle (plus rien ne tourne) se fait de l'extérieur.
/// `FERRITE_GUARDIAN_EXE` : ferrite-agent.exe ; `FERRITE_TEST_TAURI_EXE` : une application Tauri.
#[tokio::test]
#[ignore]
async fn crash_scenario() {
    ferrite_lib::automation::job::enable_guardian();
    let exe = std::env::var("FERRITE_TEST_TAURI_EXE").expect("FERRITE_TEST_TAURI_EXE");
    let a = Automation::default();
    let dir = std::env::temp_dir().join("ferrite-crash-test");
    let d = dir.display();
    let cmd = format!("$env:FERRITE_DATA_DIR='{d}\\data'; $env:WEBVIEW2_USER_DATA_FOLDER='{d}\\wv'; & '{exe}'");
    let c = CancellationToken::new();
    a.processes.start("s", "app", &cmd, &std::env::temp_dir(), (true, false), "", Duration::from_secs(3), &c).await.unwrap();
    let page = a.page("s", "app", true, false).await.unwrap();
    page.wait_text("Ferrite", false, Duration::from_secs(30)).await.unwrap();
    let browser = a.page("s", "browser", true, false).await.unwrap();
    browser.navigate("data:text/html,<h1>Essai</h1>").await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    eprintln!("PRÊT");
    std::process::abort();
}
