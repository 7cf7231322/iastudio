use crate::{engine::Run, project_diff::ProjectProposal};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Pending,
    Running,
    Paused,
    Cancelled,
    Done,
    Failed,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "En attente",
            Self::Running => "En cours",
            Self::Paused => "En pause",
            Self::Cancelled => "Annulée",
            Self::Done => "Terminée",
            Self::Failed => "Échec",
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Item {
    pub run: Run,
    pub state: State,
    pub proposal: Option<ProjectProposal>,
    #[serde(default)]
    pub conversation_id: String,
}

fn path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("Studio IA").join("tasks.json"))
}

pub fn load() -> Result<Vec<Item>, String> {
    let Some(path) = path() else {
        return Ok(Vec::new());
    };
    match fs::read(path) {
        Ok(bytes) => {
            let mut rows: Vec<Item> =
                serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            for item in &mut rows {
                if matches!(item.state, State::Running | State::Pending) {
                    item.state = State::Paused;
                }
            }
            Ok(rows)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.to_string()),
    }
}

pub fn save(rows: &[Item]) -> Result<(), String> {
    let path = path().ok_or("LOCALAPPDATA indisponible.")?;
    let parent = path.parent().ok_or("Dossier des tâches absent.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    serde_json::to_writer(&mut temporary, rows).map_err(|error| error.to_string())?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    temporary.persist(path).map_err(|error| error.to_string())?;
    Ok(())
}
