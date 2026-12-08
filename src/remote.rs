use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub username: String,
    pub identity_file: Option<PathBuf>,
    pub remote_path: String,
}

impl Host {
    pub fn validate(&self) -> Result<(), String> {
        let valid_host = !self.address.is_empty()
            && !self.address.starts_with('-')
            && self
                .address
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-:%".contains(&byte));
        let valid_user = !self.username.is_empty()
            && !self.username.starts_with('-')
            && self
                .username
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
        let valid_path =
            self.remote_path.len() <= 1024 && !self.remote_path.chars().any(char::is_control);
        if !valid_host || !valid_user || self.port == 0 || !valid_path {
            return Err("Indique un hôte, un utilisateur et un port SSH valides.".into());
        }
        if let Some(key) = &self.identity_file
            && !key.is_file()
        {
            return Err("Le fichier de clé SSH sélectionné n’existe pas.".into());
        }
        Ok(())
    }

    fn command(&self, batch_mode: bool, tty: bool) -> Result<Command, String> {
        self.validate()?;
        let mut command = crate::engine::hidden_command(Path::new("ssh.exe"));
        command.args(["-p", &self.port.to_string()]);
        if batch_mode {
            command.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=8"]);
        }
        if let Some(key) = &self.identity_file {
            command.arg("-i").arg(key);
        }
        if tty {
            command.arg("-t");
        }
        command.arg(format!("{}@{}", self.username, self.address));
        Ok(command)
    }

    pub fn test(&self) -> Result<String, String> {
        let output = self
            .command(true, false)?
            .arg("printf STUDIO_IA_SSH_OK")
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("Impossible de lancer OpenSSH : {error}"))?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr);
            return Err(if detail.trim().is_empty() {
                format!("Échec SSH ({})", output.status)
            } else {
                detail.trim().chars().take(500).collect()
            });
        }
        if !String::from_utf8_lossy(&output.stdout).contains("STUDIO_IA_SSH_OK") {
            return Err("Le serveur n’a pas confirmé le test SSH.".into());
        }
        Ok(format!(
            "Connexion SSH opérationnelle · {}:{}",
            self.address, self.port
        ))
    }

    pub fn connect(&self) -> Result<(), String> {
        let mut command = self.command(false, !self.remote_path.trim().is_empty())?;
        if !self.remote_path.trim().is_empty() {
            command.arg(format!(
                "cd -- {} && exec \"$SHELL\" -l",
                shell_quote(&self.remote_path)
            ));
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0000_0010);
        }
        command
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Impossible d’ouvrir la session SSH : {error}"))
    }

    pub fn install_rea(&self, client: &str) -> Result<String, String> {
        const CLIENTS: &[&str] = &[
            "codex",
            "claude_code",
            "gemini_cli",
            "antigravity",
            "cursor",
            "vscode",
            "copilot_cli",
            "opencode",
        ];
        if !CLIENTS.contains(&client) {
            return Err("Client Rea non pris en charge.".into());
        }
        let script = crate::installer::rea_setup_script(client);
        let mut child = self
            .command(true, false)?
            .args(["bash", "-s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("Impossible de lancer l’installation SSH : {error}"))?;
        use std::io::Write;
        child
            .stdin
            .take()
            .ok_or("Entrée SSH indisponible.")?
            .write_all(script.as_bytes())
            .map_err(|error| error.to_string())?;
        let output = child
            .wait_with_output()
            .map_err(|error| format!("Installation SSH interrompue : {error}"))?;
        let log = String::from_utf8_lossy(&output.stdout);
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "Installation REA échouée : {}",
                if error.trim().is_empty() {
                    log.trim()
                } else {
                    error.trim()
                }
            ));
        }
        Ok(log.trim().chars().take(4000).collect())
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_options_and_shell_metacharacters_in_host_fields() {
        let host = Host {
            address: "-oProxyCommand=bad".into(),
            username: "user".into(),
            port: 22,
            ..Host::default()
        };
        assert!(host.validate().is_err());
        let host = Host {
            address: "example.com".into(),
            username: "-oProxyCommand=bad".into(),
            port: 22,
            ..Host::default()
        };
        assert!(host.validate().is_err());
        let host = Host {
            address: "example.com".into(),
            username: "user;id".into(),
            port: 22,
            ..Host::default()
        };
        assert!(host.validate().is_err());
    }

    #[test]
    fn validates_profile_fields_and_remote_path() {
        let host = Host {
            name: "Build".into(),
            address: "build.example.net".into(),
            port: 2222,
            username: "studio-user".into(),
            remote_path: "/srv/studio project".into(),
            ..Host::default()
        };
        assert!(host.validate().is_ok());
        assert!(
            Host {
                port: 0,
                ..host.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            Host {
                remote_path: "/srv/project\nwhoami".into(),
                ..host
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn ssh_command_uses_noninteractive_connection_timeout() {
        let host = Host {
            address: "build.example.net".into(),
            port: 2222,
            username: "studio-user".into(),
            ..Host::default()
        };
        let command = host.command(true, false).unwrap();
        let args = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            args,
            [
                "-p",
                "2222",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=8",
                "studio-user@build.example.net"
            ]
        );
    }

    #[test]
    fn rejects_unsupported_remote_install_clients_before_starting_ssh() {
        let host = Host {
            address: "build.example.net".into(),
            port: 22,
            username: "studio-user".into(),
            ..Host::default()
        };
        assert!(
            host.install_rea("bad;touch /tmp/marker")
                .unwrap_err()
                .contains("non pris en charge")
        );
    }

    #[test]
    fn shell_quotes_remote_directory() {
        assert_eq!(shell_quote("/tmp/a'b"), "'/tmp/a'\\''b'");
    }
}
