use eframe::egui;
use reqwest::blocking::Client;
use semver::Version;
use serde::Deserialize;
use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::Duration,
};

const API: &str = "https://api.github.com/repos/7cf7231322/iastudio/releases/latest";
const DOWNLOADS: &str = "https://github.com/7cf7231322/iastudio/releases/download";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;
const WINDOWS_SETUP: &str = "studio-ia-windows-x64-setup.exe";
const WINDOWS_PORTABLE: &str = "studio-ia-windows-x64-portable.zip";

#[derive(Clone, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Clone, Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
}

#[derive(Clone)]
struct DownloadedAsset {
    name: String,
    path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowsPackage {
    Installer,
    Portable,
}

fn windows_package(name: &str) -> Option<WindowsPackage> {
    match name {
        WINDOWS_SETUP => Some(WindowsPackage::Installer),
        WINDOWS_PORTABLE => Some(WindowsPackage::Portable),
        _ => None,
    }
}

fn packages(os: &str, arch: &str) -> &'static [&'static str] {
    match (os, arch) {
        ("windows", "x86_64") => &[WINDOWS_SETUP, WINDOWS_PORTABLE],
        ("linux", "x86_64") => &["studio-ia-linux-x86_64.tar.gz"],
        ("macos", "x86_64") => &["studio-ia-macos-intel-x64.zip"],
        ("macos", "aarch64") => &["studio-ia-macos-apple-silicon-arm64.zip"],
        _ => &[],
    }
}

fn newer(tag: &str, current: &str) -> Result<bool, String> {
    let parse = |value: &str| {
        Version::parse(value.trim_start_matches('v')).map_err(|error| error.to_string())
    };
    let latest = parse(tag)?;
    Ok(latest.pre.is_empty() && latest > parse(current)?)
}

fn client(timeout: u64) -> Result<Client, String> {
    Client::builder()
        .user_agent(concat!("Studio-IA/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .timeout(Duration::from_secs(timeout))
        .build()
        .map_err(|error| error.to_string())
}

enum ResultState {
    Current,
    Available(Release),
    Downloaded(DownloadedAsset),
}

fn check() -> Result<ResultState, String> {
    let release: Release = client(15)?
        .get(API)
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.json())
        .map_err(|error| error.to_string())?;
    if newer(&release.tag_name, CURRENT)? {
        Ok(ResultState::Available(release))
    } else {
        Ok(ResultState::Current)
    }
}

fn transfer(tag: &str, asset: &Asset, output: &mut impl Write) -> Result<(), String> {
    use sha2::{Digest, Sha256};

    let supported = packages(std::env::consts::OS, std::env::consts::ARCH);
    if !supported.contains(&asset.name.as_str()) {
        return Err("Ce paquet ne correspond pas à cette plateforme.".into());
    }
    let expected = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .ok_or("Empreinte SHA-256 absente de la release.")?;
    let mut response = client(300)?
        .get(format!("{DOWNLOADS}/{tag}/{}", asset.name))
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|error| error.to_string())?;
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0; 65536];
    loop {
        let count = response
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        total = total.saturating_add(count as u64);
        if total > MAX_DOWNLOAD_BYTES {
            return Err("Le paquet dépasse la limite de téléchargement de 1 Gio.".into());
        }
        output
            .write_all(&buffer[..count])
            .map_err(|error| error.to_string())?;
        hash.update(&buffer[..count]);
    }
    if format!("{:x}", hash.finalize()) != expected {
        return Err("Le fichier reçu a une empreinte incorrecte.".into());
    }
    Ok(())
}

fn download(tag: String, asset: Asset, path: PathBuf) -> Result<ResultState, String> {
    let parent = path.parent().ok_or("Dossier de destination introuvable.")?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    transfer(&tag, &asset, file.as_file_mut())?;
    file.persist(&path)
        .map_err(|error| error.error.to_string())?;
    Ok(ResultState::Downloaded(DownloadedAsset {
        name: asset.name,
        path,
    }))
}

fn download_to_temp(tag: String, asset: Asset) -> Result<ResultState, String> {
    let suffix = match windows_package(&asset.name) {
        Some(WindowsPackage::Installer) => ".exe",
        Some(WindowsPackage::Portable) => ".zip",
        None => return Err("Type de paquet Windows inconnu.".into()),
    };
    let mut file = tempfile::Builder::new()
        .prefix("studio-ia-update-")
        .suffix(suffix)
        .tempfile()
        .map_err(|error| error.to_string())?;
    transfer(&tag, &asset, file.as_file_mut())?;
    let path = file
        .into_temp_path()
        .keep()
        .map_err(|error| error.to_string())?;
    Ok(ResultState::Downloaded(DownloadedAsset {
        name: asset.name,
        path,
    }))
}

