# Studio IA — handoff du 9 décembre 2026

## État de la release

- `v0.1.2` est publiée; workflow GitHub `48288307157` réussi avec l’exécutable et l’installateur Windows.
- Le workflow de release est préparé pour Windows x64, Linux x86_64, macOS Intel et Apple Silicon. Les tests automatisés restent Windows seulement; Linux/macOS sont compilés sans tests. Les nouveaux builds ne sont pas encore exécutés.
- `CHANGELOG.md`, README bilingue anglais puis français et pages site bilingues sont modifiés. La page d’accueil du [Wiki](https://github.com/7cf7231322/iastudio/wiki) a été publiée et le brouillon local est conservé dans `C:\Users\perso\Documents\Codex\2026-12-08\sa\work\iastudio-wiki-draft\Home.md`.

## Application

- LSP intégré pour les diagnostics de base Rust, Python, JavaScript, TypeScript et Go; les serveurs doivent être installés séparément. Complétion visible et actions de code à terminer.
- La limite de copie temporaire d’un projet est maintenant de 1 Gio / 30 000 fichiers. La limite d’aperçu reste de 32 Mio au total et 8 Mio par fichier.
- `Ctrl+V` ajoute une image PNG au chat sous le jeton `#attachment:Pasted Image-<horodatage>.png`. Elle reste locale et n’est pas transmise au modèle pour analyse.
- Paramètres → Supabase propose l’inscription/connexion e-mail, la synchronisation unidirectionnelle des conversations vers Supabase (historique manuel ou nouveaux messages en opt-in) et le téléversement manuel des images actuellement attachées.
- La session Supabase reste en mémoire. Aucun téléchargement/fusion bidirectionnel, sync de projets/fichiers, réglages cloud ou temps réel n’est implémenté.

## Supabase

- L’URL `https://eypjtiivndnpxzgevkrb.supabase.co` et la clé `sb_publishable_...` sont configurées hors dépôt dans `%LOCALAPPDATA%\Studio IA\supabase.env`.
- La migration [20261209140100_studio_ia.sql](supabase/migrations/20261209140100_studio_ia.sql) doit encore être appliquée dans SQL Editor avant d’utiliser Auth, la synchro ou Storage. Il reste à valider ces appels contre le projet réel.
- Révoquer les jetons personnels `sbp_...` et la clé serveur `sb_secret_...` collés précédemment dans le chat. Seule la clé publishable est configurée localement; aucune valeur de clé ne doit être commitée.

## À reprendre

- Appliquer puis vérifier la migration SQL Supabase; tester l’inscription, la connexion, la synchronisation d’une conversation de test et l’upload d’une image non sensible.
- Implémenter le téléchargement/fusion cloud, la synchronisation des projets/fichiers et réglages, et Realtime seulement avec un modèle de conflit et une politique de confidentialité définis.
- Tester que les images peuvent être fournies aux modèles, et non seulement conservées localement ou dans Storage.
- Vérifier les builds GitHub multi-plateformes; publier le Changelog et le contenu du Wiki une fois les changements vérifiés.
- Open VSX et l’hébergement général d’extensions VS Code restent non implémentés. Studio IA est une application native sans hôte d’extensions; le runtime devra être décidé séparément.

## Validation locale

- La dernière validation rapportée avant le changement de limite : `cargo fmt --all -- --check` réussi et `cargo test --locked --target x86_64-pc-windows-gnullvm` avec 40 réussis, 3 ignorés, 0 échec.
- Le test de frontière 1 Gio a été ajouté, mais n’a pas encore été exécuté dans cet environnement car `cargo` n’y est pas disponible. La CI release exécute les tests Windows MSVC.
