//! Small asynchronous LSP client for an egui editor.
//!
//! The UI-facing methods only enqueue work. A background thread owns the server
//! process and speaks LSP over its standard input/output; consume results with
//! [`LspClient::poll_events`]. Positions use LSP's zero-based UTF-16 code units.

use std::{
    collections::{HashMap, VecDeque},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Languages for which this module knows a server executable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Go,
}

impl Language {
    /// Return the supported language for a file extension, if any.
    ///
    /// PowerShell and other editor-highlighted languages are intentionally not
    /// included until Studio IA has a known server configuration for them.
    pub fn for_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "rs" => Some(Self::Rust),
            "py" | "pyw" => Some(Self::Python),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "ts" | "tsx" | "mts" | "cts" => Some(Self::TypeScript),
            "go" => Some(Self::Go),
            _ => None,
        }
    }

    /// The LSP `languageId` sent for documents of this language.
    pub fn language_id(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
            Self::Go => "go",
        }
    }

    /// The executable looked up on `PATH` when the client starts.
    pub fn server_executable(self) -> &'static str {
        match self {
            Self::Rust => "rust-analyzer",
            Self::Python => "pyright-langserver",
            Self::JavaScript | Self::TypeScript => "typescript-language-server",
            Self::Go => "gopls",
        }
    }

    fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::Python => &["--stdio"],
            Self::JavaScript | Self::TypeScript => &["--stdio"],
            Self::Rust | Self::Go => &[],
        }
    }
}

/// Zero-based LSP position. `character` is measured in UTF-16 code units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

