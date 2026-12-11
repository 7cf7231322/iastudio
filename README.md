# Studio IA

[Website and documentation](https://7cf7231322.github.io/iastudio/) · [Releases](https://github.com/7cf7231322/iastudio/releases)

Studio IA is a native Rust desktop application built with `eframe`/`egui`; it does not embed a web frontend. Release builds target Windows x64, Linux x86_64, and macOS Intel and Apple Silicon. The explorer, tabbed editor, chat, multi-agent orchestrator, subtasks, and settings are native. Models are accessed through the CLIs you configure; no large model or provider is bundled.

## Architecture

- `src/main.rs`: egui application, editor, chat, and panel integration.
- `src/theme.rs`: native Noir & Violet, Graphite, and Blue & Mint themes.
- `src/settings.rs`: locally persisted preferences.
- `src/studio_builder.rs`: persistent JSON catalog of custom agents, skills, presets, workflows, and commands.
- `src/optimizer.rs`: effort, timeout, and fallback presets.
- `src/remote.rs` and `src/installer.rs`: SSH connections, remote REA setup, and explicit HTTPS downloads.
- `src/rea.rs`: REA prerequisite checks and setup configuration.
- `src/supabase.rs`: local Supabase configuration and REST/Auth/Storage calls.
- `src/engine.rs`, `src/models.rs`, `src/sessions.rs`, `src/conversation_history.rs`: orchestration, CLI catalogs, session import, and chat history.
- `src/lsp.rs`: asynchronous LSP client for diagnostics, completion, and code actions in Rust, Python, JavaScript, TypeScript, and Go.
- `assets/`: logo and local Antigravity session reader.
- `extensions/studio-ia-vscode/`: separate Studio IA extension for VS Code and Cursor. Studio IA itself does **not** host VS Code extensions.
- `site/`: static GitHub Pages website and guide (HTML/CSS, no JavaScript), in English and French.
- `installer/Studio-IA.iss`: Windows Inno Setup installer.
- `.github/workflows/`: release and Pages automation.

## Using Studio IA

1. Open a project folder.
2. In **Connections**, choose or detect the CLIs you want to use. **Connect** opens the corresponding CLI for manual sign-in. Studio IA saves executable paths in its local preferences.
3. In the chat bar, choose **ChatGPT**, **Gemini**, or **Claude**, then a model from the catalog. The selected model is remembered per provider. ChatGPT and Gemini catalogs come from configured CLIs; Claude Code provides Opus, Sonnet, and Haiku aliases. The Anthropic catalog is fetched only when an API credential is available. You can also enter a model identifier.
4. Send with **Enter**; **Shift+Enter** inserts a line break. The **+** menu enables specialists, attaches a session, or changes the effort level. In **Subtasks**, select a row to inspect its report and token usage or rerun that step.

Codex and Antigravity quotas are shown only when their CLIs expose them. For Claude Code, use its interactive `/usage` command. Fallback behavior depends on the selected preset and applies only to read-only calls. When writing is enabled, the agent works on a temporary copy (excluding `.git`, `target`, `node_modules`, `.venv`, and `venv`). Studio IA previews added, modified, and deleted text files; the original project changes only after you confirm **Apply all changes**. A concurrency check refuses to apply a file changed since the preview was made. Binary changes are rejected. Copy limits: 1 GiB / 30,000 files; preview limit: 32 MiB total and 8 MiB per file.

The **History** panel stores Studio IA conversations locally and can reopen them or export the active conversation as JSON or Markdown. Task responses remain attached to the conversation that started them, even if you open another conversation. **Sessions** searches recent local Codex, Claude Code, and Antigravity CLI conversations when opened, and can import JSONL, JSON, Markdown, and TXT exports. Reading Antigravity databases requires Node.js 22.13 or later through the bundled reader. An attached conversation is included as reference text for the next message.

During a task, Studio IA shows active agents and phases and marks proposed files in the explorer. The editor previews each file; you can apply or reject changes one by one or handle the full proposal. Unhandled files remain pending, and no proposed change is applied before confirmation.

Agents and skills created in **Settings → Agents & Skills** are stored locally and can be imported/exported as JSON. Active agents can be added to a task team. Agent-specific instructions and selected skills are passed to the model as context. Write access remains governed by the chat's global permission.

Press **Ctrl+V** to add clipboard images to a message. Images are saved locally in the Studio IA attachments folder, and each can be removed before sending. When the message is sent, the files are passed to the model CLIs as local files (`--image` for Codex; a permitted folder and the file paths in the prompt for Claude Code and Antigravity), then cleared from the composer. Whether the model actually reads an image depends on the CLI and the selected model.

### Supabase (experimental)

Supabase configuration is local to the application. Store `SUPABASE_URL` and `SUPABASE_ANON_KEY` in `%LOCALAPPDATA%\Studio IA\supabase.env`; `.env.example` contains placeholders only. Use a public/publishable client key, never a service-role secret. The local configuration file is not tracked by Git. Email/password authentication is available. Conversation data syncs **one way, from Studio IA to Supabase**; this is not a two-way merge or a download of cloud conversations. Images currently attached to a conversation can be uploaded manually. This does not synchronize project files or other attachments, and there are no cloud settings or realtime updates. The user must apply the provided migration to their Supabase project before using the cloud features. Do not put personal credentials, secret keys, or user-specific configuration in source files or share them.

Release builds embed the Supabase URL and public anon/publishable key from the GitHub Actions secrets `SUPABASE_URL` and `SUPABASE_ANON_KEY`; configure both before publishing a version tag. The values are obfuscated in the executable to avoid plain-text strings, but this is not encryption: anyone with the app can recover a public client key. Never provide a `service_role` or other secret key. A local `supabase.env` can override the embedded public configuration.

### Language server features

Diagnostics, completion, and code actions are available for Rust, Python, JavaScript, TypeScript, and Go. Studio IA attempts to start `rust-analyzer`, `pyright-langserver`, `typescript-language-server`, or `gopls` when editing the corresponding file. These language servers are **not bundled**; install and configure them separately so they are available in `PATH`. If a server is unavailable, editing still works. Press **Ctrl+Space** in the editor for completion suggestions and **Ctrl+.** for code actions on the selection or the cursor line; click an entry to apply it. Only code actions that edit the current file are offered. This integration does not provide diagnostic range highlighting or per-server configuration. Other languages, including PowerShell, are not supported by this integration.

### Remote hosts and REA

SSH profiles store metadata and a key-file path, never key contents or passwords. SSH tests use OpenSSH non-interactively; interactive connections open in an external terminal. Studio IA does not provide a remote server daemon. After confirmation, remote setup runs `npx rea-agents setup` on the host for the chosen client. Explicit HTTPS downloads save a file locally without executing it.

REA requires Node.js 22.23.4+, 24.22.1+, or 26.12.1+ according to its official documentation. Use **Settings → REA Integration** to check Node.js and start setup in the current project.

The same tab has a built-in installer that runs without a terminal: **1 · Preview** (read-only `setup --dry-run --json`), **2 · Install…** (asks for confirmation, then runs `setup --yes --json` for the chosen client), and **3 · Diagnostic** (`doctor --json`). Installing is enabled only after a preview with the same client and workflow choice, and each step shows REA's result. The bundled workflow (skill) is optional. Below it, **Analysis software** checks whether Ghidra, Hopper, IDA, JADX, or Kuna is ready for REA (`doctor --provider <tool> --json`), with installation notes and a link to each official page; Studio IA does not install them.

## Build and release

To build and test on Windows with stable Rust and the Windows MSVC target:

```powershell
rustup target add x86_64-pc-windows-msvc
cargo test --locked --target x86_64-pc-windows-msvc
cargo build --locked --release --target x86_64-pc-windows-msvc
```

The executable is `target\x86_64-pc-windows-msvc\release\studio-ia.exe`.

The in-app updater installs a verified Windows setup package or updates a portable executable after confirmation; save modified files first. Linux and macOS updates download a verified package for manual installation.

To create a Windows installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php), then run:

