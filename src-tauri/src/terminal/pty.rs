//! Terminaux interactifs via ConPTY.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::Serialize;

use super::process::{find_program, powershell};
use crate::error::{AppError, Result};
use crate::sessions::new_id;

pub enum PtyEvent {
    /// Octets bruts : xterm.js gère lui-même les séquences UTF-8 coupées.
    Output(Vec<u8>),
    Exit(u32),
}

#[derive(Debug, Clone, Serialize)]
pub struct TerminalInfo {
    pub id: String,
    pub session_id: String,
    pub shell: String,
}

struct Terminal {
    info: TerminalInfo,
    master: Box<dyn MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

#[derive(Default, Clone)]
pub struct TerminalManager {
    terminals: Arc<Mutex<HashMap<String, Terminal>>>,
}

fn pty_err(e: impl std::fmt::Display) -> AppError {
    AppError::msg(format!("Terminal : {e}"))
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize { cols: cols.max(2), rows: rows.max(1), pixel_width: 0, pixel_height: 0 }
}

/// « Ignorer Ctrl+C » s'hérite du processus parent : lancé depuis certains scripts, Ferrite le
/// transmettrait à ses terminaux, où plus aucune commande ne pourrait être interrompue.
fn accept_ctrl_c() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0);
    }
}

impl TerminalManager {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Terminal>> {
        self.terminals.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn create(
        &self,
        session_id: &str,
        shell: &str,
        cwd: &Path,
        (cols, rows): (u16, u16),
        on_event: impl Fn(PtyEvent) + Send + Sync + 'static,
    ) -> Result<TerminalInfo> {
        let mut cmd = match shell {
            "powershell" => {
                let mut c = CommandBuilder::new(powershell());
                c.arg("-NoLogo");
                c
            }
            "cmd" => CommandBuilder::new(find_program("cmd").unwrap_or_else(|| "cmd.exe".into())),
            other => return Err(AppError::msg(format!("Interpréteur inconnu : {other}"))),
        };
        cmd.cwd(cwd);
        cmd.env("TERM_PROGRAM", "Ferrite");

        accept_ctrl_c();
        let pair = native_pty_system().openpty(size(cols, rows)).map_err(pty_err)?;
        let mut child = pair.slave.spawn_command(cmd).map_err(pty_err)?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(pty_err)?;
        let writer = Arc::new(Mutex::new(pair.master.take_writer().map_err(pty_err)?));
        let info = TerminalInfo { id: new_id(), session_id: session_id.into(), shell: shell.into() };
        self.lock().insert(
            info.id.clone(),
            Terminal { info: info.clone(), master: pair.master, writer, killer: child.clone_killer() },
        );

        let on_event = Arc::new(on_event);
        let out = on_event.clone();
        let pump = std::thread::spawn(move || {
            let mut buf = [0u8; 16384];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                out(PtyEvent::Output(buf[..n].to_vec()));
            }
        });
        // ConPTY ne ferme sa sortie qu'à la destruction du maître : on attend donc le
        // processus, on retire le terminal, puis la lecture se termine d'elle-même.
        let (map, id) = (self.clone(), info.id.clone());
        std::thread::spawn(move || {
            let code = child.wait().map(|s| s.exit_code()).unwrap_or(1);
            let closed = map.lock().remove(&id);
            drop(closed);
            let _ = pump.join();
            on_event(PtyEvent::Exit(code));
        });
        Ok(info)
    }

    pub fn write(&self, id: &str, data: &str) -> Result<()> {
        // Le verrou global est relâché avant l'écriture, qui peut bloquer.
        let writer = self.lock().get(id).map(|t| t.writer.clone()).ok_or_else(|| AppError::msg("Terminal fermé"))?;
        let mut w = writer.lock().unwrap_or_else(|e| e.into_inner());
        w.write_all(data.as_bytes())?;
        w.flush()?;
        Ok(())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        match self.lock().get(id) {
            Some(t) => t.master.resize(size(cols, rows)).map_err(pty_err),
            None => Ok(()),
        }
    }

