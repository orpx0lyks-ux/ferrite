# Ferrite

IDE agentique local pour Windows : une interface Tauri + React, tout le reste en Rust. L'agent travaille avec un modèle
servi sur votre machine par llama.cpp. Aucune API cloud n'est nécessaire.

## Démarrer

1. Installer Ferrite avec `Ferrite_x.y.z_x64-setup.exe`, depuis la page
   [Releases](https://github.com/orpx0lyks-ux/ferrite/releases/latest).
2. Télécharger un modèle dans **Paramètres › Modèles** (reprise après coupure, empreinte SHA-256 vérifiée) :
   - **Qwen3 Coder 30B A3B** (Q4_K_M, 18,6 Go) : spécialisé en code ;
   - **Qwen4 35B A3B Uncensored** (AD-IQ3_S + Repair LoRA, 31 Go) : généraliste avec réflexion. Prévu pour une carte
     de 24 Go : 19,6 Go en mémoire vidéo, sa table n-grammes de 11,5 Go reste en mémoire vive. Il demande un
     llama.cpp récent (b13547 ou plus) : celui fourni avec Ollama ne le charge pas encore.
3. Lancer Ferrite. Si rien ne répond à l'adresse du modèle, Ferrite démarre lui-même llama-server (celui du PATH, puis
   `~\llama.cpp\llama-server.exe`, puis celui d'Ollama) avec le modèle, sans fenêtre, et l'arrête en se fermant.
   llama-server.exe et le dossier des modèles se règlent dans **Paramètres › Modèles**. Pour le lancer à la main :

   ```powershell
   .\scripts\demarrer-modele.ps1
   ```

4. Créer une session et choisir le dossier du projet.

Le modèle se choisit pour chaque conversation, dans la barre sous la zone de saisie, avec ses réglages recommandés.
Un seul modèle tient en mémoire vidéo : au message suivant, Ferrite relance llama-server avec le modèle choisi (une
vingtaine de secondes), sauf si une autre conversation en cours utilise encore l'autre.

Tout serveur compatible OpenAI convient. L'adresse, le modèle, la température et la taille du contexte se règlent dans
**Paramètres**, pour toute l'application ou pour une seule session. La taille du contexte doit être la même que celle
du serveur.

## Autorisations de l'agent

| Action | Tout valider | Modifications automatiques | Automatique |
| --- | --- | --- | --- |
| Lire, chercher, analyser | libre | libre | libre |
| Créer ou modifier un fichier | à valider | appliqué, puis révisable | appliqué, puis révisable |
| Compiler ou tester avec une commande reconnue | à valider | libre | libre |
| Autre commande | à valider | à valider | libre |
| Supprimer, créer un commit, commande sensible | à valider | à valider | à valider |

Les outils de fichiers de l'agent ne sortent pas du dossier du projet, y compris par `..`, par un lien symbolique ou par
une jonction.

Sur une carte de commande, « Ne plus demander » autorise la commande et passe la session en mode « Automatique ».

À savoir :

- **Une commande autorisée n'est pas enfermée dans le projet.** Elle s'exécute avec vos droits Windows. Compiler ou
  tester exécute aussi le code du projet : préférer « Tout valider » pour un projet dont vous n'êtes pas sûr.
- **Les effets d'une commande ne s'annulent pas.** Seules les modifications faites par les outils de fichiers le peuvent.
- **« Toujours autoriser »** vaut pour la commande exacte, jusqu'à la fermeture de l'application.
- **Dossiers autorisés.** Une commande qui vise un emplacement hors du projet est classée sensible. Pour un dossier
  listé dans **Paramètres › Dossiers autorisés**, elle s'exécute sans confirmation, sauf si elle supprime, accède au
  réseau ou touche au système. Le bouton « Toujours autoriser ce dossier » d'une demande l'ajoute à la liste. Jamais un
  disque entier, ni Windows, Program Files ou le dossier Utilisateurs.
- **Tester une application.** L'agent peut lancer un programme en arrière-plan (`process`) et piloter son interface
  (`page`) : la page lui arrive en texte avec des repères `[e12]`, il clique, écrit et attend un texte. Lancer un
  programme suit les règles des commandes ; ouvrir un site hors de la machine demande votre accord. Tout ce qu'il lance
  s'arrête avec Ferrite, même si celui-ci plante (un petit processus « gardien » y veille), et une barre sous la
  conversation permet de l'arrêter avant.
- **Bureau virtuel de l'agent.** Les fenêtres que l'agent ouvre (navigateur de test, application lancée) vont sur un
  bureau virtuel « Ferrite — agent » : vous gardez le vôtre et suivez son travail avec Win+Tab. Le bureau disparaît
  à la fermeture de Ferrite. Désactivable dans **Paramètres › Modèle et agent**. Windows 11 24H2 ou plus récent ;
  sinon, les fenêtres restent sur le bureau courant.

## Outils externes (MCP) et REA

Ferrite peut donner à l'agent les outils d'un serveur [MCP](https://modelcontextprotocol.io) local, lancé sur son entrée
et sa sortie standard. **Paramètres › Outils externes** propose [REA](https://github.com/morluto/rea) (ingénierie
inverse d'exécutables, d'applications Electron, Android, etc., licence MIT) :

1. Cocher la ligne `rea` (commande `npx -y rea-agents@7.2.0 mcp`, Node.js 22 ou plus récent).
2. **Tester** : le premier lancement télécharge le paquet npm.
3. Demander par exemple : « Avec REA, analyse l'exécutable outil.exe : format, architecture, imports ».

REA déclare plus de 250 outils : trop pour le contexte d'un modèle local. L'agent n'en voit que deux, `mcp_tools` pour
chercher un outil et lire ses paramètres, et `mcp_call` pour l'appeler. Chaque appel demande votre accord, sauf ceux que
le serveur déclare en lecture seule en mode « Modifications automatiques ». « Toujours autoriser » vaut pour un outil,
jusqu'à la fermeture. Un serveur MCP n'est pas enfermé dans le projet : il s'exécute avec vos droits Windows. Ce qu'il
renvoie est présenté au modèle comme des données, jamais comme des instructions.

## Extension VS Code

L'agent de Ferrite existe aussi dans VS Code : même agent Rust, mêmes outils, mêmes autorisations, mêmes réglages.
Installer `ferrite-agent-win32-x64-x.y.z.vsix` depuis la page [Releases](https://github.com/orpx0lyks-ux/ferrite/releases/latest) :

```powershell
code --install-extension ferrite-agent-win32-x64-0.3.0.vsix
```

Puis ouvrir un dossier et l'icône **Ferrite** de la barre d'activité. Détails : [vscode/README.md](vscode/README.md).

## Mises à jour

Ferrite vérifie au démarrage, puis toutes les six heures, si une version plus récente est publiée sur GitHub. Si c'est le
cas, un avis apparaît en bas de la barre latérale. **Installer** télécharge l'installateur, vérifie sa signature avec la
clé publique intégrée à l'application, puis ferme Ferrite, installe la nouvelle version et la relance. Une vérification
manuelle est possible dans **Paramètres › À propos**. Sans connexion, rien n'est signalé.

## Raccourcis

| Touches | Action |
| --- | --- |
| Ctrl+N | Nouvelle session |
| Ctrl+P | Ouvrir un fichier par son nom |
| Ctrl+Maj+F | Rechercher dans le projet |
| Ctrl+S, Ctrl+Maj+S | Enregistrer, tout enregistrer |
| Ctrl+W | Fermer l'onglet |
| Ctrl+F, Ctrl+H | Rechercher, remplacer dans le fichier |
| F12, Maj+F12 | Définition, références |
| F2, Suppr | Renommer, supprimer dans l'explorateur |

Glisser un fichier ou un dossier de l'explorateur, ou un onglet de l'éditeur, dans la zone de saisie du chat y insère
son chemin (`src/main.rs`, `src/components/`), que l'agent lit ensuite.

## Développer

Prérequis : Rust (MSVC), Visual Studio Build Tools, Node 22 ou plus récent, WebView2.

```powershell
npm install
npm run tauri dev
```

Extension VS Code (dans `vscode\`, après `cargo build --bin ferrite-agent` et copie de l'exécutable dans `vscode\bin`) :
`npm install`, `npm run build`, puis F5 dans VS Code ou `npm run package` pour le `.vsix`.

Vérifications :

```powershell
npm run typecheck; npm test; cargo test --manifest-path src-tauri/Cargo.toml
```

Installateur, créé dans `src-tauri\target\release\bundle\nsis` :

```powershell
npm run tauri build
```

### Publier une version

1. Augmenter la version dans `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` et `package.json`.
2. Construire, signer et publier :

   ```powershell
   .\scripts\publier.ps1 -Notes "Ce qui change" -Publier
   ```

Le script lit la clé privée `%USERPROFILE%\.tauri\ferrite.key`. Elle ne doit jamais être publiée. Sans elle, les copies
installées refusent toute mise à jour : la conserver en lieu sûr. La version GitHub reçoit l'installateur, sa signature
et `latest.json`, que lisent les copies installées.

Pour essayer une mise à jour sans publier : `-UrlBase http://127.0.0.1:8765 -Sortie <dossier>`, servir ce dossier, puis
lancer une version debug avec `FERRITE_UPDATE_URL=http://127.0.0.1:8765/latest.json`. Une version release n'accepte que
le HTTPS.

Les sessions sont conservées dans `%APPDATA%\dev.ferrite.ide`. La variable `FERRITE_DATA_DIR` permet de choisir un autre
dossier.

Organisation du code : [docs/architecture.md](docs/architecture.md).
