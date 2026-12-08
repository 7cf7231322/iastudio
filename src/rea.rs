use std::{
    path::Path,
    process::{Command, Stdio},
};

fn supported(version: &str) -> bool {
    let mut parts = version.trim_start_matches('v').split('.');
    let Some((Ok(major), Ok(minor), Ok(patch))) = parts
        .next()
        .zip(parts.next())
        .zip(parts.next())
        .map(|((major, minor), patch)| (major.parse(), minor.parse(), patch.parse()))
    else {
        return false;
    };
    match major {
        22 => (minor, patch) >= (23, 4),
        24 => (minor, patch) >= (22, 1),
        26 => (minor, patch) >= (12, 1),
        major => major > 26,
    }
}

pub fn check() -> Result<String, String> {
    let output = crate::engine::hidden_command(Path::new("node.exe"))
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Node.js introuvable : {error}"))?;
    if !output.status.success() {
        return Err("Node.js n’a pas renvoyé sa version.".into());
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !supported(&version) {
        return Err(format!(
            "Node.js 22.23.4+, 24.22.1+ ou 26.12.1+ est requis (version détectée : {version})."
        ));
    }
    Ok(format!("Node.js {version} · prêt pour REA"))
}

pub fn setup(project: &Path, client: &str) -> Result<(), String> {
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
    check()?;
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cmd.exe");
        command.args([
            "/d",
            "/c",
            "npx.cmd",
            "--yes",
            "rea-agents",
            "setup",
            "--client",
            client,
        ]);
        command
    } else {
        let mut command = Command::new("npx");
        command.args(["--yes", "rea-agents", "setup", "--client", client]);
        command
    };
    command.current_dir(project);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_0010);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Impossible de démarrer la configuration REA : {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_rea_supported_node_release_floors() {
        for version in ["v22.23.4", "v22.24.0", "v24.22.1", "v26.12.1", "v27.0.0"] {
            assert!(supported(version), "{version}");
        }
        for version in ["v22.23.3", "v23.0.0", "v24.22.0", "v25.9.9", "v26.12.0"] {
            assert!(!supported(version), "{version}");
        }
    }
}