impl Position {
    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Information,
    Hint,
    Other(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub range: Range,
    pub severity: Option<DiagnosticSeverity>,
    pub code: Option<Value>,
    pub source: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PublishDiagnostics {
    /// The document's file URI, as supplied by the language server.
    pub uri: String,
    pub version: Option<i64>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Common completion fields plus the original server object for full fidelity.
#[derive(Clone, Debug, PartialEq)]
pub struct CompletionItem {
    pub label: String,
    pub detail: Option<String>,
    pub kind: Option<u64>,
    pub insert_text: Option<String>,
    pub raw: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionResponse {
    pub request_id: u64,
    pub uri: String,
    pub items: Vec<CompletionItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range,
    pub new_text: String,
}

/// A code action that carries edits for the requested document only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeAction {
    pub title: String,
    pub edits: Vec<TextEdit>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeActionResponse {
    pub request_id: u64,
    pub uri: String,
    pub actions: Vec<CodeAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LspStatus {
    Starting {
        language: Language,
        executable: &'static str,
    },
    Ready {
        language: Language,
    },
    Unavailable {
        language: Language,
        executable: &'static str,
        message: String,
    },
    Failed {
        language: Language,
        message: String,
    },
    Stopped {
        language: Language,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum LspEvent {
    Status(LspStatus),
    Diagnostics(PublishDiagnostics),
    Completions(CompletionResponse),
    CodeActions(CodeActionResponse),
    RequestFailed {
        request_id: u64,
        message: String,
    },
    /// A protocol, transport, or local document-operation error.
    Error(String),
}

/// Errors returned when a UI operation cannot be enqueued.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LspError {
    Stopped,
    WorkerDisconnected,
}

impl std::fmt::Display for LspError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stopped => formatter.write_str("LSP client has been shut down"),
            Self::WorkerDisconnected => formatter.write_str("LSP worker is unavailable"),
        }
    }
}

impl std::error::Error for LspError {}

enum ClientCommand {
    Open {
        uri: String,
        language_id: &'static str,
        text: String,
    },
    Close {
        uri: String,
    },
    Change {
        uri: String,
        text: String,
    },
    Completion {
        request_id: u64,
        uri: String,
        position: Position,
    },
    CodeAction {
        request_id: u64,
        uri: String,
        range: Range,
        diagnostics: Vec<Value>,
    },
    Shutdown,
}

struct DocumentState {
    language_id: &'static str,
    version: i64,
}

/// Asynchronous client for one language-server process.
///
/// Start one client per language/workspace as needed. If the executable cannot
/// be started, the client remains usable and emits [`LspStatus::Unavailable`].
/// All editor-facing operations are non-blocking; call `poll_events` each frame
/// (or at a suitable cadence) to receive status, diagnostics, and completions.
pub struct LspClient {
    language: Language,
    commands: Sender<ClientCommand>,
    events: Receiver<LspEvent>,
    next_request_id: AtomicU64,
    stopped: AtomicBool,
}

impl LspClient {
    /// Start a server worker. `workspace_root` is optional and is sent as the
    /// initialize request's root URI/workspace folder.
    pub fn start(language: Language, workspace_root: Option<PathBuf>) -> std::io::Result<Self> {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let worker_language = language;

        thread::Builder::new()
            .name(format!("lsp-{}-worker", language.language_id()))
            .spawn(move || worker_main(worker_language, workspace_root, command_rx, event_tx))?;

        Ok(Self {
            language,
            commands: command_tx,
            events: event_rx,
            next_request_id: AtomicU64::new(1),
            stopped: AtomicBool::new(false),
        })
    }

    /// Open or reopen a file and send `textDocument/didOpen`.
    pub fn open_document(
        &self,
        path: impl AsRef<Path>,
        text: impl Into<String>,
    ) -> Result<(), LspError> {
        self.enqueue(ClientCommand::Open {
            uri: path_to_file_uri(path.as_ref()),
            language_id: self.language.language_id(),
            text: text.into(),
        })
    }

    /// Replace the complete document contents using `textDocument/didChange`.
    ///
    /// This must follow `open_document` for the same path. Changes are sent as
    /// full-document sync, which is supported by the configured servers.
    pub fn change_document(
        &self,
        path: impl AsRef<Path>,
        text: impl Into<String>,
    ) -> Result<(), LspError> {
        self.enqueue(ClientCommand::Change {
            uri: path_to_file_uri(path.as_ref()),
            text: text.into(),
        })
    }

    /// Close a previously opened file and notify the language server.
    pub fn close_document(&self, path: impl AsRef<Path>) -> Result<(), LspError> {
        self.enqueue(ClientCommand::Close {
            uri: path_to_file_uri(path.as_ref()),
        })
    }

    /// Request completion at a UTF-16 LSP position and return its correlation ID.
    pub fn request_completion(
        &self,
        path: impl AsRef<Path>,
        position: Position,
    ) -> Result<u64, LspError> {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        self.enqueue(ClientCommand::Completion {
            request_id,
            uri: path_to_file_uri(path.as_ref()),
            position,
        })?;
        Ok(request_id)
    }

    /// Request quick fixes and refactorings for `range`. `diagnostics` are the
    /// diagnostics overlapping the range, sent back to the server as context.
    pub fn request_code_actions(
        &self,
        path: impl AsRef<Path>,
        range: Range,
        diagnostics: &[Diagnostic],
    ) -> Result<u64, LspError> {
        let request_id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        self.enqueue(ClientCommand::CodeAction {
            request_id,
            uri: path_to_file_uri(path.as_ref()),
            range,
            diagnostics: diagnostics.iter().map(diagnostic_to_json).collect(),
        })?;
        Ok(request_id)
    }

    /// Drain all currently available events without waiting.
    pub fn poll_events(&mut self) -> Vec<LspEvent> {
        self.events.try_iter().collect()
    }

    /// Request asynchronous shutdown. The worker sends LSP shutdown/exit,
    /// closes the process pipes, and force-terminates a server that does not exit.
    pub fn shutdown(&self) -> Result<(), LspError> {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.commands
            .send(ClientCommand::Shutdown)
            .map_err(|_| LspError::WorkerDisconnected)
    }

    fn enqueue(&self, command: ClientCommand) -> Result<(), LspError> {
        if self.stopped.load(Ordering::Acquire) {
            return Err(LspError::Stopped);
        }
        self.commands
            .send(command)
            .map_err(|_| LspError::WorkerDisconnected)
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        if !self.stopped.swap(true, Ordering::AcqRel) {
            let _ = self.commands.send(ClientCommand::Shutdown);
        }
    }
}

enum ReaderMessage {
    Message(Value),
    Closed,
    Error(String),
}

fn worker_main(
    language: Language,
    workspace_root: Option<PathBuf>,
    command_rx: Receiver<ClientCommand>,
    event_tx: Sender<LspEvent>,
) {
    let executable = language.server_executable();
    let _ = event_tx.send(LspEvent::Status(LspStatus::Starting {
        language,
        executable,
    }));

    let mut command = Command::new(executable);
    command
        .args(language.arguments())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = event_tx.send(LspEvent::Status(LspStatus::Unavailable {
                language,
                executable,
                message: error.to_string(),
            }));
            return;
        }
    };

    let Some(mut stdin) = child.stdin.take() else {
        report_failure(
            language,
            &event_tx,
            "language server stdin was unavailable".into(),
        );
        terminate_child(&mut child);
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        report_failure(
            language,
            &event_tx,
            "language server stdout was unavailable".into(),
        );
        terminate_child(&mut child);
        return;
    };

    let (reader_tx, reader_rx) = mpsc::channel();
    let reader = thread::Builder::new()
        .name(format!("lsp-{}-reader", language.language_id()))
        .spawn(move || reader_main(stdout, reader_tx));
    let reader = match reader {
        Ok(reader) => reader,
        Err(error) => {
            report_failure(language, &event_tx, error.to_string());
            terminate_child(&mut child);
            return;
        }
    };

    if let Err(error) = send_initialize(&mut stdin, language, workspace_root.as_deref()) {
        report_failure(language, &event_tx, error);
        terminate_child(&mut child);
        let _ = reader.join();
        return;
    }

    let mut ready = false;
    let mut shutdown_requested = false;
    let mut failed = false;
    let mut queued = VecDeque::new();
    let mut documents: HashMap<String, DocumentState> = HashMap::new();
    let mut completion_requests: HashMap<u64, (u64, String)> = HashMap::new();
    let mut code_action_requests: HashMap<u64, (u64, String)> = HashMap::new();

    'worker: loop {
        match command_rx.recv_timeout(POLL_INTERVAL) {
            Ok(ClientCommand::Shutdown) => {
                shutdown_requested = true;
                break;
            }
            Ok(command) if ready => {
                if !process_command(
                    command,
                    language,
                    &mut stdin,
                    &event_tx,
                    &mut documents,
                    &mut completion_requests,
                    &mut code_action_requests,
                ) {
                    failed = true;
                    break;
                }
            }
            Ok(command) => queued.push_back(command),
            Err(RecvTimeoutError::Disconnected) => {
                shutdown_requested = true;
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }

        loop {
            match reader_rx.try_recv() {
                Ok(ReaderMessage::Message(message)) => {
                    if message.get("method").and_then(Value::as_str)
                        == Some("textDocument/publishDiagnostics")
                    {
                        if let Some(params) = message.get("params") {
                            if let Some(diagnostics) = parse_diagnostics(params) {
                                let _ = event_tx.send(LspEvent::Diagnostics(diagnostics));
                            }
                        }
                        continue;
                    }
                    if message.get("method").is_some() {
                        // Server-to-client request (progress, configuration…):
                        // acknowledge it so the server never waits on us, and
                        // never mistake its id for one of our responses.
                        if let Some(id) = message.get("id") {
                            let _ = send_json(
                                &mut stdin,
                                &json!({"jsonrpc":"2.0","id":id,"result":null}),
                            );
                        }
                        continue;
                    }

                    let Some(response_id) = message.get("id").and_then(Value::as_u64) else {
                        continue;
                    };
                    if response_id == 0 {
                        if let Some(error) = message.get("error") {
                            let message = error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("initialize request failed")
                                .to_owned();
                            report_failure(language, &event_tx, message);
                            failed = true;
                            break 'worker;
                        }
                        if !ready {
                            if let Err(error) = send_json(
                                &mut stdin,
                                &json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
                            ) {
                                report_failure(language, &event_tx, error);
                                failed = true;
                                break 'worker;
                            }
                            ready = true;
                            let _ = event_tx.send(LspEvent::Status(LspStatus::Ready { language }));
                            while let Some(command) = queued.pop_front() {
                                if matches!(&command, ClientCommand::Shutdown) {
                                    shutdown_requested = true;
                                    break;
                                }
                                if !process_command(
                                    command,
                                    language,
                                    &mut stdin,
                                    &event_tx,
                                    &mut documents,
                                    &mut completion_requests,
                                    &mut code_action_requests,
                                ) {
                                    failed = true;
                                    break 'worker;
                                }
                            }
                            if shutdown_requested {
                                break 'worker;
                            }
                        }
                    } else if let Some((public_id, uri)) = completion_requests.remove(&response_id)
                    {
                        if let Some(error) = message.get("error") {
                            let error_message = error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("completion request failed")
                                .to_owned();
                            let _ = event_tx.send(LspEvent::RequestFailed {
                                request_id: public_id,
                                message: error_message,
                            });
                        } else if let Some(items) =
                            message.get("result").and_then(parse_completion_items)
                        {
                            let _ = event_tx.send(LspEvent::Completions(CompletionResponse {
                                request_id: public_id,
                                uri,
                                items,
                            }));
                        } else {
                            let _ = event_tx.send(LspEvent::RequestFailed {
                                request_id: public_id,
                                message: "language server returned an invalid completion result"
                                    .into(),
                            });
                        }
                    } else if let Some((public_id, uri)) = code_action_requests.remove(&response_id)
                    {
                        if let Some(error) = message.get("error") {
                            let error_message = error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("code action request failed")
                                .to_owned();
                            let _ = event_tx.send(LspEvent::RequestFailed {
                                request_id: public_id,
                                message: error_message,
                            });
                        } else {
                            let actions = parse_code_actions(
                                message.get("result").unwrap_or(&Value::Null),
                                &uri,
                            );
                            let _ = event_tx.send(LspEvent::CodeActions(CodeActionResponse {
                                request_id: public_id,
                                uri,
                                actions,
                            }));
                        }
                    }
                }
                Ok(ReaderMessage::Closed) => {
                    if !shutdown_requested && !failed {
                        report_failure(language, &event_tx, "language server closed stdout".into());
                        failed = true;
                    }
                    break 'worker;
                }
                Ok(ReaderMessage::Error(error)) => {
                    report_failure(language, &event_tx, error);
                    failed = true;
                    break 'worker;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !shutdown_requested && !failed {
                        report_failure(
                            language,
                            &event_tx,
                            "language server reader stopped".into(),
                        );
                        failed = true;
                    }
                    break 'worker;
                }
            }
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                if !shutdown_requested && !failed {
                    report_failure(
                        language,
                        &event_tx,
                        format!("language server exited with status {status}"),
                    );
                    failed = true;
                }
                break;
            }
            Ok(None) => {}
            Err(error) => {
                report_failure(language, &event_tx, error.to_string());
                failed = true;
                break;
            }
        }
    }

    if shutdown_requested && ready {
        graceful_shutdown(&mut stdin, &reader_rx);
    }
    drop(stdin);
    terminate_child(&mut child);
    let _ = reader.join();

    if shutdown_requested {
        let _ = event_tx.send(LspEvent::Status(LspStatus::Stopped { language }));
    } else if !failed {
        report_failure(
            language,
            &event_tx,
            "language-server worker stopped unexpectedly".into(),
        );
    }
}