    pub fn close(&self, id: &str) {
        if let Some(t) = self.lock().get_mut(id) {
            let _ = t.killer.kill();
        }
    }

    pub fn close_session(&self, session_id: &str) {
        for t in self.lock().values_mut().filter(|t| t.info.session_id == session_id) {
            let _ = t.killer.kill();
        }
    }

    pub fn count(&self) -> usize {
        self.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn session(shell: &str, input: &str, expect: &str) {
        let m = TerminalManager::default();
        let (tx, rx) = mpsc::channel();
        let dir = tempfile::tempdir().unwrap();
        let t = m.create("s", shell, dir.path(), (120, 30), move |e| drop(tx.send(e))).unwrap();
        let (mut out, mut sent, start) = (String::new(), false, Instant::now());
        let mut exit = None;
        while start.elapsed() < Duration::from_secs(40) && exit.is_none() {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(PtyEvent::Output(b)) => {
                    // ConPTY demande la position du curseur ; xterm.js répond de même.
                    if b.windows(4).any(|w| w == b"\x1b[6n") {
                        m.write(&t.id, "\x1b[1;1R").unwrap();
                    }
                    out.push_str(&String::from_utf8_lossy(&b));
                }
                Ok(PtyEvent::Exit(c)) => exit = Some(c),
                Err(_) if !sent && out.contains('>') => {
                    m.resize(&t.id, 100, 25).unwrap();
                    m.write(&t.id, input).unwrap();
                    sent = true;
                }
                Err(_) => {}
            }
        }
        assert!(out.contains(expect), "{shell} : {out}");
        assert_eq!(exit, Some(7), "{shell} : {out}");
        assert_eq!(m.count(), 0);
        assert!(m.write(&t.id, "x").is_err());
    }

    #[test]
    fn powershell_is_interactive() {
        session("powershell", "echo \"v$(6*7)\"\r\nexit 7\r\n", "v42");
    }

    #[test]
    fn cmd_is_interactive() {
        session("cmd", "set /a 6*7\r\nexit 7\r\n", "42");
    }

    #[test]
    #[cfg(windows)]
    fn ctrl_c_interrupts_even_if_parent_ignored_it() {
        unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1) };
        let m = TerminalManager::default();
        let (tx, rx) = mpsc::channel();
        let t = m.create("s", "cmd", &std::env::temp_dir(), (120, 30), move |e| drop(tx.send(e))).unwrap();
        let (mut out, mut step, start) = (String::new(), 0, Instant::now());
        while start.elapsed() < Duration::from_secs(20) {
            match rx.recv_timeout(Duration::from_millis(400)) {
                Ok(PtyEvent::Output(b)) => {
                    if b.windows(4).any(|w| w == b"\x1b[6n") {
                        m.write(&t.id, "\x1b[1;1R").unwrap();
                    }
                    out.push_str(&String::from_utf8_lossy(&b));
                }
                Ok(PtyEvent::Exit(code)) => return assert_eq!(code, 7, "{out}"),
                Err(_) if step == 0 && out.contains('>') => {
                    m.write(&t.id, "ping -t 127.0.0.1\r").unwrap();
                    step = 1;
                }
                Err(_) if step == 1 && out.contains("=32") => {
                    m.write(&t.id, "\x03").unwrap();
                    step = 2;
                }
                Err(_) if step == 2 => {
                    m.write(&t.id, "exit 7\r").unwrap();
                    step = 3;
                }
                Err(_) => {}
            }
        }
        panic!("ping n'a pas été interrompu : {out}");
    }

    #[test]
    fn close_terminates() {
        let m = TerminalManager::default();
        let (tx, rx) = mpsc::channel();
        let t = m.create("s", "cmd", &std::env::temp_dir(), (80, 24), move |e| drop(tx.send(e))).unwrap();
        m.close(&t.id);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(PtyEvent::Exit(_)) => break,
                Ok(_) => {}
                Err(e) => panic!("{e}"),
            }
        }
        assert!(m.create("s", "bash -c evil", &std::env::temp_dir(), (80, 24), |_| {}).is_err());
    }
}
