//! Boucle de l'agent : demander au modèle, exécuter ses outils, recommencer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::operations::{ToolContext, ToolError};
use super::permissions::{ApprovalRequest, Approvals, Decision};
use super::{AgentEvent, EventSink};
use crate::ai::client::{ChatClient, ChatError};
use crate::ai::streaming::{Completion, Delta, VisibleText};
use crate::ai::{context, prompts, tool_calling};
use crate::error::{AppError, Result};
use crate::security::Sandbox;
use crate::sessions::{Database, OpStatus, Role, ToolCall, now_ms};
use crate::settings::{AiSettings, ToolMode};
use crate::automation::Automation;
use crate::mcp::McpManager;
use crate::settings::McpServerConfig;
use crate::terminal::process::CommandOutput;

/// Derniers appels observés pour détecter une boucle (répétition ou va-et-vient).
const LOOP_WINDOW: usize = 6;
/// Dans cette fenêtre, un même appel vu ce nombre de fois arrête la boucle.
const MAX_REPEATS: usize = 3;
/// Deux textes qui partagent cette fraction de mots sont tenus pour semblables.
const SIM: f64 = 0.8;
/// Appels récents du même type, aux arguments et résultats semblables, avant l'arrêt.
const FUZZY_STOP: usize = 4;
/// Quand une boucle est détectée, on avertit le modèle et on le laisse repartir plutôt que
/// d'arrêter le tour. Au-delà de ce nombre d'avertissements dans un même tour (le modèle
/// boucle toujours malgré eux), on s'arrête pour de bon.
const MAX_LOOP_NUDGES: u32 = 2;
/// Longueur maximale (caractères) CONSERVÉE pour le résumé de compactage. Le modèle a toute
/// la place pour générer (certains « réfléchissent » longuement avant de répondre) ; on ne
/// borne que le texte gardé, afin qu'un résumé verbeux ne regonfle pas le contexte.
const RESUME_MAX_CHARS: usize = 6000;
/// Au-delà de ce taux de remplissage, l'agent compacte en plein tour puis poursuit la tâche
/// de lui-même, sans que l'utilisateur ait à relancer. On mesure l'ENTRÉE (jetons du prompt)
/// seule, pas entrée+sortie : comme `context::build` plafonne déjà l'entrée à
/// `contexte − réponse_max`, le total ne monte jamais jusqu'à 0,98 et le seuil resterait
/// inatteignable. On déclenche donc tôt, avant que le prompt n'approche la limite dure du
/// serveur (au-delà, le serveur rejette la requête et le tour plante).
const AUTO_COMPACT_AT: f64 = 0.80;

/// Un appel exécuté, gardé pour repérer une répétition même approximative.
struct Recent {
    tool: String,
    /// Arguments sérialisés en JSON.
    args: String,
    /// Résultat renvoyé au modèle, avant tout avertissement ajouté.
    result: String,
}

impl Recent {
    fn key(&self) -> String {
        format!("{} {}", self.tool, self.args)
    }
}

/// Mots d'un texte, en minuscules, sans les nombres (durées, tailles, numéros de
/// ligne : du bruit qui varie sans rien changer au fond). Borné pour rester léger.
fn tokens(s: &str) -> HashSet<String> {
    s.chars()
        .take(2000)
        .collect::<String>()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty() && !t.bytes().all(|b| b.is_ascii_digit()))
        .map(|t| t.to_lowercase())
        .collect()
}

/// Similarité de Jaccard entre deux ensembles de mots (0 à 1) ; deux vides sont identiques.
fn jaccard(x: &HashSet<String>, y: &HashSet<String>) -> f64 {
    let union = x.union(y).count();
    if union == 0 {
        return 1.0;
    }
    x.intersection(y).count() as f64 / union as f64
}

#[derive(Default, Clone, Serialize)]
pub struct Snapshot {
    pub running: bool,
    pub content: String,
    pub reasoning: String,
    pub activity: String,
    pub approvals: Vec<ApprovalRequest>,
    /// Messages reçus pendant le tour, en attente d'intégration au fil du modèle.
    pub pending: Vec<i64>,
}

struct Run {
    cancel: CancellationToken,
    live: Arc<Mutex<Snapshot>>,
    /// Messages reçus en plein tour, à injecter à la prochaine frontière d'étape.
    queue: Arc<Mutex<VecDeque<i64>>>,
}

/// Mémoire de travail d'une session, non persistée.
#[derive(Default)]
pub struct SessionMemory {
    /// Empreinte des fichiers tels que l'agent les a lus ou écrits.
    pub seen: HashMap<String, String>,
    pub last_output: Option<CommandOutput>,
}