fn process_command(
    command: ClientCommand,
    language: Language,
    stdin: &mut ChildStdin,
    event_tx: &Sender<LspEvent>,
    documents: &mut HashMap<String, DocumentState>,
    completion_requests: &mut HashMap<u64, (u64, String)>,
    code_action_requests: &mut HashMap<u64, (u64, String)>,
) -> bool {
    match command {
        ClientCommand::Open {
            uri,
            language_id,
            text,
        } => {
            if documents.contains_key(&uri)
                && send_json(
                    stdin,
                    &json!({"jsonrpc":"2.0","method":"textDocument/didClose",
                        "params":{"textDocument":{"uri":uri}}}),
                )
                .is_err()
            {
                report_failure_from_io(event_tx, "failed to close document before reopening");
                return false;
            }
            documents.insert(
                uri.clone(),
                DocumentState {
                    language_id,
                    version: 1,
                },
            );
            if let Err(error) = send_json(
                stdin,
                &json!({"jsonrpc":"2.0","method":"textDocument/didOpen",
                "params":{"textDocument":{
                    "uri":uri,
                    "languageId":language_id,
                    "version":1,
                    "text":text
                }}}),
            ) {
                report_failure(language, event_tx, error);
                return false;
            }
        }
        ClientCommand::Change { uri, text } => {
            let Some(document) = documents.get_mut(&uri) else {
                let _ = event_tx.send(LspEvent::Error(format!(
                    "cannot change unopened document: {uri}"
                )));
                return true;
            };
            document.version = document.version.saturating_add(1);
            if let Err(error) = send_json(
                stdin,
                &json!({"jsonrpc":"2.0","method":"textDocument/didChange",
                "params":{
                    "textDocument":{"uri":uri,"version":document.version},
                    "contentChanges":[{"text":text}]
                }}),
            ) {
                report_failure(language, event_tx, error);
                return false;
            }
        }
        ClientCommand::Close { uri } => {
            if documents.remove(&uri).is_some() {
                if let Err(error) = send_json(
                    stdin,
                    &json!({"jsonrpc":"2.0","method":"textDocument/didClose",
                        "params":{"textDocument":{"uri":uri}}}),
                ) {
                    report_failure(language, event_tx, error);
                    return false;
                }
            }
        }
        ClientCommand::Completion {
            request_id,
            uri,
            position,
        } => {
            if !documents.contains_key(&uri) {
                let _ = event_tx.send(LspEvent::RequestFailed {
                    request_id,
                    message: format!("cannot request completion for unopened document: {uri}"),
                });
                return true;
            }
            completion_requests.insert(request_id, (request_id, uri.clone()));
            if let Err(error) = send_json(
                stdin,
                &json!({"jsonrpc":"2.0","id":request_id,"method":"textDocument/completion",
                "params":{
                    "textDocument":{"uri":uri},
                    "position":{"line":position.line,"character":position.character},
                    "context":{"triggerKind":1}
                }}),
            ) {
                completion_requests.remove(&request_id);
                report_failure(language, event_tx, error);
                return false;
            }
        }
        ClientCommand::CodeAction {
            request_id,
            uri,
            range,
            diagnostics,
        } => {
            if !documents.contains_key(&uri) {
                let _ = event_tx.send(LspEvent::RequestFailed {
                    request_id,
                    message: format!("cannot request code actions for unopened document: {uri}"),
                });
                return true;
            }
            code_action_requests.insert(request_id, (request_id, uri.clone()));
            if let Err(error) = send_json(
                stdin,
                &json!({"jsonrpc":"2.0","id":request_id,"method":"textDocument/codeAction",
                "params":{
                    "textDocument":{"uri":uri},
                    "range":range_to_json(range),
                    "context":{"diagnostics":diagnostics}
                }}),
            ) {
                code_action_requests.remove(&request_id);
                report_failure(language, event_tx, error);
                return false;
            }
        }
        ClientCommand::Shutdown => return true,
    }
    true
}

