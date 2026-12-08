use crate::engine::Provider;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
};

fn cli_package(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "OpenAI.Codex",
        Provider::Claude => "Anthropic.ClaudeCode",
        Provider::Gemini => "Google.AntigravityCLI",
    }
}

pub fn install_cli(provider: Provider) -> Result<Option<PathBuf>, String> {
    let status = crate::engine::hidden_command(Path::new("winget.exe"))
        .args([
            "install",
            "--id",
            cli_package(provider),
            "--exact",
            "--source",
            "winget",
            "--accept-source-agreements",
            "--accept-package-agreements",
            "--disable-interactivity",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("Impossible de lancer WinGet : {error}"))?;
    let path = provider.detect_winget().or_else(|| provider.detect());
    if status.success() || (status.code() == Some(0x8A15002B_u32 as i32) && path.is_some()) {
        Ok(path)
    } else {
        Err(format!(
            "Installation WinGet interrompue (0x{:08X}).",
            status.code().unwrap_or(-1) as u32
        ))
    }
}

pub fn rea_setup_script(client: &str) -> String {
    format!(
        r#"#!/usr/bin/env bash
set -eu
if ! command -v node >/dev/null 2>&1 || ! command -v npm >/dev/null 2>&1; then
  echo "Node.js 22+ et npm sont requis. Installez-les puis relancez."
  exit 1
fi
node -e 'const [major,minor,patch]=process.versions.node.split(".").map(Number);const ok=(major===22&&(minor>23||(minor===23&&patch>=4)))||(major===24&&(minor>22||(minor===22&&patch>=1)))||(major===26&&(minor>12||(minor===12&&patch>=1)))||major>26;if(!ok)process.exit(1)' || {{
echo "Node.js 22.23.4+, 24.22.1+ ou 26.12.1+ est requis."
  exit 1
}}
echo "Configuration de REA pour le client {client}..."
npx --yes rea-agents setup --client {client}
echo "Configuration REA terminée."
"#
    )
}

pub fn download(url: &str, filename: &str) -> Result<PathBuf, String> {
    if !url.starts_with("https://") || url.chars().any(char::is_control) {
        return Err("Utilise une URL HTTPS valide.".into());
    }
    if filename.is_empty()
        || filename.len() > 120
        || !filename
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        || filename == "."
        || filename == ".."
    {
        return Err("Nom de fichier invalide.".into());
    }
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("LOCALAPPDATA est indisponible.")?
        .join("Studio IA")
        .join("downloads");
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let destination = root.join(filename);
    if destination.exists() {
        return Err("Un fichier de ce nom existe déjà dans Téléchargements Studio IA.".into());
    }
    let temporary = tempfile::NamedTempFile::new_in(&root).map_err(|error| error.to_string())?;
    let output = crate::engine::hidden_command(Path::new("curl.exe"))
        .args([
            "-q",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "20",
            "--speed-limit",
            "1",
            "--speed-time",
            "60",
            "--output",
        ])
        .arg(temporary.path())
        .arg("--")
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("Impossible de lancer curl.exe : {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Téléchargement échoué : {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let length = temporary
        .as_file()
        .metadata()
        .map_err(|error| error.to_string())?
        .len();
    if length == 0 {
        return Err("Le téléchargement est vide.".into());
    }
    temporary
        .persist_noclobber(&destination)
        .map_err(|error| error.to_string())?;
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_rea_script_checks_prerequisites_before_setup() {
        let script = rea_setup_script("codex");
        assert!(script.contains("Node.js 22.23.4+, 24.22.1+ ou 26.12.1+"));
        assert!(script.contains("npx --yes rea-agents setup --client codex"));
    }

    #[test]
    fn downloads_reject_insecure_urls_and_invalid_names_before_network_access() {
        assert!(download("http://example.test/tool.exe", "tool.exe").is_err());
        assert!(download("https://example.test/tool.exe", "../tool.exe").is_err());
    }
}
