use crate::engine::Provider;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentProfile {
    pub name: String,
    pub role: String,
    pub instructions: String,
    pub provider: Provider,
    pub model: String,
    pub effort: u8,
    pub skills: Vec<String>,
    pub active: bool,
    pub allow_tools: bool,
    pub allow_write: bool,
}

impl Default for AgentProfile {
    fn default() -> Self {
        Self {
            name: "Nouvel agent".into(),
            role: String::new(),
            instructions: String::new(),
            provider: Provider::Codex,
            model: String::new(),
            effort: 1,
            skills: Vec::new(),
            active: true,
            allow_tools: false,
            allow_write: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SkillProfile {
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub active: bool,
}

impl Default for SkillProfile {
    fn default() -> Self {
        Self {
            name: "Nouvelle skill".into(),
            description: String::new(),
            instructions: String::new(),
            active: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomPreset {
    pub name: String,
    pub effort: u8,
    pub timeout_secs: u64,
    pub fallback: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Workflow {
    pub name: String,
    pub description: String,
    pub agent_names: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomCommand {
    pub name: String,
    pub prompt: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Catalog {
    pub agents: Vec<AgentProfile>,
    pub skills: Vec<SkillProfile>,
    pub presets: Vec<CustomPreset>,
    pub workflows: Vec<Workflow>,
    pub commands: Vec<CustomCommand>,
    pub project_instructions: String,
}

pub fn path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("Studio IA").join("catalog.json"))
}

pub fn load() -> Result<Catalog, String> {
    let Some(path) = path() else {
        return Ok(Catalog::default());
    };
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("Catalogue Studio IA illisible : {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Catalog::default()),
        Err(error) => Err(format!("Catalogue Studio IA inaccessible : {error}")),
    }
}

pub fn save(catalog: &Catalog) -> Result<(), String> {
    let path = path().ok_or("LOCALAPPDATA est indisponible.")?;
    let parent = path.parent().ok_or("Dossier du catalogue introuvable.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    serde_json::to_writer_pretty(&mut temporary, catalog).map_err(|error| error.to_string())?;
    temporary
        .persist(&path)
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub fn merge(target: &mut Catalog, imported: Catalog) {
    for agent in imported.agents {
        if let Some(existing) = target.agents.iter_mut().find(|row| row.name == agent.name) {
            *existing = agent;
        } else {
            target.agents.push(agent);
        }
    }
    for skill in imported.skills {
        if let Some(existing) = target.skills.iter_mut().find(|row| row.name == skill.name) {
            *existing = skill;
        } else {
            target.skills.push(skill);
        }
    }
    target.presets.extend(imported.presets);
    target.workflows.extend(imported.workflows);
    target.commands.extend(imported.commands);
    if !imported.project_instructions.is_empty() {
        target.project_instructions = imported.project_instructions;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_roundtrips_and_merges_named_agents_and_skills() {
        let mut current = Catalog::default();
        current.agents.push(AgentProfile {
            name: "Reviewer".into(),
            ..AgentProfile::default()
        });
        let encoded = serde_json::to_vec(&current).unwrap();
        let restored: Catalog = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(restored.agents[0].name, "Reviewer");

        merge(
            &mut current,
            Catalog {
                agents: vec![AgentProfile {
                    name: "Reviewer".into(),
                    role: "Review".into(),
                    ..AgentProfile::default()
                }],
                ..Catalog::default()
            },
        );
        assert_eq!(current.agents.len(), 1);
        assert_eq!(current.agents[0].role, "Review");
    }
}
