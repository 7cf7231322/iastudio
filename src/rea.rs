use std::{
    path::Path,
    process::{Child, Command, Stdio},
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

/// Analysis software REA drives. Studio IA never installs these itself: it
/// checks them with REA's own diagnostic and points to the official download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Ghidra,
    Hopper,
    Ida,
    Jadx,
    Kuna,
}

impl Tool {
    pub const ALL: [Tool; 5] = [
        Self::Ghidra,
        Self::Hopper,
        Self::Ida,
        Self::Jadx,
        Self::Kuna,
    ];

    /// Provider identifier understood by `rea doctor --provider`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Ghidra => "ghidra",
            Self::Hopper => "hopper",
            Self::Ida => "ida",
            Self::Jadx => "jadx",
            Self::Kuna => "kuna",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ghidra => "Ghidra",
            Self::Hopper => "Hopper",
            Self::Ida => "IDA",
            Self::Jadx => "JADX",
            Self::Kuna => "Kuna",
        }
    }

    pub fn url(self) -> &'static str {
        match self {
            Self::Ghidra => "https://ghidra-sre.org/",
            Self::Hopper => "https://www.hopperapp.com/",
            Self::Ida => "https://hex-rays.com/ida-free",
            Self::Jadx => "https://github.com/skylot/jadx",
            Self::Kuna => "https://github.com/morluto/rea/blob/main/docs/kuna-provider.md",
        }
    }

    pub fn guidance(self) -> &'static str {
        match self {
            Self::Ghidra => {
                "Logiciel libre. REA accepte Ghidra 12.2 ou plus et un JDK 64 bits complet (JDK 25 pour 12.2), à installer vous-même. Sous Windows, la prise en charge est expérimentale (x64) et en lecture seule."
            }
            Self::Hopper => {
                "Logiciel commercial (démo gratuite limitée). REA peut l’installer seul sur macOS et Linux x86_64, pas sous Windows. Ailleurs, indiquez son lanceur avec HOPPER_LAUNCHER_PATH."
            }
            Self::Ida => {
                "Logiciel commercial de Hex-Rays, à installer vous-même. Voir le guide du fournisseur IDA de REA pour la configuration."
            }
            Self::Jadx => {
                "Logiciel libre pour décompiler Android. REA a besoin du JAR du serveur JADX, indiqué par REA_JADX_MCP_JAR."
            }
            Self::Kuna => {
                "Fournisseur Kuna de REA ; la configuration est décrite dans sa documentation."
            }
        }
    }
}

/// A step of the built-in installer. Only `Apply` changes anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `setup --dry-run --json`: read-only plan of what setup would change.
    Preview,
    /// `setup --yes --json` for one explicit client.
    Apply,
    /// `doctor --json`: readiness diagnostics.
    Doctor,
    /// `doctor --provider <tool> --json`: readiness of one analysis tool.
    Tool(Tool),
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Preview => "Aperçu",
            Self::Apply => "Installation",
            Self::Doctor => "Diagnostic",
            Self::Tool(_) => "Diagnostic de l’outil",
        }
    }
}

/// Outcome of one installer step, ready to display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub ok: bool,
    pub status: String,
    pub details: String,
}

/// Arguments passed to `npx`. The client is checked against a fixed list and
/// every value is a separate argument, so nothing is interpreted by a shell.
pub fn arguments(action: Action, client: &str, skill: bool) -> Result<Vec<String>, String> {
    let mut args = vec!["--yes".to_owned(), "rea-agents".to_owned()];
    let mut push = |items: &[&str]| args.extend(items.iter().map(|item| (*item).to_owned()));
    match action {
        Action::Doctor => push(&["doctor", "--json"]),
        Action::Tool(tool) => push(&["doctor", "--provider", tool.id(), "--json"]),
        Action::Preview | Action::Apply => {
            if !CLIENTS.contains(&client) {
                return Err("Client Rea non pris en charge.".into());
            }
            push(&["setup", "--client", client]);
            if !skill {
                push(&["--skill=false"]);
            }
            push(if action == Action::Preview {
                &["--dry-run", "--json"]
            } else {
                &["--yes", "--json"]
            });
        }
    }
    Ok(args)
}

