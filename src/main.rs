#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod code_editor;
mod conversation_history;
mod engine;
mod explorer;
mod installer;
mod lsp;
mod models;
mod optimizer;
mod project_diff;
mod queue;
mod rea;
mod remote;
mod sessions;
mod settings;
mod studio_builder;
mod supabase;
mod theme;
mod title_bar;
mod updater;

use eframe::egui::{self, Color32, RichText};
use engine::{Agent, Event, Integrations, Provider, Run, Step};
use optimizer::Preset;
use std::{
    collections::HashMap,
    env, fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MUTED: Color32 = Color32::from_gray(175);

fn proposal_preview(change: &project_diff::FileChange) -> &str {
    change
        .after
        .as_deref()
        .or(change.before.as_deref())
        .unwrap_or_default()
}

fn main() -> eframe::Result<()> {
    let logo = logo_image();
    let mut viewport = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_inner_size([1320.0, 720.0])
        .with_min_inner_size([980.0, 620.0]);
    if let Some(icon) = &logo {
        viewport = viewport.with_icon(Arc::new(icon.clone()));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Studio IA",
        options,
        Box::new(move |cc| {
            let texture = logo.map(|icon| {
                cc.egui_ctx.load_texture(
                    "studio-ia",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [icon.width as usize, icon.height as usize],
                        &icon.rgba,
                    ),
                    egui::TextureOptions::LINEAR,
                )
            });
            let studio = Studio::new(texture);
            studio.settings.theme.apply(&cc.egui_ctx);
            Ok(Box::new(studio))
        }),
    )
}

fn logo_image() -> Option<egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../assets/Studio-IA-logo.png"))
        .ok()?
        .grayscale()
        .thumbnail(128, 128)
        .to_rgba8();
    Some(egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    })
}

fn connection_settings() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("Studio IA").join("connections.json"))
}

