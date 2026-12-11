# Studio IA — handoff (mis à jour le 11 décembre 2026)

## Release

- Version courante : **0.1.8**, commit `abda233`, tag `v0.1.8` poussé. La CI de `main` est verte sur ce commit (Windows MSVC avec fmt et tests, Linux, macOS Intel, macOS Apple Silicon). Le run du tag publie la release ; vérifier qu’elle contient l’installateur Windows, l’exécutable portable, le ZIP portable, l’archive Linux et les deux ZIP macOS.
- Le problème Linux du handoff précédent (`rfd` sans backend) est **résolu** : `rfd` est en `gtk3` sous Linux (`Cargo.toml`) et le job installe `libgtk-3-dev`.
- Les tests automatisés ne tournent que sur Windows en CI ; Linux et macOS sont seulement compilés.

## Application

- **LSP** (`src/lsp.rs`, `src/code_editor.rs`, `src/main.rs`) : diagnostics, complétion (`Ctrl+Espace`) et actions de code (`Ctrl+.`) pour Rust, Python, JavaScript, TypeScript et Go. Les serveurs doivent être installés séparément. Seules les actions qui modifient le fichier courant sont proposées (pas de commande ni de résolution différée). Les URI de serveur sont comparées via `lsp::normalize_uri` (rust-analyzer écrit `file:///c%3A/…`).
- **Images collées** (`Ctrl+V`) : PNG enregistré localement, jeton `#attachment:…` dans le message. À l’envoi, les fichiers sont transmis aux CLIs (`--image=` pour Codex ; `--add-dir=` et chemins dans le prompt pour Claude Code et Antigravity) puis retirés du champ de saisie. **Jamais vérifié avec un vrai modèle** : Claude Code n’était pas connecté et Codex n’était pas installé sur la machine de développement.
- Limite de copie temporaire d’un projet : 1 Gio / 30 000 fichiers ; aperçu : 32 Mio au total, 8 Mio par fichier.
- Supabase : inscription/connexion e-mail, envoi manuel ou automatique des conversations (sens local vers cloud uniquement), téléversement manuel des images encore jointes. **Le propriétaire a décidé de ne pas utiliser le cloud** : la migration `supabase/migrations/20261209140100_studio_ia.sql` n’a pas été appliquée et la synchro bidirectionnelle a été écartée. Ne pas la reprendre sans nouvelle demande.
- Open VSX et l’hébergement d’extensions VS Code restent non implémentés.

## Construire et tester sur cette machine

Le MSVC n’est pas installé (l’installation des Build Tools échoue sur `Certificate is invalid: vs_installer.opc`, erreur 5008). Utiliser la toolchain `gnullvm`, installée globalement, avec llvm-mingw dans le PATH utilisateur (`work\rust-tools\llvm-mingw-20261202-ucrt-x86_64\bin`) :

```powershell
$env:CARGO_TARGET_DIR = "C:\Users\perso\Documents\Codex\2026-12-08\sa\work\rust-build-llvm"
cargo +stable-x86_64-pc-windows-gnullvm fmt --all -- --check
cargo +stable-x86_64-pc-windows-gnullvm test --locked
```

Résultat attendu : 55 réussis, 3 ignorés. Dans Git Bash, le `link` de coreutils masque celui de MSVC : lancer ces commandes depuis PowerShell.

## À reprendre

- Essayer à la main la complétion et les actions de code avec rust-analyzer, puis une image collée envoyée à un modèle connecté (Claude Code, Antigravity, Codex).
- Réparer l’installation des Build Tools Visual Studio (certificat, horloge, antivirus ou proxy) pour compiler comme la CI.
- Deux warnings du compilateur dans `src/lsp.rs` : champ `language_id` de `DocumentState` jamais lu, méthode `LspClient::shutdown` jamais appelée.
- `src/main.rs` dépasse 5 000 lignes et mérite un découpage.
- Révoquer les jetons personnels et la clé serveur Supabase qui avaient été collés dans une ancienne conversation. Seule la clé publique est configurée localement (`%LOCALAPPDATA%\Studio IA\supabase.env`) ; aucune valeur de clé ne doit être commitée.