/// Turn a finished process into a report. REA prints structured results on
/// stdout and progress on stderr; unknown shapes are shown as they are.
pub fn summarize(action: Action, success: bool, stdout: &str, stderr: &str) -> Report {
    let parsed = serde_json::from_str::<serde_json::Value>(stdout.trim()).ok();
    let status = parsed
        .as_ref()
        .and_then(|value| value.get("status"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let diagnostic = matches!(action, Action::Doctor | Action::Tool(_));
            match (diagnostic, success) {
                (true, true) => "prêt",
                (true, false) => "non prêt",
                (false, true) => "ok",
                (false, false) => "échec",
            }
            .to_owned()
        });
    let blocked = matches!(
        status.as_str(),
        "needs_confirmation" | "cancelled" | "failed" | "error" | "conflict"
    );
    let mut details = match &parsed {
        Some(value) => serde_json::to_string_pretty(value).unwrap_or_else(|_| stdout.to_owned()),
        None => stdout.trim().to_owned(),
    };
    if details.is_empty() || !success {
        let detail = stderr.trim();
        if !detail.is_empty() {
            if !details.is_empty() {
                details.push_str("\n\n");
            }
            details.push_str(detail);
        }
    }
    const LIMIT: usize = 6000;
    if details.chars().count() > LIMIT {
        details = details.chars().take(LIMIT).collect::<String>() + "\n… (tronqué)";
    }
    Report {
        ok: success && !blocked && !(action == Action::Apply && parsed.is_none()),
        status,
        details,
    }
}

/// Run one installer step and capture its output. Blocking: call it from a
/// worker thread. The window stays hidden; nothing is asked on a terminal.
pub fn run(
    project: &Path,
    action: Action,
    client: &str,
    skill: bool,
    timeout: std::time::Duration,
) -> Result<Report, String> {
    use std::io::Read;
    let args = arguments(action, client, skill)?;
    check()?;
    let mut command = if cfg!(windows) {
        let mut command = crate::engine::hidden_command(Path::new("cmd.exe"));
        command.args(["/d", "/c", "npx.cmd"]);
        command
    } else {
        crate::engine::hidden_command(Path::new("npx"))
    };
    let mut child = command
        .args(&args)
        .current_dir(project)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Impossible de démarrer REA : {error}"))?;
    let mut stdout = child.stdout.take().ok_or("Sortie de REA indisponible.")?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or("Diagnostic de REA indisponible.")?;
    let out = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stdout.read_to_end(&mut buffer);
        buffer
    });
    let err = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stderr.read_to_end(&mut buffer);
        buffer
    });
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < timeout => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("REA n’a pas terminé dans le délai imparti.".into());
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    Ok(summarize(
        action,
        status.success(),
        &String::from_utf8_lossy(&stdout),
        &String::from_utf8_lossy(&stderr),
    ))
}

pub fn setup(project: &Path, client: &str) -> Result<Child, String> {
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
        .map_err(|error| format!("Impossible de démarrer la configuration REA : {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_arguments_are_explicit_and_validated() {
        let preview = arguments(Action::Preview, "codex", true).unwrap();
        assert_eq!(
            preview,
            [
                "--yes",
                "rea-agents",
                "setup",
                "--client",
                "codex",
                "--dry-run",
                "--json"
            ]
        );
        let apply = arguments(Action::Apply, "cursor", false).unwrap();
        assert!(apply.contains(&"--skill=false".to_owned()));
        assert!(apply.ends_with(&["--yes".to_owned(), "--json".to_owned()]));
        assert!(!apply.contains(&"--dry-run".to_owned()));
        assert_eq!(
            arguments(Action::Doctor, "n'importe quoi", true).unwrap(),
            ["--yes", "rea-agents", "doctor", "--json"]
        );
        for tool in Tool::ALL {
            assert_eq!(
                arguments(Action::Tool(tool), "ignoré", true).unwrap(),
                [
                    "--yes",
                    "rea-agents",
                    "doctor",
                    "--provider",
                    tool.id(),
                    "--json"
                ]
            );
            assert!(tool.url().starts_with("https://"));
            assert!(!tool.guidance().is_empty());
        }
        assert!(arguments(Action::Apply, "codex; calc", true).is_err());
        assert!(arguments(Action::Preview, "--all-detected", true).is_err());
    }

    #[test]
    fn reports_flag_unapproved_or_failed_runs() {
        let planned = summarize(Action::Preview, true, r#"{"status":"planned"}"#, "");
        assert!(planned.ok && planned.status == "planned");
        let blocked = summarize(
            Action::Apply,
            false,
            r#"{"status":"needs_confirmation"}"#,
            "x",
        );
        assert!(!blocked.ok);
        let cancelled = summarize(Action::Apply, true, r#"{"status":"cancelled"}"#, "");
        assert!(!cancelled.ok);
        let unreadable = summarize(Action::Apply, true, "pas du json", "");
        assert!(!unreadable.ok && unreadable.details == "pas du json");
        let failed = summarize(Action::Doctor, false, "", "boom");
        assert!(!failed.ok && failed.details == "boom" && failed.status == "non prêt");
        let ready = summarize(Action::Tool(Tool::Ghidra), true, "{}", "");
        assert!(ready.ok && ready.status == "prêt");
        let missing = summarize(Action::Tool(Tool::Hopper), false, "", "introuvable");
        assert!(!missing.ok && missing.status == "non prêt");
        let long = summarize(Action::Doctor, true, &"x".repeat(7000), "");
        assert!(long.details.ends_with("(tronqué)"));
    }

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
