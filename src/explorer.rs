use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn outline(path: &Path, text: &str) -> Vec<(usize, String)> {
    let ext = path.extension().and_then(|value| value.to_str());
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let line = line.trim();
            let symbol = match ext {
                Some("rs") => {
                    let signature = line
                        .strip_prefix("pub ")
                        .or_else(|| {
                            line.strip_prefix("pub(").and_then(|line| {
                                line.split_once(')').map(|(_, rest)| rest.trim_start())
                            })
                        })
                        .unwrap_or(line);
                    let signature = signature.strip_prefix("async ").unwrap_or(signature);
                    [
                        "fn ", "struct ", "enum ", "trait ", "impl ", "mod ", "type ", "const ",
                    ]
                    .iter()
                    .any(|prefix| signature.starts_with(prefix))
                }
                Some("md" | "markdown") => line.trim_start_matches('#').starts_with(' '),
                _ => false,
            };
            symbol.then(|| {
                (
                    index + 1,
                    line.trim_end_matches('{').trim().chars().take(78).collect(),
                )
            })
        })
        .take(180)
        .collect()
}

pub fn rust_dependencies(root: &Path, active: Option<&Path>) -> Vec<String> {
    let manifest = active
        .and_then(|path| {
            path.ancestors()
                .skip(1)
                .take_while(|path| path.starts_with(root))
                .map(|dir| dir.join("Cargo.toml"))
                .find(|path| path.is_file())
        })
        .unwrap_or_else(|| root.join("Cargo.toml"));
    if fs::metadata(&manifest).map_or(true, |meta| meta.len() > 256 * 1024) {
        return Vec::new();
    }
    let Ok(source) = fs::read_to_string(manifest) else {
        return Vec::new();
    };
    let mut group = false;
    let mut names = std::collections::BTreeSet::new();
    for line in source.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            let section = line.trim_matches(['[', ']']);
            group = section.rsplit('.').next().is_some_and(|s| {
                matches!(
                    s,
                    "dependencies" | "dev-dependencies" | "build-dependencies"
                )
            });
        } else if group
            && !line.starts_with('#')
            && let Some((name, _)) = line.split_once('=')
        {
            let name = name.trim().trim_matches(['"', '\'']);
            if !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                names.insert(name.to_owned());
            }
        }
    }
    names.into_iter().collect()
}

pub fn create_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|ch| ch.is_control() || "<>:;\"/\\|?*".contains(ch))
        || name.ends_with('.')
    {
        return Err("Indique un seul nom de dossier valide.".into());
    }
    let path = parent.join(name);
    fs::create_dir(&path).map_err(|error| error.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tree_actions_do_not_replace_existing_folders() {
        let root = tempfile::tempdir().unwrap();
        assert!(create_folder(root.path(), "../ailleurs").is_err());
        assert!(create_folder(root.path(), "notes").unwrap().is_dir());
        assert!(create_folder(root.path(), "notes").is_err());
    }
    #[test]
    fn outline_and_dependencies_find_project_items() {
        let lines = outline(
            Path::new("main.rs"),
            "// commentaire\npub(crate) async fn charger() {\nstruct Dossier {}",
        );
        assert_eq!(lines[0].0, 2);
        assert_eq!(lines[1].0, 3);
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("Cargo.toml"), "[package]\nname = 'studio'\n[dependencies]\nserde = '1'\n[dev-dependencies]\ntempfile = '3'").unwrap();
        assert_eq!(rust_dependencies(root.path(), None), ["serde", "tempfile"]);
    }
}