#[derive(Default)]
pub struct Updater {
    pending: Option<Receiver<Result<ResultState, String>>>,
    release: Option<Release>,
    downloaded: Option<DownloadedAsset>,
    status: String,
}

impl Updater {
    pub fn start() -> Self {
        let mut updater = Self::default();
        updater.run("Recherche de mise à jour…", check);
        updater
    }

    fn run(
        &mut self,
        status: &str,
        task: impl FnOnce() -> Result<ResultState, String> + Send + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        self.status = status.into();
        std::thread::spawn(move || {
            let _ = sender.send(task());
        });
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(300));
                return;
            }
            Err(_) => Err("Opération interrompue.".into()),
        };
        self.pending = None;
        self.status = match result {
            Ok(ResultState::Current) => {
                self.release = None;
                "Studio IA est à jour.".into()
            }
            Ok(ResultState::Available(release)) => {
                let message = format!("Version {} disponible.", release.tag_name);
                self.release = Some(release);
                message
            }
            Ok(ResultState::Downloaded(downloaded)) => {
                let message = format!(
                    "Fichier vérifié et enregistré dans {}.",
                    downloaded.path.display()
                );
                self.downloaded = Some(downloaded);
                message
            }
            Err(message) => format!("Échec de la mise à jour · {message}"),
        };
    }

    pub fn available(&self) -> bool {
        self.release.is_some()
    }

    pub fn panel(&mut self, ui: &mut egui::Ui, has_unsaved_documents: bool) {
        ui.heading("Mises à jour");
        ui.label(format!("Version installée · {CURRENT}"));
        ui.label(&self.status);

        let can_start = self.pending.is_none() && self.downloaded.is_none();
        if ui
            .add_enabled(can_start, egui::Button::new("Vérifier maintenant"))
            .clicked()
        {
            self.run("Recherche de mise à jour…", check);
        }

        let Some(release) = self.release.clone() else {
            return;
        };
        let tag = release.tag_name;
        let supported = packages(std::env::consts::OS, std::env::consts::ARCH);
        let mut selected = None;
        for asset in release.assets {
            if !supported.contains(&asset.name.as_str()) {
                continue;
            }
            let label = if cfg!(windows) {
                match windows_package(&asset.name) {
                    Some(WindowsPackage::Installer) => "Télécharger l’installateur Windows",
                    Some(WindowsPackage::Portable) => "Télécharger la mise à jour portable",
                    None => "Télécharger le paquet",
                }
            } else {
                "Télécharger le paquet pour cette plateforme"
            };
            if ui
                .add_enabled(can_start, egui::Button::new(label))
                .clicked()
            {
                selected = Some(asset);
            }
        }
        ui.hyperlink_to(
            "Voir la release et les notes",
            format!("https://github.com/7cf7231322/iastudio/releases/tag/{tag}"),
        );

        if let Some(asset) = selected {
            if cfg!(windows) {
                self.run("Téléchargement et vérification…", move || {
                    download_to_temp(tag, asset)
                });
            } else if let Some(path) = rfd::FileDialog::new()
                .set_file_name(&asset.name)
                .save_file()
            {
                self.run("Téléchargement et vérification…", move || {
                    download(tag, asset, path)
                });
            }
        }

        if let Some(downloaded) = self.downloaded.clone() {
            if cfg!(windows) && windows_package(&downloaded.name).is_some() {
                ui.separator();
                ui.label(format!(
                    "Paquet téléchargé et vérifié : {}",
                    downloaded.name
                ));
                if has_unsaved_documents {
                    ui.label("Enregistre les fichiers modifiés avant l’installation.");
                }
                let label = match windows_package(&downloaded.name) {
                    Some(WindowsPackage::Installer) => "Fermer Studio IA et lancer l’installateur",
                    Some(WindowsPackage::Portable) => {
                        "Fermer Studio IA et remplacer la version portable"
                    }
                    None => "Installer la mise à jour",
                };
                if ui
                    .add_enabled(
                        !has_unsaved_documents && self.pending.is_none(),
                        egui::Button::new(label),
                    )
                    .clicked()
                {
                    match launch_windows_update(&downloaded) {
                        Ok(()) => {
                            self.downloaded = None;
                            self.status = "Studio IA va se fermer avant l’installation.".into();
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(error) => {
                            self.status = format!("Impossible de lancer la mise à jour · {error}");
                        }
                    }
                }
            } else {
                ui.label(format!(
                    "Paquet vérifié, installation manuelle requise : {}",
                    downloaded.path.display()
                ));
            }
        }
    }
}

