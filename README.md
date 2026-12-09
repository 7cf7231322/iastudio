# Studio IA

[Site et documentation](https://7cf7231322.github.io/iastudio/) · [Versions Windows](https://github.com/7cf7231322/iastudio/releases)

Application de bureau Windows native écrite en Rust avec `eframe`/`egui` (pas de frontend Web embarqué). L’explorateur, l’éditeur à onglets, le chat, l’orchestrateur multi-agent, les sous-tâches et les paramètres sont natifs. Les modèles sont appelés par les CLIs configurées dans **Connexions**; aucun modèle lourd ni fournisseur n’est préinstallé.

## Architecture

- `src/main.rs` : application egui, éditeur, chat et intégration des panneaux.
- `src/theme.rs` : thèmes natifs Noir & Violet, Graphite et Bleu & Menthe.
- `src/settings.rs` : préférences persistées dans `%LOCALAPPDATA%\Studio IA\settings.json`.
- `src/studio_builder.rs` : catalogue JSON persistant d’agents, skills, presets, workflows et commandes personnalisés (`catalog.json`).
- `src/optimizer.rs` : presets effort/délai/secours.
- `src/remote.rs` et `src/installer.rs` : connexion SSH, préparation REA distante et téléchargement HTTPS explicite.
- `src/rea.rs` : vérification des prérequis et configuration de REA.
- `src/engine.rs`, `src/models.rs`, `src/sessions.rs`, `src/conversation_history.rs` : orchestration, catalogues CLI, import de sessions et historique du chat.
- `assets/` : logo et lecteur local de sessions Antigravity.
- `extensions/studio-ia-vscode/` : extension Studio IA pour VS Code et Cursor.
- `site/` : site vitrine et guide statiques pour GitHub Pages (HTML/CSS, sans JavaScript).
- `installer/Studio-IA.iss` : installateur Windows Inno Setup.
- `.github/workflows/windows-release.yml` : tests, compilation MSVC et publication des artefacts sur les tags `v*`.
- `.github/workflows/pages.yml` : publication du site statique sur GitHub Pages.

## Utilisation

1. Ouvrir un dossier de projet.
2. Dans **Connexions**, choisir ou détecter les CLI souhaitées. Le bouton **Se connecter** ouvre la CLI correspondante pour la connexion manuelle. Seuls les chemins des exécutables sont enregistrés dans les préférences du Studio.
3. Dans la barre de chat, choisir **ChatGPT**, **Gemini** ou **Claude**, puis un modèle du catalogue. Le modèle sélectionné est mémorisé par fournisseur dans les paramètres. ChatGPT et Gemini sont chargés à partir des CLI configurées. Claude Code propose les alias Opus, Sonnet et Haiku. Le catalogue Anthropic est récupéré si `ANTHROPIC_API_KEY` est disponible. La saisie d’un identifiant reste possible.
4. Envoyer un message avec **Entrée**. **Maj + Entrée** insère une ligne. Le menu **+** permet d’activer les spécialistes, joindre une session ou régler l’intensité. Dans **Sous-tâches**, sélectionner une ligne pour lire son rapport, ses tokens et relancer l’étape.

Les quotas Codex et Antigravity sont lus uniquement quand leurs CLI les exposent. Pour Claude Code, consulter la commande interactive `/usage`. Le secours dépend du preset sélectionné et ne s’applique qu’aux appels en lecture seule. Quand l’écriture est autorisée, l’agent travaille sur une copie temporaire (hors `.git`, `target`, `node_modules`, `.venv` et `venv`) : Studio IA affiche un aperçu des fichiers texte ajoutés, modifiés ou supprimés. Le projet original ne change qu’après **Appliquer toutes les modifications**. Une vérification de concurrence refuse l’application si un fichier concerné a changé depuis l’aperçu. Les fichiers binaires modifiés sont refusés; limites de copie : 512 Mio / 30 000 fichiers, limite d’aperçu : 32 Mio au total et 8 Mio par fichier.

Le panneau **Historique** conserve localement les conversations de Studio IA dans `%LOCALAPPDATA%\Studio IA\conversations.json`; il permet de les rouvrir et d’exporter la conversation active en JSON ou Markdown. Une réponse de tâche reste liée à la conversation qui l’a lancée, même si une autre conversation est ouverte entre-temps. Le panneau **Sessions** recherche à son ouverture les conversations locales récentes de Codex, Claude Code et Antigravity CLI. Il accepte aussi les exports JSONL, JSON, Markdown et TXT. La lecture des bases Antigravity utilise Node.js 22.13 ou supérieur, via le lecteur embarqué. Une conversation jointe est utilisée comme texte de référence pour le prochain message.

Pendant une tâche, Studio IA affiche les agents et phases en cours; les fichiers proposés sont marqués dans l’explorateur. L’aperçu montre le contenu dans l’éditeur et permet d’appliquer ou rejeter chaque fichier séparément, ou de traiter toutes les modifications à la fois. Les fichiers non traités restent dans la proposition en attente; rien n’est appliqué avant confirmation.

Les agents et skills créés dans **Paramètres → Agents & Skills** sont stockés localement, peuvent être importés/exportés en JSON et les agents actifs peuvent être ajoutés à l’équipe d’une tâche. Les instructions propres aux agents et les skills sélectionnés sont transmises comme contexte au modèle. Les autorisations d’écriture restent contrôlées par l’option globale du chat.

L’extension `extensions/studio-ia-vscode/` fonctionne dans VS Code/Cursor. Elle ne constitue pas un hôte d’extensions VS Code dans l’application native Studio IA.

**Serveur distant :** les profils SSH stockent les métadonnées et le chemin de clé, jamais le contenu des clés ou des mots de passe. Le test SSH utilise OpenSSH en mode non interactif; la connexion interactive s’ouvre dans une console externe. Studio IA ne fournit pas de daemon serveur distant : le bouton de préparation exécute, après confirmation, `npx rea-agents setup` sur l’hôte pour configurer le client choisi. Le téléchargement libre HTTPS enregistre le fichier localement sans l’exécuter.

REA nécessite Node.js 22.23.4+, 24.22.1+ ou 26.12.1+ selon sa documentation officielle. Lancer **Paramètres → Intégration Rea** pour vérifier Node.js et démarrer le setup dans le projet courant.

## Compilation

Depuis ce dossier avec Rust stable et la cible Windows MSVC :

```powershell
rustup target add x86_64-pc-windows-msvc
cargo test --locked --target x86_64-pc-windows-msvc
cargo build --locked --release --target x86_64-pc-windows-msvc
```

L’exécutable est `target\x86_64-pc-windows-msvc\release\studio-ia.exe`.

Pour générer un installateur, installer [Inno Setup 6](https://jrsoftware.org/isinfo.php), puis lancer :

```powershell
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" installer\Studio-IA.iss
```

Le résultat est `dist\Studio-IA-Setup.exe`. Les releases GitHub automatisent le build et l’installateur lors de la publication d’un tag `v*`, par exemple `git tag v0.2.0; git push origin v0.2.0`.

## Site GitHub Pages

Le site statique de présentation et son guide se trouvent dans `site/`. Il n’embarque pas de JavaScript et reste séparé de l’application native. Dans les paramètres GitHub du dépôt, choisir **Settings → Pages → Build and deployment → GitHub Actions**. Le workflow publie automatiquement les changements de `site/` poussés sur `main` ou `master`; il peut aussi être lancé depuis **Actions → Deploy GitHub Pages → Run workflow**. L’adresse sera `https://<propriétaire>.github.io/<dépôt>/`.

Le symbole du Studio est généré avec imagegen. Prompt utilisé :

> Create a single original application logo mark for Studio IA, a native collaborative coding studio. No typography or letters. Square transparent canvas. Three broad interlocking diagonal ribbon shapes converge into a compact, simple three-point symbol, expressing different agents meeting to solve a problem together. Flat vector-style geometry, clean silhouette, mint green with a restrained cool blue accent and dark negative space. Center it with generous transparent padding. Designed to be identifiable at 20 pixels in a dark Windows app. No mockup, no shadows, no gradients, no stock AI motifs. This is a new brand symbol, unrelated to the screenshot's app logo.
