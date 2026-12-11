# Changelog

## 0.1.8

### Added

- Basic LSP diagnostics for Rust, Python, JavaScript, TypeScript, and Go when the matching language server is installed and available in `PATH`.
- LSP completion (`Ctrl+Space`) and code actions (`Ctrl+.`) in the editor; only actions that edit the current file are offered.
- Clipboard image attachments with `Ctrl+V`, local PNG storage, and the option to remove an image before sending.
- Increased the project copy limit to 1 GiB; the 30,000-file and preview limits are unchanged.
- Experimental Supabase email/password sign-up and sign-in, one-way conversation upload (manual or opt-in for new conversations), and manual upload of attached PNGs to a private Storage bucket.
- A Supabase SQL migration with initial tables, per-user RLS policies, and a private attachments bucket. Apply and verify this migration in the target Supabase project before using cloud features.
- Release builds for Windows x64, Linux x86_64, macOS Intel x64, and Apple Silicon ARM64. Windows includes a setup installer, a standalone portable executable, and a portable ZIP. Automated tests run on Windows only; Linux and macOS are built without tests.
- English-first, French-second README and website documentation.
- Updated the GitHub Wiki home page to match the current project and Supabase status.
- Windows updates can install the setup package or replace a portable executable after SHA-256 verification; Linux and macOS updates remain guided downloads.
- Release builds embed the Supabase URL and only an anon/publishable client key, obfuscated in the executable and supplied through GitHub Actions secrets.
- Windows executables and the setup installer now include the Studio IA application icon.
- Antigravity CLI responses are read in print mode using the current stream JSON result format.
- Windows icon resources are excluded from non-Windows build scripts.
- Antigravity uses a sandboxed conversational mode and an isolated project copy for read-only tasks.
- The chat composer uses a rounded layout with controls arranged like a modern AI chat input.

### Limitations

- Supabase synchronization is local-to-cloud only; cloud history is not downloaded or merged. Project files, cloud settings, and realtime updates are not integrated.
- Image upload to Supabase is manual and only covers images still attached to the composer, so upload before sending. Pasted images are passed to the model CLIs as local files (Codex `--image`, Claude Code and Antigravity through an allowed directory); this is not yet verified end to end.
- Authentication sessions remain in memory and require signing in again after restarting Studio IA.
- Open VSX and general VS Code extension hosting are not supported by the native Studio IA application.

### Vérifications requises avant publication

- Appliquer la migration Supabase et vérifier Auth, la synchro et Storage avec un compte de test.
- Exécuter le workflow GitHub de release pour confirmer les builds et les assets de chaque plateforme.

## Français

### 0.1.8

#### Ajouté

- Diagnostics LSP de base pour Rust, Python, JavaScript, TypeScript et Go si le serveur de langage correspondant est installé et accessible dans `PATH`.
- Complétion LSP (`Ctrl+Espace`) et actions de code (`Ctrl+.`) dans l’éditeur ; seules les actions qui modifient le fichier courant sont proposées.
- Pièces jointes d’images du presse-papiers avec `Ctrl+V`, stockage PNG local et possibilité de retirer une image avant l’envoi.
- Limite de copie du projet portée à 1 Gio ; le plafond de 30 000 fichiers et les limites d’aperçu restent inchangés.
- Authentification Supabase expérimentale par e-mail/mot de passe, envoi unidirectionnel des conversations (manuel ou opt-in pour les nouvelles conversations) et téléversement manuel des PNG attachés vers un bucket Storage privé.
- Migration SQL Supabase avec tables initiales, policies RLS par utilisateur et bucket privé pour les pièces jointes. Appliquer et vérifier cette migration dans le projet Supabase cible avant d’utiliser les fonctions cloud.
- Builds de release pour Windows x64, Linux x86_64, macOS Intel x64 et Apple Silicon ARM64. Windows fournit un installateur, un exécutable portable et son ZIP. Les tests automatisés s’exécutent uniquement sous Windows ; Linux et macOS sont compilés sans tests.
- README et documentation du site en anglais d’abord, puis en français.
- Page d’accueil de la Wiki GitHub mise à jour pour refléter l’état réel du projet et de Supabase.
- Mise à jour Windows avec installation du setup ou remplacement du binaire portable après vérification SHA-256 ; le téléchargement Linux/macOS reste guidé.
- Les builds de release intègrent l’URL Supabase et uniquement une clé cliente anon/publishable, obfusquées dans l’exécutable et fournies par les secrets GitHub Actions.
- L’exécutable Windows et l’installateur affichent maintenant l’icône de Studio IA.
- Les réponses d’Antigravity CLI utilisent le mode print et son format JSON en flux actuel.
- Les ressources d’icône Windows sont exclues des scripts de compilation hors Windows.
- Antigravity utilise un mode conversationnel sandboxé et une copie isolée du projet pour les tâches en lecture seule.
- Le champ de chat adopte une disposition arrondie avec les commandes inspirées des interfaces de chat IA modernes.

#### Limites

- La synchronisation Supabase va uniquement du local vers le cloud ; l’historique distant n’est ni téléchargé ni fusionné. Les fichiers de projet, réglages cloud et mises à jour en temps réel ne sont pas intégrés.
- Le téléversement d’image vers Supabase est manuel et ne concerne que les images encore jointes au champ de saisie : téléverse avant d’envoyer. Les images collées sont transmises aux CLIs de modèles comme fichiers locaux (`--image` pour Codex, dossier autorisé pour Claude Code et Antigravity) ; non encore vérifié de bout en bout.
- La session d’authentification reste en mémoire ; il faut se reconnecter après le redémarrage de Studio IA.
- Open VSX et l’hébergement général d’extensions VS Code ne sont pas pris en charge par l’application native Studio IA.

#### À vérifier avant publication

- Appliquer la migration Supabase et vérifier Auth, la synchronisation et Storage avec un compte de test.
- Exécuter le workflow GitHub de release afin de confirmer les builds et les fichiers de chaque plateforme.
