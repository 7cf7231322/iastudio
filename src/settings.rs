use crate::{optimizer::Preset, remote::Host, theme::Theme};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub preset: Preset,
    pub custom_preset: Option<String>,
    pub hosts: Vec<Host>,
    pub selected_host: usize,
    pub rea_client: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            preset: Preset::default(),
            custom_preset: None,
            hosts: Vec::new(),
            selected_host: 0,
            rea_client: "codex".into(),
        }
    }
}

pub fn path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("Studio IA").join("settings.json"))
}

pub fn load() -> Result<Settings, String> {
    let Some(path) = path() else {
        return Ok(Settings::default());
    };
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("Paramètres Studio IA illisibles : {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(format!("Paramètres Studio IA inaccessibles : {error}")),
    }
}

pub fn save(settings: &Settings) -> Result<(), String> {
    let path = path().ok_or("LOCALAPPDATA est indisponible.")?;
    let parent = path.parent().ok_or("Dossier des paramètres introuvable.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    serde_json::to_writer_pretty(&mut temporary, settings).map_err(|error| error.to_string())?;
    temporary
        .persist(&path)
        .map_err(|error| error.to_string())?;
    Ok(())
}
