use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Message {
    pub label: String,
    pub text: String,
    pub user: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub messages: Vec<Message>,
    pub updated_at: u64,
}

impl Conversation {
    pub fn new() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let timestamp = now();
        let sequence = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let unique_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            id: format!("{unique_time:032x}-{sequence:08x}"),
            title: "Nouvelle conversation".into(),
            messages: Vec::new(),
            updated_at: timestamp,
        }
    }

    pub fn push(&mut self, message: Message) {
        if self.messages.is_empty() && message.user {
            self.title = message
                .text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(72)
                .collect();
            if self.title.trim().is_empty() {
                self.title = "Nouvelle conversation".into();
            }
        }
        self.messages.push(message);
        self.updated_at = now();
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("Studio IA").join("conversations.json"))
}

pub fn load() -> Result<Vec<Conversation>, String> {
    let Some(path) = path() else {
        return Ok(Vec::new());
    };
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("Historique des conversations illisible : {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!(
            "Historique des conversations inaccessible : {error}"
        )),
    }
}

pub fn save(conversations: &[Conversation]) -> Result<(), String> {
    let path = path().ok_or("LOCALAPPDATA est indisponible.")?;
    let parent = path.parent().ok_or("Dossier d’historique introuvable.")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    serde_json::to_writer_pretty(&mut temporary, conversations)
        .map_err(|error| error.to_string())?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    temporary.persist(path).map_err(|error| error.to_string())?;
    Ok(())
}

pub fn export_json(conversation: &Conversation) -> Result<String, String> {
    serde_json::to_string_pretty(conversation).map_err(|error| error.to_string())
}

pub fn export_markdown(conversation: &Conversation) -> String {
    let mut output = format!("# {}\n\n", conversation.title);
    for message in &conversation.messages {
        output.push_str(&format!("## {}\n\n{}\n\n", message.label, message.text));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_round_trips_as_json_and_markdown() {
        let mut conversation = Conversation::new();
        conversation.push(Message {
            label: "Vous".into(),
            text: "Réparer le projet".into(),
            user: true,
        });
        conversation.push(Message {
            label: "Studio IA".into(),
            text: "C’est fait.".into(),
            user: false,
        });

        let json = export_json(&conversation).unwrap();
        let restored: Conversation = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.id, conversation.id);
        assert_eq!(restored.title, "Réparer le projet");
        assert_eq!(restored.messages.len(), 2);

        let markdown = export_markdown(&restored);
        assert!(markdown.contains("# Réparer le projet"));
        assert!(markdown.contains("## Studio IA\n\nC’est fait."));
    }
}
