use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};
use tempfile::TempDir;

const MAX_PROJECT_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_PROJECT_FILES: usize = 30_000;
const MAX_CHANGED_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PROPOSAL_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FileChange {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl FileChange {
    pub fn operation(&self) -> &'static str {
        match (&self.before, &self.after) {
            (None, Some(_)) => "Nouveau",
            (Some(_), None) => "Suppression",
            (Some(_), Some(_)) => "Modification",
            (None, None) => "Inchangé",
        }
    }

    pub fn diff(&self) -> String {
        let before = self.before.as_deref().unwrap_or("");
        let after = self.after.as_deref().unwrap_or("");
        let old: Vec<_> = before.split_inclusive('\n').collect();
        let new: Vec<_> = after.split_inclusive('\n').collect();
        let mut prefix = 0;
        while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
            prefix += 1;
        }
        let mut suffix = 0;
        while suffix < old.len().saturating_sub(prefix)
            && suffix < new.len().saturating_sub(prefix)
            && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
        {
            suffix += 1;
        }
        let start = prefix.saturating_sub(3);
        let old_end = old.len().saturating_sub(suffix.saturating_sub(3));
        let new_end = new.len().saturating_sub(suffix.saturating_sub(3));
        let mut output = format!(
            "--- a/{}\n+++ b/{}\n",
            self.path.display(),
            self.path.display()
        );
        output.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            start + 1,
            old_end.saturating_sub(start),
            start + 1,
            new_end.saturating_sub(start)
        ));
        let mut lines = 0;
        let mut truncated = false;
        let mut append = |prefix: char, line: &str| {
            lines += 1;
            if lines <= 500 {
                output.push(prefix);
                output.push_str(line);
                if !line.ends_with('\n') {
                    output.push('\n');
                }
            } else {
                truncated = true;
            }
        };
        for line in old.iter().take(start) {
            append(' ', line);
        }
        for line in old.iter().take(old_end).skip(prefix) {
            append('-', line);
        }
        for line in new.iter().take(new_end).skip(prefix) {
            append('+', line);
        }
        for line in old.iter().skip(old_end) {
            append(' ', line);
        }
        drop(append);
        if truncated {
            output.push_str(
                "\n… aperçu tronqué à 500 lignes; l’application conserve le fichier complet.\n",
            );
        }
        output
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProjectProposal {
    pub root: PathBuf,
    pub changes: Vec<FileChange>,
    #[serde(default)]
    pub origin: Option<ProposalOrigin>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProposalOrigin {
    pub agent: String,
    pub phase: String,
}

pub struct Workspace {
    _temporary: TempDir,
    root: PathBuf,
    baseline: PathBuf,
    candidate: PathBuf,
}

impl Workspace {
    pub fn create(project: &Path) -> Result<Self, String> {
        let root = fs::canonicalize(project)
            .map_err(|error| format!("Dossier du projet inaccessible : {error}"))?;
        if !root.is_dir() {
            return Err("Le projet doit être un dossier.".into());
        }
        let temporary = tempfile::Builder::new()
            .prefix("studio-ia-diff-")
            .tempdir()
            .map_err(|error| format!("Espace temporaire indisponible : {error}"))?;
        let baseline = temporary.path().join("baseline");
        let candidate = temporary.path().join("candidate");
        let mut limits = CopyLimits::default();
        copy_tree(&root, &baseline, &mut limits)?;
        copy_tree(&baseline, &candidate, &mut CopyLimits::default())?;
        Ok(Self {
            _temporary: temporary,
            root,
            baseline,
            candidate,
        })
    }

    pub fn candidate(&self) -> &Path {
        &self.candidate
    }

    pub fn proposal(&self) -> Result<ProjectProposal, String> {
        let before = collect_files(&self.baseline)?;
        let after = collect_files(&self.candidate)?;
        let paths: BTreeSet<_> = before.union(&after).cloned().collect();
        let mut changes = Vec::new();
        let mut proposal_bytes = 0u64;
        for relative in paths {
            let old = read_optional(&self.baseline.join(&relative))?;
            let new = read_optional(&self.candidate.join(&relative))?;
            if old == new {
                continue;
            }
            if !safe_relative(&relative) {
                return Err("Une modification vise un chemin non autorisé.".into());
            }
            for content in [&old, &new].into_iter().flatten() {
                let length = content.len() as u64;
                if length > MAX_CHANGED_FILE_BYTES {
                    return Err(format!(
                        "Le fichier {} dépasse la limite de 8 Mio pour l’aperçu.",
                        relative.display()
                    ));
                }
                proposal_bytes = proposal_bytes.saturating_add(length);
            }
            if proposal_bytes > MAX_PROPOSAL_BYTES {
                return Err("Les modifications dépassent la limite d’aperçu de 32 Mio.".into());
            }
            let before = old
                .map(|bytes| String::from_utf8(bytes).map_err(|_| {
                    format!(
                        "Le fichier {} contient des données binaires modifiées; aucune modification n’a été appliquée.",
                        relative.display()
                    )
                }))
                .transpose()?;
            let after = new
                .map(|bytes| String::from_utf8(bytes).map_err(|_| {
                    format!(
                        "Le fichier {} contient des données binaires modifiées; aucune modification n’a été appliquée.",
                        relative.display()
                    )
                }))
                .transpose()?;
            if before.as_deref().is_some_and(|text| text.contains('\0'))
                || after.as_deref().is_some_and(|text| text.contains('\0'))
            {
                return Err(format!(
                    "Le fichier {} contient des données binaires modifiées; aucune modification n’a été appliquée.",
                    relative.display()
                ));
            }
            changes.push(FileChange {
                path: relative,
                before,
                after,
            });
        }
        Ok(ProjectProposal {
            root: self.root.clone(),
            changes,
            origin: None,
        })
    }
}

#[derive(Default)]
struct CopyLimits {
    files: usize,
    bytes: u64,
}

fn skipped_dir(name: &std::ffi::OsStr) -> bool {
    [".git", "target", "node_modules", ".venv", "venv"]
        .iter()
        .any(|excluded| name == *excluded)
}

fn copy_tree(source: &Path, destination: &Path, limits: &mut CopyLimits) -> Result<(), String> {
    fs::create_dir_all(destination).map_err(|error| error.to_string())?;
    for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if skipped_dir(&name) {
            continue;
        }
        let metadata = fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        let target = destination.join(&name);
        if metadata.is_dir() {
            copy_tree(&entry.path(), &target, limits)?;
        } else if metadata.is_file() {
            limits.files += 1;
            limits.bytes = limits.bytes.saturating_add(metadata.len());
            if limits.files > MAX_PROJECT_FILES || limits.bytes > MAX_PROJECT_BYTES {
                return Err("Le projet dépasse les limites de copie pour l’aperçu (30 000 fichiers / 1 Gio).".into());
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            fs::copy(entry.path(), target).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn collect_files(root: &Path) -> Result<HashSet<PathBuf>, String> {
    let mut files = HashSet::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative_dir) = pending.pop() {
        let dir = root.join(&relative_dir);
        for entry in fs::read_dir(&dir).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry.file_name();
            if skipped_dir(&name) {
                continue;
            }
            let relative = relative_dir.join(&name);
            let metadata = fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                pending.push(relative);
            } else if metadata.is_file() {
                files.insert(relative);
            }
        }
    }
    Ok(files)
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Impossible de lire {} : {error}", path.display())),
    }
}

fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn checked_target(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    if !safe_relative(relative) {
        return Err("Chemin de modification invalide.".into());
    }
    let root = fs::canonicalize(root).map_err(|error| error.to_string())?;
    let target = root.join(relative);
    let mut current = root.clone();
    let components: Vec<_> = relative.components().collect();
    for component in components.iter().take(components.len().saturating_sub(1)) {
        let Component::Normal(name) = component else {
            return Err("Chemin de modification invalide.".into());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(format!(
                    "Le chemin {} n’est plus un dossier sûr.",
                    current.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    if let Ok(metadata) = fs::symlink_metadata(&target)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(format!(
            "La cible {} n’est pas un fichier ordinaire.",
            target.display()
        ));
    }
    Ok(target)
}

fn atomic_write(path: &Path, text: &str) -> Result<(), String> {
    let parent = path.parent().ok_or("Dossier parent introuvable.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    temporary
        .write_all(text.as_bytes())
        .map_err(|error| error.to_string())?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    temporary.persist(path).map_err(|error| error.to_string())?;
    Ok(())
}

fn restore(proposal: &ProjectProposal, change: &FileChange) -> Result<(), String> {
    let path = checked_target(&proposal.root, &change.path)?;
    match &change.before {
        Some(contents) => atomic_write(&path, contents),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        },
    }
}

impl ProjectProposal {
    pub fn apply(&self) -> Result<(), String> {
        self.apply_changes(&(0..self.changes.len()).collect::<Vec<_>>())
    }

    pub fn apply_changes(&self, selected: &[usize]) -> Result<(), String> {
        if selected.is_empty() {
            return Err("Il n’y a aucune modification à appliquer.".into());
        }
        let mut unique = BTreeSet::new();
        if selected
            .iter()
            .any(|index| *index >= self.changes.len() || !unique.insert(*index))
        {
            return Err("La sélection des fichiers à appliquer est invalide.".into());
        }
        let mut targets = Vec::with_capacity(selected.len());
        for index in selected {
            let change = &self.changes[*index];
            let target = checked_target(&self.root, &change.path)?;
            let current = read_optional(&target)?
                .map(String::from_utf8)
                .transpose()
                .map_err(|_| {
                    format!(
                        "Le fichier {} n’est plus du texte UTF-8.",
                        change.path.display()
                    )
                })?;
            if current != change.before {
                return Err(format!(
                    "{} a changé depuis la création de l’aperçu. Recommence la tâche avant d’appliquer.",
                    change.path.display()
                ));
            }
            targets.push(target);
        }
        let mut applied: Vec<usize> = Vec::new();
        for (index, target) in selected.iter().copied().zip(targets) {
            let change = &self.changes[index];
            let result = match &change.after {
                Some(contents) => atomic_write(&target, contents),
                None => fs::remove_file(&target).map_err(|error| error.to_string()),
            };
            if let Err(error) = result {
                let rollback_errors = applied
                    .iter()
                    .filter_map(|index| {
                        restore(self, &self.changes[*index]).err().map(|rollback| {
                            format!("{}: {rollback}", self.changes[*index].path.display())
                        })
                    })
                    .collect::<Vec<_>>();
                return if rollback_errors.is_empty() {
                    Err(format!(
                        "Application interrompue : {error}. Les fichiers déjà traités ont été restaurés."
                    ))
                } else {
                    Err(format!(
                        "Application interrompue : {error}. Échec de restauration : {}",
                        rollback_errors.join("; ")
                    ))
                };
            }
            applied.push(index);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposals_without_origin_remain_loadable() {
        let proposal: ProjectProposal =
            serde_json::from_str(r#"{"root":"project","changes":[]}"#).unwrap();
        assert!(proposal.origin.is_none());
    }

    #[test]
    fn agent_changes_stay_in_the_temporary_copy_until_confirmation() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("hello.rs"), "fn main() {}\n").unwrap();
        let workspace = Workspace::create(project.path()).unwrap();
        fs::write(
            workspace.candidate().join("hello.rs"),
            "fn main() { println!(\"hi\"); }\n",
        )
        .unwrap();
        fs::write(workspace.candidate().join("new.rs"), "pub fn added() {}\n").unwrap();

        let proposal = workspace.proposal().unwrap();
        assert_eq!(
            fs::read_to_string(project.path().join("hello.rs")).unwrap(),
            "fn main() {}\n"
        );
        assert_eq!(proposal.changes.len(), 2);
        assert!(
            proposal
                .changes
                .iter()
                .any(|change| change.path == Path::new("new.rs"))
        );
        proposal.apply().unwrap();
        assert!(project.path().join("new.rs").is_file());
        assert!(
            fs::read_to_string(project.path().join("hello.rs"))
                .unwrap()
                .contains("println!")
        );
    }

    #[test]
    fn refuses_to_overwrite_a_file_changed_after_preview() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("hello.txt"), "before").unwrap();
        let workspace = Workspace::create(project.path()).unwrap();
        fs::write(workspace.candidate().join("hello.txt"), "proposed").unwrap();
        let proposal = workspace.proposal().unwrap();
        fs::write(project.path().join("hello.txt"), "user edit").unwrap();
        assert!(proposal.apply().is_err());
        assert_eq!(
            fs::read_to_string(project.path().join("hello.txt")).unwrap(),
            "user edit"
        );
    }

    #[test]
    fn applies_only_the_selected_file_and_leaves_other_changes_pending() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("a.txt"), "old a").unwrap();
        fs::write(project.path().join("b.txt"), "old b").unwrap();
        let workspace = Workspace::create(project.path()).unwrap();
        fs::write(workspace.candidate().join("a.txt"), "new a").unwrap();
        fs::write(workspace.candidate().join("b.txt"), "new b").unwrap();
        let proposal = workspace.proposal().unwrap();
        let selected = proposal
            .changes
            .iter()
            .position(|change| change.path == Path::new("a.txt"))
            .unwrap();
        proposal.apply_changes(&[selected]).unwrap();

        assert_eq!(
            fs::read_to_string(project.path().join("a.txt")).unwrap(),
            "new a"
        );
        assert_eq!(
            fs::read_to_string(project.path().join("b.txt")).unwrap(),
            "old b"
        );
    }

    #[test]
    fn rejects_binary_changes_instead_of_applying_them() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("image.bin"), [0, 1, 2]).unwrap();
        let workspace = Workspace::create(project.path()).unwrap();
        fs::write(workspace.candidate().join("image.bin"), [0, 1, 3]).unwrap();
        assert!(
            workspace
                .proposal()
                .unwrap_err()
                .contains("données binaires")
        );
        assert_eq!(
            fs::read(project.path().join("image.bin")).unwrap(),
            [0, 1, 2]
        );
    }

    #[test]
    fn previews_deletions_without_removing_the_original_file() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("remove.txt"), "keep until approved").unwrap();
        let workspace = Workspace::create(project.path()).unwrap();
        fs::remove_file(workspace.candidate().join("remove.txt")).unwrap();
        let proposal = workspace.proposal().unwrap();
        assert_eq!(proposal.changes[0].operation(), "Suppression");
        assert!(project.path().join("remove.txt").exists());
        proposal.apply().unwrap();
        assert!(!project.path().join("remove.txt").exists());
    }

    #[test]
    fn project_copy_accepts_one_gibibyte_and_rejects_more() {
        let source = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        fs::write(source.path().join("one-byte.txt"), b"x").unwrap();

        let mut limits = CopyLimits {
            files: 0,
            bytes: MAX_PROJECT_BYTES - 1,
        };
        copy_tree(source.path(), destination.path(), &mut limits).unwrap();
        assert_eq!(limits.bytes, MAX_PROJECT_BYTES);

        let second_destination = tempfile::tempdir().unwrap();
        assert!(
            copy_tree(source.path(), second_destination.path(), &mut limits)
                .unwrap_err()
                .contains("1 Gio")
        );
    }
}