fn position_to_json(position: Position) -> Value {
    json!({"line":position.line,"character":position.character})
}

fn range_to_json(range: Range) -> Value {
    json!({"start":position_to_json(range.start),"end":position_to_json(range.end)})
}

fn diagnostic_to_json(diagnostic: &Diagnostic) -> Value {
    let mut value = json!({
        "range": range_to_json(diagnostic.range),
        "message": diagnostic.message,
    });
    if let Some(severity) = diagnostic.severity {
        value["severity"] = json!(match severity {
            DiagnosticSeverity::Error => 1,
            DiagnosticSeverity::Warning => 2,
            DiagnosticSeverity::Information => 3,
            DiagnosticSeverity::Hint => 4,
            DiagnosticSeverity::Other(other) => other,
        });
    }
    if let Some(code) = &diagnostic.code {
        value["code"] = code.clone();
    }
    if let Some(source) = &diagnostic.source {
        value["source"] = json!(source);
    }
    value
}

/// Keep only actions that already carry edits for `uri`. Actions that need a
/// command or a `codeAction/resolve` round trip are ignored.
fn parse_code_actions(value: &Value, uri: &str) -> Vec<CodeAction> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let wanted = normalize_uri(uri);
    items
        .iter()
        .filter_map(|item| {
            let title = item.get("title")?.as_str()?.to_owned();
            let workspace_edit = item.get("edit")?;
            let mut raw_edits: Vec<&Value> = Vec::new();
            if let Some(changes) = workspace_edit.get("changes").and_then(Value::as_object) {
                for (key, value) in changes {
                    if normalize_uri(key) != wanted {
                        return None; // touches another file: not applied here
                    }
                    raw_edits.extend(value.as_array()?);
                }
            }
            if let Some(documents) = workspace_edit
                .get("documentChanges")
                .and_then(Value::as_array)
            {
                for document in documents {
                    // File create/rename/delete operations have no `textDocument`.
                    let target = document.get("textDocument")?.get("uri")?.as_str()?;
                    if normalize_uri(target) != wanted {
                        return None;
                    }
                    raw_edits.extend(document.get("edits")?.as_array()?);
                }
            }
            let edits: Vec<TextEdit> = raw_edits
                .iter()
                .filter_map(|edit| {
                    let range = edit.get("range")?;
                    Some(TextEdit {
                        range: Range {
                            start: parse_position(range.get("start")?)?,
                            end: parse_position(range.get("end")?)?,
                        },
                        new_text: edit.get("newText")?.as_str()?.to_owned(),
                    })
                })
                .collect();
            if edits.is_empty() || edits.len() != raw_edits.len() {
                return None;
            }
            Some(CodeAction { title, edits })
        })
        .collect()
}

