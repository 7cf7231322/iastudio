use crate::engine::{Provider, hidden_command};
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::Stdio,
    sync::mpsc,
    thread,
    time::Duration,
};

#[derive(Clone)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
}

pub fn claude_aliases() -> Vec<Model> {
    [
        ("opus", "Claude Opus"),
        ("sonnet", "Claude Sonnet"),
        ("haiku", "Claude Haiku"),
    ]
    .into_iter()
    .map(|(id, name)| Model {
        id: id.into(),
        name: name.into(),
        efforts: Vec::new(),
    })
    .collect()
}

pub fn discover(provider: Provider, executable: &Path) -> Result<Vec<Model>, String> {
    let models = match provider {
        Provider::Codex => codex(executable)?,
        Provider::Gemini => gemini(executable)?,
        Provider::Claude => claude()?,
    };
    if models.is_empty() {
        Err("Aucun modèle annoncé par cette connexion.".into())
    } else {
        Ok(models)
    }
}

fn codex(path: &Path) -> Result<Vec<Model>, String> {
    let mut child = hidden_command(path)
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(value) = serde_json::from_str::<Value>(&line)
                && value.get("id").is_some()
                && sender.send(value).is_err()
            {
                break;
            }
        }
    });
    let result = (|| {
        let init = json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"studio_ia","version":"0.1.0"}}});
        let initialized = json!({"method":"initialized"});
        writeln!(stdin, "{init}\n{initialized}").map_err(|error| error.to_string())?;
        let mut models = Vec::new();
        let mut cursor: Option<String> = None;
        for id in 2..22 {
            let request = json!({"id":id,"method":"model/list","params":{"limit":100,"cursor":cursor,"includeHidden":false}});
            writeln!(stdin, "{request}").map_err(|error| error.to_string())?;
            let reply = loop {
                let message = receiver
                    .recv_timeout(Duration::from_secs(8))
                    .map_err(|_| "Catalogue ChatGPT indisponible.")?;
                if message["id"] == id {
                    break message;
                }
            };
            let rows = reply["result"]["data"]
                .as_array()
                .ok_or("Catalogue ChatGPT indisponible.")?;
            for entry in rows {
                if let Some(id) = entry["model"].as_str().or(entry["id"].as_str()) {
                    if models.iter().any(|model: &Model| model.id == id) {
                        continue;
                    }
                    models.push(Model {
                        id: id.into(),
                        name: entry["displayName"].as_str().unwrap_or(id).into(),
                        efforts: entry["supportedReasoningEfforts"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|item| item["reasoningEffort"].as_str().map(str::to_owned))
                            .collect(),
                    });
                }
            }
            let next = reply["result"]["nextCursor"].as_str().map(str::to_owned);
            if next.is_none() || next == cursor {
                break;
            }
            cursor = next;
        }
        Ok(models)
    })();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn gemini(path: &Path) -> Result<Vec<Model>, String> {
    let mut child = hidden_command(path)
        .arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let lines = BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
            .collect::<Vec<_>>();
        let _ = sender.send(lines);
    });
    let output = receiver.recv_timeout(Duration::from_secs(15));
    if output.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    Ok(output
        .map_err(|_| "Catalogue Gemini indisponible.")?
        .iter()
        .filter_map(|row| row.split_once('\t'))
        .map(|(id, name)| Model {
            id: id.trim().into(),
            name: name.trim().into(),
            efforts: Vec::new(),
        })
        .filter(|model| !model.id.is_empty() && !model.name.is_empty())
        .collect())
}

fn claude() -> Result<Vec<Model>, String> {
    let key = env::var("ANTHROPIC_API_KEY")
        .map_err(|_| "Claude Code ne publie pas de catalogue de compte. Alias CLI disponibles.")?;
    if key.is_empty()
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("Clé Anthropic incompatible avec la consultation du catalogue.".into());
    }
    let mut models = Vec::new();
    let mut cursor = String::new();
    for _ in 0..20 {
        let mut child = hidden_command(Path::new("curl.exe"))
            .args([
                "-q",
                "--silent",
                "--fail",
                "--max-time",
                "10",
                "--get",
                "--data-urlencode",
                "limit=1000",
                "--config",
                "-",
            ])
            .arg("https://api.anthropic.com/v1/models")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| error.to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = writeln!(
                stdin,
                "header = \"x-api-key: {key}\"\nheader = \"anthropic-version: 2023-06-01\""
            );
            if !cursor.is_empty()
                && cursor
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            {
                let _ = writeln!(stdin, "data-urlencode = \"after_id={cursor}\"");
            }
        }
        let output = child
            .wait_with_output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err("Catalogue API Anthropic indisponible.".into());
        }
        let reply: Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| "Catalogue API Anthropic illisible.")?;
        let rows = reply["data"]
            .as_array()
            .ok_or("Catalogue API Anthropic indisponible.")?;
        for entry in rows {
            if let Some(id) = entry["id"].as_str() {
                models.push(Model {
                    id: id.into(),
                    name: entry["display_name"].as_str().unwrap_or(id).into(),
                    efforts: Vec::new(),
                });
            }
        }
        let next = reply["last_id"].as_str().unwrap_or_default();
        if reply["has_more"] != true || next.is_empty() || next == cursor {
            break;
        }
        cursor = next.into();
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Interroge les fournisseurs locaux déjà configurés"]
    fn reads_live_model_catalogues() {
        for provider in [Provider::Codex, Provider::Gemini] {
            let path = provider.detect().expect("CLI installée");
            let models = discover(provider, &path).expect("catalogue disponible");
            assert!(
                models
                    .iter()
                    .all(|model| !model.id.is_empty() && !model.name.is_empty())
            );
            println!("{} : {} modèles", provider.label(), models.len());
        }
    }
}
