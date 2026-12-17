use std::path::PathBuf;

use serde::Serialize;

use crate::error::{AppError, Result};
use crate::filesystem::reader;
use crate::security::Sandbox;
use crate::terminal::process::{find_program, hidden_command};

#[derive(Debug, Clone, Serialize)]
pub struct FileStatus {
    pub path: String,
    pub old_path: Option<String>,
    /// Lettres porcelain : index puis copie de travail (`M`, `A`, `D`, `R`, `?`, espace).
    pub index: char,
    pub worktree: char,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub is_repo: bool,
    pub branch: String,
    pub files: Vec<FileStatus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Commit {
    pub hash: String,
    pub author: String,
    pub date: i64,
    pub subject: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileDiff {
    pub before: String,
    pub after: String,
}

/// Dépôt contenant le projet. Toutes les opérations sont limitées au dossier du projet.
pub struct Repo<'a> {
    sb: &'a Sandbox,
    git: PathBuf,
}

impl<'a> Repo<'a> {
    pub fn new(sb: &'a Sandbox) -> Result<Self> {
        let git = find_program("git").ok_or_else(|| AppError::msg("Git n'est pas installé ou absent du PATH"))?;
        Ok(Self { sb, git })
    }

    async fn raw(&self, args: &[&str]) -> Result<std::process::Output> {
        Ok(hidden_command(&self.git)
            .args(["-c", "core.quotepath=false", "-c", "core.fsmonitor=false"])
            .args(args)
            .current_dir(self.sb.root())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("LC_ALL", "C.UTF-8")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await?)
    }

    async fn run(&self, args: &[&str]) -> Result<String> {
        let out = self.raw(args).await?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let err = if err.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { err };
            return Err(AppError::msg(format!("git : {}", err.trim())));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Chemin du projet dans le dépôt, vide ou terminé par `/`.
    async fn prefix(&self) -> Result<Option<String>> {
        let out = self.raw(&["rev-parse", "--is-inside-work-tree", "--show-prefix"]).await?;
        if !out.status.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut lines = text.lines();
        Ok((lines.next() == Some("true")).then(|| lines.next().unwrap_or("").to_string()))
    }

    pub async fn init(&self) -> Result<()> {
        self.run(&["init"]).await.map(drop)
    }

    pub async fn status(&self) -> Result<Status> {
        let Some(prefix) = self.prefix().await? else {
            return Ok(Status { is_repo: false, branch: String::new(), files: vec![] });
        };
        let branch = match self.run(&["symbolic-ref", "--short", "-q", "HEAD"]).await {
            Ok(b) => b.trim().to_string(),
            Err(_) => format!("détachée ({})", self.run(&["rev-parse", "--short", "HEAD"]).await?.trim()),
        };
        let raw = self.run(&["status", "--porcelain=v1", "-z", "--untracked-files=all", "--", "."]).await?;
        Ok(Status { is_repo: true, branch, files: parse_status(&raw, &prefix) })
    }

    /// Contenu dans HEAD et sur disque.
    pub async fn file_diff(&self, path: &str, old_path: Option<&str>) -> Result<FileDiff> {
        let abs = self.sb.resolve(path)?;
        let source = self.sb.rel(&self.sb.resolve(old_path.unwrap_or(path))?);
        let out = self.raw(&["show", "--no-textconv", &format!("HEAD:./{source}")]).await?;
        let text = |b: &[u8]| reader::decode(b).map(|d| d.0).unwrap_or_else(|| "(fichier binaire)".into());
        let before = if out.status.success() { text(&out.stdout) } else { String::new() };
        let after = match std::fs::read(&abs) {
            Ok(b) => text(&b),
            Err(_) => String::new(),
        };
        // Le dépôt stocke souvent en LF un fichier CRLF sur disque : ce n'est pas un changement.
        Ok(FileDiff { before: before.replace("\r\n", "\n"), after: after.replace("\r\n", "\n") })
    }

    /// Diff textuel, pour le modèle.
    pub async fn diff(&self, path: Option<&str>, staged: bool) -> Result<String> {
        let path = match path.filter(|p| !p.trim().is_empty()) {
            Some(p) => self.literal(p)?,
            None => ".".into(),
        };
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        if staged {
            args.push("--cached");
        }
        args.extend(["--", &path]);
        self.run(&args).await
    }

    pub async fn log(&self, limit: u32) -> Result<Vec<Commit>> {
        if self.prefix().await?.is_none() || !self.raw(&["rev-parse", "--verify", "-q", "HEAD"]).await?.status.success() {
            return Ok(vec![]);
        }
        let n = format!("-{}", limit.clamp(1, 500));
        let raw = self.run(&["log", &n, "--no-color", "--format=%h%x1f%an%x1f%at%x1f%s", "--", "."]).await?;
        Ok(raw
            .lines()
            .filter_map(|l| {
                let mut f = l.splitn(4, '\x1f');
                Some(Commit {
                    hash: f.next()?.into(),
                    author: f.next()?.into(),
                    date: f.next()?.parse().ok()?,
                    subject: f.next()?.into(),
                })
            })
            .collect())
    }

    /// Détail d'un commit (message et diff).
    pub async fn show(&self, hash: &str) -> Result<String> {
        if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(AppError::msg("Identifiant de commit invalide"));
        }
        self.run(&["show", "--no-ext-diff", "--no-textconv", "--no-color", "--stat", "--patch", hash, "--", "."]).await
    }