pub struct Agent {
    pub(super) db: Arc<Database>,
    pub(super) sink: Arc<dyn EventSink>,
    pub(super) approvals: Approvals,
    pub(super) memory: Mutex<HashMap<String, SessionMemory>>,
    runs: Mutex<HashMap<String, Run>>,
    pub(super) mcp: McpManager,
    /// Programmes lancés et pages pilotées par l'agent.
    pub automation: Automation,
    /// Serveurs ayant refusé l'API native d'outils.
    prompt_only: Mutex<HashSet<String>>,
    /// Serveur du modèle lancé par l'application, pour changer de modèle entre conversations.
    pub model_server: std::sync::OnceLock<Arc<crate::model_server::ModelServer>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Agent {
    pub fn new(db: Arc<Database>, sink: Arc<dyn EventSink>) -> Arc<Self> {
        Arc::new(Self {
            db,
            sink,
            approvals: Approvals::default(),
            memory: Mutex::default(),
            runs: Mutex::default(),
            mcp: McpManager::default(),
            automation: Automation::default(),
            prompt_only: Mutex::default(),
            model_server: std::sync::OnceLock::new(),
        })
    }

    pub fn is_running(&self, session: &str) -> bool {
        lock(&self.runs).contains_key(session)
    }

    pub fn snapshot(&self, session: &str) -> Snapshot {
        let (mut s, pending) = {
            let runs = lock(&self.runs);
            match runs.get(session) {
                Some(r) => (lock(&r.live).clone(), lock(&r.queue).iter().copied().collect()),
                None => (Snapshot::default(), Vec::new()),
            }
        };
        s.pending = pending;
        s.approvals = self.approvals.pending(session);
        s
    }

    pub fn stop(&self, session: &str) {
        if let Some(r) = lock(&self.runs).get(session) {
            r.cancel.cancel();
        }
    }

    /// Arrête la session et attend que sa boucle soit réellement terminée.
    pub async fn stop_and_wait(&self, session: &str) {
        self.stop(session);
        while self.is_running(session) {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        lock(&self.memory).remove(session);
        self.automation.close_session(session).await;
    }

    pub fn resolve(&self, approval: &str, decision: Decision) -> bool {
        self.approvals.resolve(approval, decision)
    }

    /// Enregistre la demande et lance la boucle en arrière-plan.
    pub fn send(self: &Arc<Self>, session_id: &str, text: &str) -> Result<()> {
        self.start(session_id, text, None)
    }

    /// Lance un tour « /web » : une recherche web forcée, exécutée avant toute réponse du modèle.
    pub fn web_search(self: &Arc<Self>, session_id: &str, query: &str) -> Result<()> {
        let query = query.trim();
        if query.is_empty() {
            return Err(AppError::msg("Indiquer ce qu'il faut chercher, par exemple : /web dernière version de tauri"));
        }
        let call = ToolCall {
            id: crate::sessions::new_id(),
            name: "web_search".into(),
            arguments: serde_json::json!({ "query": query }),
        };
        self.start(session_id, &format!("Recherche web : {query}"), Some(call))
    }

    fn start(self: &Arc<Self>, session_id: &str, text: &str, forced: Option<ToolCall>) -> Result<()> {
        if text.trim().is_empty() {
            return Err(AppError::msg("Le message est vide"));
        }
        // L'agent travaille déjà : au lieu de refuser, mettre le message en file. Comme chaque
        // étape relit l'historique, il sera injecté à la prochaine frontière d'étape (entre deux
        // appels d'outils), ou à défaut en fin de tour — sans jeter le travail en cours.
        let queue = lock(&self.runs).get(session_id).map(|r| r.queue.clone());
        if let Some(queue) = queue {
            // En plein tour, impossible de forcer un appel d'outil : on demande explicitement la
            // recherche dans le message mis en file.
            let body = match &forced {
                Some(c) => format!("Utilise l'outil web_search pour « {} ».", c.arguments["query"].as_str().unwrap_or("")),
                None => text.trim().to_string(),
            };
            let message = self.db.add_message(session_id, Role::User, &body, "", &[], None)?;
            self.sink.emit(session_id, AgentEvent::Message { message: message.clone() });
            let ids = {
                let mut q = lock(&queue);
                q.push_back(message.id);
                q.iter().copied().collect()
            };
            self.sink.emit(session_id, AgentEvent::Pending { ids });
            return Ok(());
        }
        let session = self.db.session(session_id)?;
        let settings = self.db.effective_ai_settings(&session)?;
        let mcp: Vec<McpServerConfig> = self.db.settings()?.mcp_servers.into_iter().filter(|s| s.enabled).collect();
        let sandbox = Sandbox::new(session.workspace.as_ref())?;
        let cancel = CancellationToken::new();
        let live = Arc::new(Mutex::new(Snapshot { running: true, ..Default::default() }));
        let queue = Arc::new(Mutex::new(VecDeque::<i64>::new()));
        {
            let mut runs = lock(&self.runs);
            if runs.contains_key(session_id) {
                return Err(AppError::msg("L'agent travaille déjà dans cette session"));
            }
            runs.insert(session_id.into(), Run { cancel: cancel.clone(), live: live.clone(), queue: queue.clone() });
        }
        let (agent, id) = (self.clone(), session_id.to_string());
        // La garde libère la session même si la boucle panique.
        let guard = RunGuard { agent: agent.clone(), session: id.clone(), status: "error" };
        let message = self.db.add_message(session_id, Role::User, text.trim(), "", &[], None)?;
        self.db.set_session_status(session_id, "running")?;
        self.sink.emit(session_id, AgentEvent::Message { message });
        tokio::spawn(async move {
            let mut guard = guard;
            agent.mcp.retain(&mcp).await;
            let turn = Turn { agent: &agent, id: &id, settings, mcp, sandbox, cancel, live, queue, forced };
            guard.status = match turn.run().await {
                Ok(()) => "done",
                Err(AppError::Cancelled) => "interrupted",
                Err(e) => {
                    agent.notice(&id, &e.to_string());
                    "error"
                }
            };
        });
        Ok(())
    }

    fn notice(&self, session: &str, text: &str) {
        if let Ok(message) = self.db.add_message(session, Role::Notice, text, "", &[], None) {
            self.sink.emit(session, AgentEvent::Message { message });
        }
    }

    /// Résume la conversation et pose une frontière de compactage : les tours suivants
    /// ne renvoient au modèle que ce résumé, et le compteur de contexte retombe.
    pub fn compact(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let session = self.db.session(session_id)?;
        let settings = self.db.effective_ai_settings(&session)?;
        let history = self.db.messages(session_id)?;
        let start = history.iter().rposition(|m| m.role == Role::Summary).map_or(0, |i| i + 1);
        let echanges = history[start..].iter().filter(|m| matches!(m.role, Role::User | Role::Assistant)).count();
        if echanges < 2 {
            return Err(AppError::msg("Rien à compacter : pas assez d'échanges depuis le dernier résumé."));
        }
        let cancel = CancellationToken::new();
        let live = Arc::new(Mutex::new(Snapshot { running: true, ..Default::default() }));
        {
            let mut runs = lock(&self.runs);
            if runs.contains_key(session_id) {
                return Err(AppError::msg("L'agent travaille déjà dans cette session"));
            }
            runs.insert(session_id.into(), Run {
                cancel: cancel.clone(),
                live: live.clone(),
                queue: Arc::new(Mutex::new(VecDeque::new())),
            });
        }
        let (agent, id) = (self.clone(), session_id.to_string());
        let guard = RunGuard { agent: agent.clone(), session: id.clone(), status: "error" };
        self.db.set_session_status(session_id, "running")?;
        tokio::spawn(async move {
            let mut guard = guard;
            guard.status = match agent.run_compaction(&id, &settings, &cancel, &live, &history[start..]).await {
                Ok(()) => "done",
                Err(AppError::Cancelled) => "interrupted",
                Err(e) => {
                    agent.notice(&id, &e.to_string());
                    "error"
                }
            };
        });
        Ok(())
    }

    async fn run_compaction(
        self: &Arc<Self>,
        id: &str,
        settings: &AiSettings,
        cancel: &CancellationToken,
        live: &Arc<Mutex<Snapshot>>,
        convo: &[crate::sessions::Message],
    ) -> Result<()> {
        let activity = |label: &str| {
            lock(live).activity = label.into();
            self.sink.emit(id, AgentEvent::Activity { label: label.into() });
        };
        // Charger le modèle choisi pour cette conversation, comme pour un tour normal.
        if let Some(server) = self.model_server.get() {
            let mut app = self.db.settings()?;
            app.ai = settings.clone();
            if server.needs_switch(&app) {
                activity(&format!("Chargement de {}…", settings.model));
            }
            tokio::select! {
                r = server.use_model(id, &app) => r.map_err(AppError::Msg)?,
                _ = cancel.cancelled() => return Err(AppError::Cancelled),
            }
        }
        activity("Compactage de la conversation…");
        let resume = self.generate_summary(settings, cancel, convo).await?;
        self.store_summary(id, &resume, settings.context_size)?;
        Ok(())
    }

    /// Produit le résumé de compactage à partir des messages donnés. Volontairement court,
    /// avec assez de marge de contexte pour que le modèle ait la place de l'écrire.
    async fn generate_summary(
        &self,
        settings: &AiSettings,
        cancel: &CancellationToken,
        convo: &[crate::sessions::Message],
    ) -> Result<String> {
        // Ne PAS réduire le plafond de réponse : ce modèle « réfléchit » avant de répondre, et un
        // plafond trop bas épuise tout le budget en réflexion sans jamais produire le résumé
        // (contenu vide → « Le modèle n'a pas renvoyé de résumé »). On garde le plafond normal ;
        // seul le CONTENU est conservé (jamais la réflexion), borné plus bas.
        let s = settings.clone();
        let client = ChatClient::new(&s.base_url)?;
        // Budget d'ENTRÉE prudent : garder au moins un quart du contexte libre pour la réponse
        // (réflexion comprise) et la marge d'estimation, sinon la requête déborde la fenêtre.
        let reserve = s.max_tokens.max(s.context_size / 4);
        let budget = s.context_size.saturating_sub(reserve) as usize;
        let transcript = render_transcript(convo, budget);
        let system = "Tu résumes une conversation de travail entre un développeur et un agent de \
            codage, pour qu'on puisse poursuivre sans conserver tout l'historique. Résume en \
            français, de façon dense et factuelle, sans rien inventer. Vise 400 mots au maximum.";
        let user = format!(
            "Voici la conversation à résumer. Produis un résumé structuré et concis (400 mots max) \
             couvrant : l'objectif en cours, les décisions prises, les fichiers et fonctions \
             touchés, l'état actuel, les prochaines étapes et les points en suspens. Pas de \
             formule d'introduction.\n\n---\n{transcript}"
        );
        let messages = vec![json!({"role": "system", "content": system}), json!({"role": "user", "content": user})];
        let done = match client.chat(&s, messages, None, cancel, |_| {}).await {
            Ok(c) => c,
            Err(ChatError::Other(e)) => return Err(e),
            Err(ChatError::ToolsUnsupported(e)) => return Err(AppError::msg(e)),
        };
        if cancel.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        let resume = done.content.trim();
        if resume.is_empty() {
            return Err(AppError::msg("Le modèle n'a pas renvoyé de résumé. Réessayer."));
        }
        // Borne de sécurité : un résumé verbeux ne doit pas regonfler le contexte.
        Ok(truncate_middle(resume, RESUME_MAX_CHARS))
    }

    /// Enregistre le résumé comme frontière de compactage et fait retomber le compteur de contexte.
    fn store_summary(&self, id: &str, resume: &str, context_size: u32) -> Result<()> {
        let message = self.db.add_message(id, Role::Summary, resume, "", &[], None)?;
        self.sink.emit(id, AgentEvent::Message { message });
        self.notice(id, "Conversation compactée : le contexte repart de ce résumé.");
        // Le compteur de contexte retombe aussitôt, sans attendre le prochain tour.
        let used = context::estimate_tokens(resume) as u64 + 256;
        self.sink.emit(id, AgentEvent::Usage { prompt_tokens: used, completion_tokens: 0, context_size });
        Ok(())
    }
}

struct RunGuard {
    agent: Arc<Agent>,
    session: String,
    status: &'static str,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        self.agent.approvals.clear(&self.session);
        let _ = self.agent.db.set_session_status(&self.session, self.status);
        if let Some(m) = self.agent.model_server.get() {
            m.release(&self.session);
        }
        lock(&self.agent.runs).remove(&self.session);
        self.agent.sink.emit(&self.session, AgentEvent::Finished { status: self.status.into() });
    }
}

struct Turn<'a> {
    agent: &'a Arc<Agent>,
    id: &'a str,
    settings: AiSettings,
    /// Serveurs MCP activés.
    mcp: Vec<McpServerConfig>,
    sandbox: Sandbox,
    cancel: CancellationToken,
    live: Arc<Mutex<Snapshot>>,
    /// Messages reçus en plein tour, à injecter à la prochaine frontière d'étape.
    queue: Arc<Mutex<VecDeque<i64>>>,
    /// Appel d'outil à exécuter d'office au tout début du tour (commande « /web »).
    forced: Option<ToolCall>,
}