/// Servers percent-encode and case drive letters differently from us
/// (`file:///c%3A/x` vs `file:///C:/x`); compare URIs through this form.
pub fn normalize_uri(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).to_lowercase()
}

/// Convert a character index (egui cursor) into an LSP UTF-16 position.
pub fn position_for_char_index(text: &str, char_index: usize) -> Position {
    let mut line = 0u32;
    let mut character = 0u32;
    for ch in text.chars().take(char_index) {
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }
    Position { line, character }
}

/// Convert an LSP position into a byte offset, clamped to the document and to
/// character boundaries.
pub fn byte_offset_for_position(text: &str, position: Position) -> usize {
    let mut offset = 0usize;
    for (index, line) in text.split('\n').enumerate() {
        if index as u32 == position.line {
            let mut units = 0u32;
            for (byte, ch) in line.char_indices() {
                let next = units + ch.len_utf16() as u32;
                if next > position.character {
                    return offset + byte;
                }
                units = next;
            }
            let content = line.strip_suffix('\r').unwrap_or(line);
            return offset + content.len();
        }
        offset += line.len() + 1;
    }
    text.len()
}

/// Apply edits from last to first so earlier offsets stay valid. Overlapping
/// edits are rejected and leave the text unchanged.
pub fn apply_text_edits(text: &str, edits: &[TextEdit]) -> Option<String> {
    let mut spans: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|edit| {
            (
                byte_offset_for_position(text, edit.range.start),
                byte_offset_for_position(text, edit.range.end),
                edit.new_text.as_str(),
            )
        })
        .collect();
    spans.sort_by_key(|span| (span.0, span.1));
    if spans.iter().any(|span| span.0 > span.1)
        || spans.windows(2).any(|pair| pair[0].1 > pair[1].0)
    {
        return None;
    }
    let mut result = text.to_owned();
    for (start, end, new_text) in spans.into_iter().rev() {
        result.replace_range(start..end, new_text);
    }
    Some(result)
}

