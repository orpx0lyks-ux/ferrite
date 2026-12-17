# Ferrite Agent pour VS Code

L'agent de [Ferrite](https://github.com/orpx0lyks-ux/ferrite) dans VS Code : il travaille dans le dossier ouvert avec un
modèle servi sur votre machine par llama.cpp. Aucune API cloud.

C'est le même agent que dans l'application Ferrite, écrit en Rust : mêmes outils, mêmes règles d'autorisation, mêmes
outils externes (REA, etc.). L'extension lance `ferrite-agent.exe`, fourni avec elle, et l'affiche dans une vue.

## Utilisation

1. Démarrer le serveur du modèle (voir le README de Ferrite, `scripts\demarrer-modele.ps1`).
2. Ouvrir un dossier, puis l'icône **Ferrite** dans la barre d'activité.
3. Écrire la demande. Entrée envoie, Maj+Entrée va à la ligne.

- **Accords** : chaque modification, commande, suppression ou appel d'outil externe s'affiche dans une carte.
  « Voir le diff » ouvre la modification dans l'éditeur de différences de VS Code.
- **Modifications** : la barre au-dessus de la saisie liste les fichiers modifiés par l'agent. Un clic montre le diff,
  « Tout annuler » rétablit les fichiers.
- **Autorisations** : « Tout valider » ou « Modifications automatiques », pour chaque session.
- **Sélection** : clic droit › « Demander à l'agent à propos de la sélection » (Ctrl+Maj+Alt+I).
- **Sessions** : boutons + et historique en haut de la vue. Chaque dossier a les siennes.

Les fichiers non enregistrés sont proposés à l'enregistrement avant l'envoi : l'agent lit le disque.

## Réglages

L'adresse du serveur, le modèle, la taille du contexte et les outils externes sont ceux de l'application Ferrite
(**Paramètres**), relus à chaque demande. Sans l'application, les valeurs par défaut s'appliquent :
`http://127.0.0.1:8080/v1`.

`ferrite.agentPath` permet d'utiliser un autre `ferrite-agent.exe`.

## Données

Sessions dans `%APPDATA%\dev.ferrite.ide\vscode`, une base par dossier, séparée de celle de l'application. Une seule
fenêtre VS Code à la fois peut utiliser l'agent sur un même dossier.

Windows 10 ou 11, x64.