impl Turn<'_> {
    fn emit(&self, e: AgentEvent) {
        self.agent.sink.emit(self.id, e);
    }

    /// Y a-t-il un message reçu en plein tour, pas encore intégré ?
    fn has_pending(&self) -> bool {
        !lock(&self.queue).is_empty()
    }

    /// Marque comme intégrés les messages reçus depuis la dernière étape : ils sont déjà dans
    /// l'historique, donc le prochain `ask` les enverra au modèle. On vide la file et on
    /// l'annonce à l'interface (le fil passe de « en attente » à intégré).
    fn consume_pending(&self) {
        if lock(&self.queue).is_empty() {
            return;
        }
        lock(&self.queue).clear();
        self.emit(AgentEvent::Pending { ids: Vec::new() });
    }

    fn activity(&self, label: &str) {
        lock(&self.live).activity = label.into();
        self.emit(AgentEvent::Activity { label: label.into() });
    }

    /// Charge le modèle choisi pour cette conversation s'il n'est pas celui du serveur.
    async fn load_model(&self) -> Result<()> {
        let Some(server) = self.agent.model_server.get() else { return Ok(()) };
        let mut app = self.agent.db.settings()?;
        app.ai = self.settings.clone();
        if server.needs_switch(&app) {
            self.activity(&format!("Chargement de {}…", self.settings.model));
        }
        let load = server.use_model(self.id, &app);
        tokio::select! {
            r = load => r.map_err(AppError::Msg),
            _ = self.cancel.cancelled() => Err(AppError::Cancelled),
        }
    }

    async fn run(&self) -> Result<()> {
        self.load_model().await?;
        let client = ChatClient::new(&self.settings.base_url)?;
        let mut recent: VecDeque<Recent> = VecDeque::new();
        // Nombre d'avertissements « tu boucles » déjà donnés dans ce tour.
        let mut nudges: u32 = 0;
        // Commande « /web » : lancer la recherche d'office, puis laisser le modèle exploiter les
        // résultats (déjà en base comme message d'outil) au premier tour de boucle ci-dessous.
        if let Some(call) = self.forced.clone() {
            let m = self.agent.db.add_message(self.id, Role::Assistant, "", "", std::slice::from_ref(&call), None)?;
            self.emit(AgentEvent::Message { message: m.clone() });
            self.execute(m.id, call, Ok(()), false).await?;
        }
        for _ in 0..self.settings.max_steps {
            // Message(s) reçu(s) depuis la dernière étape : les intégrer avant d'interroger le
            // modèle. Déjà en base, ils seront envoyés par l'`ask` ci-dessous.
            self.consume_pending();
            let done = self.ask(&client).await?;
            // Taux de remplissage de l'ENTRÉE rapporté par le serveur : c'est lui qui grossit
            // d'un tour à l'autre et finit par déborder la fenêtre. La sortie est volatile et
            // repart de zéro à chaque appel, donc on ne la compte pas ici.
            let prompt = done.prompt_tokens.unwrap_or(0) as u64;
            let fill = prompt as f64 / self.settings.context_size.max(1) as f64;
            let cancelled = self.cancel.is_cancelled();

            let (mut text, mut raw) = (done.content, done.tool_calls);
            raw.retain(|c| !c.name.is_empty() || !c.arguments.is_empty());
            if raw.is_empty() {
                // Appel écrit dans le texte, voire dans la réflexion.
                let (rest, calls) = tool_calling::extract_text_calls(&text);
                (text, raw) = (rest, calls);
                if raw.is_empty() && text.trim().is_empty() {
                    raw = tool_calling::extract_text_calls(&done.reasoning).1;
                }
            }
            if cancelled {
                // Un appel interrompu peut être incomplet : on ne garde que le texte.
                raw.clear();
            }
            let calls: Vec<_> = raw.into_iter().map(tool_calling::validate).collect();
            let wire: Vec<ToolCall> = calls.iter().map(|c| c.0.clone()).collect();
            let mut message_id = 0;
            if !text.trim().is_empty() || !wire.is_empty() || !done.reasoning.trim().is_empty() {
                let m = self.agent.db.add_message(
                    self.id,
                    Role::Assistant,
                    text.trim(),
                    done.reasoning.trim(),
                    &wire,
                    None,
                )?;
                message_id = m.id;
                self.emit(AgentEvent::Message { message: m });
            }
            {
                let mut live = lock(&self.live);
                live.content.clear();
                live.reasoning.clear();
            }
            if cancelled {
                return Err(AppError::Cancelled);
            }
            if calls.is_empty() {
                if done.finish_reason.as_deref() == Some("length") {
                    let m = "Réponse coupée : la longueur maximale est atteinte. Augmenter « Réponse maximale » ou \
                             demander de continuer.";
                    self.agent.notice(self.id, m);
                } else if text.trim().is_empty() && !self.has_pending() {
                    return Err(AppError::msg("Le modèle a renvoyé une réponse vide. Reformuler ou relancer la demande."));
                }
                // Un message est arrivé pendant cette réponse finale : poursuivre la boucle pour
                // que le modèle en tienne compte, au lieu de clore le tour.
                if self.has_pending() {
                    continue;
                }
                return Ok(());
            }

            // Renseigné si un appel de ce message révèle une boucle : on sort alors de la
            // boucle interne pour avertir le modèle (voir plus bas), sans exécuter la suite.
            let mut looped: Option<String> = None;
            for (call, valid) in calls {
                let (name, args) = (call.name.clone(), call.arguments.to_string());
                let key = format!("{name} {args}");

                // Répétition stricte : les appels récents se réduisent à un seul qui se
                // répète, ou à un va-et-vient entre deux une fois la fenêtre assez remplie.
                // Trois appels distincts qui alternent (éditer, construire, tester) non.
                let occurs = recent.iter().filter(|r| r.key() == key).count() + 1;
                let mut keys: HashSet<String> = recent.iter().map(|r| r.key()).collect();
                keys.insert(key);
                let window = recent.len() + 1;
                let strict = keys.len() == 1 || (keys.len() == 2 && window >= 4);
                if strict && occurs >= MAX_REPEATS {
                    looped = Some(format!("tu répètes {name} sans progresser"));
                    break;
                }

                // Répétition approximative : le même type d'appel, aux arguments semblables,
                // qui ne renvoie plus rien de neuf. On compare non pas le résultat brut (il
                // contient l'écho de la commande, presque identique d'un appel à l'autre), mais
                // ce qu'il a réellement produit — le résultat privé des mots de sa propre commande.
                // C'est ce qui distingue un balayage stérile (mêmes sorties) de la lecture de
                // fichiers différents (sorties différentes).
                let cur_args = tokens(&args);
                let akin: Vec<HashSet<String>> = recent
                    .iter()
                    .filter(|r| r.tool == name && jaccard(&tokens(&r.args), &cur_args) >= SIM)
                    .map(|r| &tokens(&r.result) - &tokens(&r.args))
                    .collect();
                // Plus grand sous-ensemble dont les sorties sont quasi identiques.
                let stale = akin
                    .iter()
                    .map(|a| akin.iter().filter(|b| jaccard(a, b) >= SIM).count())
                    .max()
                    .unwrap_or(0);
                if stale >= FUZZY_STOP {
                    looped = Some(format!("tu relances {name} sans rien obtenir de nouveau"));
                    break;
                }

                // Un avertissement est ajouté au résultat dès la deuxième répétition (voir execute).
                let warn = (strict && occurs >= 2) || stale >= FUZZY_STOP - 1;
                let result = self.execute(message_id, call, valid, warn).await?;
                recent.push_back(Recent { tool: name, args, result });
                while recent.len() > LOOP_WINDOW {
                    recent.pop_front();
                }
            }

            // Boucle détectée : au lieu d'arrêter le tour, on prévient le modèle qu'il tourne en
            // rond et on le laisse repartir (comme après un compactage). Après plusieurs
            // avertissements sans effet, on s'arrête pour de bon afin de ne pas boucler sans fin.
            if let Some(reason) = looped {
                if nudges >= MAX_LOOP_NUDGES {
                    return Err(AppError::msg(format!(
                        "Agent arrêté : {reason}, malgré les avertissements. Reformuler la demande ou \
                         préciser l'étape suivante."
                    )));
                }
                nudges += 1;
                recent.clear(); // fenêtre remise à zéro : on juge la suite, pas le passé.
                let warning = format!(
                    "[Intervention automatique] Attention : {reason}. Tu tournes en rond. Arrête cette \
                     approche : change complètement de méthode (autre outil, autres arguments, autre \
                     angle) ou conclus avec ce que tu sais déjà. Ne relance pas le même appel."
                );
                let m = self.agent.db.add_message(self.id, Role::User, &warning, "", &[], None)?;
                self.emit(AgentEvent::Message { message: m });
                continue;
            }

            // Contexte presque plein : compacter en place, puis laisser la boucle poursuivre
            // la tâche d'elle-même, sans que l'utilisateur ait à relancer.
            if fill >= AUTO_COMPACT_AT {
                self.compact_inline().await?;
            }
        }
        Err(AppError::msg(format!(
            "Limite de {} étapes atteinte. Envoyer « continue » pour poursuivre.",
            self.settings.max_steps
        )))
    }

    /// Compacte la conversation en plein tour, puis laisse la boucle poursuivre la tâche.
    /// Le prochain `ask` relira l'historique et ne renverra au modèle que le nouveau résumé.
    async fn compact_inline(&self) -> Result<()> {
        let history = self.agent.db.messages(self.id)?;
        let start = history.iter().rposition(|m| m.role == Role::Summary).map_or(0, |i| i + 1);
        let echanges = history[start..]
            .iter()
            .filter(|m| matches!(m.role, Role::User | Role::Assistant))
            .count();
        // Pas assez de nouveaux échanges pour qu'un résumé ait du sens — évite aussi de
        // recompacter en boucle juste après un résumé.
        if echanges < 2 {
            return Ok(());
        }
        self.activity("Compactage automatique du contexte…");
        let resume = self.agent.generate_summary(&self.settings, &self.cancel, &history[start..]).await?;
        self.agent.store_summary(self.id, &resume, self.settings.context_size)?;
        Ok(())
    }

    /// Interroge le modèle, en basculant sur les outils décrits en texte si nécessaire.
    async fn ask(&self, client: &ChatClient) -> Result<Completion> {
        let s = &self.settings;
        let history = self.agent.db.messages(self.id)?;
        // Facteur de resserrement : 1.0 au départ, réduit si le serveur juge la requête trop
        // grande malgré notre budget. Évite que le tour plante sur un dépassement de contexte.
        let mut squeeze = 1.0f64;
        loop {
            let native = match s.tool_mode {
                ToolMode::Native => true,
                ToolMode::Prompt => false,
                ToolMode::Auto => !lock(&self.agent.prompt_only).contains(&s.base_url),
            };
            let tools = &tool_calling::definitions_for(!self.mcp.is_empty());
            let mut system = prompts::system_prompt(&self.sandbox, s, &self.mcp);
            // Budget d'entrée = contexte − plafond de réponse, moins une marge de sûreté :
            // l'estimation en caractères sous-compte les vrais jetons (accents, symboles,
            // JSON), et sans marge la requête réelle peut dépasser la limite dure du serveur.
            let mut budget = s.context_size.saturating_sub(s.max_tokens) as usize;
            budget = budget.saturating_sub(s.context_size as usize / 8);
            budget = ((budget as f64) * squeeze).max(1024.0) as usize;
            if native {
                budget = budget.saturating_sub(context::estimate_tokens(&tools.to_string()));
            } else {
                system.push_str(&prompts::tools_prompt(tools));
            }
            let messages = context::build(&system, &history, budget, native);
            self.activity("Le modèle réfléchit…");

            let mut view = LiveView::new(self);
            let result = client
                .chat(s, messages, native.then(|| tools.clone()), &self.cancel, |d| view.push(d))
                .await;
            view.flush();
            match result {
                Ok(c) => {
                    if let (Some(p), Some(o)) = (c.prompt_tokens, c.completion_tokens) {
                        self.emit(AgentEvent::Usage {
                            prompt_tokens: p,
                            completion_tokens: o,
                            context_size: s.context_size,
                        });
                    }
                    return Ok(c);
                }
                Err(ChatError::ToolsUnsupported(_)) if native && s.tool_mode == ToolMode::Auto => {
                    lock(&self.agent.prompt_only).insert(s.base_url.clone());
                }
                Err(ChatError::ToolsUnsupported(e)) => {
                    return Err(AppError::msg(format!(
                        "Le serveur refuse les appels d'outils natifs ({e}). Choisir le mode « Automatique » ou \
                         démarrer llama-server avec --jinja."
                    )));
                }
                // Le serveur juge la requête trop grande pour sa fenêtre : on resserre le budget
                // et on réessaie, au lieu de laisser le tour planter. La boucle poursuivra ensuite
                // avec un contexte compacté.
                Err(ChatError::Other(e)) if is_context_overflow(&e.to_string()) && squeeze > 0.4 => {
                    squeeze *= 0.7;
                    self.activity("Contexte trop plein : réduction puis nouvel essai…");
                }
                Err(ChatError::Other(e)) => return Err(e),
            }
        }
    }

    async fn execute(
        &self,
        message_id: i64,
        call: ToolCall,
        valid: std::result::Result<(), String>,
        warn: bool,
    ) -> Result<String> {
        let summary = summarize(&call);
        self.activity(&summary);
        let operation = self.agent.db.start_operation(self.id, message_id, &call, &summary)?;
        self.emit(AgentEvent::Operation { operation: operation.clone() });
        let mut ctx = ToolContext {
            agent: self.agent.clone(),
            session: self.id.into(),
            sandbox: self.sandbox.clone(),
            settings: self.settings.clone(),
            cancel: self.cancel.clone(),
            operation,
            command_failed: false,
            mcp: self.mcp.clone(),
        };
        let outcome = match valid {
            Ok(()) => ctx.call(&call).await,
            Err(e) => Err(ToolError::Failed(e)),
        };
        let failed = ctx.command_failed;
        let mut op = ctx.operation;
        let (status, mut result) = match outcome {
            Ok(r) => (if failed { OpStatus::Error } else { OpStatus::Done }, r),
            Err(ToolError::Failed(e)) => (OpStatus::Error, format!("Erreur : {e}")),
            Err(ToolError::Rejected(r)) if r.trim().is_empty() => {
                (OpStatus::Rejected, "L'utilisateur a refusé cette action.".into())
            }
            Err(ToolError::Rejected(r)) => {
                (OpStatus::Rejected, format!("L'utilisateur a refusé cette action. Motif : {r}"))
            }
            Err(ToolError::Cancelled) => (OpStatus::Cancelled, "Action annulée par l'utilisateur.".into()),
        };
        // Un résultat ne doit pas occuper trop de contexte. À un quart (ancien réglage),
        // trois ou quatre lectures suffisaient à saturer la fenêtre et compacter ne tenait
        // pas : on plafonne bien plus bas (~un huitième, borné), quitte à ce que l'agent
        // relise une plage précise si besoin.
        let cap_resultat = ((self.settings.context_size as usize * 3) / 8).min(8000);
        result = truncate_middle(&result, cap_resultat);
        // Gardé pour comparer aux appels suivants, sans l'avertissement qu'on ajoute nous-mêmes.
        let stored = result.clone();
        if warn {
            result.push_str(
                "\n\nAttention : ce même appel vient d'être fait et a donné le même résultat. Ne pas le refaire : \
                 changer complètement d'approche, ou conclure avec ce qui est déjà connu.",
            );
        }
        op.status = status;
        op.result = result;
        op.finished_at = Some(now_ms());
        self.agent.db.update_operation(&op)?;
        self.agent.db.add_message(self.id, Role::Tool, &op.result, "", &[], Some(&op.call_id))?;
        self.emit(AgentEvent::Operation { operation: op });
        if status == OpStatus::Cancelled || self.cancel.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        Ok(stored)
    }
}