fn send_initialize(
    stdin: &mut ChildStdin,
    language: Language,
    workspace_root: Option<&Path>,
) -> Result<(), String> {
    let root_uri = workspace_root.map(path_to_file_uri);
    let workspace_folders = root_uri
        .as_ref()
        .map(|uri| {
            json!([{"uri":uri,"name":workspace_root.unwrap().file_name()
            .unwrap_or_default().to_string_lossy()}])
        })
        .unwrap_or(Value::Null);

    send_json(
        stdin,
        &json!({
            "jsonrpc":"2.0",
            "id":0,
            "method":"initialize",
            "params":{
                "processId":std::process::id(),
                "clientInfo":{"name":"Studio IA","version":"0.1"},
                "rootUri":root_uri,
                "workspaceFolders":workspace_folders,
                "capabilities":{
                    "general":{"positionEncodings":["utf-16"]},
                    "textDocument":{
                        "synchronization":{"dynamicRegistration":false,"willSave":false,"didSave":false},
                        "completion":{"completionItem":{
                            "snippetSupport":false,
                            "documentationFormat":["markdown","plaintext"],
                            "deprecatedSupport":true,
                            "preselectSupport":true,
                            "insertReplaceSupport":true,
                            "resolveSupport":{"properties":["detail","documentation","additionalTextEdits"]}
                        }},
                        "codeAction":{
                            "dynamicRegistration":false,
                            "isPreferredSupport":true,
                            "codeActionLiteralSupport":{"codeActionKind":{"valueSet":
                                ["quickfix","refactor","refactor.extract","refactor.inline","refactor.rewrite","source"]}}
                        }
                    },
                    "workspace":{"workspaceFolders":true}
                }
            }
        }),
    )
    .map_err(|error| format!("failed to send initialize request: {error}"))?;

    // Keep the argument intentionally referenced in this helper's signature so
    // the initialization logic remains language-aware when capabilities grow.
    let _ = language;
    Ok(())
}

fn graceful_shutdown(stdin: &mut ChildStdin, reader_rx: &Receiver<ReaderMessage>) {
    const SHUTDOWN_ID: u64 = u64::MAX;
    if send_json(
        stdin,
        &json!({"jsonrpc":"2.0","id":SHUTDOWN_ID,"method":"shutdown","params":null}),
    )
    .is_ok()
    {
        let deadline = Instant::now() + Duration::from_millis(350);
        while Instant::now() < deadline {
            match reader_rx.recv_timeout(Duration::from_millis(20)) {
                Ok(ReaderMessage::Message(message))
                    if message.get("id").and_then(Value::as_u64) == Some(SHUTDOWN_ID) =>
                {
                    break;
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    let _ = send_json(
        stdin,
        &json!({"jsonrpc":"2.0","method":"exit","params":null}),
    );
}

fn reader_main(stdout: impl Read, sender: Sender<ReaderMessage>) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_lsp_message(&mut reader) {
            Ok(Some(message)) => {
                if sender.send(ReaderMessage::Message(message)).is_err() {
                    return;
                }
            }
            Ok(None) => {
                let _ = sender.send(ReaderMessage::Closed);
                return;
            }
            Err(error) => {
                let _ = sender.send(ReaderMessage::Error(error));
                return;
            }
        }
    }
}

fn read_lsp_message(reader: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut content_length = None;
    let mut total_header_bytes = 0usize;
    loop {
        let mut line = String::new();
        let count = reader
            .read_line(&mut line)
            .map_err(|error| format!("failed to read LSP header: {error}"))?;
        if count == 0 {
            return if total_header_bytes == 0 {
                Ok(None)
            } else {
                Err("unexpected EOF in LSP header".into())
            };
        }
        total_header_bytes = total_header_bytes.saturating_add(count);
        if total_header_bytes > MAX_HEADER_BYTES {
            return Err("LSP header exceeded size limit".into());
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = Some(
                    value
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| "invalid LSP Content-Length".to_owned())?,
                );
            }
        }
    }
    let length = content_length.ok_or_else(|| "missing LSP Content-Length".to_owned())?;
    if length > MAX_MESSAGE_BYTES {
        return Err("LSP message exceeded size limit".into());
    }
    let mut body = vec![0; length];
    reader
        .read_exact(&mut body)
        .map_err(|error| format!("failed to read LSP message body: {error}"))?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|error| format!("invalid JSON-RPC message: {error}"))
}