fn load_connections() -> [Option<PathBuf>; 3] {
    connection_settings()
        .and_then(|path| fs::read(&path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_else(|| Provider::ALL.map(Provider::detect))
}

struct Document {
    path: PathBuf,
    saved: String,
    text: String,
    bom: bool,
    preview: Option<FilePreview>,
}

struct FilePreview {
    size: u64,
    offset: u64,
    jump: String,
}

struct PastedImage {
    name: String,
    path: PathBuf,
}

const PREVIEW_PAGE: u64 = 64 * 1024;
const EDIT_IN_MEMORY: u64 = 8 * 1024 * 1024;

fn read_file_page(path: &Path, offset: u64) -> Result<(u64, u64, String), String> {
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    let last = size.saturating_sub(1) / PREVIEW_PAGE * PREVIEW_PAGE;
    let offset = (offset / PREVIEW_PAGE * PREVIEW_PAGE).min(last);
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(PREVIEW_PAGE)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let text = if bytes.contains(&0) {
        use std::fmt::Write as _;
        let mut text = String::new();
        for (index, row) in bytes.chunks(16).enumerate() {
            let _ = write!(text, "{:012X}  ", offset + index as u64 * 16);
            for byte in row {
                let _ = write!(text, "{byte:02X} ");
            }
            text.push('\n');
        }
        text
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok((size, offset, text))
}

impl Document {
    fn open(path: PathBuf) -> Result<Self, String> {
        if fs::metadata(&path)
            .map_err(|error| error.to_string())?
            .len()
            > EDIT_IN_MEMORY
        {
            return Self::open_preview(path);
        }
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                return Self::open_preview(path);
            }
            Err(error) => return Err(error.to_string()),
        };
        if source.contains('\0') {
            return Self::open_preview(path);
        }
        let bom = source.starts_with('\u{feff}');
        let text = source.trim_start_matches('\u{feff}').to_owned();
        Ok(Self {
            path,
            saved: text.clone(),
            text,
            bom,
            preview: None,
        })
    }

    fn open_preview(path: PathBuf) -> Result<Self, String> {
        let (size, offset, text) = read_file_page(&path, 0)?;
        Ok(Self {
            path,
            saved: String::new(),
            text,
            bom: false,
            preview: Some(FilePreview {
                size,
                offset,
                jump: "1".into(),
            }),
        })
    }

    fn dirty(&self) -> bool {
        self.preview.is_none() && self.text != self.saved
    }

    fn save(&mut self) -> Result<(), String> {
        if self.preview.is_some() {
            return Err("Ce fichier est ouvert en lecture paginée.".into());
        }
        if !self.dirty() {
            return Ok(());
        }
        let current = fs::read_to_string(&self.path).map_err(|error| error.to_string())?;
        if current.trim_start_matches('\u{feff}') != self.saved
            || current.starts_with('\u{feff}') != self.bom
        {
            return Err(
                "Le fichier a changé sur le disque. Copie tes modifications avant de le rouvrir."
                    .into(),
            );
        }
        let parent = self.path.parent().ok_or("Dossier parent introuvable.")?;
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        if self.bom {
            temporary
                .write_all("\u{feff}".as_bytes())
                .map_err(|error| error.to_string())?;
        }
        temporary
            .write_all(self.text.as_bytes())
            .map_err(|error| error.to_string())?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        temporary
            .persist(&self.path)
            .map_err(|error| error.to_string())?;
        self.saved.clone_from(&self.text);
        Ok(())
    }
}

#[cfg(test)]
mod document_tests {
    use super::*;

    #[test]
    fn large_file_opens_and_seeks_without_loading_it_all() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let block = vec![b'x'; PREVIEW_PAGE as usize];
        for _ in 0..=EDIT_IN_MEMORY / PREVIEW_PAGE {
            file.write_all(&block).unwrap();
        }
        file.write_all(b"derniere page").unwrap();
        file.flush().unwrap();
        let document = Document::open(file.path().into()).unwrap();
        assert!(document.preview.is_some());
        assert_eq!(document.text.len(), PREVIEW_PAGE as usize);
        assert!(!document.dirty());
        let (_, _, last) = read_file_page(file.path(), u64::MAX).unwrap();
        assert_eq!(last, "derniere page");
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;

    fn item(label: &str, insert: Option<&str>) -> lsp::CompletionItem {
        lsp::CompletionItem {
            label: label.into(),
            detail: None,
            kind: None,
            insert_text: insert.map(str::to_owned),
            raw: serde_json::json!({}),
        }
    }

    #[test]
    fn completion_replaces_typed_fragment_and_places_cursor_after_it() {
        let (text, cursor) = apply_completion("let x = pri;", 11, &item("println!", None));
        assert_eq!(text, "let x = println!;");
        assert_eq!(cursor, 16);
        let (text, cursor) = apply_completion("a.", 2, &item("len", Some("len()")));
        assert_eq!(text, "a.len()");
        assert_eq!(cursor, 7);
    }
}

#[cfg(test)]
mod proposal_preview_tests {
    use super::*;

    #[test]
    fn preview_shows_proposed_content_or_deleted_file_contents() {
        let modified = project_diff::FileChange {
            path: "src/lib.rs".into(),
            before: Some("old".into()),
            after: Some("new".into()),
        };
        let deleted = project_diff::FileChange {
            path: "src/remove.rs".into(),
            before: Some("existing".into()),
            after: None,
        };
        assert_eq!(proposal_preview(&modified), "new");
        assert_eq!(proposal_preview(&deleted), "existing");
    }
}

struct FileTree {
    path: PathBuf,
    is_dir: bool,
    children: Option<Vec<FileTree>>,
}

impl FileTree {
    fn scan(path: &Path) -> Vec<Self> {
        let mut entries: Vec<_> = fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let kind = entry.file_type().ok()?;
                if kind.is_symlink() || entry.file_name() == ".git" {
                    return None;
                }
                Some(Self {
                    path: entry.path(),
                    is_dir: kind.is_dir(),
                    children: None,
                })
            })
            .collect();
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.path.file_name().cmp(&b.path.file_name()))
        });
        entries
    }

    fn ui(
        &mut self,
        ui: &mut egui::Ui,
        active: Option<&Path>,
        proposal: Option<&project_diff::ProjectProposal>,
        open: &mut Option<PathBuf>,
    ) {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        if self.is_dir {
            egui::CollapsingHeader::new(RichText::new(name.as_ref()).size(13.0))
                .id_salt(&self.path)
                .show(ui, |ui| {
                    for child in self.children.get_or_insert_with(|| Self::scan(&self.path)) {
                        child.ui(ui, active, proposal, open);
                    }
                });
        } else {
            let (glyph, color) = match self.path.extension().and_then(|ext| ext.to_str()) {
                Some("rs") => ("Rs", Color32::from_gray(171)),
                Some("toml" | "lock" | "json" | "yml") => ("{}", Color32::from_gray(180)),
                Some("md" | "txt") => ("Md", Color32::from_gray(188)),
                Some("js" | "cjs") => ("JS", Color32::from_gray(186)),
                Some("png" | "jpg" | "svg") => ("Im", Color32::from_gray(202)),
                _ => ("·", MUTED),
            };
            let mut row = egui::text::LayoutJob::default();
            row.append(
                glyph,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(11.0),
                    color,
                    ..Default::default()
                },
            );
            row.append(
                name.as_ref(),
                9.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(13.0),
                    color: ui.visuals().text_color(),
                    ..Default::default()
                },
            );
            if proposal.is_some_and(|proposal| {
                proposal
                    .changes
                    .iter()
                    .any(|change| proposal.root.join(&change.path) == self.path)
            }) {
                row.append(
                    "  · proposé",
                    4.0,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(11.0),
                        color: Color32::from_rgb(220, 180, 112),
                        ..Default::default()
                    },
                );
            }
            if ui
                .selectable_label(active == Some(self.path.as_path()), row)
                .on_hover_text(
                    proposal
                        .and_then(|proposal| {
                            proposal
                                .changes
                                .iter()
                                .find(|change| proposal.root.join(&change.path) == self.path)
                                .map(|_| {
                                    proposal.origin.as_ref().map_or_else(
                                        || "Fichier proposé par le workflow".to_owned(),
                                        |origin| {
                                            format!(
                                                "Proposé par {} · {}",
                                                origin.agent, origin.phase
                                            )
                                        },
                                    )
                                })
                        })
                        .unwrap_or_else(|| self.path.display().to_string()),
                )
                .clicked()
            {
                *open = Some(self.path.clone());
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TeamTab {
    Chat,
    History,
    Board,
    Journal,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Updates,
    Themes,
    Optimizer,
    AgentsSkills,
    Supabase,
    Remote,
    Rea,
    Downloads,
}
enum RemoteAction {
    Test,
    Install(String),
}
type ChatMessage = conversation_history::Message;

type ModelResult = (Provider, PathBuf, Result<Vec<models::Model>, String>);
type SupabaseAuthResult = (SupabaseAuthAction, Result<serde_json::Value, String>);

#[derive(Clone, Copy)]
enum SupabaseAuthAction {
    SignIn,
    SignUp,
}

/// One REA installer step running on a worker thread.
struct ReaJob {
    action: rea::Action,
    client: String,
    skill: bool,
    receiver: Receiver<Result<rea::Report, String>>,
}

struct SupabaseSession {
    user_id: String,
    access_token: String,
}

struct Studio {
    updater: updater::Updater,
    logo: Option<egui::TextureHandle>,
    project: PathBuf,
    tree: Vec<FileTree>,
    docs: Vec<Document>,
    lsp_clients: HashMap<lsp::Language, lsp::LspClient>,
    lsp_status: HashMap<lsp::Language, String>,
    /// Diagnostics keyed by `lsp::normalize_uri`.
    lsp_diagnostics: HashMap<String, Vec<lsp::Diagnostic>>,
    lsp_completion_request: Option<(u64, usize)>,
    lsp_completions: Vec<lsp::CompletionItem>,
    lsp_completion_anchor: usize,
    lsp_action_request: Option<u64>,
    lsp_actions: Vec<lsp::CodeAction>,
    /// Normalized URI of the document the suggestion lists belong to.
    lsp_popup_uri: String,
    lsp_editor_id: Option<egui::Id>,
    active: Option<usize>,
    file_history: Vec<PathBuf>,
    tree_generation: u64,
    show_new_folder: bool,
    new_folder_name: String,
    history_cursor: usize,
    filter: String,
    connections: [Option<PathBuf>; 3],
    quotas: [String; 3],
    quota_updates: Vec<Receiver<(Provider, String)>>,
    cli_install: Option<Receiver<(Provider, Result<Option<PathBuf>, String>)>>,
    cli_install_status: [String; 3],
    agents: Vec<Agent>,
    director: Provider,
    model: String,
    catalogues: [Vec<models::Model>; 3],
    catalogue_notes: [String; 3],
    catalogue_requested: [bool; 3],
    catalogue_updates: Vec<Receiver<ModelResult>>,
    custom_model: bool,
    effort: u8,
    debate: bool,
    team_mode: bool,
    apply: bool,
    fallback: bool,
    timeout: u64,
    integrations: Integrations,
    task: String,
    pasted_images: Vec<PastedImage>,
    chat: Vec<ChatMessage>,
    conversations: Vec<conversation_history::Conversation>,
    active_conversation: String,
    steps: Vec<Step>,
    selected_step: Option<usize>,
    journal: Vec<String>,
    sessions: Vec<sessions::Session>,
    session_preview: usize,
    discovery: Option<Receiver<Vec<sessions::Session>>>,
    discovered: bool,
    events: Option<Receiver<Event>>,
    pending_proposal: Option<project_diff::ProjectProposal>,
    selected_diff: usize,
    previous_run: Option<Run>,
    tasks: Vec<queue::Item>,
    active_task: Option<usize>,
    proposal_task: Option<usize>,
    show_tasks: bool,
    retrying: bool,
    status: String,
    error: bool,
    show_files: bool,
    show_team: bool,
    show_output: bool,
    show_connections: bool,
    show_agents: bool,
    show_sessions: bool,
    show_settings: bool,
    settings_tab: SettingsTab,
    settings_search: String,
    supabase_status: String,
    supabase_email: String,
    supabase_password: String,
    supabase_auth_status: String,
    supabase_session: Option<SupabaseSession>,
    supabase_auth_updates: Vec<Receiver<SupabaseAuthResult>>,
    supabase_sync_status: String,
    supabase_sync_enabled: bool,
    supabase_sync_updates: Vec<Receiver<Result<(), String>>>,
    supabase_upload_status: String,
    supabase_upload_updates: Vec<Receiver<Result<usize, String>>>,
    settings: settings::Settings,
    catalog: studio_builder::Catalog,
    selected_skills: Vec<String>,
    remote_status: String,
    rea_status: String,
    rea_process: Option<std::process::Child>,
    rea_confirming_setup: bool,
    rea_skill: bool,
    rea_tool: rea::Tool,
    rea_job: Option<ReaJob>,
    rea_report: Option<(rea::Action, Result<rea::Report, String>)>,
    /// Client and skill choice of the last successful preview.
    rea_previewed: Option<(String, bool)>,
    rea_confirming_apply: bool,
    remote_updates: Vec<Receiver<Result<String, String>>>,
    download_url: String,
    download_filename: String,
    download_status: String,
    download_updates: Vec<Receiver<Result<PathBuf, String>>>,
    search: String,
    show_palette: bool,
    palette_ready: bool,
    palette_index: usize,
    confirm_remote_install: bool,
    tab: TeamTab,
}

impl Studio {
    fn selected_route(&self) -> optimizer::Route {
        self.settings
            .custom_preset
            .as_ref()
            .and_then(|name| {
                self.catalog
                    .presets
                    .iter()
                    .find(|preset| &preset.name == name)
            })
            .map(|preset| optimizer::Route {
                effort: preset.effort.min(2),
                timeout_secs: preset.timeout_secs.clamp(20, 300),
                fallback: preset.fallback,
            })
            .unwrap_or_else(|| self.settings.preset.route())
    }

    fn new(logo: Option<egui::TextureHandle>) -> Self {
        let (settings, settings_error) = match settings::load() {
            Ok(settings) => (settings, None),
            Err(error) => (settings::Settings::default(), Some(error)),
        };
        let (catalog, catalog_error) = match studio_builder::load() {
            Ok(catalog) => (catalog, None),
            Err(error) => (studio_builder::Catalog::default(), Some(error)),
        };
        let (mut conversations, history_error) = match conversation_history::load() {
            Ok(conversations) => (conversations, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        if conversations.is_empty() {
            conversations.push(conversation_history::Conversation::new());
        }
        conversations.sort_by_key(|conversation| conversation.updated_at);
        let active_conversation = conversations
            .last()
            .map(|conversation| conversation.id.clone())
            .unwrap_or_default();
        let chat = conversations
            .last()
            .map(|conversation| conversation.messages.clone())
            .unwrap_or_default();
        let startup_error = [settings_error, catalog_error, history_error]
            .into_iter()
            .flatten()
            .next();
        let has_startup_error = startup_error.is_some();
        let supabase_status = match supabase::Config::from_environment() {
            Ok(config) => config.status(),
            Err(error) => error,
        };
        let project = env::args_os()
            .nth(1)
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .or_else(|| env::current_dir().ok())
            .unwrap_or_default();
        Self {
            tree: FileTree::scan(&project),
            project,
            logo,
            docs: Vec::new(),
            lsp_clients: HashMap::new(),
            lsp_status: HashMap::new(),
            lsp_diagnostics: HashMap::new(),
            lsp_completion_request: None,
            lsp_completions: Vec::new(),
            lsp_completion_anchor: 0,
            lsp_action_request: None,
            lsp_actions: Vec::new(),
            lsp_popup_uri: String::new(),
            lsp_editor_id: None,
            active: None,
            file_history: Vec::new(),
            tree_generation: 0,
            show_new_folder: false,
            new_folder_name: String::new(),
            history_cursor: 0,
            filter: String::new(),
            connections: load_connections(),
            quotas: std::array::from_fn(|_| "Quota non vérifié".into()),
            quota_updates: Vec::new(),
            cli_install: None,
            cli_install_status: std::array::from_fn(|_| String::new()),
            agents: vec![
                Agent {
                    name: "Vérification".into(),
                    provider: Provider::Gemini,
                    model: settings.selected_models[Provider::Codex as usize].clone(),
                    role: "Identifier les risques et les tests utiles.".into(),
                    instructions: String::new(),
                    effort: None,
                    allow_tools: false,
                },
                Agent {
                    name: "Architecture".into(),
                    provider: Provider::Codex,
                    model: String::new(),
                    role: "Proposer une implémentation et comparer les compromis.".into(),
                    instructions: String::new(),
                    effort: None,
                    allow_tools: false,
                },
            ],
            director: Provider::Codex,
            model: String::new(),
            catalogues: [Vec::new(), Vec::new(), models::claude_aliases()],
            catalogue_notes: std::array::from_fn(|_| String::new()),
            catalogue_requested: [false; 3],
            catalogue_updates: Vec::new(),
            custom_model: !settings.selected_models[Provider::Codex as usize].is_empty(),
            effort: 1,
            debate: true,
            team_mode: false,
            apply: false,
            fallback: false,
            timeout: 120,
            integrations: Integrations::default(),
            task: String::new(),
            pasted_images: Vec::new(),
            chat,
            conversations,
            active_conversation,
            steps: Vec::new(),
            selected_step: None,
            journal: Vec::new(),
            sessions: Vec::new(),
            session_preview: 0,
            discovery: None,
            discovered: false,
            events: None,
            pending_proposal: None,
            selected_diff: 0,
            previous_run: None,
            tasks: queue::load().unwrap_or_default(),
            active_task: None,
            proposal_task: None,
            show_tasks: false,
            retrying: false,
            status: startup_error.unwrap_or_else(|| "Prêt".into()),
            error: has_startup_error,
            show_files: true,
            show_team: true,
            show_output: true,
            show_connections: false,
            show_agents: false,
            show_sessions: false,
            show_settings: false,
            settings_tab: SettingsTab::Themes,
            settings_search: String::new(),
            supabase_status,
            supabase_email: String::new(),
            supabase_password: String::new(),
            supabase_auth_status: "Non connecté".into(),
            supabase_session: None,
            supabase_auth_updates: Vec::new(),
            supabase_sync_status: String::new(),
            supabase_sync_enabled: false,
            supabase_sync_updates: Vec::new(),
            supabase_upload_status: String::new(),
            supabase_upload_updates: Vec::new(),
            settings,
            catalog,
            selected_skills: Vec::new(),
            updater: updater::Updater::start(),
            remote_status: String::new(),
            rea_status: String::new(),
            rea_process: None,
            rea_confirming_setup: false,
            rea_skill: true,
            rea_tool: rea::Tool::Ghidra,
            rea_job: None,
            rea_report: None,
            rea_previewed: None,
            rea_confirming_apply: false,
            remote_updates: Vec::new(),
            download_url: String::new(),
            download_filename: String::new(),
            download_status: String::new(),
            download_updates: Vec::new(),
            search: String::new(),
            show_palette: false,
            palette_ready: false,
            palette_index: 0,
            confirm_remote_install: false,
            tab: TeamTab::Chat,
        }
    }

    fn status(&mut self, text: impl Into<String>, error: bool) {
        self.status = text.into();
        self.error = error;
    }

    fn open_lsp_document(&mut self, path: &Path, text: &str) {
        let Some(language) = lsp::Language::for_path(path) else {
            return;
        };
        if !self.lsp_clients.contains_key(&language) {
            match lsp::LspClient::start(language, Some(self.project.clone())) {
                Ok(client) => {
                    self.lsp_clients.insert(language, client);
                    self.lsp_status
                        .insert(language, "Démarrage du serveur…".into());
                }
                Err(error) => {
                    self.lsp_status.insert(
                        language,
                        format!("Impossible de démarrer le client : {error}"),
                    );
                    return;
                }
            }
        }
        if let Some(client) = self.lsp_clients.get(&language)
            && let Err(error) = client.open_document(path, text.to_owned())
        {
            self.lsp_status
                .insert(language, format!("Erreur d’ouverture : {error}"));
        }
    }

    fn change_lsp_document(&mut self, path: &Path, text: String) {
        let Some(language) = lsp::Language::for_path(path) else {
            return;
        };
        if let Some(client) = self.lsp_clients.get(&language)
            && let Err(error) = client.change_document(path, text)
        {
            self.lsp_status
                .insert(language, format!("Erreur de synchronisation : {error}"));
        }
    }

    fn poll_lsp(&mut self, ctx: &egui::Context) {
        let languages: Vec<_> = self.lsp_clients.keys().copied().collect();
        for language in languages {
            let events = self
                .lsp_clients
                .get_mut(&language)
                .map(lsp::LspClient::poll_events)
                .unwrap_or_default();
            for event in events {
                match event {
                    lsp::LspEvent::Status(status) => {
                        let message = match status {
                            lsp::LspStatus::Starting { executable, .. } => {
                                format!("Démarrage de {executable}…")
                            }
                            lsp::LspStatus::Ready { .. } => "Serveur prêt".into(),
                            lsp::LspStatus::Unavailable {
                                executable,
                                message,
                                ..
                            } => format!("{executable} indisponible : {message}"),
                            lsp::LspStatus::Failed { message, .. } => {
                                format!("Erreur du serveur : {message}")
                            }
                            lsp::LspStatus::Stopped { .. } => "Serveur arrêté".into(),
                        };
                        self.lsp_status.insert(language, message);
                    }
                    lsp::LspEvent::Diagnostics(diagnostics) => {
                        self.lsp_diagnostics.insert(
                            lsp::normalize_uri(&diagnostics.uri),
                            diagnostics.diagnostics,
                        );
                    }
                    lsp::LspEvent::RequestFailed {
                        request_id,
                        message,
                    } => {
                        if self.lsp_completion_request.map(|(id, _)| id) == Some(request_id) {
                            self.lsp_completion_request = None;
                        }
                        if self.lsp_action_request == Some(request_id) {
                            self.lsp_action_request = None;
                        }
                        self.lsp_status
                            .insert(language, format!("Erreur LSP : {message}"));
                    }
                    lsp::LspEvent::Error(message) => {
                        self.lsp_status
                            .insert(language, format!("Erreur LSP : {message}"));
                    }
                    lsp::LspEvent::Completions(response) => {
                        if let Some((id, anchor)) = self.lsp_completion_request
                            && id == response.request_id
                        {
                            self.lsp_completion_request = None;
                            self.lsp_completion_anchor = anchor;
                            self.lsp_popup_uri = lsp::normalize_uri(&response.uri);
                            self.lsp_actions.clear();
                            self.lsp_completions = response.items.into_iter().take(50).collect();
                            if self.lsp_completions.is_empty() {
                                self.lsp_status
                                    .insert(language, "Aucune complétion disponible".into());
                            }
                        }
                    }
                    lsp::LspEvent::CodeActions(response) => {
                        if self.lsp_action_request == Some(response.request_id) {
                            self.lsp_action_request = None;
                            self.lsp_popup_uri = lsp::normalize_uri(&response.uri);
                            self.lsp_completions.clear();
                            self.lsp_actions = response.actions;
                            if self.lsp_actions.is_empty() {
                                self.lsp_status
                                    .insert(language, "Aucune action de code disponible".into());
                            }
                        }
                    }
                }
            }
        }
        if !self.lsp_clients.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    fn start_rea_job(&mut self, action: rea::Action) {
        if self.rea_job.is_some() {
            return;
        }
        let project = self.project.clone();
        let client = self.settings.rea_client.clone();
        let skill = self.rea_skill;
        let (sender, receiver) = mpsc::channel();
        self.rea_report = None;
        self.rea_job = Some(ReaJob {
            action,
            client: client.clone(),
            skill,
            receiver,
        });
        thread::spawn(move || {
            let result = rea::run(&project, action, &client, skill, Duration::from_secs(300));
            let _ = sender.send(result);
        });
    }

    fn poll_rea_job(&mut self, ctx: &egui::Context) {
        let Some(job) = self.rea_job.take() else {
            return;
        };
        let result = match job.receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                self.rea_job = Some(job);
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err("L’étape REA s’est interrompue.".into()),
        };
        if job.action == rea::Action::Preview {
            let planned = result.as_ref().is_ok_and(|report| report.ok);
            self.rea_previewed = planned.then(|| (job.client.clone(), job.skill));
        }
        self.rea_report = Some((job.action, result));
    }

    fn start_supabase_auth(&mut self, action: SupabaseAuthAction) {
        let config = match supabase::Config::from_environment() {
            Ok(config) => config,
            Err(error) => {
                self.supabase_auth_status = error;
                return;
            }
        };
        let email = self.supabase_email.trim().to_owned();
        let password = std::mem::take(&mut self.supabase_password);
        if email.is_empty() || password.is_empty() {
            self.supabase_auth_status = "Saisis ton adresse e-mail et ton mot de passe.".into();
            return;
        }

        let (sender, receiver) = mpsc::channel();
        self.supabase_auth_updates.push(receiver);
        self.supabase_auth_status = match action {
            SupabaseAuthAction::SignIn => "Connexion en cours…".into(),
            SupabaseAuthAction::SignUp => "Création du compte…".into(),
        };
        thread::spawn(move || {
            let result = match action {
                SupabaseAuthAction::SignIn => config.auth_sign_in(&email, &password),
                SupabaseAuthAction::SignUp => config.auth_sign_up(&email, &password),
            };
            let _ = sender.send((action, result));
        });
    }

    fn poll_supabase_auth(&mut self) {
        let mut pending = Vec::new();
        let mut completed = Vec::new();
        for receiver in self.supabase_auth_updates.drain(..) {
            match receiver.try_recv() {
                Ok(result) => completed.push(result),
                Err(mpsc::TryRecvError::Empty) => pending.push(receiver),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.supabase_auth_status = "La requête de connexion s’est interrompue.".into();
                }
            }
        }
        self.supabase_auth_updates = pending;
        for (action, result) in completed {
            match result {
                Ok(value) => {
                    let access_token = value
                        .get("access_token")
                        .and_then(serde_json::Value::as_str);
                    let user_id = value
                        .get("user")
                        .and_then(|user| user.get("id"))
                        .and_then(serde_json::Value::as_str);
                    if let (Some(access_token), Some(user_id)) = (access_token, user_id) {
                        self.supabase_session = Some(SupabaseSession {
                            user_id: user_id.to_owned(),
                            access_token: access_token.to_owned(),
                        });
                        self.supabase_auth_status =
                            "Connecté. La session reste en mémoire uniquement.".into();
                    } else if matches!(action, SupabaseAuthAction::SignUp) {
                        self.supabase_auth_status =
                            "Compte créé si l’e-mail est valide. Vérifie ta boîte mail puis connecte-toi.".into();
                    } else {
                        self.supabase_auth_status = "Réponse d’authentification incomplète.".into();
                    }
                }
                Err(error) => self.supabase_auth_status = error,
            }
        }
    }

    fn sync_conversations(&mut self, conversations: Vec<conversation_history::Conversation>) {
        let Some(session) = self.supabase_session.as_ref() else {
            self.supabase_sync_status = "Connecte-toi avant de synchroniser.".into();
            return;
        };
        let config = match supabase::Config::from_environment() {
            Ok(config) => config,
            Err(error) => {
                self.supabase_sync_status = error;
                return;
            }
        };
        let access_token = session.access_token.clone();
        let user_id = session.user_id.clone();
        let (sender, receiver) = mpsc::channel();
        self.supabase_sync_updates.push(receiver);
        self.supabase_sync_status = "Synchronisation des conversations…".into();
        thread::spawn(move || {
            let result = conversations.into_iter().try_for_each(|conversation| {
                let messages = serde_json::to_value(&conversation.messages)
                    .map_err(|error| error.to_string())?;
                config.upsert_conversation(
                    &access_token,
                    &user_id,
                    &conversation.id,
                    &conversation.title,
                    &messages,
                )
            });
            let _ = sender.send(result);
        });
    }

    fn poll_supabase_sync(&mut self) {
        let mut pending = Vec::new();
        let mut completed = Vec::new();
        for receiver in self.supabase_sync_updates.drain(..) {
            match receiver.try_recv() {
                Ok(result) => completed.push(result),
                Err(mpsc::TryRecvError::Empty) => pending.push(receiver),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.supabase_sync_status = "La synchronisation s’est interrompue.".into();
                }
            }
        }
        self.supabase_sync_updates = pending;
        for result in completed {
            self.supabase_sync_status = match result {
                Ok(()) => "Conversations synchronisées.".into(),
                Err(error) => format!("Synchronisation refusée : {error}"),
            };
        }
    }

    fn upload_pasted_images(&mut self) {
        let Some(session) = self.supabase_session.as_ref() else {
            self.supabase_upload_status = "Connecte-toi avant de téléverser les images.".into();
            return;
        };
        let config = match supabase::Config::from_environment() {
            Ok(config) => config,
            Err(error) => {
                self.supabase_upload_status = error;
                return;
            }
        };
        let mut total_bytes = 0u64;
        let mut images = Vec::new();
        for image in &self.pasted_images {
            let metadata = match fs::metadata(&image.path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    self.supabase_upload_status =
                        format!("Pièce jointe inaccessible {} : {error}", image.name);
                    return;
                }
            };
            total_bytes = total_bytes.saturating_add(metadata.len());
            if metadata.len() > 32 * 1024 * 1024 || total_bytes > 32 * 1024 * 1024 {
                self.supabase_upload_status =
                    "Limite de téléversement : 32 Mio au total et par image.".into();
                return;
            }
            match fs::read(&image.path) {
                Ok(bytes) => images.push((image.name.clone(), bytes)),
                Err(error) => {
                    self.supabase_upload_status = format!(
                        "Lecture de la pièce jointe impossible {} : {error}",
                        image.name
                    );
                    return;
                }
            }
        }
        if images.is_empty() {
            self.supabase_upload_status = "Aucune image à téléverser.".into();
            return;
        }

        let access_token = session.access_token.clone();
        let user_id = session.user_id.clone();
        let (sender, receiver) = mpsc::channel();
        self.supabase_upload_updates.push(receiver);
        self.supabase_upload_status = "Téléversement des images…".into();
        thread::spawn(move || {
            let result = images
                .into_iter()
                .try_fold(0usize, |uploaded, (name, bytes)| {
                    config.upload_attachment(
                        &access_token,
                        &format!("{user_id}/{name}"),
                        &bytes,
                    )?;
                    Ok(uploaded + 1)
                });
            let _ = sender.send(result);
        });
    }

    fn poll_supabase_uploads(&mut self) {
        let mut pending = Vec::new();
        let mut completed = Vec::new();
        for receiver in self.supabase_upload_updates.drain(..) {
            match receiver.try_recv() {
                Ok(result) => completed.push(result),
                Err(mpsc::TryRecvError::Empty) => pending.push(receiver),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.supabase_upload_status = "Le téléversement s’est interrompu.".into();
                }
            }
        }
        self.supabase_upload_updates = pending;
        for result in completed {
            self.supabase_upload_status = match result {
                Ok(count) => format!("{count} image(s) téléversée(s) dans le bucket privé."),
                Err(error) => format!("Téléversement refusé : {error}"),
            };
        }
    }

    fn poll_pasted_image(&mut self, ctx: &egui::Context) {
        let paste_requested =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::V));
        if !paste_requested {
            return;
        }

        let mut clipboard = match arboard::Clipboard::new() {
            Ok(clipboard) => clipboard,
            Err(error) => {
                self.status(
                    format!("Impossible d’accéder au presse-papiers : {error}"),
                    true,
                );
                return;
            }
        };
        let image = match clipboard.get_image() {
            Ok(image) => image,
            Err(_) => return,
        };
        if image.width == 0
            || image.height == 0
            || image.bytes.len() != image.width.saturating_mul(image.height).saturating_mul(4)
        {
            self.status(
                String::from("Format d’image du presse-papiers non pris en charge"),
                true,
            );
            return;
        }

        let Some(parent) = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("Studio IA").join("attachments"))
        else {
            self.status("LOCALAPPDATA est indisponible", true);
            return;
        };
        if let Err(error) = fs::create_dir_all(&parent) {
            self.status(
                format!("Impossible de créer le dossier des pièces jointes : {error}"),
                true,
            );
            return;
        }
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let name = format!("Pasted Image-{timestamp}.png");
        let path = parent.join(&name);
        let rgba = image::RgbaImage::from_raw(
            image.width as u32,
            image.height as u32,
            image.bytes.into_owned(),
        );
        let Some(rgba) = rgba else {
            self.status("Image du presse-papiers invalide", true);
            return;
        };
        if let Err(error) = rgba.save_with_format(&path, image::ImageFormat::Png) {
            self.status(
                format!("Impossible d’enregistrer la pièce jointe : {error}"),
                true,
            );
            return;
        }

        self.task
            .push_str(if self.task.is_empty() { "" } else { "\n" });
        self.task.push_str(&format!("#attachment:{name}"));
        self.pasted_images.push(PastedImage { name, path });
        self.status("Image collée ajoutée aux pièces jointes", false);
    }

    fn save_conversations(&mut self) {
        if let Err(error) = conversation_history::save(&self.conversations) {
            self.status(
                format!("Historique des conversations non enregistré : {error}"),
                true,
            );
        }
    }

    fn append_to_conversation(&mut self, id: &str, message: ChatMessage) {
        let updated = if let Some(conversation) = self
            .conversations
            .iter_mut()
            .find(|conversation| conversation.id == id)
        {
            conversation.push(message);
            if self.active_conversation == id {
                self.chat.clone_from(&conversation.messages);
            }
            Some(conversation.clone())
        } else {
            None
        };
        if let Some(conversation) = updated {
            self.save_conversations();
            if self.supabase_sync_enabled {
                self.sync_conversations(vec![conversation]);
            }
        }
    }

    fn new_conversation(&mut self) {
        let conversation = conversation_history::Conversation::new();
        self.active_conversation.clone_from(&conversation.id);
        self.chat.clear();
        self.conversations.push(conversation);
        self.save_conversations();
        self.steps.clear();
        self.journal.clear();
        self.selected_step = None;
        self.previous_run = None;
        self.tab = TeamTab::Chat;
    }

    fn open_conversation(&mut self, id: &str) {
        if let Some(conversation) = self
            .conversations
            .iter()
            .find(|conversation| conversation.id == id)
        {
            self.active_conversation.clone_from(&conversation.id);
            self.chat.clone_from(&conversation.messages);
            self.steps.clear();
            self.journal.clear();
            self.selected_step = None;
            self.previous_run = None;
            self.tab = TeamTab::Chat;
            self.show_team = true;
        }
    }

    fn open_folder(&mut self) {
        if self.pending_proposal.is_some() {
            self.status(
                "Applique ou refuse l’aperçu avant de changer de projet.",
                true,
            );
            return;
        }
        if self.events.is_some() {
            self.status(
                "Attends la fin du message avant de changer de projet.",
                true,
            );
            return;
        }
        if self.docs.iter().any(Document::dirty) {
            self.status(
                "Enregistre les fichiers modifiés avant de changer de projet.",
                true,
            );
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .set_directory(&self.project)
            .pick_folder()
        {
            self.lsp_clients.clear();
            self.lsp_status.clear();
            self.lsp_diagnostics.clear();
            self.tree = FileTree::scan(&path);
            self.project = path;
            self.docs.clear();
            self.active = None;
            self.file_history.clear();
            self.history_cursor = 0;
            self.new_conversation();
            for session in &mut self.sessions {
                session.attached = false;
            }
            self.tab = TeamTab::Chat;
            self.status("Dossier ouvert", false);
        }
    }

    fn open_file(&mut self, path: PathBuf) {
        if self.activate_file(path.clone())
            && self.file_history.get(self.history_cursor) != Some(&path)
        {
            self.file_history.truncate(self.history_cursor + 1);
            self.file_history.push(path);
            self.history_cursor = self.file_history.len() - 1;
        }
    }

    fn navigate_files(&mut self, offset: isize) {
        let Some(next) = self.history_cursor.checked_add_signed(offset) else {
            return;
        };
        if let Some(path) = self.file_history.get(next).cloned()
            && self.activate_file(path)
        {
            self.history_cursor = next;
        }
    }

    fn activate_file(&mut self, path: PathBuf) -> bool {
        if let Some(index) = self.docs.iter().position(|doc| doc.path == path) {
            self.active = Some(index);
            return true;
        }
        match Document::open(path) {
            Ok(doc) => {
                if doc.preview.is_none() {
                    self.open_lsp_document(&doc.path, &doc.text);
                }
                self.active = Some(self.docs.len());
                self.docs.push(doc);
                self.status("Fichier ouvert", false);
                true
            }
            Err(error) => {
                self.status(error, true);
                false
            }
        }
    }

    fn new_file(&mut self) {
        if self.events.is_some() {
            self.status("Attends la fin du message avant de créer un fichier.", true);
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .set_directory(&self.project)
            .save_file()
        else {
            return;
        };
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {
                self.tree = FileTree::scan(&self.project);
                self.open_file(path);
            }
            Err(error) => self.status(format!("Fichier non créé : {error}"), true),
        }
    }

    fn save(&mut self) {
        if let Some(index) = self.active {
            match self.docs[index].save() {
                Ok(()) => self.status("Fichier enregistré", false),
                Err(error) => self.status(error, true),
            }
        }
    }

    fn apply_proposal(&mut self, selected: Option<usize>) {
        let Some(proposal) = self.pending_proposal.clone() else {
            return;
        };
        let indices = selected
            .map(|index| vec![index])
            .unwrap_or_else(|| (0..proposal.changes.len()).collect());
        if self.docs.iter().any(|doc| {
            doc.dirty()
                && indices
                    .iter()
                    .any(|index| doc.path == proposal.root.join(&proposal.changes[*index].path))
        }) {
            self.status(
                "Enregistre ou ferme les fichiers ouverts modifiés avant d’appliquer le diff.",
                true,
            );
            return;
        }
        let application = if selected.is_some() {
            proposal.apply_changes(&indices)
        } else {
            proposal.apply()
        };
        match application {
            Ok(()) => {
                for index in &indices {
                    let change = &proposal.changes[*index];
                    let path = proposal.root.join(&change.path);
                    if let Some(index) = self.docs.iter().position(|doc| doc.path == path) {
                        if let Some(contents) = &change.after {
                            self.docs[index].text.clone_from(contents);
                            self.docs[index].saved.clone_from(contents);
                            self.change_lsp_document(&path, contents.clone());
                        } else {
                            let path = self.docs[index].path.clone();
                            if let Some(language) = lsp::Language::for_path(&path) {
                                if let Some(client) = self.lsp_clients.get(&language) {
                                    let _ = client.close_document(&path);
                                }
                                self.lsp_diagnostics
                                    .remove(&lsp::normalize_uri(&lsp::path_to_file_uri(&path)));
                            }
                            self.docs.remove(index);
                            self.active = match self.active {
                                Some(active) if active == index => self.docs.len().checked_sub(1),
                                Some(active) if active > index => Some(active - 1),
                                active => active,
                            };
                        }
                    }
                }
                if let Some(pending) = &mut self.pending_proposal {
                    for index in indices.iter().rev() {
                        pending.changes.remove(*index);
                    }
                }
                if self
                    .pending_proposal
                    .as_ref()
                    .is_some_and(|pending| pending.changes.is_empty())
                {
                    self.pending_proposal = None;
                    self.clear_saved_proposal();
                } else {
                    self.selected_diff = self.pending_proposal.as_ref().map_or(0, |pending| {
                        self.selected_diff.min(pending.changes.len() - 1)
                    });
                    self.save_pending_proposal();
                }
                self.tree = FileTree::scan(&self.project);
                self.status(format!("{} fichier(s) appliqué(s).", indices.len()), false);
            }
            Err(error) => self.status(error, true),
        }
    }

    fn reject_proposal(&mut self) {
        self.pending_proposal = None;
        self.clear_saved_proposal();
        self.selected_diff = 0;
        self.status(
            "Modifications proposées rejetées; le projet reste inchangé.",
            false,
        );
    }

    fn reject_selected_change(&mut self, selected: usize) {
        if let Some(pending) = &mut self.pending_proposal
            && selected < pending.changes.len()
        {
            let path = pending.changes.remove(selected).path;
            if pending.changes.is_empty() {
                self.pending_proposal = None;
                self.clear_saved_proposal();
            } else {
                self.selected_diff = selected.min(pending.changes.len() - 1);
                self.save_pending_proposal();
            }
            self.status(
                format!("Modification de {} rejetée.", path.display()),
                false,
            );
        }
    }

    fn launch(&mut self) {
        if self.pending_proposal.is_some() {
            self.status(
                "Applique ou refuse l’aperçu précédent avant une nouvelle tâche.",
                true,
            );
            return;
        }
        if self.task.trim().is_empty() {
            return;
        }
        if self.connections[self.director as usize].is_none() {
            self.show_connections = true;
            self.status("Configure la connexion du coordinateur.", true);
            return;
        }
        if self.apply && self.connections[Provider::Codex as usize].is_none() {
            self.status(
                "Choisis un exécutable Codex pour autoriser les modifications.",
                true,
            );
            return;
        }
        if self.apply && self.docs.iter().any(Document::dirty) {
            self.status(
                "Enregistre les fichiers ouverts avant de lancer une modification.",
                true,
            );
            return;
        }
        let specialists = self
            .agents
            .iter()
            .filter(|agent| {
                self.team_mode
                    && !agent.name.trim().is_empty()
                    && !agent.role.trim().is_empty()
                    && self.connections[agent.provider as usize].is_some()
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut names = std::collections::HashSet::new();
        if specialists
            .iter()
            .any(|agent| agent.name == "Renfort" || !names.insert(&agent.name))
        {
            self.status(
                "Utilise un nom différent pour chaque spécialiste. Renfort est réservé.",
                true,
            );
            return;
        }
        let prior_chat = self
            .chat
            .iter()
            .rev()
            .take(10)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|message| format!("{}\n{}", message.label, sessions::tail(&message.text, 1100)))
            .collect::<Vec<_>>()
            .join("\n\n");
        let attached = self
            .sessions
            .iter()
            .filter(|session| session.attached)
            .take(3)
            .map(|session| {
                format!(
                    "{}\n{}",
                    session.title,
                    sessions::tail(&session.transcript, 4200)
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let history = [prior_chat, attached]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let skill_context = self
            .catalog
            .skills
            .iter()
            .filter(|skill| skill.active && self.selected_skills.contains(&skill.name))
            .map(|skill| {
                format!(
                    "### {}\n{}\n{}",
                    skill.name, skill.description, skill.instructions
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let task = if skill_context.is_empty() {
            self.task.trim().to_owned()
        } else {
            format!(
                "{}\n\nCompétences activées (consignes) :\n{}",
                self.task.trim(),
                skill_context
            )
        };
        let run = Run {
            project: self.project.clone(),
            task,
            history,
            director: Agent {
                name: "Coordinateur".into(),
                provider: self.director,
                model: self.model.clone(),
                role: String::new(),
                instructions: self.catalog.project_instructions.clone(),
                effort: None,
                allow_tools: true,
            },
            specialists,
            connections: self.connections.clone(),
            debate: self.team_mode && self.debate,
            apply: self.apply,
            timeout: Duration::from_secs(self.timeout),
            effort: self.effort,
            fallback: self.fallback,
            integrations: self.integrations.clone(),
            quota_blocked: Default::default(),
            control: Default::default(),
            checkpoint: Vec::new(),
            images: self
                .pasted_images
                .iter()
                .filter(|image| self.task.contains(&format!("#attachment:{}", image.name)))
                .map(|image| image.path.clone())
                .collect(),
            model_efforts: self.catalogues[Provider::Codex as usize]
                .iter()
                .map(|model| (model.id.clone(), model.efforts.clone()))
                .collect(),
        };
        for session in &mut self.sessions {
            session.attached = false;
        }
        let conversation_id = self.active_conversation.clone();
        let user_message = std::mem::take(&mut self.task);
        // The files now belong to the queued task; the composer starts clean.
        self.pasted_images.clear();
        self.append_to_conversation(
            &conversation_id,
            ChatMessage {
                label: "Vous".into(),
                text: user_message,
                user: true,
            },
        );
        self.tab = TeamTab::Chat;
        self.tasks.push(queue::Item {
            run,
            state: queue::State::Pending,
            proposal: None,
            conversation_id,
        });
        self.save_tasks();
        if self.events.is_some() {
            self.status("Tâche ajoutée à la file.", false);
        }
    }

    fn save_tasks(&mut self) {
        if let Err(error) = queue::save(&self.tasks) {
            self.status(
                format!("Historique des tâches non enregistré : {error}"),
                true,
            );
        }
    }

    fn clear_saved_proposal(&mut self) {
        if let Some(task) = self.proposal_task.take() {
            self.tasks[task].proposal = None;
            self.save_tasks();
        }
    }

    fn save_pending_proposal(&mut self) {
        if let (Some(task), Some(proposal)) = (self.proposal_task, &self.pending_proposal) {
            self.tasks[task].proposal = Some(proposal.clone());
            self.save_tasks();
        }
    }

    fn tasks_window(&mut self, ctx: &egui::Context) {
        use queue::State;
        let mut open = self.show_tasks;
        let mut changed = false;
        let mut proposal_action = None;
        egui::Window::new("File de tâches")
            .open(&mut open)
            .default_width(560.0)
            .show(ctx, |ui| {
                if self.tasks.is_empty() {
                    ui.label("Les prochains messages apparaîtront ici.");
                }
                egui::ScrollArea::vertical()
                    .max_height(430.0)
                    .show(ui, |ui| {
                        for (index, item) in self.tasks.iter_mut().enumerate().rev() {
                            ui.group(|ui| {
                                let title: String = item
                                    .run
                                    .task
                                    .lines()
                                    .next()
                                    .unwrap_or_default()
                                    .chars()
                                    .take(78)
                                    .collect();
                                ui.label(RichText::new(title).strong());
                                ui.label(format!(
                                    "{} · {} étape(s) enregistrée(s)",
                                    item.state.label(),
                                    item.run.checkpoint.len()
                                ));
                                ui.label(
                                    RichText::new(item.run.project.display().to_string())
                                        .small()
                                        .color(MUTED),
                                );
                                if !item.run.checkpoint.is_empty() {
                                    ui.collapsing("Rapports enregistrés", |ui| {
                                        for report in &item.run.checkpoint {
                                            ui.collapsing(
                                                format!("{} · {}", report.agent, report.phase),
                                                |ui| {
                                                    ui.label(&report.report);
                                                },
                                            );
                                        }
                                    });
                                }
                                ui.horizontal_wrapped(|ui| {
                                    let state =
                                        item.run.control.load(std::sync::atomic::Ordering::Relaxed);
                                    if item.state == State::Running && state != 0 {
                                        ui.label(if state == engine::PAUSE {
                                            "Pause après l’appel en cours…"
                                        } else {
                                            "Annulation en cours…"
                                        });
                                    }
                                    if (item.state == State::Pending
                                        || (item.state == State::Running && state == 0))
                                        && ui.button("Pause").clicked()
                                    {
                                        if item.state == State::Running {
                                            item.run.control.store(
                                                engine::PAUSE,
                                                std::sync::atomic::Ordering::Relaxed,
                                            );
                                        } else {
                                            item.state = State::Paused;
                                        }
                                        changed = true;
                                    }
                                    if matches!(item.state, State::Paused | State::Failed)
                                        && ui.button("Reprendre").clicked()
                                    {
                                        item.state = State::Pending;
                                        changed = true;
                                    }
                                    if matches!(
                                        item.state,
                                        State::Pending | State::Paused | State::Running
                                    ) && state != engine::CANCEL
                                        && ui.button("Annuler").clicked()
                                    {
                                        if item.state == State::Running {
                                            item.run.control.store(
                                                engine::CANCEL,
                                                std::sync::atomic::Ordering::Relaxed,
                                            );
                                        } else {
                                            item.state = State::Cancelled;
                                        }
                                        changed = true;
                                    }
                                    if item.proposal.is_some()
                                        && self.project == item.run.project
                                        && self.events.is_none()
                                        && self.pending_proposal.is_none()
                                        && ui.button("Afficher le diff").clicked()
                                    {
                                        proposal_action = Some(index);
                                    }
                                });
                            });
                        }
                    });
            });
        self.show_tasks = open;
        if changed {
            self.save_tasks();
        }
        if let Some(index) = proposal_action {
            self.proposal_task = Some(index);
            self.pending_proposal
                .clone_from(&self.tasks[index].proposal);
            self.selected_diff = 0;
            self.show_tasks = false;
        }
    }

    fn start_next_task(&mut self) {
        if self.events.is_some() || self.pending_proposal.is_some() {
            return;
        }
        let Some(index) = self.tasks.iter().position(|item| {
            item.state == queue::State::Pending && item.run.project == self.project
        }) else {
            return;
        };
        let fallback_conversation = self.active_conversation.clone();
        let item = &mut self.tasks[index];
        if item.run.apply && self.docs.iter().any(Document::dirty) {
            return;
        }
        item.state = queue::State::Running;
        if item.conversation_id.is_empty() {
            item.conversation_id = fallback_conversation;
        }
        let mut run = item.run.clone();
        run.control = Default::default();
        run.quota_blocked = Default::default();
        run.connections = self.connections.clone();
        run.integrations
            .github_token
            .clone_from(&self.integrations.github_token);
        item.run.control = run.control.clone();
        self.active_task = Some(index);
        self.steps.clear();
        self.journal.clear();
        self.selected_step = None;
        self.previous_run = Some(run.clone());
        self.retrying = false;
        let (sender, receiver) = mpsc::channel();
        self.events = Some(receiver);
        self.status("Orchestration en cours", false);
        thread::spawn(move || engine::orchestrate(&run, &sender));
        self.save_tasks();
    }

    fn retry(&mut self, step: Step) {
        if self.events.is_some() || !step.retryable {
            return;
        }
        let Some(mut run) = self.previous_run.clone() else {
            return;
        };
        run.connections = self.connections.clone();
        run.quota_blocked = Default::default();
        run.control = Default::default();
        run.checkpoint.clear();
        self.retrying = true;
        let (sender, receiver) = mpsc::channel();
        self.events = Some(receiver);
        self.status(format!("Relance de {}", step.agent.name), false);
        thread::spawn(move || engine::retry(&run, step, &sender));
    }

    fn refresh_catalogue(&mut self, provider: Provider) {
        let index = provider as usize;
        self.catalogue_requested[index] = true;
        let Some(path) = self.connections[index].clone() else {
            self.catalogue_notes[index] = "Configure d’abord la connexion.".into();
            return;
        };
        self.catalogue_notes[index] = "Chargement des modèles…".into();
        let (sender, receiver) = mpsc::channel();
        self.catalogue_updates.push(receiver);
        thread::spawn(move || {
            let result = models::discover(provider, &path);
            let _ = sender.send((provider, path, result));
        });
    }

    fn find_sessions(&mut self) {
        if self.discovery.is_some() {
            return;
        }
        self.discovered = true;
        let (sender, receiver) = mpsc::channel();
        self.discovery = Some(receiver);
        thread::spawn(move || {
            let _ = sender.send(sessions::discover());
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_lsp(ctx);
        self.poll_supabase_auth();
        self.poll_supabase_sync();
        self.poll_supabase_uploads();
        for provider in Provider::ALL {
            if !self.catalogue_requested[provider as usize] {
                self.refresh_catalogue(provider);
            }
        }
        let catalogues = &mut self.catalogues;
        let notes = &mut self.catalogue_notes;
        let connections = &self.connections;
        self.catalogue_updates
            .retain(|receiver| match receiver.try_recv() {
                Ok((provider, path, result)) => {
                    let index = provider as usize;
                    if connections[index].as_ref() == Some(&path) {
                        match result {
                            Ok(models) => {
                                notes[index] = format!("{} modèles annoncés", models.len());
                                catalogues[index] = models;
                            }
                            Err(error) => notes[index] = error,
                        }
                    }
                    false
                }
                Err(mpsc::TryRecvError::Disconnected) => false,
                Err(mpsc::TryRecvError::Empty) => true,
            });
        if let Some(receiver) = &self.discovery {
            match receiver.try_recv() {
                Ok(sessions) => {
                    for session in sessions {
                        if !self
                            .sessions
                            .iter()
                            .any(|existing| existing.source == session.source)
                            && self.sessions.len() < 60
                        {
                            self.sessions.push(session);
                        }
                    }
                    self.discovery = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.discovery = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.catalogue_updates.is_empty() || self.discovery.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        let mut finished = false;
        let mut status = None;
        let channel = self.events.take();
        if let Some(channel) = channel {
            for event in channel.try_iter() {
                match event {
                    Event::Step(step) => {
                        if let Some(task) = self.active_task
                            && step.state == "Terminé"
                        {
                            engine::Checkpoint::record(&mut self.tasks[task].run.checkpoint, &step);
                            self.save_tasks();
                        }
                        if let Some(index) = self.steps.iter().position(|other| {
                            other.agent.name == step.agent.name && other.phase == step.phase
                        }) {
                            self.steps[index] = step;
                        } else {
                            self.steps.push(step);
                        }
                    }
                    Event::Log(line) => self.journal.push(line),
                    Event::Quota(provider, status) => {
                        self.journal
                            .push(format!("{} · {status}", provider.label()));
                        self.quotas[provider as usize] = status;
                    }
                    Event::Proposal(proposal) => {
                        if let Some(task) = self.active_task {
                            self.tasks[task].proposal = Some(proposal.clone());
                            self.proposal_task = Some(task);
                            self.save_tasks();
                        }
                        self.selected_diff = 0;
                        self.pending_proposal = Some(proposal);
                        status = Some((
                            "Vérifie l’aperçu Diff avant d’appliquer les changements.".into(),
                            false,
                        ));
                    }
                    Event::Finished(result) => {
                        let response_conversation = self
                            .active_task
                            .and_then(|task| self.tasks.get(task))
                            .map(|task| {
                                if task.conversation_id.is_empty() {
                                    self.active_conversation.clone()
                                } else {
                                    task.conversation_id.clone()
                                }
                            });
                        if let Some(task) = self.active_task.take() {
                            self.tasks[task].state = match result.as_ref().map_err(String::as_str) {
                                Ok(()) => queue::State::Done,
                                Err("En pause") => queue::State::Paused,
                                Err("Annulée") => queue::State::Cancelled,
                                Err(_) => queue::State::Failed,
                            };
                            self.save_tasks();
                        }
                        if !self.retrying {
                            let returned = self
                                .steps
                                .iter()
                                .filter(|step| {
                                    matches!(step.phase, "Décision" | "Code")
                                        && !step.report.is_empty()
                                })
                                .map(|step| {
                                    let provider = step.served_by.unwrap_or(step.agent.provider);
                                    let model = if provider == step.agent.provider
                                        && !step.agent.model.is_empty()
                                    {
                                        format!(" · {}", step.agent.model)
                                    } else {
                                        String::new()
                                    };
                                    ChatMessage {
                                        label: format!("{}{model}", provider_name(provider)),
                                        text: step.report.clone(),
                                        user: false,
                                    }
                                })
                                .collect::<Vec<_>>();
                            if let Some(conversation_id) = response_conversation.as_deref() {
                                for message in returned {
                                    self.append_to_conversation(conversation_id, message);
                                }
                            }
                            if let Err(error) = &result {
                                if let Some(conversation_id) = response_conversation.as_deref() {
                                    self.append_to_conversation(
                                        conversation_id,
                                        ChatMessage {
                                            label: "Studio IA".into(),
                                            text: error.clone(),
                                            user: false,
                                        },
                                    );
                                }
                            }
                        }
                        finished = true;
                        status = Some(match result {
                            Ok(()) if self.retrying => {
                                for step in &mut self.steps {
                                    if step.phase == "Décision" && step.state == "Terminé" {
                                        step.state = "À revoir";
                                    }
                                }
                                ("Sous-tâche relancée".into(), false)
                            }
                            Ok(()) if self.pending_proposal.is_some() => {
                                ("Aperçu prêt · en attente de confirmation".into(), false)
                            }
                            Ok(()) => ("Tâche terminée".into(), false),
                            Err(error) => (error, true),
                        });
                    }
                }
            }
            ctx.request_repaint_after(Duration::from_millis(90));
            if !finished {
                self.events = Some(channel);
            }
        }
        if finished {
            self.events = None;
        }
        if let Some((text, error)) = status {
            self.status(text, error);
        }
        let quotas = &mut self.quotas;
        self.quota_updates
            .retain(|receiver| match receiver.try_recv() {
                Ok((provider, status)) => {
                    quotas[provider as usize] = status;
                    false
                }
                Err(mpsc::TryRecvError::Disconnected) => false,
                Err(mpsc::TryRecvError::Empty) => true,
            });
        if !self.quota_updates.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(350));
        }
    }

    fn connect(&mut self, provider: Provider) {
        let Some(path) = &self.connections[provider as usize] else {
            return;
        };
        let mut command = Command::new(path);
        if self.project.is_dir() {
            command.current_dir(&self.project);
        }
        match provider {
            Provider::Codex => {
                command.arg("login");
            }
            Provider::Claude => {
                command.args(["auth", "login"]);
            }
            Provider::Gemini => {}
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0000_0010);
        }
        match command.spawn() {
            Ok(_) => self.status("Connexion ouverte dans la CLI", false),
            Err(error) => self.status(error.to_string(), true),
        }
    }

    fn save_connections(&mut self) {
        let Some(path) = connection_settings() else {
            return;
        };
        let Some(parent) = path.parent() else { return };
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            fs::create_dir_all(parent)?;
            let mut file = tempfile::NamedTempFile::new_in(parent)?;
            serde_json::to_writer(&mut file, &self.connections)?;
            file.persist(&path)?;
            Ok(())
        })();
        if let Err(error) = result {
            self.status(format!("Connexions non enregistrées : {error}"), true);
        }
    }

    fn save_settings(&mut self) {
        if let Err(error) = settings::save(&self.settings) {
            self.status(format!("Paramètres non enregistrés : {error}"), true);
        }
    }

    fn save_catalog(&mut self) {
        if let Err(error) = studio_builder::save(&self.catalog) {
            self.status(format!("Catalogue non enregistré : {error}"), true);
        }
    }

    fn start_remote_action(&mut self, host: remote::Host, action: RemoteAction) {
        let (sender, receiver) = mpsc::channel();
        self.remote_updates.push(receiver);
        self.remote_status = match action {
            RemoteAction::Test => "Test SSH en cours…".into(),
            RemoteAction::Install(ref client) => format!("Installation REA ({client}) en cours…"),
        };
        thread::spawn(move || {
            let result = match action {
                RemoteAction::Test => host.test(),
                RemoteAction::Install(client) => host.install_rea(&client),
            };
            let _ = sender.send(result);
        });
    }

    fn poll_auxiliary(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.cli_install {
            match receiver.try_recv() {
                Ok((provider, result)) => {
                    self.cli_install = None;
                    let index = provider as usize;
                    self.cli_install_status[index] = match result {
                        Ok(Some(path)) => {
                            self.connections[index] = Some(path);
                            self.catalogue_requested[index] = false;
                            self.quotas[index] = "Quota non vérifié".into();
                            self.save_connections();
                            "CLI prête. Ouvre la connexion quand tu le souhaites.".into()
                        }
                        Ok(None) => {
                            "Installation terminée. Relance le Studio ou sélectionne l’exécutable."
                                .into()
                        }
                        Err(error) => error,
                    };
                }
                Err(mpsc::TryRecvError::Disconnected) => self.cli_install = None,
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(250))
                }
            }
        }
        let remote_status = &mut self.remote_status;
        self.remote_updates
            .retain(|receiver| match receiver.try_recv() {
                Ok(Ok(result)) => {
                    *remote_status = result;
                    false
                }
                Ok(Err(error)) => {
                    *remote_status = format!("Erreur : {error}");
                    false
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    *remote_status = "Action distante interrompue.".into();
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
            });
        let download_status = &mut self.download_status;
        self.download_updates
            .retain(|receiver| match receiver.try_recv() {
                Ok(Ok(path)) => {
                    *download_status = format!("Téléchargement terminé : {}", path.display());
                    false
                }
                Ok(Err(error)) => {
                    *download_status = format!("Erreur : {error}");
                    false
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    *download_status = "Téléchargement interrompu.".into();
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
            });
        if !self.remote_updates.is_empty() || !self.download_updates.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }

    fn check_quota(&mut self, provider: Provider) {
        let Some(path) = self.connections[provider as usize].clone() else {
            return;
        };
        if provider == Provider::Claude {
            self.quotas[provider as usize] =
                "Quota non exposé ici · consulte /usage dans Claude Code".into();
            return;
        }
        self.quotas[provider as usize] = "Lecture du quota…".into();
        let (sender, receiver) = mpsc::channel();
        self.quota_updates.push(receiver);
        thread::spawn(move || {
            let _ = sender.send((provider, engine::quota(provider, &path)));
        });
    }

    fn chrome(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("barre")
            .frame(
                egui::Frame::new()
                    .fill(self.settings.theme.surface())
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| {
                let (bar, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 34.0),
                    egui::Sense::hover(),
                );
                let controls = egui::Rect::from_min_max(
                    egui::pos2(bar.right() - title_bar::CONTROLS_WIDTH, bar.top()),
                    bar.max,
                );
                let left = egui::Rect::from_min_size(bar.min, egui::vec2(237.0, bar.height()));
                let right = egui::Rect::from_min_max(
                    egui::pos2(controls.left() - 145.0, bar.top()),
                    egui::pos2(controls.left() - 6.0, bar.bottom()),
                );
                let center = egui::Rect::from_min_max(
                    egui::pos2(left.right(), bar.top()),
                    egui::pos2(right.left() - 62.0, bar.bottom()),
                );
                title_bar::drag_area(
                    ui,
                    egui::Rect::from_min_max(
                        egui::pos2(center.right(), bar.top()),
                        egui::pos2(right.left(), bar.bottom()),
                    ),
                );
                title_bar::controls(ui, controls);
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(left)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        if let Some(logo) = &self.logo {
                            ui.image((logo.id(), egui::vec2(23.0, 23.0)));
                        }

                        ui.menu_button("Fichier", |ui| {
                            if ui.button("Nouveau fichier…").clicked() {
                                self.new_file();
                                ui.close();
                            }
                            if ui.button("Ouvrir un dossier…").clicked() {
                                self.open_folder();
                                ui.close();
                            }
                            if ui.button("Enregistrer").clicked() {
                                self.save();
                                ui.close();
                            }
                            if ui.button("Sessions").clicked() {
                                self.show_sessions = true;
                                ui.close();
                            }
                        });
                        ui.menu_button("Affichage", |ui| {
                            ui.checkbox(&mut self.show_files, "Explorateur");
                            ui.checkbox(&mut self.show_team, "Chat / Agent");
                        });
                        ui.menu_button("Outils", |ui| {
                            if ui.button("File de tâches").clicked() {
                                self.show_tasks = true;
                                ui.close();
                            }
                            if ui.button("Agents et skills").clicked() {
                                self.show_settings = true;
                                self.settings_tab = SettingsTab::AgentsSkills;
                                ui.close();
                            }
                            if ui.button("Connexions").clicked() {
                                self.show_connections = true;
                                ui.close();
                            }
                            if ui.button("Serveurs SSH").clicked() {
                                self.show_settings = true;
                                self.settings_tab = SettingsTab::Remote;
                                ui.close();
                            }
                            if ui.button("Configurer REA").clicked() {
                                self.show_settings = true;
                                self.settings_tab = SettingsTab::Rea;
                                ui.close();
                            }
                        });
                    },
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(center)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        if ui
                            .add_enabled(self.history_cursor > 0, egui::Button::new("<"))
                            .on_hover_text("Fichier précédent")
                            .clicked()
                        {
                            self.navigate_files(-1);
                        }
                        if ui
                            .add_enabled(
                                self.history_cursor + 1 < self.file_history.len(),
                                egui::Button::new(">"),
                            )
                            .on_hover_text("Fichier suivant")
                            .clicked()
                        {
                            self.navigate_files(1);
                        }
                        if ui
                            .add_sized(
                                [ui.available_width().max(85.0), 26.0],
                                egui::Button::new("Fichier ou commande…"),
                            )
                            .on_hover_text("Rechercher un fichier ou une commande (Ctrl+Maj+P)")
                            .clicked()
                        {
                            self.show_palette = true;
                        }
                    },
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(right)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    |ui| {
                        if rail_button(ui, "settings", self.show_settings, "Paramètres").clicked()
                        {
                            self.show_settings = true;
                        }
                        if rail_button(ui, "team", self.show_team, "Chat et agents").clicked() {
                            self.show_team = !self.show_team;
                            self.tab = TeamTab::Chat;
                        }
                        if rail_button(ui, "files", self.show_files, "Explorateur").clicked() {
                            self.show_files = !self.show_files;
                        }
                    },
                );
            });
        egui::TopBottomPanel::bottom("etat")
            .frame(
                egui::Frame::new()
                    .fill(self.settings.theme.surface())
                    .inner_margin(egui::Margin::symmetric(12, 5)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.updater.available() && ui.button("Mise à jour disponible").clicked() {
                        self.settings_search.clear();
                        self.settings_tab = SettingsTab::Updates;
                        self.show_settings = true;
                    }
                    ui.colored_label(
                        if self.error {
                            Color32::from_gray(238)
                        } else {
                            self.settings.theme.accent()
                        },
                        &self.status,
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(self.project.display().to_string())
                            .color(MUTED)
                            .small(),
                    );
                })
            });
    }

    fn explore(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("commandes-laterales")
            .exact_width(43.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(self.settings.theme.surface())
                    .inner_margin(egui::Margin::symmetric(4, 8)),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    if rail_button(ui, "files", self.show_files, "Explorateur").clicked() {
                        self.show_files = !self.show_files;
                    }
                    if rail_button(ui, "search", self.show_palette, "Rechercher une commande")
                        .clicked()
                    {
                        self.show_palette = true;
                    }
                    if rail_button(ui, "team", self.show_team, "Chat et agents").clicked() {
                        self.show_team = !self.show_team;
                    }
                });
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    let gear = rail_button(ui, "settings", self.show_settings, "Gérer");
                    egui::Popup::menu(&gear).show(|ui| {
                        ui.set_min_width(210.0);
                        if ui.button("Palette de commandes    Ctrl+P").clicked() {
                            self.show_palette = true;
                            ui.close();
                        }
                        if ui.button("Paramètres").clicked() {
                            self.show_settings = true;
                            ui.close();
                        }
                        if ui.button("Connexions et installation des CLI").clicked() {
                            self.show_connections = true;
                            ui.close();
                        }
                        if ui.button("Sessions").clicked() {
                            self.show_sessions = true;
                            ui.close();
                        }
                        ui.separator();
                        ui.checkbox(&mut self.show_files, "Explorateur");
                        ui.checkbox(&mut self.show_team, "Panneau d’équipe");
                        ui.checkbox(&mut self.show_output, "Panneau Sortie");
                    });
                });
            });
        if !self.show_files {
            return;
        }
        egui::SidePanel::left("explorateur")
            .default_width(250.0)
            .width_range(180.0..=420.0)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Explorateur").size(13.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.menu_button("…", |ui| {
                            if ui.button("Actualiser").clicked() {
                                self.tree = FileTree::scan(&self.project);
                                ui.close();
                            }
                            if ui.button("Nouveau fichier…").clicked() {
                                self.new_file();
                                ui.close();
                            }
                            ui.add(
                                egui::TextEdit::singleline(&mut self.filter)
                                    .hint_text("Filtrer à la racine"),
                            );
                        });
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if explorer_button(ui, ExplorerIcon::File, "Nouveau fichier").clicked() { self.new_file(); }
                    if explorer_button(ui, ExplorerIcon::Folder, "Nouveau dossier à la racine").clicked() { self.show_new_folder = true; }
                    if explorer_button(ui, ExplorerIcon::Refresh, "Actualiser l’arborescence").clicked() { self.tree = FileTree::scan(&self.project); }
                    if explorer_button(ui, ExplorerIcon::Collapse, "Replier tous les dossiers").clicked() {
                        self.tree_generation = self.tree_generation.wrapping_add(1);
                    }
                });
                let root_title = self
                    .project
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let active = self.active.map(|index| self.docs[index].path.as_path());
                let proposal = self.pending_proposal.as_ref();
                let mut open = None;
                let filter = self.filter.to_lowercase();
                egui::TopBottomPanel::bottom("explorer-details")
                    .frame(egui::Frame::new().fill(self.settings.theme.surface()).inner_margin(egui::Margin::same(6)))
                    .show_inside(ui, |ui| {
                        ui.collapsing("Plan du fichier", |ui| {
                            let symbols = self.active.and_then(|index| self.docs.get(index))
                                .filter(|doc| doc.preview.is_none()).map(|doc| explorer::outline(&doc.path, &doc.text)).unwrap_or_default();
                            if symbols.is_empty() { ui.label("Ouvre un fichier Rust ou Markdown."); }
                            egui::ScrollArea::vertical().id_salt("symboles").max_height(100.0).show(ui, |ui| {
                                for (line, symbol) in symbols { ui.label(format!("{line}   {symbol}")); }
                            });
                        });
                        ui.collapsing("Fichiers récents", |ui| {
                            if self.file_history.is_empty() { ui.label("Aucun fichier consulté."); }
                            egui::ScrollArea::vertical().id_salt("recents").max_height(100.0).show(ui, |ui| {
                                for path in self.file_history.iter().rev().take(20) {
                                    if ui.link(path.file_name().unwrap_or_default().to_string_lossy()).on_hover_text(path.display().to_string()).clicked() {
                                        open = Some(path.clone());
                                    }
                                }
                            });
                        });
                        ui.collapsing("Dépendances Rust", |ui| {
                            let dependencies = explorer::rust_dependencies(&self.project, active);
                            if dependencies.is_empty() { ui.label("Aucune dépendance trouvée dans le Cargo.toml du projet courant."); }
                            egui::ScrollArea::vertical().id_salt("dependances").max_height(100.0).show(ui, |ui| {
                                for name in dependencies { ui.label(name); }
                            });
                        });
                    });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.push_id(self.tree_generation, |ui| {
                    egui::CollapsingHeader::new(RichText::new(root_title).strong())
                        .id_salt(&self.project)
                        .default_open(true)
                        .show(ui, |ui| {
                            for entry in &mut self.tree {
                                if filter.is_empty()
                                    || entry
                                        .path
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .to_lowercase()
                                        .contains(&filter)
                                {
                                    entry.ui(ui, active, proposal, &mut open);
                                }
                            }
                        });
                    });
                });
                if let Some(path) = open {
                    self.open_file(path);
                }
            });
    }

    fn new_folder_window(&mut self, ctx: &egui::Context) {
        let mut visible = self.show_new_folder;
        egui::Window::new("Nouveau dossier")
            .open(&mut visible)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(self.project.display().to_string());
                let input = ui.text_edit_singleline(&mut self.new_folder_name);
                if ui.button("Créer").clicked()
                    || (input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                {
                    match explorer::create_folder(&self.project, &self.new_folder_name) {
                        Ok(_) => {
                            self.new_folder_name.clear();
                            self.tree = FileTree::scan(&self.project);
                            self.show_new_folder = false;
                            self.status("Dossier créé", false);
                        }
                        Err(error) => self.status(error, true),
                    }
                }
            });
        self.show_new_folder &= visible;
    }

    fn team(&mut self, ctx: &egui::Context) {
        if !self.show_team {
            return;
        }
        egui::SidePanel::right("equipe")
            .default_width(456.0)
            .width_range(345.0..=700.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, TeamTab::Chat, "Chat");
                    ui.selectable_value(&mut self.tab, TeamTab::History, "Historique");
                    if ui
                        .small_button("+")
                        .on_hover_text("Nouvelle conversation")
                        .clicked()
                        && self.events.is_none()
                    {
                        self.new_conversation();
                    }
                    if ui.small_button("Tâches").clicked() {
                        self.show_tasks = true;
                    }
                    ui.selectable_value(&mut self.tab, TeamTab::Board, "Sous-tâches");
                    ui.selectable_value(&mut self.tab, TeamTab::Journal, "Journal");
                    if ui.small_button("Spécialistes").clicked() {
                        self.show_agents = true;
                    }
                });
                ui.separator();
                if self.tab != TeamTab::History {
                    egui::TopBottomPanel::bottom("compose")
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 7)))
                        .show_inside(ui, |ui| self.composer(ui));
                }
                match self.tab {
                    TeamTab::Chat => {
                        egui::ScrollArea::vertical()
                            .id_salt("conversation")
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                if self.chat.is_empty() {
                                    ui.add_space(16.0);
                                    ui.label(
                                        RichText::new("Nouvelle conversation").size(21.0).strong(),
                                    );
                                    ui.label(
                                        RichText::new("Choisis un modèle et écris un message.")
                                            .color(MUTED),
                                    );
                                }
                                for message in &self.chat {
                                    egui::Frame::new()
                                        .fill(if message.user {
                                            Color32::from_gray(46)
                                        } else {
                                            self.settings.theme.surface()
                                        })
                                        .corner_radius(10)
                                        .inner_margin(egui::Margin::same(11))
                                        .show(ui, |ui| {
                                            ui.set_min_width((ui.available_width() - 3.0).max(0.0));
                                            ui.label(
                                                RichText::new(&message.label)
                                                    .color(if message.user {
                                                        self.settings.theme.accent()
                                                    } else {
                                                        MUTED
                                                    })
                                                    .strong(),
                                            );
                                            ui.label(&message.text);
                                        });
                                    ui.add_space(5.0);
                                }
                                if self.events.is_some() && !self.retrying {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label("Réponse en cours…");
                                    });
                                }
                            });
                    }
                    TeamTab::History => self.conversation_history_panel(ui),
                    TeamTab::Board => self.board(ui),
                    TeamTab::Journal => {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for line in &self.journal {
                                ui.label(line);
                            }
                            for step in &self.steps {
                                ui.collapsing(
                                    format!(
                                        "{} · {} · {}",
                                        step.agent.name, step.phase, step.state
                                    ),
                                    |ui| {
                                        ui.label(&step.assignment);
                                        ui.label(&step.usage);
                                        if !step.error.is_empty() {
                                            ui.colored_label(Color32::from_gray(238), &step.error);
                                        }
                                        ui.label(&step.report);
                                    },
                                );
                            }
                        });
                    }
                }
            });
    }

    fn composer(&mut self, ui: &mut egui::Ui) {
        let input_id = ui.make_persistent_id("chat-input");
        let focused = ui.memory(|memory| memory.has_focus(input_id));
        let send_key = focused
            && ui.input_mut(|input| {
                input.key_pressed(egui::Key::Enter)
                    && !input.modifiers.shift
                    && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            });
        egui::Frame::new()
            .fill(self.settings.theme.surface())
            .stroke(egui::Stroke::new(1.0_f32, self.settings.theme.border()))
            .corner_radius(22)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.task)
                        .id(input_id)
                        .frame(false)
                        .hint_text("Écrire un message…")
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .char_limit(16_000),
                );
                if !self.pasted_images.is_empty() {
                    let mut remove = None;
                    ui.horizontal_wrapped(|ui| {
                        for (index, image) in self.pasted_images.iter().enumerate() {
                            ui.group(|ui| {
                                ui.label(&image.name);
                                if ui.small_button("×").clicked() {
                                    remove = Some(index);
                                }
                            });
                        }
                    });
                    if let Some(index) = remove {
                        if let Some(image) = self.pasted_images.get(index) {
                            let attachment = format!("#attachment:{}", image.name);
                            self.task = self.task.replace(&attachment, "").trim().to_owned();
                            let _ = fs::remove_file(&image.path);
                        }
                        self.pasted_images.remove(index);
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    ui.menu_button("+", |ui| {
                        if ui.button("Joindre une session").clicked() {
                            self.show_sessions = true;
                            ui.close();
                        }
                        ui.checkbox(&mut self.team_mode, "Faire travailler les spécialistes");
                        if self.team_mode {
                            ui.checkbox(&mut self.debate, "Débat entre spécialistes");
                        }
                        ui.checkbox(&mut self.apply, "Autoriser Codex à modifier");
                        if self.catalog.skills.iter().any(|skill| skill.active) {
                            ui.separator();
                            ui.label("Skills");
                            for skill in self.catalog.skills.iter().filter(|skill| skill.active) {
                                let mut selected = self.selected_skills.contains(&skill.name);
                                if ui.checkbox(&mut selected, &skill.name).changed() {
                                    if selected {
                                        self.selected_skills.push(skill.name.clone());
                                    } else {
                                        self.selected_skills.retain(|name| name != &skill.name);
                                    }
                                }
                            }
                        }
                        ui.separator();
                        ui.label("Optimisation du routage");
                        let preset_before =
                            (self.settings.preset, self.settings.custom_preset.clone());
                        egui::ComboBox::from_id_salt("composer-preset")
                            .selected_text(
                                self.settings
                                    .custom_preset
                                    .as_deref()
                                    .unwrap_or_else(|| self.settings.preset.label()),
                            )
                            .show_ui(ui, |ui| {
                                for preset in Preset::ALL {
                                    if ui
                                        .selectable_value(
                                            &mut self.settings.preset,
                                            preset,
                                            preset.label(),
                                        )
                                        .clicked()
                                    {
                                        self.settings.custom_preset = None;
                                    }
                                }
                                for preset in &self.catalog.presets {
                                    ui.selectable_value(
                                        &mut self.settings.custom_preset,
                                        Some(preset.name.clone()),
                                        &preset.name,
                                    );
                                }
                            });
                        if preset_before
                            != (self.settings.preset, self.settings.custom_preset.clone())
                        {
                            let route = self.selected_route();
                            self.effort = route.effort;
                            self.timeout = route.timeout_secs;
                            self.fallback = route.fallback;
                            self.save_settings();
                        }
                        ui.add(
                            egui::Slider::new(&mut self.effort, 0..=2)
                                .text("Intensité")
                                .show_value(false),
                        );
                        ui.label(["Faible", "Moyenne", "Élevée"][self.effort as usize]);
                        if !self.chat.is_empty()
                            && ui
                                .add_enabled(
                                    self.events.is_none(),
                                    egui::Button::new("Nouvelle conversation"),
                                )
                                .clicked()
                        {
                            self.new_conversation();
                            ui.close();
                        }
                    });
                    ui.label(
                        RichText::new(if self.apply {
                            "Accès complet"
                        } else {
                            "Lecture seule"
                        })
                        .small()
                        .color(if self.apply {
                            self.settings.theme.accent()
                        } else {
                            MUTED
                        }),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let ready = !self.task.trim().is_empty();
                        if ui
                            .add_enabled(
                                ready,
                                egui::Button::new(
                                    RichText::new(if self.events.is_some() {
                                        "Mettre en file"
                                    } else {
                                        "Envoyer"
                                    })
                                    .color(self.settings.theme.accent())
                                    .strong(),
                                ),
                            )
                            .on_hover_text("Envoyer · Entrée")
                            .clicked()
                            || (ready && send_key)
                        {
                            self.launch();
                            ui.memory_mut(|memory| memory.request_focus(input_id));
                        }
                        let previous = self.director;
                        provider_picker(ui, "coordinator", &mut self.director);
                        if previous != self.director {
                            self.settings.selected_models[previous as usize] = self.model.clone();
                            self.model =
                                self.settings.selected_models[self.director as usize].clone();
                            self.custom_model = !self.model.is_empty();
                            self.save_settings();
                        }
                        let index = self.director as usize;
                        let model_before = self.model.clone();
                        let refresh = model_picker(
                            ui,
                            "director-model",
                            &mut self.model,
                            &mut self.custom_model,
                            &self.catalogues[index],
                            &self.catalogue_notes[index],
                        );
                        if self.model != model_before {
                            self.settings.selected_models[index] = self.model.clone();
                            self.save_settings();
                        }
                        if refresh {
                            self.refresh_catalogue(self.director);
                        }
                    });
                });
                let attachments = self
                    .sessions
                    .iter()
                    .filter(|session| session.attached)
                    .count();
                if self.team_mode || self.apply || attachments > 0 {
                    let mut flags = Vec::new();
                    if self.team_mode {
                        flags.push("Équipe".to_owned());
                    }
                    if self.apply {
                        flags.push("Écriture autorisée".to_owned());
                    }
                    if attachments > 0 {
                        flags.push(format!("{attachments} session(s) jointe(s)"));
                    }
                    ui.label(RichText::new(flags.join(" · ")).color(MUTED).small());
                }
            });
    }

    fn board(&mut self, ui: &mut egui::Ui) {
        if self.steps.is_empty() {
            ui.label(RichText::new("Les sous-tâches apparaîtront ici.").color(MUTED));
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("liste-etapes")
            .max_height((ui.available_height() * 0.46).max(85.0))
            .show(ui, |ui| {
                for (index, step) in self.steps.iter().enumerate() {
                    let label =
                        format!("{}  ·  {}  ·  {}", step.agent.name, step.phase, step.state);
                    if ui
                        .selectable_label(self.selected_step == Some(index), label)
                        .clicked()
                    {
                        self.selected_step = Some(index);
                    }
                }
            });
        let selected = self
            .selected_step
            .or_else(|| self.steps.len().checked_sub(1));
        if let Some(index) = selected {
            let step = self.steps[index].clone();
            ui.separator();
            ui.label(RichText::new(&step.assignment).strong());
            ui.label(
                RichText::new(format!(
                    "{}  {}",
                    step.served_by.unwrap_or(step.agent.provider).label(),
                    step.usage
                ))
                .color(MUTED)
                .small(),
            );
            if ui
                .add_enabled(
                    self.events.is_none() && step.retryable,
                    egui::Button::new("Relancer cette sous-tâche"),
                )
                .clicked()
            {
                self.selected_step = Some(index);
                self.retry(step.clone());
            }
            if !step.error.is_empty() {
                ui.colored_label(Color32::from_gray(238), &step.error);
            }
            egui::ScrollArea::vertical()
                .id_salt("rapport")
                .show(ui, |ui| {
                    ui.label(&step.report);
                });
        }
    }

    fn editor(&mut self, ctx: &egui::Context) {
        if self.show_output {
            egui::TopBottomPanel::bottom("sortie-studio")
                .default_height(145.0)
                .height_range(85.0..=340.0)
                .resizable(true)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Sortie").strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Fermer").clicked() {
                                self.show_output = false;
                            }
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if self.journal.is_empty() {
                                ui.label(
                                    RichText::new("Aucune sortie pour le moment.").color(MUTED),
                                );
                            }
                            for line in &self.journal {
                                ui.label(RichText::new(line).monospace().small());
                            }
                        });
                });
        }
        let mut lsp_change = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            let working = self
                .steps
                .iter()
                .filter(|step| step.state == "En cours")
                .map(|step| format!("{} · {}", step.agent.name, step.phase))
                .collect::<Vec<_>>();
            if !working.is_empty() {
                ui.label(
                    RichText::new(format!("En cours · {}", working.join("  ·  ")))
                        .color(self.settings.theme.accent())
                        .strong(),
                );
            }
            if self.pending_proposal.is_some() {
                self.diff_preview(ui);
                return;
            }
            if self.docs.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.29).max(64.0));
                    if let Some(logo) = &self.logo {
                        ui.image((logo.id(), egui::vec2(88.0, 88.0)));
                    }
                    ui.label(RichText::new("Studio IA").size(33.0).strong());
                    ui.label(RichText::new("Build with Agent").size(20.0).strong());
                    ui.label(
                        RichText::new("Ouvre un projet, puis demande à ton agent de l’explorer.")
                            .color(MUTED),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Ouvrir un dossier").clicked() {
                            self.open_folder();
                        }
                        if ui.button("Nouveau fichier").clicked() {
                            self.new_file();
                        }
                        if ui.button("Chat / Agent").clicked() {
                            self.show_team = true;
                            self.tab = TeamTab::Chat;
                        }
                        if ui.button("Se connecter à un serveur").clicked() {
                            self.show_settings = true;
                            self.settings_tab = SettingsTab::Remote;
                        }
                        if ui.button("Installer REA").clicked() {
                            self.show_settings = true;
                            self.settings_tab = SettingsTab::Rea;
                        }
                        if ui.button("Créer un agent / skill").clicked() {
                            self.show_settings = true;
                            self.settings_tab = SettingsTab::AgentsSkills;
                        }
                    });
                });
                return;
            }
            let mut close = None;
            let mut selected_file = None;
            egui::ScrollArea::horizontal()
                .id_salt("fichiers-ouverts")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, doc) in self.docs.iter().enumerate() {
                            let mut label = doc
                                .path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned();
                            if doc.dirty() {
                                label.push_str(" •");
                            }
                            if ui
                                .add(
                                    egui::Button::new(label)
                                        .selected(self.active == Some(index))
                                        .corner_radius(8),
                                )
                                .clicked()
                            {
                                selected_file = Some(doc.path.clone());
                            }
                            if self.active == Some(index)
                                && ui.small_button("×").on_hover_text("Fermer").clicked()
                            {
                                close = Some(index);
                            }
                        }
                    })
                });
            if let Some(path) = selected_file {
                self.open_file(path);
            }
            if let Some(index) = close {
                if self.docs[index].dirty() {
                    self.status("Enregistre le fichier avant de fermer son onglet.", true);
                } else {
                    let path = self.docs[index].path.clone();
                    if let Some(language) = lsp::Language::for_path(&path) {
                        if let Some(client) = self.lsp_clients.get(&language) {
                            let _ = client.close_document(&path);
                        }
                        self.lsp_diagnostics
                            .remove(&lsp::normalize_uri(&lsp::path_to_file_uri(&path)));
                    }
                    self.lsp_completions.clear();
                    self.lsp_actions.clear();
                    self.docs.remove(index);
                    self.active = self.docs.len().checked_sub(1).map(|last| last.min(index));
                }
            }
            ui.separator();
            if let Some(index) = self.active {
                let doc = &mut self.docs[index];
                ui.label(
                    RichText::new(
                        doc.path
                            .strip_prefix(&self.project)
                            .unwrap_or(&doc.path)
                            .display()
                            .to_string(),
                    )
                    .color(MUTED)
                    .small(),
                );
                let doc_uri = lsp::normalize_uri(&lsp::path_to_file_uri(&doc.path));
                let mut chosen_completion: Option<usize> = None;
                let mut chosen_action: Option<usize> = None;
                let mut close_suggestions = false;
                if let Some(language) = lsp::Language::for_path(&doc.path) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!("LSP · {}", language.language_id()))
                                .color(MUTED)
                                .small(),
                        );
                        ui.label(
                            self.lsp_status
                                .get(&language)
                                .map(String::as_str)
                                .unwrap_or("En attente"),
                        );
                    });
                    ui.label(
                        RichText::new("Ctrl+Espace : complétion · Ctrl+. : actions de code")
                            .small()
                            .weak(),
                    );
                    if let Some(diagnostics) = self.lsp_diagnostics.get(&doc_uri) {
                        for diagnostic in diagnostics.iter().take(4) {
                            let severity = match diagnostic.severity {
                                Some(lsp::DiagnosticSeverity::Error) => "Erreur",
                                Some(lsp::DiagnosticSeverity::Warning) => "Avertissement",
                                Some(lsp::DiagnosticSeverity::Information) => "Info",
                                Some(lsp::DiagnosticSeverity::Hint) => "Suggestion",
                                Some(lsp::DiagnosticSeverity::Other(_)) | None => "Diagnostic",
                            };
                            ui.label(
                                RichText::new(format!("{severity} : {}", diagnostic.message))
                                    .small(),
                            );
                        }
                        if diagnostics.len() > 4 {
                            ui.label(
                                RichText::new(format!("… et {} autre(s)", diagnostics.len() - 4))
                                    .small()
                                    .weak(),
                            );
                        }
                    }
                    if self.lsp_popup_uri == doc_uri
                        && (!self.lsp_completions.is_empty() || !self.lsp_actions.is_empty())
                    {
                        ui.separator();
                        ui.horizontal(|ui| {
                            let title = if self.lsp_actions.is_empty() {
                                "Complétions"
                            } else {
                                "Actions de code"
                            };
                            ui.label(RichText::new(title).small().strong());
                            if ui.small_button("Fermer").clicked() {
                                close_suggestions = true;
                            }
                        });
                        egui::ScrollArea::vertical()
                            .id_salt("lsp-suggestions")
                            .max_height(150.0)
                            .show(ui, |ui| {
                                for (index, item) in self.lsp_completions.iter().enumerate() {
                                    let label = match &item.detail {
                                        Some(detail) => format!("{}  ·  {detail}", item.label),
                                        None => item.label.clone(),
                                    };
                                    if ui.selectable_label(false, label).clicked() {
                                        chosen_completion = Some(index);
                                    }
                                }
                                for (index, action) in self.lsp_actions.iter().enumerate() {
                                    if ui.selectable_label(false, &action.title).clicked() {
                                        chosen_action = Some(index);
                                    }
                                }
                            });
                        ui.separator();
                    }
                }
                if close_suggestions {
                    self.lsp_completions.clear();
                    self.lsp_actions.clear();
                }
                if let Some(index) = chosen_completion
                    && let Some(item) = self.lsp_completions.get(index).cloned()
                {
                    let (text, cursor) =
                        apply_completion(&doc.text, self.lsp_completion_anchor, &item);
                    doc.text = text;
                    lsp_change = Some((doc.path.clone(), doc.text.clone()));
                    self.lsp_completions.clear();
                    if let Some(id) = self.lsp_editor_id
                        && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id)
                    {
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(
                                egui::text::CCursor::new(cursor),
                            )));
                        state.store(ui.ctx(), id);
                    }
                }
                if let Some(index) = chosen_action
                    && let Some(action) = self.lsp_actions.get(index).cloned()
                {
                    match lsp::apply_text_edits(&doc.text, &action.edits) {
                        Some(text) => {
                            doc.text = text;
                            lsp_change = Some((doc.path.clone(), doc.text.clone()));
                            self.status = format!("Action appliquée : {}", action.title);
                            self.error = false;
                        }
                        None => {
                            self.status = format!(
                                "Action impossible (modifications en conflit) : {}",
                                action.title
                            );
                            self.error = true;
                        }
                    }
                    self.lsp_actions.clear();
                }
                if let Some(view) = &mut doc.preview {
                    let mut requested = None;
                    let page = view.offset / PREVIEW_PAGE + 1;
                    let count = view.size.div_ceil(PREVIEW_PAGE).max(1);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "Lecture seule · {} octets · page {page}/{count}",
                            view.size
                        ));
                        if ui
                            .add_enabled(page > 1, egui::Button::new("Précédente"))
                            .clicked()
                        {
                            requested = Some(view.offset.saturating_sub(PREVIEW_PAGE));
                        }
                        if ui
                            .add_enabled(page < count, egui::Button::new("Suivante"))
                            .clicked()
                        {
                            requested = Some(view.offset.saturating_add(PREVIEW_PAGE));
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut view.jump)
                                .desired_width(80.0)
                                .hint_text("Page"),
                        );
                        if ui.button("Aller à la page").clicked() {
                            requested = view
                                .jump
                                .trim()
                                .parse::<u64>()
                                .ok()
                                .map(|n| n.saturating_sub(1).saturating_mul(PREVIEW_PAGE));
                        }
                    });
                    if let Some(offset) = requested {
                        match read_file_page(&doc.path, offset) {
                            Ok((size, offset, text)) => {
                                view.size = size;
                                view.offset = offset;
                                view.jump = (offset / PREVIEW_PAGE + 1).to_string();
                                doc.text = text;
                            }
                            Err(error) => {
                                self.status = error;
                                self.error = true;
                            }
                        }
                    }
                    code_editor::show(ui, &doc.path, Some(view.offset), &mut doc.text.as_str());
                    return;
                }
                let want_completion =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Space));
                let want_actions =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Period));
                let output = code_editor::show_with_cursor(ui, &doc.path, None, &mut doc.text);
                self.lsp_editor_id = Some(output.id);
                if output.changed {
                    lsp_change = Some((doc.path.clone(), doc.text.clone()));
                    self.lsp_completions.clear();
                    self.lsp_actions.clear();
                }
                if (want_completion || want_actions)
                    && let (Some(cursor), Some(selection), Some(language)) = (
                        output.cursor,
                        output.selection,
                        lsp::Language::for_path(&doc.path),
                    )
                    && let Some(client) = self.lsp_clients.get(&language)
                {
                    if want_completion {
                        let position = lsp::position_for_char_index(&doc.text, cursor);
                        if let Ok(id) = client.request_completion(&doc.path, position) {
                            self.lsp_completion_request = Some((id, cursor));
                            self.lsp_popup_uri = doc_uri.clone();
                        }
                    } else {
                        let range = lsp::Range {
                            start: lsp::position_for_char_index(&doc.text, selection.0),
                            end: lsp::position_for_char_index(&doc.text, selection.1),
                        };
                        let overlapping: Vec<lsp::Diagnostic> = self
                            .lsp_diagnostics
                            .get(&doc_uri)
                            .map(|all| {
                                all.iter()
                                    .filter(|d| {
                                        d.range.start.line <= range.end.line
                                            && d.range.end.line >= range.start.line
                                    })
                                    .cloned()
                                    .collect()
                            })
                            .unwrap_or_default();
                        if let Ok(id) = client.request_code_actions(&doc.path, range, &overlapping)
                        {
                            self.lsp_action_request = Some(id);
                            self.lsp_popup_uri = doc_uri.clone();
                        }
                    }
                }
            }
        });
        if let Some((path, text)) = lsp_change {
            self.change_lsp_document(&path, text);
        }
    }

    fn diff_preview(&mut self, ui: &mut egui::Ui) {
        let Some(proposal) = self.pending_proposal.as_ref() else {
            return;
        };
        let mut action: Option<(bool, Option<usize>)> = None;
        ui.horizontal(|ui| {
            ui.heading("Aperçu des modifications");
            ui.label(
                RichText::new(format!("{} fichier(s)", proposal.changes.len()))
                    .color(self.settings.theme.accent()),
            );
            let source = proposal.origin.as_ref().map_or_else(
                || "Source : workflow (agent non attribué)".to_owned(),
                |origin| format!("Source : {} · {}", origin.agent, origin.phase),
            );
            ui.label(RichText::new(source).color(MUTED).small());
        });
        ui.label(
            RichText::new("Les fichiers d’origine n’ont pas été modifiés. Vérifie le diff, puis applique-le explicitement ou rejette-le.")
                .color(MUTED),
        );
        ui.horizontal(|ui| {
            if ui.button("✓ Appliquer toutes les modifications").clicked() {
                action = Some((true, None));
            }
            if ui.button("Rejeter").clicked() {
                action = Some((false, None));
            }
        });
        ui.separator();
        let mut selected = self.selected_diff;
        let mut select_file = None;
        let mut diff = String::new();
        ui.columns(2, |columns| {
            egui::ScrollArea::vertical()
                .id_salt("diff-file-list")
                .show(&mut columns[0], |ui| {
                    for (index, change) in proposal.changes.iter().enumerate() {
                        let label = format!("{}  {}", change.operation(), change.path.display());
                        if ui.selectable_label(selected == index, label).clicked() {
                            select_file = Some(index);
                            selected = index;
                        }
                    }
                });
            if let Some(change) = proposal.changes.get(selected) {
                egui::ScrollArea::both()
                    .id_salt("diff-content")
                    .show(&mut columns[1], |ui| {
                        ui.label(
                            RichText::new(change.path.display().to_string())
                                .strong()
                                .color(self.settings.theme.accent()),
                        );
                        if change.after.is_none() {
                            ui.label(
                                RichText::new("Suppression proposée · le contenu d’origine est affiché en lecture seule.")
                                    .color(MUTED)
                                    .small(),
                            );
                        }
                        let mut preview = proposal_preview(change);
                        code_editor::show(ui, &change.path, None, &mut preview);
                        diff = change.diff();
                        ui.collapsing("Voir le diff textuel", |ui| {
                            for line in diff.lines() {
                                let color = if line.starts_with('+') && !line.starts_with("+++") {
                                    Color32::from_gray(170)
                                } else if line.starts_with('-') && !line.starts_with("---") {
                                    Color32::from_gray(165)
                                } else {
                                    MUTED
                                };
                                ui.colored_label(color, RichText::new(line).monospace());
                            }
                        });
                    });
            }
        });
        if let Some(index) = select_file {
            self.selected_diff = index;
        }
        if self.selected_diff < proposal.changes.len() {
            ui.horizontal(|ui| {
                if ui.button("Appliquer ce fichier").clicked() {
                    action = Some((true, Some(self.selected_diff)));
                }
                if ui.button("Rejeter ce fichier").clicked() {
                    action = Some((false, Some(self.selected_diff)));
                }
            });
        }
        if let Some((apply, selected)) = action {
            if apply {
                self.apply_proposal(selected);
            } else if let Some(index) = selected {
                self.reject_selected_change(index);
            } else {
                self.reject_proposal();
            }
        }
    }

    fn connection_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_connections;
        egui::Window::new("Connexions et quotas")
            .open(&mut open)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.label("Installe une CLI ou sélectionne celle que tu utilises déjà. La connexion au compte se fait dans la CLI.");
                for provider in Provider::ALL {
                    let index = provider as usize;
                    ui.separator();
                    ui.label(RichText::new(provider.label()).strong());
                    if let Some(path) = &self.connections[index] {
                        ui.label(
                            RichText::new(path.display().to_string())
                                .small()
                                .color(MUTED),
                        );
                    } else {
                        ui.label("CLI non configurée");
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(self.cli_install.is_none(), egui::Button::new("Installer via WinGet")).clicked() {
                            let (sender, receiver) = mpsc::channel();
                            self.cli_install = Some(receiver);
                            self.cli_install_status[index] = "Téléchargement et installation en cours…".into();
                            thread::spawn(move || { let _ = sender.send((provider, installer::install_cli(provider))); });
                        }
                        if ui.button("Choisir la CLI").clicked() {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Exécutable", &["exe"])
                                .pick_file()
                            {
                                self.connections[index] = Some(path);
                                self.catalogue_requested[index] = false;
                                self.quotas[index] = "Quota non vérifié".into();
                                self.save_connections();
                            }
                        }
                        if ui.button("Détecter").clicked() {
                            self.connections[index] = provider.detect();
                            self.catalogue_requested[index] = false;
                            self.quotas[index] = "Quota non vérifié".into();
                            self.save_connections();
                        }
                        let linked = self.connections[index].is_some();
                        if ui
                            .add_enabled(linked, egui::Button::new("Se connecter"))
                            .clicked()
                        {
                            self.connect(provider);
                        }
                        if ui
                            .add_enabled(linked, egui::Button::new("Vérifier le quota"))
                            .clicked()
                        {
                            self.check_quota(provider);
                        }
                        if ui
                            .add_enabled(linked, egui::Button::new("Retirer du Studio"))
                            .clicked()
                        {
                            self.connections[index] = None;
                            self.catalogue_requested[index] = false;
                            self.quotas[index] = "Quota non vérifié".into();
                            self.save_connections();
                        }
                    });
                    ui.colored_label(self.settings.theme.accent(), &self.quotas[index]);
                    if !self.cli_install_status[index].is_empty() {
                        ui.label(&self.cli_install_status[index]);
                    }
                }
                ui.separator();
                ui.checkbox(
                    &mut self.fallback,
                    "Autoriser un fournisseur de secours déjà configuré",
                );
                ui.add(
                    egui::Slider::new(&mut self.timeout, 20..=300)
                        .text("Délai par appel, en secondes"),
                );
                ui.collapsing("Intégrations Codex", |ui| {
                    ui.checkbox(&mut self.integrations.context7, "Context7 · documentation");
                    ui.checkbox(&mut self.integrations.playwright, "Playwright · tests web");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.integrations.github_token)
                            .password(true)
                            .hint_text("Jeton GitHub · lecture seule · en mémoire"),
                    );
                    if ui.button("Effacer le jeton").clicked() {
                        self.integrations.github_token.clear();
                    }
                });
            });
        self.show_connections = open;
    }

    fn agents_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_agents;
        egui::Window::new("Spécialistes")
            .open(&mut open)
            .default_width(520.0)
            .show(ctx, |ui| {
                let mut remove = None;
                for (index, agent) in self.agents.iter_mut().enumerate() {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut agent.name)
                                    .hint_text("Nom")
                                    .desired_width(125.0)
                                    .char_limit(28),
                            );
                            let previous = agent.provider;
                            provider_picker(ui, ("specialiste", index), &mut agent.provider);
                            if previous != agent.provider {
                                agent.model.clear();
                            }
                            if ui.small_button("Retirer").clicked() {
                                remove = Some(index);
                            }
                        });
                        let provider = agent.provider as usize;
                        let id = ui.make_persistent_id(("specialiste-modele", index));
                        let mut custom =
                            ui.data_mut(|data| data.get_temp::<bool>(id).unwrap_or_default());
                        if model_picker(
                            ui,
                            id,
                            &mut agent.model,
                            &mut custom,
                            &self.catalogues[provider],
                            &self.catalogue_notes[provider],
                        ) {
                            self.catalogue_requested[provider] = false;
                        }
                        ui.data_mut(|data| data.insert_temp(id, custom));
                        ui.add(
                            egui::TextEdit::multiline(&mut agent.role)
                                .hint_text("Rôle")
                                .desired_rows(2)
                                .char_limit(300),
                        );
                    });
                }
                if let Some(index) = remove {
                    self.agents.remove(index);
                }
                if ui
                    .add_enabled(
                        self.agents.len() < 5,
                        egui::Button::new("Ajouter un spécialiste"),
                    )
                    .clicked()
                {
                    self.agents.push(Agent {
                        name: String::new(),
                        provider: self.director,
                        model: String::new(),
                        role: String::new(),
                        instructions: String::new(),
                        effort: None,
                        allow_tools: false,
                    });
                }
            });
        self.show_agents = open;
    }

    fn conversation_history_panel(&mut self, ui: &mut egui::Ui) {
        let mut selected = None;
        let mut export_markdown = false;
        let mut export_json = false;
        ui.heading("Historique des conversations");
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.events.is_none(),
                    egui::Button::new("Nouvelle conversation"),
                )
                .clicked()
            {
                self.new_conversation();
            }
            if ui.button("Exporter en Markdown").clicked() {
                export_markdown = true;
            }
            if ui.button("Exporter en JSON").clicked() {
                export_json = true;
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("conversation-history-panel")
            .show(ui, |ui| {
                for conversation in self.conversations.iter().rev() {
                    let label = format!(
                        "{} · {} message(s)",
                        conversation.title,
                        conversation.messages.len()
                    );
                    if ui
                        .selectable_label(self.active_conversation == conversation.id, label)
                        .clicked()
                    {
                        selected = Some(conversation.id.clone());
                    }
                }
            });
        if let Some(id) = selected {
            self.open_conversation(&id);
        }
        if export_markdown || export_json {
            if let Some(conversation) = self
                .conversations
                .iter()
                .find(|conversation| conversation.id == self.active_conversation)
            {
                let markdown = export_markdown;
                let extension = if markdown { "md" } else { "json" };
                let dialog = rfd::FileDialog::new()
                    .add_filter("Conversation", &[extension])
                    .set_file_name(if markdown {
                        "conversation.md"
                    } else {
                        "conversation.json"
                    });
                if let Some(path) = dialog.save_file() {
                    let contents = if markdown {
                        conversation_history::export_markdown(conversation)
                    } else {
                        match conversation_history::export_json(conversation) {
                            Ok(contents) => contents,
                            Err(error) => {
                                self.status(format!("Export JSON impossible : {error}"), true);
                                return;
                            }
                        }
                    };
                    match fs::write(path, contents) {
                        Ok(()) => self.status("Conversation exportée.", false),
                        Err(error) => {
                            self.status(format!("Export impossible : {error}"), true);
                        }
                    }
                }
            }
        }
    }

    fn sessions_window(&mut self, ctx: &egui::Context) {
        if !self.discovered {
            self.find_sessions();
        }
        let mut open = self.show_sessions;
        egui::Window::new("Sessions")
            .open(&mut open)
            .default_width(680.0)
            .show(ctx, |ui| {
                let mut import = false;
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.discovery.is_none(),
                            egui::Button::new("Rechercher les sessions locales"),
                        )
                        .clicked()
                    {
                        self.find_sessions();
                    }
                    import = ui.button("Importer un fichier").clicked();
                });
                if self.discovery.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Recherche locale…");
                    });
                } else if self.sessions.is_empty() {
                    ui.label("Aucune conversation locale compatible trouvée.");
                }
                if import
                    && let Some(paths) = rfd::FileDialog::new()
                        .add_filter("Sessions", &["jsonl", "json", "md", "txt", "db", "sqlite"])
                        .pick_files()
                {
                    for path in paths {
                        match sessions::open(&path) {
                            Ok(sessions) => self.sessions.extend(
                                sessions
                                    .into_iter()
                                    .take(60usize.saturating_sub(self.sessions.len())),
                            ),
                            Err(error) => self.status(error, true),
                        }
                    }
                }
                ui.label("Coche jusqu’à trois conversations à joindre à la prochaine tâche.");
                let mut attached = self
                    .sessions
                    .iter()
                    .filter(|session| session.attached)
                    .count();
                egui::ScrollArea::vertical()
                    .id_salt("session-list")
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for (index, session) in self.sessions.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                let before = session.attached;
                                ui.add_enabled(
                                    before || attached < 3,
                                    egui::Checkbox::without_text(&mut session.attached),
                                );
                                if before != session.attached {
                                    if before {
                                        attached -= 1;
                                    } else {
                                        attached += 1;
                                    }
                                }
                                if ui
                                    .selectable_label(self.session_preview == index, &session.title)
                                    .clicked()
                                {
                                    self.session_preview = index;
                                }
                            });
                        }
                    });
                if let Some(session) = self.sessions.get(self.session_preview) {
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("texte-session")
                        .max_height(350.0)
                        .show(ui, |ui| {
                            ui.label(sessions::tail(&session.transcript, 25000));
                        });
                }
            });
        self.show_sessions = open;
    }

    fn builder_panel(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let mut add_to_team = Vec::new();
        let mut duplicate_agent = None;
        let mut remove_agent = None;
        let mut duplicate_skill = None;
        let mut remove_skill = None;
        let mut remove_preset = None;
        let mut remove_workflow = None;
        let mut remove_command = None;
        let workflow_agents = self
            .catalog
            .agents
            .iter()
            .map(|agent| agent.name.clone())
            .collect::<Vec<_>>();
        ui.heading("Agents, Skills & Workflows");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Créer un agent").clicked() {
                self.catalog
                    .agents
                    .push(studio_builder::AgentProfile::default());
                changed = true;
            }
            if ui.button("Créer une skill").clicked() {
                self.catalog
                    .skills
                    .push(studio_builder::SkillProfile::default());
                changed = true;
            }
            if ui.button("Importer un catalogue JSON…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("Catalogue Studio IA", &["json"])
                    .pick_file()
            {
                let result = fs::read(&path)
                    .map_err(|error| error.to_string())
                    .and_then(|bytes| {
                        serde_json::from_slice::<studio_builder::Catalog>(&bytes)
                            .map_err(|error| error.to_string())
                    });
                match result {
                    Ok(imported) => {
                        studio_builder::merge(&mut self.catalog, imported);
                        changed = true;
                        self.status("Catalogue importé et fusionné par nom.", false);
                    }
                    Err(error) => {
                        self.status(format!("Import du catalogue échoué : {error}"), true)
                    }
                }
            }
            if ui.button("Exporter le catalogue JSON…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name("studio-ia-catalog.json")
                    .save_file()
            {
                match serde_json::to_vec_pretty(&self.catalog)
                    .map_err(|error| error.to_string())
                    .and_then(|bytes| fs::write(path, bytes).map_err(|error| error.to_string()))
                {
                    Ok(()) => self.status("Catalogue exporté.", false),
                    Err(error) => {
                        self.status(format!("Export du catalogue échoué : {error}"), true)
                    }
                }
            }
        });
        ui.collapsing("Instructions du projet", |ui| {
            changed |= ui
                .add(
                    egui::TextEdit::multiline(&mut self.catalog.project_instructions)
                        .hint_text("Conventions, objectifs ou contexte partagé...")
                        .desired_rows(3),
                )
                .changed();
        });
        let skill_options = self
            .catalog
            .skills
            .iter()
            .map(|skill| skill.name.clone())
            .collect::<Vec<_>>();
        let skills_for_team = self.catalog.skills.clone();
        ui.collapsing(format!("Agents ({})", self.catalog.agents.len()), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("builder-agents")
                .max_height(275.0)
                .show(ui, |ui| {
                    for (index, profile) in self.catalog.agents.iter_mut().enumerate() {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                changed |= ui.checkbox(&mut profile.active, "Actif").changed();
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut profile.name)
                                            .hint_text("Nom de l’agent"),
                                    )
                                    .changed();
                                provider_picker(
                                    ui,
                                    ("builder-provider", index),
                                    &mut profile.provider,
                                );
                                if ui.small_button("Ajouter à l’équipe").clicked() && profile.active
                                {
                                    add_to_team.push(profile.clone());
                                }
                                if ui.small_button("Dupliquer").clicked() {
                                    duplicate_agent = Some(profile.clone());
                                }
                                if ui.small_button("Supprimer").clicked() {
                                    remove_agent = Some(index);
                                }
                            });
                            changed |= ui
                                .add(
                                    egui::TextEdit::singleline(&mut profile.role)
                                        .hint_text("Rôle / spécialité"),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::TextEdit::multiline(&mut profile.instructions)
                                        .hint_text("Instructions système propres à cet agent")
                                        .desired_rows(2),
                                )
                                .changed();
                            ui.horizontal(|ui| {
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut profile.model)
                                            .hint_text("Modèle préféré"),
                                    )
                                    .changed();
                                changed |= ui
                                    .add(
                                        egui::Slider::new(&mut profile.effort, 0..=2)
                                            .text("Effort"),
                                    )
                                    .changed();
                                changed |=
                                    ui.checkbox(&mut profile.allow_tools, "Outils").changed();
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Skills");
                                for name in &skill_options {
                                    let mut selected = profile.skills.contains(name);
                                    if ui.checkbox(&mut selected, name).changed() {
                                        if selected {
                                            profile.skills.push(name.clone());
                                        } else {
                                            profile.skills.retain(|skill| skill != name);
                                        }
                                        changed = true;
                                    }
                                }
                            });
                        });
                    }
                });
        });
        if let Some(profile) = duplicate_agent {
            let mut profile = profile;
            profile.name.push_str(" (copie)");
            self.catalog.agents.push(profile);
            changed = true;
        }
        if let Some(index) = remove_agent {
            self.catalog.agents.remove(index);
            changed = true;
        }
        for profile in add_to_team {
            let skill_instructions = profile
                .skills
                .iter()
                .filter_map(|name| {
                    skills_for_team
                        .iter()
                        .find(|skill| skill.active && skill.name == *name)
                })
                .map(|skill| {
                    format!(
                        "### {}\n{}\n{}",
                        skill.name, skill.description, skill.instructions
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            let instructions = [profile.instructions, skill_instructions]
                .into_iter()
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            self.agents.push(Agent {
                name: profile.name,
                provider: profile.provider,
                model: profile.model,
                role: profile.role,
                instructions,
                effort: Some(profile.effort.min(2)),
                allow_tools: profile.allow_tools,
            });
        }
        ui.collapsing(format!("Skills ({})", self.catalog.skills.len()), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("builder-skills")
                .max_height(220.0)
                .show(ui, |ui| {
                    for (index, skill) in self.catalog.skills.iter_mut().enumerate() {
                        ui.group(|ui| {
                            ui.horizontal(|ui| {
                                changed |= ui.checkbox(&mut skill.active, "Active").changed();
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut skill.name)
                                            .hint_text("Nom"),
                                    )
                                    .changed();
                                if ui.small_button("Dupliquer").clicked() {
                                    duplicate_skill = Some(skill.clone());
                                }
                                if ui.small_button("Supprimer").clicked() {
                                    remove_skill = Some(index);
                                }
                            });
                            changed |= ui
                                .add(
                                    egui::TextEdit::singleline(&mut skill.description)
                                        .hint_text("Résumé"),
                                )
                                .changed();
                            changed |= ui
                                .add(
                                    egui::TextEdit::multiline(&mut skill.instructions)
                                        .hint_text("Consignes et méthode réutilisables")
                                        .desired_rows(2),
                                )
                                .changed();
                        });
                    }
                });
        });
        if let Some(mut skill) = duplicate_skill {
            skill.name.push_str(" (copie)");
            self.catalog.skills.push(skill);
            changed = true;
        }
        if let Some(index) = remove_skill {
            self.catalog.skills.remove(index);
            changed = true;
        }
        ui.collapsing("Presets et workflows personnalisés", |ui| {
            if ui.button("Ajouter un preset").clicked() {
                self.catalog.presets.push(studio_builder::CustomPreset {
                    name: "Mon preset".into(),
                    effort: 1,
                    timeout_secs: 120,
                    fallback: false,
                });
                changed = true;
            }
            for (index, preset) in self.catalog.presets.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut preset.name).hint_text("Nom"))
                        .changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut preset.effort, 0..=2).text("Effort"))
                        .changed();
                    changed |= ui
                        .add(egui::DragValue::new(&mut preset.timeout_secs).range(20..=300))
                        .changed();
                    changed |= ui.checkbox(&mut preset.fallback, "Secours").changed();
                    if ui.small_button("Supprimer").clicked() {
                        remove_preset = Some(index);
                    }
                });
            }
            if let Some(index) = remove_preset {
                self.catalog.presets.remove(index);
                changed = true;
            }
            if ui.button("Ajouter un workflow").clicked() {
                self.catalog.workflows.push(studio_builder::Workflow {
                    name: "Nouveau workflow".into(),
                    description: String::new(),
                    agent_names: Vec::new(),
                });
                changed = true;
            }
            for (index, workflow) in self.catalog.workflows.iter_mut().enumerate() {
                let title = workflow.name.clone();
                ui.collapsing(title, |ui| {
                    if ui.small_button("Supprimer le workflow").clicked() {
                        remove_workflow = Some(index);
                    }
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut workflow.name))
                        .changed();
                    changed |= ui
                        .add(
                            egui::TextEdit::multiline(&mut workflow.description)
                                .hint_text("Description du pipeline"),
                        )
                        .changed();
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Agents");
                        for name in &workflow_agents {
                            let mut selected = workflow.agent_names.contains(name);
                            if ui.checkbox(&mut selected, name).changed() {
                                if selected {
                                    workflow.agent_names.push(name.clone());
                                } else {
                                    workflow.agent_names.retain(|agent| agent != name);
                                }
                                changed = true;
                            }
                        }
                    });
                });
            }
            if let Some(index) = remove_workflow {
                self.catalog.workflows.remove(index);
                changed = true;
            }
            if ui.button("Ajouter une commande personnalisée").clicked() {
                self.catalog.commands.push(studio_builder::CustomCommand {
                    name: "Nouvelle commande".into(),
                    prompt: String::new(),
                });
                changed = true;
            }
            for (index, command) in self.catalog.commands.iter_mut().enumerate() {
                let title = command.name.clone();
                ui.collapsing(title, |ui| {
                    if ui.small_button("Supprimer la commande").clicked() {
                        remove_command = Some(index);
                    }
                    changed |= ui
                        .add(egui::TextEdit::singleline(&mut command.name))
                        .changed();
                    changed |= ui
                        .add(egui::TextEdit::multiline(&mut command.prompt))
                        .changed();
                });
            }
            if let Some(index) = remove_command {
                self.catalog.commands.remove(index);
                changed = true;
            }
        });
        if changed {
            self.save_catalog();
            if self.settings.custom_preset.as_ref().is_some_and(|name| {
                !self
                    .catalog
                    .presets
                    .iter()
                    .any(|preset| &preset.name == name)
            }) {
                self.settings.custom_preset = None;
                let route = self.selected_route();
                self.effort = route.effort;
                self.timeout = route.timeout_secs;
                self.fallback = route.fallback;
                self.save_settings();
            } else if let Some(route) = self
                .settings
                .custom_preset
                .as_ref()
                .and_then(|name| {
                    self.catalog
                        .presets
                        .iter()
                        .find(|preset| &preset.name == name)
                })
                .map(|preset| optimizer::Route {
                    effort: preset.effort.min(2),
                    timeout_secs: preset.timeout_secs.clamp(20, 300),
                    fallback: preset.fallback,
                })
            {
                self.effort = route.effort;
                self.timeout = route.timeout_secs;
                self.fallback = route.fallback;
                self.save_settings();
            }
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let size = ctx.content_rect().size();
        let width = (size.x - 72.0).clamp(550.0, 1150.0);
        let height = (size.y - 175.0).clamp(100.0, 660.0);
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("studio-settings")).show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.heading("Paramètres");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("×").on_hover_text("Fermer").clicked();
                });
            });
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.settings_search)
                    .desired_width(width)
                    .hint_text("Rechercher dans les paramètres…"),
            );
            ui.add_space(8.0);
            let query = self.settings_search.trim().to_lowercase();
            let tabs = [
                (
                    SettingsTab::Updates,
                    "Mises à jour",
                    "version vérifier télécharger release",
                ),
                (
                    SettingsTab::Themes,
                    "Apparence",
                    "thème themes noir blanc contraste",
                ),
                (
                    SettingsTab::Optimizer,
                    "Optimisation",
                    "preset routage effort modèle délai",
                ),
                (
                    SettingsTab::AgentsSkills,
                    "Agents & Skills",
                    "instructions prompts profils workflows",
                ),
                (
                    SettingsTab::Supabase,
                    "Connexion",
                    "cloud authentification conversations pièces jointes",
                ),
                (
                    SettingsTab::Remote,
                    "Serveurs distants",
                    "ssh connexion hôte installation",
                ),
                (
                    SettingsTab::Rea,
                    "Intégration Rea",
                    "mcp extensions installation",
                ),
                (
                    SettingsTab::Downloads,
                    "Téléchargements",
                    "outils modèles fichier url installation",
                ),
            ];
            let matches: Vec<_> = tabs
                .into_iter()
                .filter(|(_, label, keywords)| {
                    let terms = format!("{} {}", label.to_lowercase(), keywords);
                    query.split_whitespace().all(|word| terms.contains(word))
                })
                .collect();
            ui.allocate_ui_with_layout(
                egui::vec2(width, height),
                egui::Layout::left_to_right(egui::Align::Min),
                |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(178.0, height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.strong("Catégories");
                            for &(tab, label, _) in &matches {
                                ui.selectable_value(&mut self.settings_tab, tab, label);
                            }
                        },
                    );
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        let visible_tab = matches
                            .iter()
                            .find(|(tab, _, _)| *tab == self.settings_tab)
                            .or_else(|| matches.first())
                            .map(|&(tab, _, _)| tab);
                        egui::ScrollArea::vertical()
                            .id_salt(("settings-content", visible_tab.map(|tab| tab as u8)))
                            .max_height(height)
                            .min_scrolled_height(height)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let Some(tab) = visible_tab else {
                                    ui.label("Aucune catégorie trouvée.");
                                    return;
                                };
                                self.settings_content(ctx, ui, tab);
                            });
                    });
                },
            );
            ui.separator();
            if ui.button("Enregistrer les paramètres").clicked() {
                self.save_settings();
            }
        });
        if close || modal.should_close() {
            self.show_settings = false;
            self.settings_search.clear();
        }
    }

    fn settings_content(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, tab: SettingsTab) {
        match tab {
            SettingsTab::Updates => {
                let has_unsaved_documents = self.docs.iter().any(|document| document.dirty());
                self.updater.panel(ui, has_unsaved_documents);
            }
            SettingsTab::Themes => {
                ui.heading("Apparence");
                ui.label("Choisis un thème natif, appliqué immédiatement.");
                let before = self.settings.theme;
                egui::ComboBox::from_id_salt("theme-picker")
                    .selected_text(self.settings.theme.label())
                    .show_ui(ui, |ui| {
                        for theme in theme::Theme::ALL {
                            ui.selectable_value(&mut self.settings.theme, theme, theme.label());
                        }
                    });
                if before != self.settings.theme {
                    self.settings.theme.apply(ctx);
                    self.save_settings();
                }
            }
            SettingsTab::Optimizer => {
                ui.heading("Optimisation et routage");
                ui.label("Le preset règle l’effort, le délai et le secours. Le fournisseur et le modèle restent sélectionnables dans le chat.");
                let before = (self.settings.preset, self.settings.custom_preset.clone());
                egui::ComboBox::from_id_salt("settings-preset")
                    .selected_text(
                        self.settings
                            .custom_preset
                            .as_deref()
                            .unwrap_or_else(|| self.settings.preset.label()),
                    )
                    .show_ui(ui, |ui| {
                        for preset in Preset::ALL {
                            if ui
                                .selectable_value(&mut self.settings.preset, preset, preset.label())
                                .clicked()
                            {
                                self.settings.custom_preset = None;
                            }
                        }
                        for preset in &self.catalog.presets {
                            ui.selectable_value(
                                &mut self.settings.custom_preset,
                                Some(preset.name.clone()),
                                &preset.name,
                            );
                        }
                    });
                if before != (self.settings.preset, self.settings.custom_preset.clone()) {
                    let route = self.selected_route();
                    self.effort = route.effort;
                    self.timeout = route.timeout_secs;
                    self.fallback = route.fallback;
                    self.save_settings();
                }
                let route = self.selected_route();
                ui.label(format!(
                    "Effort : {} · délai : {} s · secours : {}",
                    ["faible", "moyen", "élevé"][route.effort as usize],
                    route.timeout_secs,
                    if route.fallback {
                        "activé"
                    } else {
                        "désactivé"
                    }
                ));
                ui.label("Le routage s’appuie sur les CLIs configurées; il ne télécharge aucun modèle automatiquement.");
            }
            SettingsTab::AgentsSkills => self.builder_panel(ui),
            SettingsTab::Supabase => {
                ui.heading("Connexion");
                ui.label(&self.supabase_status);
                ui.label("Le service protège les données par compte et règles d’accès.");
                if let Some(session) = self.supabase_session.as_ref() {
                    ui.label(format!("Connecté · compte {}", session.user_id));
                    if ui.button("Se déconnecter").clicked() {
                        self.supabase_session = None;
                        self.supabase_sync_enabled = false;
                        self.supabase_auth_status = "Déconnecté.".into();
                        self.supabase_sync_status.clear();
                    }
                    ui.checkbox(
                        &mut self.supabase_sync_enabled,
                        "Synchroniser automatiquement les nouveaux messages",
                    );
                    if ui
                        .button("Synchroniser l’historique local maintenant")
                        .clicked()
                    {
                        self.sync_conversations(self.conversations.clone());
                    }
                    if !self.supabase_sync_status.is_empty() {
                        ui.label(&self.supabase_sync_status);
                    }
                    if !self.pasted_images.is_empty() {
                        if ui
                            .add_enabled(
                                self.supabase_upload_updates.is_empty(),
                                egui::Button::new("Téléverser les images jointes"),
                            )
                            .clicked()
                        {
                            self.upload_pasted_images();
                        }
                        ui.label(format!(
                            "{} image(s) actuellement jointes au chat",
                            self.pasted_images.len()
                        ));
                    }
                    if !self.supabase_upload_status.is_empty() {
                        ui.label(&self.supabase_upload_status);
                    }
                } else {
                    ui.label("Connecte-toi avec ton compte. Le mot de passe n’est gardé qu’en mémoire pendant la connexion.");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.supabase_email)
                            .hint_text("E-mail")
                            .desired_width(300.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.supabase_password)
                            .password(true)
                            .hint_text("Mot de passe")
                            .desired_width(300.0),
                    );
                    let busy = !self.supabase_auth_updates.is_empty();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!busy, egui::Button::new("Se connecter"))
                            .clicked()
                        {
                            self.start_supabase_auth(SupabaseAuthAction::SignIn);
                        }
                        if ui
                            .add_enabled(!busy, egui::Button::new("Créer un compte"))
                            .clicked()
                        {
                            self.start_supabase_auth(SupabaseAuthAction::SignUp);
                        }
                    });
                    ui.label(&self.supabase_auth_status);
                }
                ui.separator();
                ui.label("La connexion et la synchronisation nécessitent une configuration initiale du service. Les conversations restent locales tant que tu ne déclenches pas leur synchronisation. Les projets/fichiers, les réglages cloud et le temps réel ne sont pas encore raccordés.");
            }
            SettingsTab::Remote => {
                ui.heading("Hôtes distants · SSH");
                ui.label("Les secrets ne sont pas stockés ici : configure une clé dans l’agent SSH ou choisis un chemin de clé privé.");
                let mut changed = false;
                ui.horizontal(|ui| {
                    if ui.button("Ajouter un hôte").clicked() {
                        self.settings.hosts.push(remote::Host {
                            name: "Nouveau serveur".into(),
                            port: 22,
                            ..remote::Host::default()
                        });
                        self.settings.selected_host = self.settings.hosts.len() - 1;
                        changed = true;
                    }
                    if !self.settings.hosts.is_empty() {
                        egui::ComboBox::from_id_salt("remote-host-picker")
                            .selected_text(
                                self.settings
                                    .hosts
                                    .get(self.settings.selected_host)
                                    .map(|host| host.name.as_str())
                                    .unwrap_or("Hôte"),
                            )
                            .show_ui(ui, |ui| {
                                for (index, host) in self.settings.hosts.iter().enumerate() {
                                    ui.selectable_value(
                                        &mut self.settings.selected_host,
                                        index,
                                        &host.name,
                                    );
                                }
                            });
                    }
                });
                if self.settings.selected_host >= self.settings.hosts.len() {
                    self.settings.selected_host = self.settings.hosts.len().saturating_sub(1);
                }
                let host_index = self.settings.selected_host;
                let mut remove_host = false;
                let mut remote_action: Option<(remote::Host, RemoteAction)> = None;
                if let Some(host) = self.settings.hosts.get_mut(host_index) {
                    ui.horizontal(|ui| {
                        ui.label("Nom");
                        changed |= ui
                            .add(egui::TextEdit::singleline(&mut host.name).desired_width(140.0))
                            .changed();
                        ui.label("Utilisateur");
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(&mut host.username).desired_width(120.0),
                            )
                            .changed();
                        ui.label("Port");
                        let mut port = host.port as u32;
                        if ui
                            .add(egui::DragValue::new(&mut port).range(1..=65535))
                            .changed()
                        {
                            host.port = port as u16;
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Adresse / hôte");
                        changed |= ui
                            .add(egui::TextEdit::singleline(&mut host.address).desired_width(260.0))
                            .changed();
                        ui.label("Dossier distant");
                        changed |= ui
                            .add(
                                egui::TextEdit::singleline(&mut host.remote_path)
                                    .desired_width(170.0),
                            )
                            .changed();
                    });
                    ui.horizontal(|ui| {
                        ui.label(
                            host.identity_file
                                .as_ref()
                                .map(|path| path.display().to_string())
                                .unwrap_or_else(|| "Clé via ssh-agent".into()),
                        );
                        if ui.button("Choisir une clé…").clicked()
                            && let Some(path) = rfd::FileDialog::new().pick_file()
                        {
                            host.identity_file = Some(path);
                            changed = true;
                        }
                        if host.identity_file.is_some() && ui.small_button("Effacer").clicked() {
                            host.identity_file = None;
                            changed = true;
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Tester la connexion").clicked() {
                            remote_action = Some((host.clone(), RemoteAction::Test));
                        }
                        if ui.button("Connexion SSH").clicked() {
                            match host.connect() {
                                Ok(()) => {
                                    self.remote_status =
                                        "Session SSH ouverte dans une console.".into()
                                }
                                Err(error) => self.remote_status = format!("Erreur : {error}"),
                            }
                        }
                        if ui.button("Supprimer l’hôte").clicked() {
                            remove_host = true;
                        }
                    });
                    ui.separator();
                    ui.label("Installer un serveur : Studio IA n’embarque pas de daemon serveur. Cette action prépare la configuration REA sur l’hôte, sans privilèges root.");
                    ui.checkbox(
                        &mut self.confirm_remote_install,
                        "J’autorise l’exécution de npx rea-agents setup sur cet hôte",
                    );
                    let busy = !self.remote_updates.is_empty();
                    if ui
                        .add_enabled(
                            self.confirm_remote_install && !busy,
                            egui::Button::new("Préparer l’environnement REA sur le serveur"),
                        )
                        .clicked()
                    {
                        self.confirm_remote_install = false;
                        remote_action = Some((
                            host.clone(),
                            RemoteAction::Install(self.settings.rea_client.clone()),
                        ));
                    }
                }
                if remove_host {
                    self.settings.hosts.remove(host_index);
                    self.settings.selected_host =
                        host_index.min(self.settings.hosts.len().saturating_sub(1));
                    changed = true;
                }
                if let Some((host, action)) = remote_action {
                    self.start_remote_action(host, action);
                }
                if changed {
                    self.save_settings();
                }
                if !self.remote_status.is_empty() {
                    ui.label(&self.remote_status);
                }
                if !self.remote_updates.is_empty() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Commande distante en cours…");
                    });
                }
            }
            SettingsTab::Rea => {
                ui.heading("Assistant d’installation REA");
                ui.label(
                    "Choisis un client, vérifie les prérequis, puis confirme la configuration.",
                );
                ui.hyperlink_to("Documentation officielle", "https://rea.tools/get-started/");
                ui.add_space(10.0);
                ui.strong("1. Choisir le client");
                ui.add_enabled_ui(self.rea_process.is_none(), |ui| {
                    let previous = self.settings.rea_client.clone();
                    let clients = [
                        ("codex", "Codex"),
                        ("claude_code", "Claude Code"),
                        ("gemini_cli", "Gemini CLI"),
                        ("antigravity", "Antigravity"),
                        ("cursor", "Cursor"),
                        ("vscode", "VS Code · GitHub Copilot"),
                        ("copilot_cli", "GitHub Copilot CLI"),
                        ("opencode", "OpenCode"),
                    ];
                    let selected = clients
                        .iter()
                        .find(|(id, _)| *id == previous)
                        .map_or(previous.as_str(), |(_, name)| *name);
                    egui::ComboBox::from_id_salt("rea-client-picker")
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for (id, name) in clients {
                                ui.selectable_value(&mut self.settings.rea_client, id.into(), name);
                            }
                        });
                    if previous != self.settings.rea_client {
                        self.save_settings();
                    }
                });
                ui.add_space(10.0);
                ui.strong("2. Vérifier les prérequis");
                if ui
                    .add_enabled(
                        self.rea_process.is_none(),
                        egui::Button::new("Vérifier Node.js"),
                    )
                    .clicked()
                {
                    self.rea_status = match rea::check() {
                        Ok(status) => status,
                        Err(error) => error,
                    };
                }
                ui.add_space(10.0);
                ui.strong("3. Vérifier la cible");
                ui.label(format!("Dossier de lancement · {}", self.project.display()));
                ui.monospace(format!(
                    "npx --yes rea-agents setup --client {}",
                    self.settings.rea_client
                ));
                ui.label("L’assistant officiel s’ouvrira dans un terminal après confirmation; tu pourras examiner les changements proposés.");
                if ui
                    .add_enabled(
                        self.rea_process.is_none(),
                        egui::Button::new("Prévisualiser et continuer"),
                    )
                    .clicked()
                {
                    self.rea_confirming_setup = true;
                }
                if !self.rea_status.is_empty() {
                    ui.label(&self.rea_status);
                }
                if self.rea_confirming_setup {
                    let mut cancel = false;
                    let mut confirm = false;
                    egui::Window::new("Confirmer l’installation REA")
                        .collapsible(false)
                        .resizable(false)
                        .show(ctx, |ui| {
                            ui.label(format!("Client : {}", self.settings.rea_client));
                            ui.label(format!("Dossier : {}", self.project.display()));
                            ui.monospace(format!(
                                "npx --yes rea-agents setup --client {}",
                                self.settings.rea_client
                            ));
                            ui.separator();
                            ui.label("La commande ouvre l’assistant interactif officiel dans un terminal. Examine les changements qu’il propose avant de les accepter.");
                            ui.horizontal(|ui| {
                                if ui.button("Annuler").clicked() {
                                    cancel = true;
                                }
                                if ui.button("Confirmer et ouvrir").clicked() {
                                    confirm = true;
                                }
                            });
                        });
                    if cancel {
                        self.rea_confirming_setup = false;
                    }
                    if confirm {
                        self.rea_confirming_setup = false;
                        match rea::setup(&self.project, &self.settings.rea_client) {
                            Ok(process) => {
                                self.rea_process = Some(process);
                                self.rea_status = "Assistant REA en cours dans le terminal.".into();
                            }
                            Err(error) => self.rea_status = error,
                        }
                    }
                }
                ui.add_space(14.0);
                ui.separator();
                ui.heading("Installateur intégré (sans terminal)");
                ui.label("Les étapes se déroulent ici : aperçu sans aucune modification, approbation, installation, puis diagnostic. Le client est celui choisi plus haut.");
                ui.checkbox(
                    &mut self.rea_skill,
                    "Installer aussi le workflow (skill) fourni par REA",
                );
                let busy = self.rea_job.is_some() || self.rea_process.is_some();
                let previewed = self.rea_previewed.as_ref()
                    == Some(&(self.settings.rea_client.clone(), self.rea_skill));
                let mut start = None;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!busy, egui::Button::new("1 · Aperçu (aucune modification)"))
                        .clicked()
                    {
                        start = Some(rea::Action::Preview);
                    }
                    if ui
                        .add_enabled(!busy && previewed, egui::Button::new("2 · Installer…"))
                        .on_disabled_hover_text(
                            "Lance d’abord l’aperçu pour ce client et ce choix de workflow.",
                        )
                        .clicked()
                    {
                        self.rea_confirming_apply = true;
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new("3 · Diagnostic"))
                        .clicked()
                    {
                        start = Some(rea::Action::Doctor);
                    }
                });
                ui.add_space(10.0);
                ui.strong("Logiciels d’analyse");
                ui.label("REA s’appuie sur ces outils pour analyser un programme. Studio IA ne les installe pas : il vérifie, avec REA, lequel est prêt.");
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_id_salt("rea-tool-picker")
                        .selected_text(self.rea_tool.label())
                        .show_ui(ui, |ui| {
                            for tool in rea::Tool::ALL {
                                ui.selectable_value(&mut self.rea_tool, tool, tool.label());
                            }
                        });
                });
                ui.label(self.rea_tool.guidance());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(format!("Vérifier {}", self.rea_tool.label())),
                        )
                        .clicked()
                    {
                        start = Some(rea::Action::Tool(self.rea_tool));
                    }
                    ui.hyperlink_to("Page officielle", self.rea_tool.url());
                });
                if let Some(job) = &self.rea_job {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("{} en cours…", job.action.label()));
                    });
                }
                match &self.rea_report {
                    Some((action, Ok(report))) => {
                        let color = if report.ok {
                            egui::Color32::from_rgb(110, 190, 120)
                        } else {
                            egui::Color32::from_rgb(230, 120, 110)
                        };
                        ui.label(
                            RichText::new(format!("{} · {}", action.label(), report.status))
                                .color(color)
                                .strong(),
                        );
                        egui::ScrollArea::vertical()
                            .id_salt("rea-report")
                            .max_height(240.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(RichText::new(&report.details).monospace())
                                        .selectable(true),
                                );
                            });
                    }
                    Some((action, Err(error))) => {
                        ui.label(
                            RichText::new(format!("{} · {error}", action.label()))
                                .color(egui::Color32::from_rgb(230, 120, 110)),
                        );
                    }
                    None => {}
                }
                if self.rea_confirming_apply {
                    let mut cancel = false;
                    let mut confirm = false;
                    egui::Window::new("Installer REA")
                        .collapsible(false)
                        .resizable(false)
                        .show(ctx, |ui| {
                            ui.label(format!("Client : {}", self.settings.rea_client));
                            ui.label(format!("Dossier : {}", self.project.display()));
                            ui.label(if self.rea_skill {
                                "Avec le workflow (skill) REA."
                            } else {
                                "Sans le workflow (skill) REA."
                            });
                            ui.separator();
                            ui.label("REA va modifier la configuration du client choisi, comme dans l’aperçu que tu viens de lire. Une sauvegarde est conservée si un fichier existant est modifié.");
                            ui.horizontal(|ui| {
                                if ui.button("Annuler").clicked() {
                                    cancel = true;
                                }
                                if ui.button("Installer").clicked() {
                                    confirm = true;
                                }
                            });
                        });
                    if cancel || confirm {
                        self.rea_confirming_apply = false;
                    }
                    if confirm {
                        start = Some(rea::Action::Apply);
                    }
                }
                if let Some(action) = start {
                    self.start_rea_job(action);
                }
            }
            SettingsTab::Downloads => {
                ui.heading("Installation des fournisseurs");
                if ui
                    .button("Gérer les connexions et installer une CLI")
                    .clicked()
                {
                    self.show_connections = true;
                }
                ui.separator();
                ui.heading("Téléchargements à la demande");
                ui.label("Aucun modèle lourd n’est livré avec l’application. Les fichiers téléchargés ne sont jamais exécutés automatiquement.");
                ui.add(
                    egui::TextEdit::singleline(&mut self.download_url)
                        .hint_text("URL HTTPS du modèle, outil ou paquet")
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.download_filename)
                            .hint_text("Nom de fichier (ex. outil.exe)")
                            .desired_width(300.0),
                    );
                    let busy = !self.download_updates.is_empty();
                    if ui
                        .add_enabled(!busy, egui::Button::new("Télécharger"))
                        .clicked()
                    {
                        let url = self.download_url.trim().to_owned();
                        let filename = self.download_filename.trim().to_owned();
                        let (sender, receiver) = mpsc::channel();
                        self.download_updates.push(receiver);
                        self.download_status = "Téléchargement en cours…".into();
                        thread::spawn(move || {
                            let _ = sender.send(installer::download(&url, &filename));
                        });
                    }
                });
                if !self.download_status.is_empty() {
                    ui.label(&self.download_status);
                }
                if !self.download_updates.is_empty() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Téléchargement en cours…");
                    });
                }
            }
        }
    }

    fn palette_window(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.show_palette = false;
            self.search.clear();
            return;
        }
        let mut open = self.show_palette;
        let mut close_palette = false;
        let width = (ctx.content_rect().width() - 48.0).clamp(280.0, 620.0);
        egui::Window::new("Recherche Studio IA")
            .open(&mut open)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 43.0])
            .default_width(width)
            .frame(egui::Frame::window(&ctx.style()).inner_margin(egui::Margin::same(9)))
            .show(ctx, |ui| {
                ui.set_min_width(width);
                let enter =
                    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                let up =
                    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
                let down =
                    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
                let input = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .desired_width(f32::INFINITY)
                        .hint_text("Fichier ouvert, commande ou workflow…"),
                );
                if !self.palette_ready {
                    input.request_focus();
                    self.palette_ready = true;
                    self.palette_index = 0;
                }
                if input.changed() {
                    self.palette_index = 0;
                }
                let query = self.search.to_lowercase();
                let mut commands: Vec<(String, String)> = [
                    ("Ouvrir un dossier", "folder"),
                    ("Nouveau fichier", "new-file"),
                    ("Nouvelle conversation", "new-chat"),
                    ("Afficher / masquer l’explorateur", "files"),
                    ("Afficher / masquer Chat Agent", "chat"),
                    ("Paramètres", "settings"),
                    ("Agents & Skills", "builder"),
                    ("Connexion SSH", "remote"),
                    ("Configurer REA", "rea"),
                ]
                .into_iter()
                .map(|(label, action)| (label.into(), action.into()))
                .collect();
                commands.extend(
                    self.catalog
                        .commands
                        .iter()
                        .map(|command| (command.name.clone(), format!("custom:{}", command.name))),
                );
                commands.extend(self.catalog.workflows.iter().map(|workflow| {
                    (workflow.name.clone(), format!("workflow:{}", workflow.name))
                }));
                let files = self.docs.iter().enumerate().rev().map(|(index, doc)| {
                    let path = doc.path.strip_prefix(&self.project).unwrap_or(&doc.path);
                    (path.display().to_string(), format!("file:{index}"))
                });
                let results: Vec<_> = files
                    .chain(commands)
                    .filter(|(label, _)| query.is_empty() || label.to_lowercase().contains(&query))
                    .collect();
                let last = results.len().saturating_sub(1);
                self.palette_index = self.palette_index.min(last);
                if up {
                    self.palette_index = self.palette_index.saturating_sub(1);
                }
                if down {
                    self.palette_index = (self.palette_index + 1).min(last);
                }
                let mut selected = None;
                if results.is_empty() {
                    ui.label(RichText::new("Aucun résultat").color(MUTED));
                }
                egui::ScrollArea::vertical()
                    .max_height(310.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (index, (label, action)) in results.into_iter().enumerate() {
                            let active = index == self.palette_index;
                            let row = ui.add_sized(
                                [ui.available_width(), 25.0],
                                egui::Button::new(label)
                                    .frame(false)
                                    .selected(active)
                                    .sense(egui::Sense::click()),
                            );
                            if active && (up || down) {
                                row.scroll_to_me(None);
                            }
                            if row.clicked() || (enter && active) {
                                selected = Some(action);
                            }
                        }
                    });
                if let Some(action) = selected {
                    match action.as_str() {
                        _ if action.starts_with("file:") => {
                            if let Ok(index) = action[5..].parse::<usize>()
                                && let Some(path) = self.docs.get(index).map(|doc| doc.path.clone())
                            {
                                self.open_file(path);
                            }
                        }
                        "folder" => self.open_folder(),
                        "new-file" => self.new_file(),
                        "new-chat" => {
                            self.new_conversation();
                        }
                        "files" => self.show_files = !self.show_files,
                        "chat" => self.show_team = !self.show_team,
                        "settings" => self.show_settings = true,
                        "builder" => {
                            self.show_settings = true;
                            self.settings_tab = SettingsTab::AgentsSkills;
                        }
                        "remote" => {
                            self.show_settings = true;
                            self.settings_tab = SettingsTab::Remote;
                        }
                        "rea" => {
                            self.show_settings = true;
                            self.settings_tab = SettingsTab::Rea;
                        }
                        _ if action.starts_with("custom:") => {
                            let name = &action["custom:".len()..];
                            if let Some(command) = self
                                .catalog
                                .commands
                                .iter()
                                .find(|command| command.name == name)
                            {
                                self.task = command.prompt.clone();
                                self.show_team = true;
                                self.tab = TeamTab::Chat;
                            }
                        }
                        _ if action.starts_with("workflow:") => {
                            let name = &action["workflow:".len()..];
                            if let Some(workflow) = self
                                .catalog
                                .workflows
                                .iter()
                                .find(|workflow| workflow.name == name)
                                .cloned()
                            {
                                self.task = workflow.description;
                                self.team_mode = true;
                                self.show_team = true;
                                self.tab = TeamTab::Chat;
                                let profiles = self.catalog.agents.clone();
                                for profile in profiles.into_iter().filter(|profile| {
                                    profile.active && workflow.agent_names.contains(&profile.name)
                                }) {
                                    if !self.agents.iter().any(|agent| agent.name == profile.name) {
                                        self.agents.push(Agent {
                                            name: profile.name,
                                            provider: profile.provider,
                                            model: profile.model,
                                            role: profile.role,
                                            instructions: profile.instructions,
                                            effort: Some(profile.effort.min(2)),
                                            allow_tools: profile.allow_tools,
                                        });
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                    self.search.clear();
                    close_palette = true;
                }
            });
        if close_palette {
            open = false;
        }
        self.show_palette = open;
    }
}

#[derive(Clone, Copy)]
enum ExplorerIcon {
    File,
    Folder,
    Refresh,
    Collapse,
}

fn explorer_button(ui: &mut egui::Ui, icon: ExplorerIcon, label: &str) -> egui::Response {
    let response = ui.add_sized([28.0, 24.0], egui::Button::new(""));
    let center = response.rect.center();
    let stroke = egui::Stroke::new(1.35_f32, ui.style().interact(&response).fg_stroke.color);
    let point = |x, y| center + egui::vec2(x, y);
    let path = |coords: &[(f32, f32)]| {
        ui.painter().add(egui::Shape::line(
            coords.iter().map(|&(x, y)| point(x, y)).collect(),
            stroke,
        ));
    };
    match icon {
        ExplorerIcon::File => {
            path(&[
                (0., 7.),
                (-6., 7.),
                (-6., -7.),
                (0., -7.),
                (4., -3.),
                (4., -1.),
            ]);
            path(&[(0., -7.), (0., -3.), (4., -3.)]);
        }
        ExplorerIcon::Folder => {
            path(&[
                (0., 6.),
                (-8., 6.),
                (-8., -6.),
                (-3., -6.),
                (-1., -4.),
                (7., -4.),
                (7., -1.),
            ]);
        }
        ExplorerIcon::Refresh => {
            let arc = (0..=20)
                .map(|step| {
                    let angle = -0.5 + step as f32 * 0.278;
                    point(6. * angle.cos(), 6. * angle.sin())
                })
                .collect();
            ui.painter().add(egui::Shape::line(arc, stroke));
            path(&[(1.5, -2.), (5.5, -2.), (5.5, -6.5)]);
        }
        ExplorerIcon::Collapse => {
            path(&[(-3., -7.), (7., -7.), (7., 3.)]);
            path(&[(-7., -4.), (4., -4.), (4., 7.), (-7., 7.), (-7., -4.)]);
            path(&[(-4.5, 1.5), (1.5, 1.5)]);
        }
    }
    if matches!(icon, ExplorerIcon::File | ExplorerIcon::Folder) {
        path(&[(1., 4.), (8., 4.)]);
        path(&[(4.5, 0.5), (4.5, 7.5)]);
    }
    response.on_hover_text(label)
}
fn rail_button(ui: &mut egui::Ui, icon: &str, active: bool, label: &str) -> egui::Response {
    let response = ui.add_sized([33.0, 34.0], egui::Button::new("").selected(active));
    let painter = ui.painter();
    let center = response.rect.center();
    let stroke = egui::Stroke::new(
        1.35_f32,
        if active {
            ui.visuals().text_color()
        } else {
            MUTED
        },
    );
    let point = |x, y| center + egui::vec2(x, y);
    let line = |x, y, a, b| painter.line_segment([point(x, y), point(a, b)], stroke);
    let outline = |x, y, a, b| {
        painter.rect_stroke(
            egui::Rect::from_min_max(point(x, y), point(a, b)),
            2,
            stroke,
            egui::StrokeKind::Inside,
        )
    };
    match icon {
        "files" => {
            outline(-6.0, -7.0, 3.0, 5.0);
            line(6.0, -3.0, 6.0, 8.0);
            line(6.0, 8.0, -3.0, 8.0);
        }
        "search" => {
            painter.circle_stroke(point(-2.0, -2.0), 5.0, stroke);
            line(2.0, 2.0, 7.0, 7.0);
        }
        "team" => {
            outline(-7.0, -6.0, 7.0, 4.0);
            line(-4.0, 4.0, -4.0, 8.0);
            line(-4.0, 8.0, 0.0, 4.0);
        }
        _ => {
            painter.circle_stroke(center, 2.4, stroke);
            for y in [-5.0, 0.0, 5.0] {
                line(-8.0, y, -4.0, y);
                line(4.0, y, 8.0, y);
            }
        }
    }
    response.on_hover_text(label)
}

/// Insert a completion at `anchor` (a character index), replacing the
/// identifier fragment typed right before it. Returns the new text and the
/// character index just after the inserted text.
fn apply_completion(text: &str, anchor: usize, item: &lsp::CompletionItem) -> (String, usize) {
    let inserted = item
        .raw
        .get("textEdit")
        .and_then(|edit| edit.get("newText"))
        .and_then(|value| value.as_str())
        .map(str::to_owned)
        .or_else(|| item.insert_text.clone())
        .unwrap_or_else(|| item.label.clone());
    let chars: Vec<char> = text.chars().collect();
    let anchor = anchor.min(chars.len());
    let mut start = anchor;
    while start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
        start -= 1;
    }
    let mut result: String = chars[..start].iter().collect();
    result.push_str(&inserted);
    result.extend(chars[anchor..].iter());
    (result, start + inserted.chars().count())
}