/// Regroupe les fragments reçus pour ne pas noyer l'interface d'événements.
struct LiveView<'a> {
    turn: &'a Turn<'a>,
    visible: VisibleText,
    content: String,
    reasoning: String,
    /// Dernier envoi ; `None` pour afficher le premier fragment sans attendre.
    last: Option<Instant>,
    writing: String,
}

impl<'a> LiveView<'a> {
    fn new(turn: &'a Turn<'a>) -> Self {
        Self {
            turn,
            visible: VisibleText::default(),
            content: String::new(),
            reasoning: String::new(),
            last: None,
            writing: String::new(),
        }
    }

    fn push(&mut self, d: Delta) {
        match d {
            Delta::Content(t) => self.content.push_str(&self.visible.push(&t)),
            Delta::Reasoning(t) => self.reasoning.push_str(&t),
            Delta::Tool(name, _) => {
                self.flush();
                if self.writing != name {
                    self.turn.activity(&format!("Préparation de {name}…"));
                    self.writing = name;
                }
            }
        }
        if self.last.is_none_or(|t| t.elapsed() >= Duration::from_millis(40)) {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.content.is_empty() && self.reasoning.is_empty() {
            return;
        }
        self.last = Some(Instant::now());
        let (content, reasoning) = (std::mem::take(&mut self.content), std::mem::take(&mut self.reasoning));
        {
            let mut live = lock(&self.turn.live);
            live.content.push_str(&content);
            live.reasoning.push_str(&reasoning);
        }
        self.turn.emit(AgentEvent::Delta { content, reasoning });
    }
}

/// Garde le début et surtout la fin, où se trouvent en général les erreurs.
pub fn truncate_middle(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.into();
    }
    let head: String = s.chars().take(max / 3).collect();
    let tail: String = s.chars().skip(n - max * 2 / 3).collect();
    format!("{head}\n[… {} caractères retirés …]\n{tail}", n - max)
}