fn send_json(stdin: &mut ChildStdin, message: &Value) -> Result<(), String> {
    let body = serde_json::to_vec(message)
        .map_err(|error| format!("failed to encode LSP message: {error}"))?;
    write_lsp_frame(stdin, &body).map_err(|error| format!("failed to write LSP message: {error}"))
}

fn write_lsp_frame(writer: &mut impl Write, body: &[u8]) -> std::io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(body)?;
    writer.flush()
}

fn parse_diagnostics(params: &Value) -> Option<PublishDiagnostics> {
    let uri = params.get("uri")?.as_str()?.to_owned();
    let diagnostics = params
        .get("diagnostics")?
        .as_array()?
        .iter()
        .filter_map(parse_diagnostic)
        .collect();
    Some(PublishDiagnostics {
        uri,
        version: params.get("version").and_then(Value::as_i64),
        diagnostics,
    })
}

fn parse_diagnostic(value: &Value) -> Option<Diagnostic> {
    let range = value.get("range")?;
    Some(Diagnostic {
        range: Range {
            start: parse_position(range.get("start")?)?,
            end: parse_position(range.get("end")?)?,
        },
        severity: value
            .get("severity")
            .and_then(Value::as_u64)
            .map(|severity| match severity {
                1 => DiagnosticSeverity::Error,
                2 => DiagnosticSeverity::Warning,
                3 => DiagnosticSeverity::Information,
                4 => DiagnosticSeverity::Hint,
                other => DiagnosticSeverity::Other(other),
            }),
        code: value.get("code").cloned(),
        source: value
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_owned),
        message: value.get("message")?.as_str()?.to_owned(),
    })
}

fn parse_position(value: &Value) -> Option<Position> {
    Some(Position {
        line: u32::try_from(value.get("line")?.as_u64()?).ok()?,
        character: u32::try_from(value.get("character")?.as_u64()?).ok()?,
    })
}

fn parse_completion_items(value: &Value) -> Option<Vec<CompletionItem>> {
    let values = if value.is_null() {
        return Some(Vec::new());
    } else if let Some(items) = value.as_array() {
        items
    } else {
        value.get("items")?.as_array()?
    };
    Some(
        values
            .iter()
            .filter_map(|raw| {
                Some(CompletionItem {
                    label: raw.get("label")?.as_str()?.to_owned(),
                    detail: raw.get("detail").and_then(Value::as_str).map(str::to_owned),
                    kind: raw.get("kind").and_then(Value::as_u64),
                    insert_text: raw
                        .get("insertText")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    raw: raw.clone(),
                })
            })
            .collect(),
    )
}

pub(crate) fn path_to_file_uri(path: &Path) -> String {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let path = absolute.to_string_lossy().replace('\\', "/");
    let encoded = encode_uri_path(&path);

    if encoded.starts_with("//") {
        // UNC path: file://server/share/file
        format!("file:{encoded}")
    } else if encoded.starts_with('/') {
        // POSIX absolute path.
        format!("file://{encoded}")
    } else {
        // Windows drive path, e.g. C:/src/main.rs.
        format!("file:///{encoded}")
    }
}

fn encode_uri_path(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{byte:02X}"));
        }
    }
    encoded
}