fn provider_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "ChatGPT",
        Provider::Gemini => "Gemini",
        Provider::Claude => "Claude",
    }
}

fn provider_picker(ui: &mut egui::Ui, id: impl std::hash::Hash, provider: &mut Provider) {
    egui::ComboBox::from_id_salt(id)
        .width(79.0)
        .selected_text(provider_name(*provider))
        .show_ui(ui, |ui| {
            for choice in Provider::ALL {
                ui.selectable_value(provider, choice, provider_name(choice));
            }
        });
}

fn model_picker(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    model: &mut String,
    custom: &mut bool,
    catalogue: &[models::Model],
    note: &str,
) -> bool {
    let title = if model.is_empty() {
        "Modèle par défaut".to_owned()
    } else {
        catalogue
            .iter()
            .find(|entry| entry.id == *model)
            .map(|entry| entry.name.as_str())
            .unwrap_or(model)
            .chars()
            .take(26)
            .collect()
    };
    let mut refresh = false;
    egui::ComboBox::from_id_salt(id)
        .width(138.0)
        .selected_text(title)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(model.is_empty() && !*custom, "Modèle par défaut")
                .clicked()
            {
                model.clear();
                *custom = false;
                ui.close();
            }
            for entry in catalogue {
                if ui
                    .selectable_label(*model == entry.id, &entry.name)
                    .on_hover_text(&entry.id)
                    .clicked()
                {
                    model.clone_from(&entry.id);
                    *custom = false;
                    ui.close();
                }
            }
            ui.separator();
            if !note.is_empty() {
                ui.label(RichText::new(note).small().color(MUTED));
            }
            if ui.button("Actualiser le catalogue").clicked() {
                refresh = true;
            }
            if ui.button("Saisir un identifiant…").clicked() {
                *custom = true;
                ui.close();
            }
        });
    if *custom {
        ui.add(
            egui::TextEdit::singleline(model)
                .hint_text("Identifiant du modèle")
                .desired_width(140.0)
                .char_limit(100),
        );
    }
    refresh
}

