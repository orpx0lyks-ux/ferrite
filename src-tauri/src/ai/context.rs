//! Construction de la conversation envoyée au modèle, dans la limite du contexte.

use serde_json::{Value, json};

use crate::sessions::{Message, Role};

/// Estimation prudente : le code produit environ un jeton pour trois caractères.
pub fn estimate_tokens(s: &str) -> usize {
    s.chars().count() / 3 + 4
}

fn cost(m: &Message) -> usize {
    let calls: usize = m.tool_calls.iter().map(|c| estimate_tokens(&c.arguments.to_string()) + 12).sum();
    estimate_tokens(&m.content) + calls
}

fn shorten(s: &mut String, keep: usize) {
    if s.chars().count() > keep + 80 {
        let head: String = s.chars().take(keep).collect();
        *s = format!("{head}\n[… contenu ancien retiré pour libérer du contexte ; relire si nécessaire]");
    }
}

/// `native` : appels d'outils au format de l'API. Sinon, ils sont rendus en texte.
/// `budget` : jetons disponibles pour l'ensemble, message système compris.
pub fn build(system: &str, history: &[Message], budget: usize, native: bool) -> Vec<Value> {
    // Compactage : repartir du dernier résumé. Tout ce qui le précède est condensé
    // dans ce résumé, ajouté au message système ; seul ce qui suit est encore envoyé.
    let mut system = system.to_string();
    let history: &[Message] = match history.iter().rposition(|m| m.role == Role::Summary) {
        Some(i) => {
            system.push_str(
                "\n\n[Résumé de la conversation précédente, pour la continuité ; \
                 relire les fichiers avant de s'y fier]\n",
            );
            system.push_str(&history[i].content);
            &history[i + 1..]
        }
        None => history,
    };
    // Un groupe = un message et les résultats d'outils qui lui répondent ; il est
    // conservé ou retiré d'un bloc pour que la conversation reste valide.
    let mut groups: Vec<Vec<Message>> = Vec::new();
    for m in history {
        match m.role {
            // Un résumé plus ancien a déjà été fondu dans le système ci-dessus.
            Role::Notice | Role::Summary => {}
            Role::Tool => {
                // Un résultat sans appel correspondant serait rejeté par le serveur.
                if let Some(g) = groups.last_mut()
                    && g[0].tool_calls.iter().any(|c| Some(&c.id) == m.tool_call_id.as_ref())
                {
                    g.push(m.clone());
                }
            }
            Role::Assistant if m.content.trim().is_empty() && m.tool_calls.is_empty() => {}
            _ => groups.push(vec![m.clone()]),
        }
    }
    // Appels restés sans réponse après une interruption.
    for g in &mut groups {
        for c in g[0].tool_calls.clone() {
            if !g.iter().any(|m| m.tool_call_id.as_ref() == Some(&c.id)) {
                let mut m = g[0].clone();
                m.role = Role::Tool;
                m.content = "Interrompu avant la fin : résultat inconnu.".into();
                m.tool_calls.clear();
                m.tool_call_id = Some(c.id);
                g.push(m);
            }
        }
    }

    let budget = budget.saturating_sub(estimate_tokens(&system));
    let total = |g: &[Vec<Message>]| g.iter().flatten().map(cost).sum::<usize>();

    // 1. Alléger les anciens résultats, du plus vieux au plus récent.
    let recent = groups.len().saturating_sub(3);
    for i in 0..recent {
        if total(&groups) <= budget {
            break;
        }
        for m in &mut groups[i] {
            if m.role == Role::Tool {
                shorten(&mut m.content, 200);
            }
            for c in &mut m.tool_calls {
                for v in c.arguments.as_object_mut().into_iter().flat_map(|o| o.values_mut()) {
                    if let Value::String(s) = v {
                        shorten(s, 200);
                    }
                }
            }
        }
    }
    // 2. Retirer les plus anciens échanges, sauf la première et la dernière demande.
    let mut dropped = false;
    while total(&groups) > budget && groups.len() > 2 {
        let last_user = groups.iter().rposition(|g| g[0].role == Role::User);
        let first_user = groups.iter().position(|g| g[0].role == Role::User);
        let candidate =
            (0..groups.len() - 1).find(|&i| Some(i) != last_user && (Some(i) != first_user || groups.len() <= 3));
        let Some(i) = candidate else { break };
        groups.remove(i);
        dropped = true;
    }
    // 3. En dernier recours, tronquer les plus gros messages restants.
    while total(&groups) > budget {
        let Some(m) = groups.iter_mut().flatten().max_by_key(|m| m.content.len()) else { break };
        let len = m.content.chars().count();
        if len < 800 {
            break;
        }
        shorten(&mut m.content, len / 2);
    }

    if dropped {
        system.push_str("\n\n[Des échanges intermédiaires ont été retirés. Relire les fichiers avant de s'y fier.]");
    }
    let mut out = vec![json!({"role": "system", "content": system})];
    for g in groups {
        render(&g, native, &mut out);
    }
    out
}