fn terminate_child(child: &mut Child) {
    match child.try_wait() {
        Ok(Some(_)) => return,
        Ok(None) | Err(_) => {}
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn report_failure(language: Language, events: &Sender<LspEvent>, message: String) {
    let _ = events.send(LspEvent::Status(LspStatus::Failed { language, message }));
}

fn report_failure_from_io(events: &Sender<LspEvent>, context: &str) {
    let _ = events.send(LspEvent::Error(context.to_owned()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frames_use_utf8_byte_length_and_accept_header_case() {
        let body = br#"{"jsonrpc":"2.0","result":"\u00e9"}"#;
        let mut framed = Vec::new();
        write_lsp_frame(&mut framed, body).unwrap();
        assert!(framed.starts_with(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes()));
        let message = read_lsp_message(&mut Cursor::new(
            b"content-length: 31\r\n\r\n{\"jsonrpc\":\"2.0\",\"result\":\"x\"}",
        ));
        assert!(message.is_err()); // invalid byte length is rejected rather than truncated
        let message = read_lsp_message(&mut Cursor::new(&framed))
            .unwrap()
            .unwrap();
        assert_eq!(message["result"], "é");
    }

    #[test]
    fn completion_parser_supports_both_lsp_result_forms() {
        let array = json!([{"label":"println!","kind":3}]);
        let list = json!({"isIncomplete":false,"items":[{"label":"print","detail":"macro"}]});
        assert_eq!(parse_completion_items(&array).unwrap()[0].label, "println!");
        assert_eq!(
            parse_completion_items(&list).unwrap()[0].detail.as_deref(),
            Some("macro")
        );
        assert!(parse_completion_items(&Value::Null).unwrap().is_empty());
    }

    #[test]
    fn uri_encoding_handles_windows_drive_and_reserved_characters() {
        assert_eq!(
            path_to_file_uri(Path::new(r"C:\work dir\a#b.rs")),
            "file:///C:/work%20dir/a%23b.rs"
        );
    }

    #[test]
    fn positions_count_utf16_units_and_lines() {
        let text = "a😀b\nxy";
        assert_eq!(position_for_char_index(text, 2), Position::new(0, 3));
        assert_eq!(position_for_char_index(text, 4), Position::new(1, 0));
        assert_eq!(position_for_char_index(text, 5), Position::new(1, 1));
        assert_eq!(byte_offset_for_position(text, Position::new(0, 3)), 5);
        assert_eq!(byte_offset_for_position(text, Position::new(1, 1)), 8);
        assert_eq!(
            byte_offset_for_position(text, Position::new(9, 0)),
            text.len()
        );
    }

    #[test]
    fn text_edits_apply_back_to_front_and_reject_overlaps() {
        let edit = |l1, c1, l2, c2, text: &str| TextEdit {
            range: Range {
                start: Position::new(l1, c1),
                end: Position::new(l2, c2),
            },
            new_text: text.to_owned(),
        };
        let text = "let x = 1;\nlet y = 2;";
        let result =
            apply_text_edits(text, &[edit(0, 4, 0, 5, "a"), edit(1, 4, 1, 5, "b")]).unwrap();
        assert_eq!(result, "let a = 1;\nlet b = 2;");
        assert!(apply_text_edits(text, &[edit(0, 0, 0, 5, ""), edit(0, 3, 0, 6, "")]).is_none());
    }

    #[test]
    fn uri_normalization_matches_server_spelling() {
        assert_eq!(
            normalize_uri("file:///c%3A/Work%20Dir/a.rs"),
            normalize_uri(&path_to_file_uri(Path::new(r"C:\Work Dir\a.rs")))
        );
    }

    #[test]
    fn code_actions_keep_only_single_document_edits() {
        let uri = "file:///C:/p/a.rs";
        let edit = |target: &str| {
            json!({"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}},
                "newText":"z","uri":target})
        };
        let value = json!([
            {"title":"fix","edit":{"changes":{"file:///c%3A/p/a.rs":[edit(uri)]}}},
            {"title":"doc changes","edit":{"documentChanges":[
                {"textDocument":{"uri":"file:///c%3A/p/a.rs","version":1},"edits":[edit(uri)]}]}},
            {"title":"other file","edit":{"changes":{"file:///C:/p/b.rs":[edit(uri)]}}},
            {"title":"command only","command":{"title":"x","command":"y"}}
        ]);
        let titles: Vec<_> = parse_code_actions(&value, uri)
            .into_iter()
            .map(|action| action.title)
            .collect();
        assert_eq!(titles, ["fix", "doc changes"]);
    }

    #[test]
    fn language_server_arguments_are_explicit() {
        assert_eq!(Language::Rust.server_executable(), "rust-analyzer");
        assert_eq!(Language::Python.arguments(), &["--stdio"]);
        assert_eq!(
            Language::JavaScript.server_executable(),
            "typescript-language-server"
        );
        assert!(Language::Go.arguments().is_empty());
    }

    #[test]
    fn file_detection_only_enables_configured_language_servers() {
        assert_eq!(
            Language::for_path(Path::new("main.rs")),
            Some(Language::Rust)
        );
        assert_eq!(
            Language::for_path(Path::new("script.PYW")),
            Some(Language::Python)
        );
        assert_eq!(
            Language::for_path(Path::new("app.tsx")),
            Some(Language::TypeScript)
        );
        assert_eq!(Language::for_path(Path::new("main.go")), Some(Language::Go));
        assert_eq!(Language::for_path(Path::new("script.ps1")), None);
        assert_eq!(Language::for_path(Path::new("notes.md")), None);
    }
}