    /// Chemin validé, protégé contre l'interprétation des jokers par Git.
    fn literal(&self, p: &str) -> Result<String> {
        let rel = self.sb.rel(&self.sb.resolve(p)?);
        Ok(if rel.is_empty() { ".".into() } else { format!(":(literal){rel}") })
    }

    fn literals(&self, paths: &[String]) -> Result<Vec<String>> {
        paths.iter().map(|p| self.literal(p)).collect()
    }

    pub async fn stage(&self, paths: &[String]) -> Result<()> {
        let paths = self.literals(paths)?;
        let mut args = vec!["add", "-A", "--"];
        args.extend(paths.iter().map(String::as_str));
        self.run(&args).await.map(drop)
    }

    pub async fn unstage(&self, paths: &[String]) -> Result<()> {
        let paths = self.literals(paths)?;
        let has_head = self.raw(&["rev-parse", "--verify", "-q", "HEAD"]).await?.status.success();
        let mut args =
            if has_head { vec!["reset", "-q", "HEAD", "--"] } else { vec!["rm", "-r", "-q", "--cached", "--"] };
        args.extend(paths.iter().map(String::as_str));
        self.run(&args).await.map(drop)
    }

    /// Crée un commit à partir de l'index.
    pub async fn commit(&self, message: &str) -> Result<String> {
        if message.trim().is_empty() {
            return Err(AppError::msg("Le message de commit est vide"));
        }
        let has_identity = self.raw(&["config", "user.email"]).await?.status.success()
            && self.raw(&["config", "user.name"]).await?.status.success();
        if !has_identity {
            return Err(AppError::msg("Identité Git absente : renseigner un nom et une adresse e-mail dans l'onglet Git"));
        }
        self.run(&["commit", "-m", message]).await
    }

    /// Enregistre l'identité pour ce dépôt uniquement.
    pub async fn set_identity(&self, name: &str, email: &str) -> Result<()> {
        if name.trim().is_empty() || !email.contains('@') {
            return Err(AppError::msg("Nom ou adresse e-mail invalide"));
        }
        self.run(&["config", "--local", "user.name", name.trim()]).await?;
        self.run(&["config", "--local", "user.email", email.trim()]).await.map(drop)
    }
}

fn parse_status(raw: &str, prefix: &str) -> Vec<FileStatus> {
    let local = |p: &str| p.strip_prefix(prefix).unwrap_or(p).to_string();
    let mut items = raw.split('\0');
    let mut out = Vec::new();
    while let Some(item) = items.next() {
        let (Some(code), Some(path)) = (item.get(..2), item.get(3..)) else { continue };
        let mut c = code.chars();
        let (index, worktree) = (c.next().unwrap_or(' '), c.next().unwrap_or(' '));
        let old_path = if matches!(index, 'R' | 'C') { items.next().map(local) } else { None };
        out.push(FileStatus { path: local(path), old_path, index, worktree });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn full_cycle_in_subfolder_project() {
        let d = tempfile::tempdir().unwrap();
        // Le projet est un sous-dossier du dépôt : les chemins doivent rester relatifs au projet.
        let outer = Sandbox::new(d.path()).unwrap();
        Repo::new(&outer).unwrap().init().await.unwrap();
        std::fs::create_dir_all(d.path().join("app/été")).unwrap();
        std::fs::write(d.path().join("hors.txt"), "x").unwrap();
        let sb = Sandbox::new(&d.path().join("app")).unwrap();
        let r = Repo::new(&sb).unwrap();
        std::fs::write(sb.root().join("été/a b.txt"), "un\r\n").unwrap();
        let s = r.status().await.unwrap();
        assert!(s.is_repo);
        assert_eq!(s.files.len(), 1, "{s:?}");
        assert_eq!((s.files[0].path.as_str(), s.files[0].index), ("été/a b.txt", '?'));
        assert!(r.log(10).await.unwrap().is_empty());

        r.stage(&["été/a b.txt".into()]).await.unwrap();
        r.unstage(&["été/a b.txt".into()]).await.unwrap();
        assert_eq!(r.status().await.unwrap().files[0].index, '?');
        r.stage(&[".".into()]).await.unwrap();
        r.set_identity("Test", "test@example.com").await.unwrap();
        r.commit("Premier \"commit\"").await.unwrap();
        let log = r.log(10).await.unwrap();
        assert_eq!(log[0].subject, "Premier \"commit\"");
        assert!(r.show(&log[0].hash).await.unwrap().contains("+un"));
        assert!(r.show("--output=x").await.is_err());

        std::fs::write(sb.root().join("été/a b.txt"), "deux\r\n").unwrap();
        assert!(r.diff(None, false).await.unwrap().contains("+deux"));
        let fd = r.file_diff("été/a b.txt", None).await.unwrap();
        assert_eq!((fd.before.as_str(), fd.after.as_str()), ("un\n", "deux\n"));
        assert!(r.stage(&["../hors.txt".into()]).await.is_err());
        assert!(r.commit(" ").await.is_err());
    }

    #[tokio::test]
    async fn non_repository() {
        let d = tempfile::tempdir().unwrap();
        let sb = Sandbox::new(d.path()).unwrap();
        assert!(!Repo::new(&sb).unwrap().status().await.unwrap().is_repo);
    }

    #[test]
    fn renames_consume_two_fields() {
        let f = parse_status("R  app/new\0app/old\0 M app/x\0", "app/");
        assert_eq!((f[0].path.as_str(), f[0].old_path.as_deref()), ("new", Some("old")));
        assert_eq!((f[1].path.as_str(), f[1].worktree), ("x", 'M'));
    }
}