fn render(group: &[Message], native: bool, out: &mut Vec<Value>) {
    let head = &group[0];
    if head.role == Role::User {
        out.push(json!({"role": "user", "content": head.content}));
    } else if native {
        let mut m = json!({"role": "assistant", "content": head.content});
        if !head.tool_calls.is_empty() {
            m["tool_calls"] = head
                .tool_calls
                .iter()
                .map(|c| {
                    json!({"id": c.id, "type": "function",
                           "function": {"name": c.name, "arguments": c.arguments.to_string()}})
                })
                .collect();
        }
        out.push(m);
        for t in &group[1..] {
            out.push(json!({"role": "tool", "tool_call_id": t.tool_call_id, "content": t.content}));
        }
    } else {
        let mut text = head.content.clone();
        for c in &head.tool_calls {
            text.push_str(&format!("\n<tool_call>\n<function={}>\n", c.name));
            for (k, v) in c.arguments.as_object().into_iter().flatten() {
                let v = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
                text.push_str(&format!("<parameter={k}>\n{v}\n</parameter>\n"));
            }
            text.push_str("</function>\n</tool_call>");
        }
        out.push(json!({"role": "assistant", "content": text}));
        if group.len() > 1 {
            let results: Vec<_> =
                group[1..].iter().map(|t| format!("<tool_response>\n{}\n</tool_response>", t.content)).collect();
            out.push(json!({"role": "user", "content": results.join("\n")}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::ToolCall;

    fn msg(role: Role, content: &str, calls: &[&str], answer: Option<&str>) -> Message {
        Message {
            id: 0,
            role,
            content: content.into(),
            reasoning: String::new(),
            tool_calls: calls
                .iter()
                .map(|i| ToolCall { id: i.to_string(), name: "read_file".into(), arguments: json!({"path": "a"}) })
                .collect(),
            tool_call_id: answer.map(Into::into),
            created_at: 0,
        }
    }

    /// Chaque appel a exactement une réponse, juste après lui.
    fn assert_valid(v: &[Value]) {
        let mut i = 0;
        while i < v.len() {
            let n = v[i]["tool_calls"].as_array().map_or(0, Vec::len);
            assert!(v[i]["role"] != "tool", "résultat orphelin");
            for k in 0..n {
                assert_eq!(v[i + 1 + k]["role"], "tool");
            }
            i += 1 + n;
        }
    }

    #[test]
    fn repairs_missing_results_and_skips_notices() {
        let h = [
            msg(Role::User, "q", &[], None),
            msg(Role::Assistant, "", &["1", "2"], None),
            msg(Role::Tool, "r", &[], Some("1")),
            msg(Role::Notice, "erreur", &[], None),
            msg(Role::Tool, "orphelin", &[], Some("zz")),
            msg(Role::User, "suite", &[], None),
        ];
        let v = build("s", &h, 10_000, true);
        assert_valid(&v);
        assert_eq!(v.len(), 6);
        let t = build("s", &h, 10_000, false);
        assert!(t[2]["content"].as_str().unwrap().contains("<function=read_file>"));
        assert_eq!(t[3]["role"], "user");
    }

    #[test]
    fn stays_within_budget_and_keeps_the_task() {
        let mut h = vec![msg(Role::User, "TACHE", &[], None)];
        for i in 0..40 {
            let id = format!("c{i}");
            h.push(msg(Role::Assistant, "je lis", &[&id], None));
            h.push(msg(Role::Tool, &"x".repeat(6000), &[], Some(&id)));
        }
        for budget in [2000, 6000, 20_000] {
            let v = build("s", &h, budget, true);
            assert_valid(&v);
            let size: usize = v.iter().map(|m| estimate_tokens(&m.to_string())).sum();
            assert!(size < budget + budget / 4, "{size} pour {budget}");
            assert_eq!(v[1]["content"], "TACHE");
            assert_eq!(v.last().unwrap()["tool_call_id"], "c39");
        }
    }

    #[test]
    fn summary_resets_context_to_what_follows() {
        let h = [
            msg(Role::User, "vieille demande", &[], None),
            msg(Role::Assistant, "vieux travail", &[], None),
            msg(Role::Summary, "RESUME: on en est la", &[], None),
            msg(Role::User, "nouvelle demande", &[], None),
        ];
        let v = build("SYS", &h, 10_000, true);
        assert_valid(&v);
        // Le résumé est fondu dans le message système…
        assert!(v[0]["content"].as_str().unwrap().contains("RESUME: on en est la"));
        // …et rien d'avant le résumé n'est renvoyé : seul ce qui suit reste.
        assert_eq!(v.len(), 2);
        assert_eq!(v[1]["content"], "nouvelle demande");
        let tout: String = v.iter().filter_map(|m| m["content"].as_str()).collect();
        assert!(!tout.contains("vieux travail") && !tout.contains("vieille demande"));
    }
}
