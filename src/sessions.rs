use crate::engine::hidden_command;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
};

pub struct Session {
    pub title: String,
    pub transcript: String,
    pub attached: bool,
    pub source: PathBuf,
}

fn message(event: &Value) -> Option<String> {
    let node = match event["type"].as_str() {
        Some("response_item") if event["payload"]["type"] == "message" => &event["payload"],
        Some("response_item") => return None,
        Some("item.completed") if event["item"]["type"] == "agent_message" => {
            return event["item"]["text"]
                .as_str()
                .map(|text| format!("Assistant\n{text}"));
        }
        Some("item.completed") => return None,
        Some("assistant" | "user") => event.get("message").unwrap_or(event),
        _ => event,
    };
    if node["metadata"]["is_visually_hidden_from_conversation"] == true
        || event["isSidechain"] == true
        || event["isMeta"] == true
    {
        return None;
    }
    let role = node["role"]
        .as_str()
        .or(node["author"]["role"].as_str())
        .or(node["sender"].as_str())
        .or(event["type"].as_str());
    let role = match role {
        Some("user" | "human") => "Utilisateur",
        Some("assistant" | "gemini" | "model") => "Assistant",
        _ => return None,
    };
    let value = node
        .get("content")
        .or(node.get("parts"))
        .or(node.get("text"))?;
    let parts = value.get("parts").unwrap_or(value);
    let text = if let Some(text) = parts.as_str() {
        text.to_owned()
    } else {
        parts
            .as_array()?
            .iter()
            .filter_map(|part| {
                part.as_str().or_else(|| {
                    if part["type"]
                        .as_str()
                        .is_none_or(|kind| matches!(kind, "text" | "input_text" | "output_text"))
                    {
                        part["text"].as_str()
                    } else {
                        None
                    }
                })
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    (!text.trim().is_empty()).then(|| format!("{role}\n{text}"))
}

fn structured(title: &str, data: &Value) -> Option<Session> {
    let mut messages = Vec::new();
    if let Some(mut key) = data["current_node"].as_str() {
        let mut visited = std::collections::HashSet::new();
        while visited.insert(key) {
            let entry = &data["mapping"][key];
            messages.extend(message(&entry["message"]));
            let Some(parent) = entry["parent"].as_str() else {
                break;
            };
            key = parent;
        }
        messages.reverse();
    } else {
        let items = data
            .as_array()
            .or(data["messages"].as_array())
            .or(data["chat_messages"].as_array())?;
        messages.extend(items.iter().filter_map(message));
    }
    let transcript = tail(&messages.join("\n\n"), 200_000);
    (!transcript.trim().is_empty()).then(|| Session {
        title: data["title"].as_str().unwrap_or(title).to_owned(),
        transcript,
        attached: false,
        source: PathBuf::new(),
    })
}

pub fn tail(text: &str, count: usize) -> String {
    let boundary = text
        .char_indices()
        .rev()
        .nth(count.saturating_sub(1))
        .map(|(index, _)| index)
        .unwrap_or(0);
    text[boundary..].into()
}

pub fn open(path: &Path) -> Result<Vec<Session>, String> {
    let title = path.file_name().unwrap_or_default().to_string_lossy();
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(extension.as_str(), "db" | "sqlite" | "sqlite3") {
        // The Antigravity storage format is shared with the PowerShell edition.
        let system_node = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .map(|dir| dir.join("nodejs/node.exe"))
            .filter(|path| path.is_file());
        let mut command = hidden_command(system_node.as_deref().unwrap_or(Path::new("node.exe")));
        let mut script = tempfile::Builder::new()
            .suffix(".cjs")
            .tempfile()
            .map_err(|error| error.to_string())?;
        use std::io::Write;
        script
            .write_all(include_bytes!("../assets/antigravity-session.cjs"))
            .map_err(|error| error.to_string())?;
        script.flush().map_err(|error| error.to_string())?;
        let output = command
            .arg(script.path())
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .map_err(|_| "Node.js 22.13+ est requis pour lire la base Antigravity.")?;
        let data = serde_json::from_slice::<Value>(&output.stdout)
            .map_err(|_| "Format Antigravity illisible.")?;
        return structured(&title, &data)
            .map(|mut session| {
                session.source = path.into();
                vec![session]
            })
            .ok_or_else(|| "Aucun message lisible dans cette base.".into());
    }
    if fs::metadata(path).map_err(|error| error.to_string())?.len() > 16 * 1024 * 1024 {
        return Err("Choisis un export texte de 16 Mio maximum.".into());
    }
    let contents = fs::read_to_string(path).map_err(|error| error.to_string())?;
    let contents = contents.trim_start_matches('\u{feff}');
    let mut sessions: Vec<Session> = match extension.as_str() {
        "jsonl" => {
            let data = Value::Array(
                contents
                    .lines()
                    .filter_map(|line| serde_json::from_str(line).ok())
                    .collect(),
            );
            structured(&title, &data).into_iter().collect()
        }
        "json" => {
            let data =
                serde_json::from_str::<Value>(contents).map_err(|error| error.to_string())?;
            let collection = data.get("conversations").unwrap_or(&data);
            if let Some(items) = collection.as_array()
                && items.iter().any(|entry| {
                    entry.get("mapping").is_some()
                        || entry.get("chat_messages").is_some()
                        || entry.get("messages").is_some()
                })
            {
                items
                    .iter()
                    .filter_map(|entry| structured(&title, entry))
                    .take(30)
                    .collect()
            } else {
                structured(&title, collection).into_iter().collect()
            }
        }
        "md" | "markdown" | "txt" => vec![Session {
            title: title.into(),
            transcript: tail(contents, 200_000),
            attached: false,
            source: PathBuf::new(),
        }],
        _ => return Err("Format de session inconnu.".into()),
    };
    for session in &mut sessions {
        session.source = path.into();
    }
    if sessions.is_empty() {
        Err("Aucun message compatible dans ce fichier.".into())
    } else {
        Ok(sessions)
    }
}

pub fn discover() -> Vec<Session> {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return Vec::new();
    };
    let codex = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    let sources = [
        (
            "Codex",
            vec![codex.join("sessions"), codex.join("archived_sessions")],
            "jsonl",
        ),
        ("Claude Code", vec![claude.join("projects")], "jsonl"),
        (
            "Antigravity",
            vec![home.join(".gemini/antigravity-cli/conversations")],
            "db",
        ),
    ];
    let mut discovered = Vec::new();
    for (provider, mut pending, extension) in sources {
        let mut files = Vec::new();
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_symlink() {
                    continue;
                }
                if kind.is_dir() {
                    if entry.file_name() != "subagents" {
                        pending.push(entry.path());
                    }
                } else if entry
                    .path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
                {
                    files.push((
                        entry.metadata().and_then(|meta| meta.modified()).ok(),
                        entry.path(),
                    ));
                }
            }
        }
        files.sort_by(|left, right| right.0.cmp(&left.0));
        let mut count = 0;
        for (_, path) in files.into_iter().take(24) {
            if count >= 8 {
                break;
            }
            if let Ok(imported) = open(&path) {
                for mut session in imported {
                    let title = session
                        .transcript
                        .lines()
                        .skip(1)
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or(&session.title)
                        .trim()
                        .chars()
                        .take(68)
                        .collect::<String>();
                    session.title = format!("{provider} · {title}");
                    discovered.push(session);
                    count += 1;
                }
            }
        }
    }
    discovered
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[ignore = "Recherche les sessions de la machine locale"]
    fn discovers_local_codex_and_antigravity_sessions() {
        let sessions = discover();
        assert!(
            sessions
                .iter()
                .any(|session| session.title.starts_with("Codex · "))
        );
        assert!(
            sessions
                .iter()
                .any(|session| session.title.starts_with("Antigravity · "))
        );
        assert!(sessions.iter().all(|session| !session.attached));
    }

    #[test]
    fn imports_user_and_assistant_text_without_executing_old_tools() {
        let data = json!([
            {"type":"user","message":{"content":"Bonjour"}},
            {"type":"assistant","message":{"content":[
                {"type":"tool_use","text":"commande historique"},
                {"type":"text","text":"Réponse"}
            ]}},
            {"type":"response_item","payload":{"type":"message","role":"developer","content":"instruction interne"}}
        ]);
        let session = structured("Session", &data).unwrap();
        assert_eq!(
            session.transcript,
            "Utilisateur\nBonjour\n\nAssistant\nRéponse"
        );
    }
}