/// Vrai si le message d'erreur du serveur signale un dépassement de la fenêtre de contexte.
/// Couvre les formulations de llama-server (« exceeds the available context size », « n_ctx »)
/// et les variantes OpenAI (« context length », « maximum context »).
fn is_context_overflow(msg: &str) -> bool {
    let m = msg.to_lowercase();
    m.contains("n_ctx")
        || (m.contains("context") && (m.contains("exceed") || m.contains("length") || m.contains("maximum")))
}

/// Transcription en texte de la conversation à résumer, bornée au budget de contexte.
fn render_transcript(convo: &[crate::sessions::Message], budget_tokens: usize) -> String {
    let mut out = String::new();
    for m in convo {
        let (label, body) = match m.role {
            Role::User => ("Utilisateur", m.content.clone()),
            Role::Assistant => {
                let mut b = m.content.clone();
                for c in &m.tool_calls {
                    b.push_str(&format!("\n[appel {} {}]", c.name, c.arguments));
                }
                ("Agent", b)
            }
            Role::Tool => ("Résultat d'outil", truncate_middle(&m.content, 600)),
            _ => continue,
        };
        if body.trim().is_empty() {
            continue;
        }
        out.push_str(&format!("\n## {label}\n{}\n", body.trim()));
    }
    // Trop long : garder la fin, le plus récent et le plus utile pour poursuivre.
    let max = budget_tokens.saturating_mul(3);
    let n = out.chars().count();
    if max > 0 && n > max {
        let tail: String = out.chars().skip(n - max).collect();
        out = format!("[… début de la conversation omis …]\n{tail}");
    }
    out
}

