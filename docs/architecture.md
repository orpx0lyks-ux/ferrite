# Architecture

L'interface React affiche et transmet. Fichiers, terminaux, Git, base de données, modèle et agent sont gérés en Rust.

```
src/                         interface (React, TypeScript)
  services/ipc.ts            seul fichier qui appelle Rust, avec des types
  stores/                    état : session, éditeur, agent, terminaux, navigateur (Zustand)
  components/                une zone de l'écran par dossier
src-tauri/src/               logique (Rust)
  commands.rs                commandes exposées à l'interface, sans logique propre
  ai/                        client OpenAI, flux SSE, appels d'outils, fenêtre de contexte
  agent/                     boucle, outils, autorisations, révision des modifications
  security/                  confinement des chemins, classement des commandes
  filesystem/  editor/       lecture, écriture, surveillance, recherche, diff, mise en forme
  project/                   type de projet, analyse tree-sitter
  terminal/  git/  browser/  ConPTY, exécutable git, webviews WebView2
  sessions/                  SQLite
  mcp/                       client des serveurs d'outils externes (MCP sur stdio), dont REA
  updates.rs                 vérification et installation des mises à jour signées
  bin/ferrite-agent.rs       agent sans fenêtre, piloté en JSON sur stdio par l'extension VS Code
vscode/                      extension VS Code : processus de l'agent, vue de discussion (webview)
```

L'extension et l'application partagent l'agent et ses réglages, pas leurs sessions : chaque dossier ouvert dans VS Code a
sa base (`%APPDATA%\dev.ferrite.ide\vscode`), verrouillée tant que l'agent tourne. À l'ouverture, une base remet à
« interrompu » ce qui était en cours : partagée entre deux processus, elle casserait les sessions de l'autre.

## Une demande à l'agent

1. `agent_send` enregistre le message, puis `agent/executor.rs` construit le contexte (`ai/context.rs`). Les anciens
   résultats sont raccourcis quand la conversation approche de la limite.
2. La réponse arrive en SSE et s'affiche au fur et à mesure.
3. Les appels d'outils sont lus dans l'API native ou, à défaut, dans le texte (formats Qwen et JSON). Chacun est validé
   contre son schéma. Un appel incorrect n'est jamais exécuté : l'erreur est renvoyée au modèle, qui peut se corriger.
4. `agent/operations.rs` demande l'autorisation si nécessaire, exécute, puis enregistre l'opération et les contenus
   d'avant et d'après modification.
5. La boucle continue jusqu'à une réponse sans outil, un arrêt, la limite d'étapes ou une répétition sans progrès.

## Sécurité

- **Chemins** : `Sandbox::resolve` est le passage obligé. Il refuse les chemins absolus hors projet, `..`, les noms
  réservés de Windows et tout lien ou jonction qui mène dehors.
- **Commandes** : le classement décide seulement s'il faut demander. Dans le doute, il demande. Ce n'est pas un bac à
  sable : une commande autorisée a les droits de l'utilisateur.
- **Écritures** : elles sont atomiques et comparent l'empreinte du fichier à celle de sa lecture. Une modification
  extérieure n'est donc jamais écrasée en silence. Les suppressions demandées dans l'explorateur vont à la corbeille.
- **Pages web** : les droits Tauri visent la seule webview `main`. Les pages du navigateur intégré n'ont accès à aucune
  commande, et leurs téléchargements sont bloqués.
- **Serveurs MCP** : lancés hors du projet, cherchés dans le PATH, jamais dans le dossier courant. Chaque appel passe
  par `approve`, sauf les outils déclarés en lecture seule en mode automatique. Leurs résultats sont marqués comme
  données externes.
- **Mises à jour** : `latest.json` et l'installateur doivent être signés par la clé dont la partie publique est dans
  `tauri.conf.json`. En release, seule une adresse HTTPS est acceptée.
- **Réponses du modèle** : le Markdown est rendu sans HTML et sans charger d'images distantes, pour qu'une réponse ne
  puisse pas faire sortir de données.

## Données

La base SQLite contient les sessions, les messages, le journal des opérations, les modifications réversibles et les
paramètres. L'état de l'interface (onglets, positions, brouillons, pages web) est enregistré avec la session. Les
processus des terminaux ne survivent pas à la fermeture.

## Ajouter un outil à l'agent

1. Déclarer son nom, sa description et ses paramètres dans `ai/tool_calling.rs`.
2. Le traiter dans `ToolContext::call`, ou dans `inspect` s'il ne fait que lire (`agent/operations.rs`).
3. Passer par `self.sandbox` pour tout chemin et par `self.approve` pour tout effet de bord.
4. Ajouter un scénario dans `src-tauri/tests/agent.rs`.