#[cfg(windows)]
fn launch_windows_update(downloaded: &DownloadedAsset) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    if windows_package(&downloaded.name).is_none() {
        return Err("Type de paquet Windows inconnu.".into());
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let mut script = tempfile::Builder::new()
        .prefix("studio-ia-update-")
        .suffix(".ps1")
        .tempfile()
        .map_err(|error| error.to_string())?;
    script
        .write_all(WINDOWS_UPDATE_SCRIPT.as_bytes())
        .map_err(|error| error.to_string())?;
    let script_path = script
        .into_temp_path()
        .keep()
        .map_err(|error| error.to_string())?;
    let result = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script_path)
        .arg(std::process::id().to_string())
        .arg(&downloaded.path)
        .arg(&downloaded.name)
        .arg(executable)
        .arg(&script_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(0x08000000)
        .spawn();
    if let Err(error) = result {
        let _ = std::fs::remove_file(script_path);
        return Err(error.to_string());
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_windows_update(_: &DownloadedAsset) -> Result<(), String> {
    Err("L’installation automatique est uniquement disponible sous Windows.".into())
}

#[cfg(windows)]
const WINDOWS_UPDATE_SCRIPT: &str = r#"
param([int]$ProcessId, [string]$PackagePath, [string]$PackageName, [string]$ExecutablePath, [string]$ScriptPath)
$ErrorActionPreference = 'Stop'
$stage = $null
function Show-UpdateError {
    param([string]$Message)
    try {
        Add-Type -AssemblyName System.Windows.Forms
        [System.Windows.Forms.MessageBox]::Show($Message, 'Studio IA - Update') | Out-Null
    } catch {}
}
try {
    Wait-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if ($PackageName -eq 'studio-ia-windows-x64-setup.exe') {
        $installer = Start-Process -FilePath $PackagePath -Wait -PassThru
        if ($installer.ExitCode -ne 0) { throw "Installer exited with code $($installer.ExitCode)." }
        Remove-Item -LiteralPath $PackagePath -Force
    } elseif ($PackageName -eq 'studio-ia-windows-x64-portable.zip') {
        $stage = Join-Path $env:TEMP ('studio-ia-update-' + [guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $stage | Out-Null
        Expand-Archive -LiteralPath $PackagePath -DestinationPath $stage
        $files = @(Get-ChildItem -LiteralPath $stage -Filter 'studio-ia-windows-x64.exe' -File -Recurse)
        if ($files.Count -ne 1) { throw 'The portable archive does not contain exactly one application executable.' }
        $directory = Split-Path -LiteralPath $ExecutablePath -Parent
        $replacement = Join-Path $directory ('.studio-ia-' + [guid]::NewGuid().ToString('N') + '.exe')
        Copy-Item -LiteralPath $files[0].FullName -Destination $replacement
        Move-Item -LiteralPath $replacement -Destination $ExecutablePath -Force
        Start-Process -FilePath $ExecutablePath -WorkingDirectory $directory
        Remove-Item -LiteralPath $PackagePath -Force
    } else {
        throw 'Unsupported update package.'
    }
} catch {
    Show-UpdateError -Message ("The update could not be completed. The downloaded package is kept at:`n" + $PackagePath + "`n`n" + $_.Exception.Message)
} finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) {
        Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath $ScriptPath -Force -ErrorAction SilentlyContinue
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_update_order() {
        assert!(newer("v0.10.0", "0.9.9").unwrap());
        for tag in ["v0.9.9", "v0.8.9", "v1.0.0-beta.1"] {
            assert!(!newer(tag, "0.9.9").unwrap());
        }
        assert!(newer("vbroken", "0.9.9").is_err());
    }

    #[test]
    fn chooses_only_matching_architecture() {
        assert_eq!(packages("windows", "x86_64").len(), 2);
        assert!(packages("windows", "aarch64").is_empty());
        assert_ne!(packages("macos", "aarch64"), packages("macos", "x86_64"));
    }

    #[test]
    fn classifies_only_supported_windows_installation_packages() {
        assert_eq!(
            windows_package(WINDOWS_SETUP),
            Some(WindowsPackage::Installer)
        );
        assert_eq!(
            windows_package(WINDOWS_PORTABLE),
            Some(WindowsPackage::Portable)
        );
        assert_eq!(windows_package("unknown.exe"), None);
    }
}