/// Libellé court d'un appel, affiché dans le journal.
fn summarize(c: &ToolCall) -> String {
    let a = |k: &str| c.arguments[k].as_str().unwrap_or("").to_string();
    let dir = || match a("dir") {
        d if d.is_empty() => String::new(),
        d => format!(" dans {d}"),
    };
    match c.name.as_str() {
        "read_file" => match (c.arguments["start_line"].as_i64(), c.arguments["end_line"].as_i64()) {
            (None, None) => format!("Lecture de {}", a("path")),
            (s, e) => format!(
                "Lecture de {} (lignes {}–{})",
                a("path"),
                s.unwrap_or(1),
                e.map_or("fin".into(), |e| e.to_string())
            ),
        },
        "write_file" => format!("Écriture de {}", a("path")),
        "create_file" => format!("Création de {}", a("path")),
        "delete_file" => format!("Suppression de {}", a("path")),
        "rename_file" => format!("Renommage de {} en {}", a("path"), a("new_path")),
        "apply_patch" => format!("Modification de {}", a("path")),
        "list_directory" => format!("Contenu de {}", if a("path").is_empty() { "la racine".into() } else { a("path") }),
        "search_files" => format!("Recherche de fichiers « {} »", a("pattern")),
        "search_in_files" => format!("Recherche de « {} »", a("query")),
        "inspect_project" => "Inspection du projet".into(),
        "detect_project_type" => "Détection du type de projet".into(),
        "inspect_dependencies" => "Lecture des dépendances".into(),
        "analyze_code" => format!("Analyse de {}", a("path")),
        "find_references" => format!("Références de {}", a("symbol")),
        "get_file_diff" => format!("Diff de {}", a("path")),
        "run_command" => format!("Commande : {}", a("command")),
        "build_project" => format!("Compilation du projet{}", dir()),
        "run_tests" => format!("Exécution des tests{}", dir()),
        "inspect_build_errors" => "Analyse des erreurs".into(),
        "git_status" => "État Git".into(),
        "git_diff" => "Différences Git".into(),
        "git_log" => "Historique Git".into(),
        "git_commit" => format!("Commit : {}", a("message")),
        "mcp_tools" => match (a("server"), a("query")) {
            (s, q) if q.is_empty() => format!("Outils MCP{}", if s.is_empty() { String::new() } else { format!(" de {s}") }),
            (_, q) => format!("Recherche d'outils MCP « {q} »"),
        },
        "mcp_call" => format!("{} : {}", a("server"), a("tool")),
        "process" => match a("action").as_str() {
            "start" => format!("Lancement de {} : {}", a("name"), a("command")),
            "output" => format!("Sortie de {}", a("name")),
            "stop" => format!("Arrêt de {}", a("name")),
            _ => "Processus lancés".into(),
        },
        "page" => {
            let on = match a("target") {
                t if t.is_empty() || t == "browser" => String::new(),
                t => format!(" ({t})"),
            };
            let what = match a("action").as_str() {
                "open" => format!("Ouverture de {}", a("url")),
                "click" if !a("ref").is_empty() => format!("Clic sur [{}]", a("ref")),
                "click" => format!("Clic sur « {} »", a("text")),
                "type" => format!("Saisie « {} »", a("text").chars().take(40).collect::<String>()),
                "key" => format!("Touche {}", a("key")),
                "wait" => format!("Attente de « {} »", a("text")),
                "close" => "Fermeture du navigateur de test".into(),
                _ => "Lecture de la page".into(),
            };
            format!("{what}{on}")
        }
        "web_search" => format!("Recherche web « {} »", a("query")),
        other => other.to_string(),
    }
}