```powershell
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" installer\Studio-IA.iss
```

The installer is written to `dist\Studio-IA-Setup.exe`. A release tag (`v*`) publishes the Windows x64 setup installer, a standalone portable executable and ZIP, a Linux x86_64 archive, and macOS Intel x64 and Apple Silicon ARM64 archives to the [GitHub Release](https://github.com/7cf7231322/iastudio/releases). Automated tests run on Windows only; Linux and macOS builds are compiled without running tests.

## GitHub Pages

The static presentation site and guide are in `site/`; they have English and French content and use no JavaScript. In the repository's GitHub settings, choose **Settings → Pages → Build and deployment → GitHub Actions**. The Pages workflow publishes changes from `site/` pushed to `main` or `master`, and can also be started from **Actions → Deploy GitHub Pages → Run workflow**. The address is `https://<owner>.github.io/<repository>/`.

---

# Studio IA (français)

[Site et documentation](https://7cf7231322.github.io/iastudio/) · [Releases](https://github.com/7cf7231322/iastudio/releases)

Studio IA est une application de bureau native écrite en Rust avec `eframe`/`egui`, sans frontend Web embarqué. Les builds de release ciblent Windows x64, Linux x86_64 et macOS Intel et Apple Silicon. L’explorateur, l’éditeur à onglets, le chat, l’orchestrateur multi-agent, les sous-tâches et les paramètres sont natifs. Les modèles sont appelés par les CLI configurées ; aucun modèle lourd ni fournisseur n’est préinstallé.

## Architecture

- `src/main.rs` : application egui, éditeur, chat et intégration des panneaux.
- `src/theme.rs` : thèmes natifs Noir & Violet, Graphite et Bleu & Menthe.
- `src/settings.rs` : préférences enregistrées localement.
- `src/studio_builder.rs` : catalogue JSON persistant d’agents, skills, presets, workflows et commandes personnalisés.
- `src/optimizer.rs` : presets d’effort, de délai et de secours.
- `src/remote.rs` et `src/installer.rs` : connexions SSH, préparation de REA à distance et téléchargements HTTPS explicites.
- `src/rea.rs` : vérification des prérequis et configuration de REA.
- `src/supabase.rs` : configuration Supabase locale et appels REST/Auth/Storage.
- `src/engine.rs`, `src/models.rs`, `src/sessions.rs`, `src/conversation_history.rs` : orchestration, catalogues CLI, import de sessions et historique du chat.
- `src/lsp.rs` : client LSP asynchrone pour les diagnostics, la complétion et les actions de code en Rust, Python, JavaScript, TypeScript et Go.
- `assets/` : logo et lecteur local de sessions Antigravity.
- `extensions/studio-ia-vscode/` : extension Studio IA séparée pour VS Code et Cursor. Studio IA lui-même **n’héberge pas** d’extensions VS Code.
- `site/` : site vitrine et guide statiques pour GitHub Pages (HTML/CSS, sans JavaScript), en anglais et en français.
- `installer/Studio-IA.iss` : installateur Windows Inno Setup.
- `.github/workflows/` : automatisations de release et de publication Pages.

## Utilisation

1. Ouvrir un dossier de projet.
2. Dans **Connexions**, choisir ou détecter les CLI souhaitées. **Se connecter** ouvre la CLI correspondante pour la connexion manuelle. Studio IA enregistre les chemins des exécutables dans ses préférences locales.
3. Dans la barre de chat, choisir **ChatGPT**, **Gemini** ou **Claude**, puis un modèle du catalogue. Le modèle sélectionné est mémorisé par fournisseur. Les catalogues ChatGPT et Gemini proviennent des CLI configurées ; Claude Code propose les alias Opus, Sonnet et Haiku. Le catalogue Anthropic est récupéré uniquement si un identifiant d’API est disponible. La saisie d’un identifiant de modèle reste possible.
4. Envoyer avec **Entrée** ; **Maj + Entrée** insère une ligne. Le menu **+** permet d’activer des spécialistes, de joindre une session ou de régler l’intensité. Dans **Sous-tâches**, sélectionner une ligne pour lire son rapport, ses tokens ou relancer l’étape.

Les quotas Codex et Antigravity sont affichés uniquement lorsque leurs CLI les exposent. Pour Claude Code, utiliser la commande interactive `/usage`. Le secours dépend du preset sélectionné et ne s’applique qu’aux appels en lecture seule. Quand l’écriture est autorisée, l’agent travaille sur une copie temporaire (hors `.git`, `target`, `node_modules`, `.venv` et `venv`). Studio IA affiche un aperçu des fichiers texte ajoutés, modifiés ou supprimés ; le projet original ne change qu’après confirmation de **Tout appliquer**. Une vérification de concurrence refuse l’application si un fichier concerné a changé depuis l’aperçu. Les fichiers binaires modifiés sont refusés. Limites de copie : 1 Gio / 30 000 fichiers ; limite d’aperçu : 32 Mio au total et 8 Mio par fichier.

Le panneau **Historique** conserve localement les conversations de Studio IA et permet de les rouvrir ou d’exporter la conversation active en JSON ou Markdown. Une réponse de tâche reste liée à la conversation qui l’a lancée, même si une autre conversation est ouverte entre-temps. **Sessions** recherche à son ouverture les conversations locales récentes de Codex, Claude Code et Antigravity CLI, et accepte les exports JSONL, JSON, Markdown et TXT. La lecture des bases Antigravity utilise Node.js 22.13 ou supérieur via le lecteur embarqué. Une conversation jointe est utilisée comme texte de référence pour le prochain message.

Pendant une tâche, Studio IA affiche les agents et phases en cours et marque les fichiers proposés dans l’explorateur. L’éditeur permet d’examiner chaque fichier et d’appliquer ou rejeter les changements séparément, ou de traiter toute la proposition. Les fichiers non traités restent en attente ; rien n’est appliqué avant confirmation.

Les agents et skills créés dans **Paramètres → Agents & Skills** sont stockés localement et peuvent être importés/exportés en JSON. Les agents actifs peuvent être ajoutés à l’équipe d’une tâche. Leurs instructions et les skills sélectionnés sont transmis comme contexte au modèle. Les autorisations d’écriture restent contrôlées par l’option globale du chat.

**Ctrl+V** ajoute au message les images du presse-papiers. Elles sont enregistrées localement dans le dossier des pièces jointes de Studio IA ; chacune peut être retirée avant l’envoi. À l’envoi du message, les fichiers sont transmis aux CLI de modèles comme fichiers locaux (`--image` pour Codex ; un dossier autorisé et les chemins dans le prompt pour Claude Code et Antigravity), puis retirés du champ de saisie. La lecture effective d’une image dépend de la CLI et du modèle choisi.

### Supabase (expérimental)

La configuration Supabase est locale à l’application. Enregistrez `SUPABASE_URL` et `SUPABASE_ANON_KEY` dans `%LOCALAPPDATA%\Studio IA\supabase.env`; `.env.example` ne contient que des valeurs fictives. Utilisez uniquement une clé cliente publique/publishable, jamais une clé secrète de service. Ce fichier local n’est pas suivi par Git. L’authentification par e-mail et mot de passe est disponible. La synchronisation des conversations est **unidirectionnelle, de Studio IA vers Supabase** ; il ne s’agit pas d’une fusion bidirectionnelle ni d’un téléchargement des conversations cloud. Les images actuellement attachées à une conversation peuvent être téléversées manuellement. Il n’y a pas de synchronisation des projets ou fichiers, des paramètres cloud, ni de mises à jour en temps réel. L’utilisateur doit appliquer la migration fournie à son projet Supabase avant d’utiliser les fonctions cloud. Ne placez pas d’identifiants personnels, de clés secrètes ou de configuration utilisateur dans le code source et ne les partagez pas.

Les builds de release intègrent l’URL Supabase et la clé publique anon/publishable fournies par les secrets GitHub Actions `SUPABASE_URL` et `SUPABASE_ANON_KEY`; configurez-les avant de publier un tag de version. Les valeurs sont obfusquées dans l’exécutable pour éviter leur affichage en clair, mais ce n’est pas un chiffrement : toute personne ayant l’application peut retrouver une clé cliente publique. Ne fournissez jamais une clé `service_role` ni une autre clé secrète. Un fichier local `supabase.env` peut remplacer cette configuration publique intégrée.

### Fonctions des serveurs de langage

Les diagnostics, la complétion et les actions de code sont disponibles pour Rust, Python, JavaScript, TypeScript et Go. Studio IA tente de démarrer `rust-analyzer`, `pyright-langserver`, `typescript-language-server` ou `gopls` pour le fichier correspondant. Ces serveurs ne sont **pas fournis avec l’application** : installez-les et configurez-les séparément pour qu’ils soient disponibles dans `PATH`. Si un serveur est absent, l’édition reste possible. Dans l’éditeur, **Ctrl+Espace** propose la complétion et **Ctrl+.** les actions de code pour la sélection ou la ligne du curseur ; un clic sur une entrée l’applique. Seules les actions de code qui modifient le fichier courant sont proposées. L’intégration n’offre pas de surlignage des plages diagnostiquées ni de configuration propre à chaque serveur. Les autres langages, dont PowerShell, ne sont pas pris en charge.

### Hôtes distants et REA

Les profils SSH stockent les métadonnées et le chemin de clé, jamais le contenu des clés ou des mots de passe. Le test SSH utilise OpenSSH en mode non interactif ; la connexion interactive s’ouvre dans une console externe. Studio IA ne fournit pas de daemon serveur distant. Après confirmation, la préparation distante exécute `npx rea-agents setup` sur l’hôte pour le client choisi. Le téléchargement HTTPS explicite enregistre un fichier localement sans l’exécuter.

REA nécessite Node.js 22.23.4+, 24.22.1+ ou 26.12.1+ selon sa documentation officielle. Utiliser **Paramètres → Intégration Rea** pour vérifier Node.js et lancer le setup dans le projet courant.

Le même onglet propose un installateur intégré, sans terminal : **1 · Aperçu** (`setup --dry-run --json`, lecture seule), **2 · Installer…** (demande une confirmation, puis lance `setup --yes --json` pour le client choisi) et **3 · Diagnostic** (`doctor --json`). L’installation n’est activée qu’après un aperçu du même client et du même choix de workflow, et chaque étape affiche le résultat de REA. Le workflow (skill) fourni est optionnel. Plus bas, **Logiciels d’analyse** vérifie si Ghidra, Hopper, IDA, JADX ou Kuna est prêt pour REA (`doctor --provider <outil> --json`), avec des consignes d’installation et un lien vers chaque page officielle ; Studio IA ne les installe pas.

## Compilation et releases

Pour compiler et tester sous Windows avec Rust stable et la cible Windows MSVC :

```powershell
rustup target add x86_64-pc-windows-msvc
cargo test --locked --target x86_64-pc-windows-msvc
cargo build --locked --release --target x86_64-pc-windows-msvc
```

L’exécutable est `target\x86_64-pc-windows-msvc\release\studio-ia.exe`.

Le système intégré installe un setup Windows vérifié ou met à jour l’exécutable portable après confirmation ; enregistrez d’abord les fichiers modifiés. Sous Linux et macOS, le paquet vérifié est téléchargé pour une installation manuelle.

Pour générer un installateur Windows, installer [Inno Setup 6](https://jrsoftware.org/isinfo.php), puis lancer :

```powershell
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" installer\Studio-IA.iss
```

L’installateur est créé dans `dist\Studio-IA-Setup.exe`. Un tag de release (`v*`) publie l’installateur Windows x64, un exécutable autonome et son ZIP portable, une archive Linux x86_64 ainsi que des archives macOS Intel x64 et Apple Silicon ARM64 sur la [GitHub Release](https://github.com/7cf7231322/iastudio/releases). Les tests automatisés sont exécutés uniquement sous Windows ; Linux et macOS sont compilés sans exécuter les tests.

## GitHub Pages

Le site vitrine statique et son guide se trouvent dans `site/` ; ils proposent l’anglais et le français sans JavaScript. Dans les paramètres GitHub du dépôt, choisir **Settings → Pages → Build and deployment → GitHub Actions**. Le workflow Pages publie les changements de `site/` poussés sur `main` ou `master` et peut également être lancé depuis **Actions → Deploy GitHub Pages → Run workflow**. L’adresse est `https://<propriétaire>.github.io/<dépôt>/`.