impl eframe::App for Studio {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        self.updater.poll(ctx);
        self.poll_pasted_image(ctx);
        self.poll_auxiliary(ctx);
        self.start_next_task();
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            self.save();
        }
        if ctx.input_mut(|input| {
            input.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::P,
            ) || input.consume_key(egui::Modifiers::COMMAND, egui::Key::P)
        }) {
            self.show_palette = true;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::B)) {
            self.show_files = !self.show_files;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::J)) {
            self.show_team = !self.show_team;
        }
        if ctx.input(|input| input.viewport().close_requested())
            && self.docs.iter().any(Document::dirty)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status("Enregistre les fichiers modifiés avant de quitter.", true);
        }
        self.poll_rea_job(ctx);
        if let Some(process) = &mut self.rea_process {
            match process.try_wait() {
                Ok(None) => ctx.request_repaint_after(std::time::Duration::from_millis(300)),
                result => {
                    self.rea_status = match result {
                        Ok(Some(status)) if status.success() => "Processus Rea terminé. Vérifie le résumé du terminal, puis redémarre le client si Rea le demande.".into(),
                        Ok(Some(status)) => format!("Rea s’est arrêté avec le statut {status}."),
                        Err(error) => format!("Impossible de lire le statut de Rea : {error}"),
                        Ok(None) => unreachable!(),
                    };
                    self.rea_process = None;
                }
            }
        }
        title_bar::resize(ctx);
        self.chrome(ctx);
        self.explore(ctx);
        self.team(ctx);
        self.editor(ctx);
        if self.show_connections {
            self.connection_window(ctx);
        }
        if self.show_agents {
            self.agents_window(ctx);
        }
        if self.show_sessions {
            self.sessions_window(ctx);
        }
        if self.show_tasks {
            self.tasks_window(ctx);
        }
        if self.show_new_folder {
            self.new_folder_window(ctx);
        }
        if self.show_settings {
            self.settings_window(ctx);
        }
        if self.show_palette {
            self.palette_window(ctx);
        } else {
            self.palette_ready = false;
        }
    }
}
