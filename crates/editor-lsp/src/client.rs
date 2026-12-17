//! The language-server client: process management, handshake, document sync
//! and request/response plumbing, all on plain std threads and channels.
//!
//! Threads per client:
//! * reader: parses frames from the server's stdout and dispatches them;
//! * writer: drains an outgoing queue into the server's stdin (so callers never
//!   block on a full pipe);
//! * stderr: forwards server stderr lines as [`LspEvent::Log`];
//! * monitor: reaps the child and emits [`LspEvent::Exited`].

use std::collections::HashMap;
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::convert;
use crate::framing::{FrameReader, encode_frame};
use crate::text::{DocText, path_to_uri};
use crate::types::{
    CodeAction, CompletionItem, Diagnostic, Location, Position, RenameTarget, RequestId,
    SignatureHelp, Symbol, TextEdit, TextRange, WorkspaceEdit,
};

/// How long [`LspClient::shutdown`] and `Drop` wait for a graceful exit
/// before killing the server.
pub const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// How to start a language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSpec {
    /// Executable (looked up on `PATH` unless it contains a path separator).
    pub command: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Extra environment variables for the server process.
    pub env: Vec<(String, String)>,
    /// Workspace root; also the server's working directory.
    pub root: PathBuf,
}

/// Errors returned by [`LspClient`] methods.
#[derive(Debug)]
pub enum LspError {
    /// The server process could not be started.
    Spawn {
        /// The command that failed.
        command: String,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The server has exited (or never started properly).
    NotRunning,
    /// The document is not open.
    UnknownDocument(String),
    /// The document is already open.
    AlreadyOpen(String),
    /// Another I/O problem.
    Io(std::io::Error),
}

impl fmt::Display for LspError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LspError::Spawn { command, source } => {
                write!(f, "cannot start language server `{command}`: {source}")
            }
            LspError::NotRunning => write!(f, "language server is not running"),
            LspError::UnknownDocument(u) => write!(f, "document is not open: {u}"),
            LspError::AlreadyOpen(u) => write!(f, "document is already open: {u}"),
            LspError::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for LspError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LspError::Spawn { source, .. } => Some(source),
            LspError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for LspError {
    fn from(e: std::io::Error) -> Self {
        LspError::Io(e)
    }
}

/// Something that happened on the server side.
#[derive(Debug, Clone, PartialEq)]
pub enum LspEvent {
    /// The initialize/initialized handshake completed.
    Ready,
    /// Diagnostics for a document (replaces all earlier ones for that URI).
    /// `version` is the document version the server analysed, when it says.
    Diagnostics {
        /// Document URI as sent by the server.
        uri: String,
        /// Document version these diagnostics belong to.
        version: Option<i32>,
        /// The diagnostics, in char columns.
        items: Vec<Diagnostic>,
    },
    /// Result of a completion request.
    Completion {
        /// The request.
        id: RequestId,
        /// Proposals.
        items: Vec<CompletionItem>,
    },
    /// Result of a hover request; `None` when there is nothing to show.
    Hover {
        /// The request.
        id: RequestId,
        /// Display text (markdown source).
        text: Option<String>,
    },
    /// Result of a signature-help request.
    SignatureHelp {
        /// The request.
        id: RequestId,
        /// The help, if any.
        help: Option<SignatureHelp>,
    },
    /// Result of a go-to-definition request.
    Definition {
        /// The request.
        id: RequestId,
        /// Targets (possibly empty).
        locations: Vec<Location>,
    },
    /// Result of a rename request: the edit to apply, `None` if the server
    /// returned null (nothing to rename).
    Rename {
        /// The request.
        id: RequestId,
        /// Edits per file, in char columns.
        edit: Option<WorkspaceEdit>,
    },
    /// Result of a prepare-rename request. `None` means the position cannot
    /// be renamed.
    PrepareRename {
        /// The request.
        id: RequestId,
        /// The symbol that would be renamed.
        target: Option<RenameTarget>,
    },
    /// Result of a find-references request.
    References {
        /// The request.
        id: RequestId,
        /// Reference sites (possibly empty).
        locations: Vec<Location>,
    },
    /// Result of a code-action request.
    CodeActions {
        /// The request.
        id: RequestId,
        /// Available actions (possibly empty).
        actions: Vec<CodeAction>,
    },
    /// Result of a code-action resolve request.
    CodeActionResolved {
        /// The request.
        id: RequestId,
        /// The action with its edit filled in.
        action: CodeAction,
    },
    /// Result of a formatting or range-formatting request.
    Formatting {
        /// The request.
        id: RequestId,
        /// Edits that format the document (possibly empty), in char columns.
        edits: Vec<TextEdit>,
    },
    /// Result of a document-symbol request.
    DocumentSymbols {
        /// The request.
        id: RequestId,
        /// The outline, flattened in pre-order.
        symbols: Vec<Symbol>,
    },
    /// The server asked the client to apply a workspace edit
    /// (`workspace/applyEdit`). The client has already answered
    /// `applied: true`; the host is expected to apply `edit`.
    ApplyEdit {
        /// Label for undo history, if the server gave one.
        label: Option<String>,
        /// The edit, in char columns.
        edit: WorkspaceEdit,
    },
    /// A request failed (server error, unparsable result, or server gone).
    RequestFailed {
        /// The request.
        id: RequestId,
        /// What went wrong.
        message: String,
    },
    /// A log line: server stderr, `window/logMessage`, `window/showMessage`,
    /// or a protocol problem noticed by the client.
    Log(String),
    /// The server process exited. The last event originating from the server:
    /// pending requests are failed with [`LspEvent::RequestFailed`] just
    /// before it, and requests made afterwards fail immediately with
    /// `RequestFailed`.
    Exited {
        /// Exit code, `None` if killed by a signal.
        code: Option<i32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Initialize,
    Shutdown,
    Completion { uri: String },
    Hover,
    SignatureHelp,
    Definition,
    Rename,
    PrepareRename { uri: String },
    References,
    CodeAction,
    CodeActionResolve,
    Formatting { uri: String },
    DocumentSymbols { uri: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// `initialize` sent, no response yet; other traffic is queued.
    Starting,
    Ready,
    /// The server rejected `initialize`.
    Failed,
}

struct OpenDoc {
    version: i32,
    text: Arc<DocText>,
}

struct State {
    docs: HashMap<String, OpenDoc>,
    pending: HashMap<u64, Pending>,
    next_id: u64,
    phase: Phase,
    /// Frames waiting for the handshake to finish.
    queued: Vec<Vec<u8>>,
    shutdown_acked: bool,
    /// `Some(code)` once the process has exited and been reaped.
    exit: Option<Option<i32>>,
    completion_triggers: Vec<String>,
    signature_triggers: Vec<String>,
    /// Raw unresolved code actions of the latest code-action response.
    code_action_raw: HashMap<u64, Value>,
    next_action_token: u64,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
    out: Sender<Vec<u8>>,
    events: Sender<LspEvent>,
    root_uri: String,
}

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn frame(v: &Value) -> Vec<u8> {
    encode_frame(v.to_string().as_bytes())
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, ev: LspEvent) {
        let _ = self.events.send(ev);
    }

    fn log(&self, msg: impl Into<String>) {
        self.emit(LspEvent::Log(msg.into()));
    }

    /// Sends (or, during the handshake, queues) a frame. Call with the state lock held.
    fn send_gated(&self, st: &mut State, bytes: Vec<u8>) {
        match st.phase {
            Phase::Starting => st.queued.push(bytes),
            Phase::Ready => {
                let _ = self.out.send(bytes);
            }
            Phase::Failed => {}
        }
    }

    fn is_dead(st: &State) -> bool {
        st.exit.is_some() || st.phase == Phase::Failed
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), LspError> {
        let mut st = self.lock();
        if Self::is_dead(&st) {
            return Err(LspError::NotRunning);
        }
        self.send_gated(&mut st, frame(&notification(method, params)));
        Ok(())
    }

    fn request(&self, kind: Pending, method: &str, params: Value) -> RequestId {
        let mut st = self.lock();
        let id = st.next_id;
        st.next_id += 1;
        if Self::is_dead(&st) {
            self.emit(LspEvent::RequestFailed {
                id: RequestId(id),
                message: "language server is not running".into(),
            });
            return RequestId(id);
        }
        st.pending.insert(id, kind);
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send_gated(&mut st, frame(&msg));
        RequestId(id)
    }

    /// Allocates a request id and immediately answers it with `RequestFailed`.
    fn fail_request(&self, message: &str) -> RequestId {
        let mut st = self.lock();
        let id = st.next_id;
        st.next_id += 1;
        drop(st);
        self.emit(LspEvent::RequestFailed {
            id: RequestId(id),
            message: message.to_owned(),
        });
        RequestId(id)
    }

    /// Waits (releasing the lock) until `cond` holds or the deadline passes.
    fn wait_until(&self, deadline: Instant, cond: impl Fn(&State) -> bool) -> bool {
        let mut st = self.lock();
        loop {
            if cond(&st) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            st = self
                .cv
                .wait_timeout(st, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Text of an open document. Falls back from an exact URI match to a
    /// path match, since servers may re-encode the URIs they echo back.
    fn doc(&self, uri: &str) -> Option<Arc<DocText>> {
        let st = self.lock();
        if let Some(d) = st.docs.get(uri) {
            return Some(d.text.clone());
        }
        let want = crate::text::uri_to_path(uri)?;
        st.docs
            .iter()
            .find(|(k, _)| crate::text::uri_to_path(k).is_some_and(|p| p == want))
            .map(|(_, d)| d.text.clone())
    }

    // ---- incoming messages (reader thread) ----

    fn handle_message(&self, body: &[u8]) {
        let msg: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(e) => {
                self.log(format!("lsp: invalid JSON from server: {e}"));
                return;
            }
        };
        let has_method = msg.get("method").and_then(Value::as_str).is_some();
        let has_id = msg.get("id").is_some_and(|v| !v.is_null());
        match (has_method, has_id) {
            (true, true) => self.handle_server_request(&msg),
            (true, false) => self.handle_notification(&msg),
            (false, true) => self.handle_response(&msg),
            (false, false) => self.log("lsp: ignoring malformed message from server"),
        }
    }

    fn respond(&self, id: &Value, result: Result<Value, (i64, &str)>) {
        let msg = match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, m)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": m}})
            }
        };
        let _ = self.out.send(frame(&msg));
    }

    fn handle_server_request(&self, msg: &Value) {
        let id = &msg["id"];
        let method = msg["method"].as_str().unwrap_or_default();
        let params = msg.get("params").unwrap_or(&Value::Null);
        match method {
            "workspace/configuration" => {
                let n = params
                    .get("items")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                self.respond(id, Ok(Value::Array(vec![Value::Null; n])));
            }
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "window/showMessageRequest"
            | "window/showDocument" => {
                if method == "window/showMessageRequest" {
                    if let Some(m) = params.get("message").and_then(Value::as_str) {
                        self.log(m.to_owned());
                    }
                }
                let result = if method == "window/showDocument" {
                    json!({"success": false})
                } else {
                    Value::Null
                };
                self.respond(id, Ok(result));
            }
            "workspace/workspaceFolders" => {
                self.respond(
                    id,
                    Ok(json!([{"uri": self.root_uri, "name": "workspace"}])),
                );
            }
            "workspace/applyEdit" => {
                let lookup = |uri: &str| self.doc(uri);
                let edit = params
                    .get("edit")
                    .ok_or_else(|| "missing `edit`".to_owned())
                    .and_then(|e| convert::parse_workspace_edit(e, &lookup));
                match edit {
                    Ok(edit) => {
                        let label = params.get("label").and_then(Value::as_str).map(str::to_owned);
                        self.respond(id, Ok(json!({"applied": true})));
                        self.emit(LspEvent::ApplyEdit { label, edit });
                    }
                    Err(e) => self.respond(
                        id,
                        Ok(json!({"applied": false, "failureReason": e})),
                    ),
                }
            }
            _ => self.respond(id, Err((-32601, "method not found"))),
        }
    }

    fn handle_notification(&self, msg: &Value) {
        let params = msg.get("params").unwrap_or(&Value::Null);
        match msg["method"].as_str().unwrap_or_default() {
            "textDocument/publishDiagnostics" => {
                let lookup = |uri: &str| self.doc(uri);
                match convert::parse_diagnostics(params, &lookup) {
                    Some((uri, version, items)) => self.emit(LspEvent::Diagnostics {
                        uri,
                        version,
                        items,
                    }),
                    None => self.log("lsp: malformed publishDiagnostics"),
                }
            }
            "window/logMessage" | "window/showMessage" => {
                if let Some(m) = params.get("message").and_then(Value::as_str) {
                    self.log(m.to_owned());
                }
            }
            _ => {}
        }
    }

    fn handle_response(&self, msg: &Value) {
        let raw_id = &msg["id"];
        let Some(id) = raw_id
            .as_u64()
            .or_else(|| raw_id.as_str().and_then(|s| s.parse().ok()))
        else {
            self.log(format!("lsp: response with unknown id {raw_id}"));
            return;
        };
        let pending = self.lock().pending.remove(&id);
        let Some(pending) = pending else {
            self.log(format!("lsp: response for unknown request {id}"));
            return;
        };
        let rid = RequestId(id);

        if let Some(err) = msg.get("error") {
            let text = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            let message = match err.get("code").and_then(Value::as_i64) {
                Some(c) => format!("{text} (code {c})"),
                None => text.to_owned(),
            };
            match pending {
                Pending::Shutdown => {
                    self.lock().shutdown_acked = true;
                    self.cv.notify_all();
                }
                Pending::Initialize => {
                    {
                        let mut st = self.lock();
                        st.phase = Phase::Failed;
                        st.queued.clear();
                    }
                    self.cv.notify_all();
                    self.emit(LspEvent::RequestFailed {
                        id: rid,
                        message: format!("initialize failed: {message}"),
                    });
                }
                _ => self.emit(LspEvent::RequestFailed { id: rid, message }),
            }
            return;
        }

        let result = msg.get("result").unwrap_or(&Value::Null);
        let ev = match pending {
            Pending::Initialize => {
                self.finish_handshake(result);
                self.emit(LspEvent::Ready);
                return;
            }
            Pending::Shutdown => {
                self.lock().shutdown_acked = true;
                self.cv.notify_all();
                return;
            }
            Pending::Completion { uri } => {
                let doc = self.doc(&uri);
                convert::parse_completion(result, doc.as_deref())
                    .map(|items| LspEvent::Completion { id: rid, items })
            }
            Pending::Hover => {
                convert::parse_hover(result).map(|text| LspEvent::Hover { id: rid, text })
            }
            Pending::SignatureHelp => convert::parse_signature_help(result)
                .map(|help| LspEvent::SignatureHelp { id: rid, help }),
            Pending::Definition => {
                let lookup = |uri: &str| self.doc(uri);
                convert::parse_definition(result, &lookup)
                    .map(|locations| LspEvent::Definition { id: rid, locations })
            }
            Pending::References => {
                let lookup = |uri: &str| self.doc(uri);
                convert::parse_definition(result, &lookup)
                    .map(|locations| LspEvent::References { id: rid, locations })
            }
            Pending::Rename => {
                let lookup = |uri: &str| self.doc(uri);
                convert::parse_rename(result, &lookup)
                    .map(|edit| LspEvent::Rename { id: rid, edit })
            }
            Pending::PrepareRename { uri } => {
                let lookup = |u: &str| self.doc(u);
                convert::parse_prepare_rename(result, &uri, &lookup)
                    .map(|target| LspEvent::PrepareRename { id: rid, target })
            }
            Pending::Formatting { uri } => {
                let lookup = |u: &str| self.doc(u);
                convert::parse_text_edits(result, &uri, &lookup)
                    .map(|edits| LspEvent::Formatting { id: rid, edits })
            }
            Pending::DocumentSymbols { uri } => {
                let lookup = |u: &str| self.doc(u);
                convert::parse_document_symbols(result, &uri, &lookup)
                    .map(|symbols| LspEvent::DocumentSymbols { id: rid, symbols })
            }
            Pending::CodeAction => {
                let lookup = |uri: &str| self.doc(uri);
                convert::parse_code_actions(result, &lookup).map(|parsed| {
                    let mut st = self.lock();
                    st.code_action_raw.clear();
                    let actions = parsed
                        .into_iter()
                        .map(|(mut action, raw)| {
                            if let Some(raw) = raw {
                                let token = st.next_action_token;
                                st.next_action_token += 1;
                                st.code_action_raw.insert(token, raw);
                                action.resolve_token = Some(token);
                            }
                            action
                        })
                        .collect();
                    LspEvent::CodeActions { id: rid, actions }
                })
            }
            Pending::CodeActionResolve => {
                let lookup = |uri: &str| self.doc(uri);
                convert::parse_code_action_resolved(result, &lookup)
                    .map(|action| LspEvent::CodeActionResolved { id: rid, action })
            }
        };
        self.emit(ev.unwrap_or_else(|message| LspEvent::RequestFailed { id: rid, message }));
    }

    fn finish_handshake(&self, result: &Value) {
        let triggers = |path: &[&str]| -> Vec<String> {
            let mut v = result.get("capabilities").unwrap_or(&Value::Null);
            for p in path {
                v = v.get(p).unwrap_or(&Value::Null);
            }
            v.as_array()
                .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect())
                .unwrap_or_default()
        };
        let completion = triggers(&["completionProvider", "triggerCharacters"]);
        let signature = triggers(&["signatureHelpProvider", "triggerCharacters"]);
        {
            let mut st = self.lock();
            st.completion_triggers = completion;
            st.signature_triggers = signature;
            st.phase = Phase::Ready;
            // `initialized` must precede everything queued during the handshake.
            let _ = self.out.send(frame(&notification("initialized", json!({}))));
            for q in std::mem::take(&mut st.queued) {
                let _ = self.out.send(q);
            }
        }
        self.cv.notify_all();
    }
}

/// Capabilities advertised to the server.
pub(crate) fn client_capabilities() -> Value {
    let kinds: Vec<u32> = (1..=25).collect();
    json!({
        "general": {"positionEncodings": ["utf-16"]},
        "workspace": {
            "workspaceFolders": true,
            "configuration": true,
            "applyEdit": true,
            "workspaceEdit": {"documentChanges": true}
        },
        "textDocument": {
            "synchronization": {
                "dynamicRegistration": false,
                "willSave": false,
                "willSaveWaitUntil": false,
                "didSave": true
            },
            "publishDiagnostics": {
                "relatedInformation": false,
                "versionSupport": true,
                "codeDescriptionSupport": false,
                "dataSupport": false
            },
            "completion": {
                "dynamicRegistration": false,
                "contextSupport": false,
                "completionItem": {
                    "snippetSupport": true,
                    "commitCharactersSupport": false,
                    "documentationFormat": ["markdown", "plaintext"],
                    "deprecatedSupport": false,
                    "preselectSupport": false
                },
                "completionItemKind": {"valueSet": kinds}
            },
            "hover": {
                "dynamicRegistration": false,
                "contentFormat": ["markdown", "plaintext"]
            },
            "signatureHelp": {
                "dynamicRegistration": false,
                "signatureInformation": {
                    "documentationFormat": ["markdown", "plaintext"],
                    "parameterInformation": {"labelOffsetSupport": true},
                    "activeParameterSupport": true
                },
                "contextSupport": false
            },
            "definition": {"dynamicRegistration": false, "linkSupport": true},
            "implementation": {"dynamicRegistration": false, "linkSupport": true},
            "typeDefinition": {"dynamicRegistration": false, "linkSupport": true},
            "declaration": {"dynamicRegistration": false, "linkSupport": true},
            "references": {"dynamicRegistration": false},
            "rename": {
                "dynamicRegistration": false,
                "prepareSupport": true,
                "honorsChangeAnnotations": false
            },
            "codeAction": {
                "dynamicRegistration": false,
                "isPreferredSupport": true,
                "disabledSupport": true,
                "dataSupport": true,
                "resolveSupport": {"properties": ["edit"]},
                "codeActionLiteralSupport": {"codeActionKind": {"valueSet": [
                    "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                    "refactor.rewrite", "source", "source.organizeImports"
                ]}}
            },
            "documentSymbol": {
                "dynamicRegistration": false,
                "hierarchicalDocumentSymbolSupport": true,
                "symbolKind": {"valueSet": (1..=26).collect::<Vec<u32>>()}
            },
            "formatting": {"dynamicRegistration": false},
            "rangeFormatting": {"dynamicRegistration": false}
        }
    })
}

fn initialize_params(root_uri: &str) -> Value {
    json!({
        "processId": std::process::id(),
        "clientInfo": {"name": "kodemill-editor", "version": env!("CARGO_PKG_VERSION")},
        "rootUri": root_uri,
        "workspaceFolders": [{"uri": root_uri, "name": "workspace"}],
        "capabilities": client_capabilities(),
        "trace": "off"
    })
}

fn reader_loop(shared: Arc<Shared>, mut stdout: ChildStdout, _done: Sender<()>) {
    let mut frames = FrameReader::new();
    let mut buf = [0u8; 8192];
    loop {
        match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                frames.push(&buf[..n]);
                loop {
                    match frames.next_frame() {
                        Ok(Some(body)) => shared.handle_message(&body),
                        Ok(None) => break,
                        Err(e) => shared.log(format!("lsp: {e}")),
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

fn writer_loop(rx: Receiver<Vec<u8>>, mut stdin: ChildStdin) {
    for bytes in rx {
        if stdin.write_all(&bytes).and_then(|()| stdin.flush()).is_err() {
            break;
        }
    }
}

fn stderr_loop(shared: Arc<Shared>, stderr: impl Read, _done: Sender<()>) {
    let mut r = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let s = String::from_utf8_lossy(&line);
                let s = s.trim_end_matches(['\n', '\r']);
                if !s.is_empty() {
                    shared.log(s.to_owned());
                }
            }
        }
    }
}

fn monitor_loop(shared: Arc<Shared>, child: Arc<Mutex<Child>>, io_done: Receiver<()>) {
    let code = loop {
        let status = child.lock().unwrap_or_else(|e| e.into_inner()).try_wait();
        match status {
            Ok(Some(s)) => break s.code(),
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            Err(_) => break None,
        }
    };
    // Let the reader and stderr threads drain what the server wrote before dying.
    let deadline = Instant::now() + Duration::from_secs(1);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match io_done.recv_timeout(left) {
            Ok(()) => {}
            Err(_) => break, // all senders gone (done) or timed out
        }
    }
    let failed: Vec<u64> = {
        let mut st = shared.lock();
        st.exit = Some(code);
        let mut ids: Vec<u64> = st
            .pending
            .drain()
            .filter(|(_, k)| !matches!(k, Pending::Initialize | Pending::Shutdown))
            .map(|(id, _)| id)
            .collect();
        ids.sort_unstable();
        ids
    };
    for id in failed {
        shared.emit(LspEvent::RequestFailed {
            id: RequestId(id),
            message: "language server exited".into(),
        });
    }
    shared.emit(LspEvent::Exited { code });
    shared.cv.notify_all();
}

/// A running language server.
///
/// All methods take `&self`; results come back as [`LspEvent`]s through
/// [`poll`](LspClient::poll) / [`recv_timeout`](LspClient::recv_timeout).
/// Requests made before [`LspEvent::Ready`] are queued and sent, in order,
/// once the handshake completes.
pub struct LspClient {
    shared: Arc<Shared>,
    events: Receiver<LspEvent>,
    child: Arc<Mutex<Child>>,
    pid: u32,
}

impl LspClient {
    /// Starts the server and begins the initialize handshake in the
    /// background. Returns as soon as the process is running; wait for
    /// [`LspEvent::Ready`].
    pub fn spawn(spec: ServerSpec) -> Result<LspClient, LspError> {
        let mut child = Command::new(&spec.command)
            .args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&spec.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| LspError::Spawn {
                command: spec.command.clone(),
                source,
            })?;
        let pid = child.id();
        let stdin = child.stdin.take().ok_or(LspError::NotRunning)?;
        let stdout = child.stdout.take().ok_or(LspError::NotRunning)?;
        let stderr = child.stderr.take().ok_or(LspError::NotRunning)?;

        let root_uri = path_to_uri(&spec.root);
        let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
        let (ev_tx, ev_rx) = mpsc::channel::<LspEvent>();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                docs: HashMap::new(),
                pending: HashMap::new(),
                next_id: 1,
                phase: Phase::Starting,
                queued: Vec::new(),
                shutdown_acked: false,
                exit: None,
                completion_triggers: Vec::new(),
                signature_triggers: Vec::new(),
                code_action_raw: HashMap::new(),
                next_action_token: 1,
            }),
            cv: Condvar::new(),
            out: out_tx,
            events: ev_tx,
            root_uri: root_uri.clone(),
        });
        let child = Arc::new(Mutex::new(child));

        // Queue `initialize` before any thread can race us with other traffic.
        {
            let mut st = shared.lock();
            let id = st.next_id;
            st.next_id += 1;
            st.pending.insert(id, Pending::Initialize);
            let msg = json!({
                "jsonrpc": "2.0", "id": id, "method": "initialize",
                "params": initialize_params(&root_uri)
            });
            let _ = shared.out.send(frame(&msg));
        }

        let (done_tx, done_rx) = mpsc::channel::<()>();
        thread::Builder::new()
            .name("lsp-writer".into())
            .spawn(move || writer_loop(out_rx, stdin))?;
        {
            let s = shared.clone();
            let d = done_tx.clone();
            thread::Builder::new()
                .name("lsp-reader".into())
                .spawn(move || reader_loop(s, stdout, d))?;
        }
        {
            let s = shared.clone();
            thread::Builder::new()
                .name("lsp-stderr".into())
                .spawn(move || stderr_loop(s, stderr, done_tx))?;
        }
        {
            let s = shared.clone();
            let c = child.clone();
            thread::Builder::new()
                .name("lsp-monitor".into())
                .spawn(move || monitor_loop(s, c, done_rx))?;
        }

        Ok(LspClient {
            shared,
            events: ev_rx,
            child,
            pid,
        })
    }

    /// OS process id of the server.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether the handshake has completed and the server is alive.
    pub fn is_ready(&self) -> bool {
        let st = self.shared.lock();
        st.phase == Phase::Ready && st.exit.is_none()
    }

    /// `Some(code)` once the server process has exited.
    pub fn exit_status(&self) -> Option<Option<i32>> {
        self.shared.lock().exit
    }

    /// Characters on which the server asked completion to be triggered
    /// (known after [`LspEvent::Ready`]).
    pub fn completion_trigger_characters(&self) -> Vec<String> {
        self.shared.lock().completion_triggers.clone()
    }

    /// Characters on which the server asked signature help to be triggered
    /// (known after [`LspEvent::Ready`]).
    pub fn signature_trigger_characters(&self) -> Vec<String> {
        self.shared.lock().signature_triggers.clone()
    }

    /// Next pending event, without blocking.
    pub fn poll(&self) -> Option<LspEvent> {
        self.events.try_recv().ok()
    }

    /// Next event, waiting at most `timeout`.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<LspEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    // ---- document synchronisation (full-text) ----

    /// Announces an opened document (version 1). Returns the version.
    pub fn did_open(&self, uri: &str, language_id: &str, text: &str) -> Result<i32, LspError> {
        let version = 1;
        {
            let mut st = self.shared.lock();
            if st.docs.contains_key(uri) {
                return Err(LspError::AlreadyOpen(uri.to_owned()));
            }
            st.docs.insert(
                uri.to_owned(),
                OpenDoc {
                    version,
                    text: Arc::new(DocText::new(text)),
                },
            );
        }
        let r = self.shared.notify(
            "textDocument/didOpen",
            json!({"textDocument": {
                "uri": uri, "languageId": language_id, "version": version, "text": text
            }}),
        );
        if r.is_err() {
            self.shared.lock().docs.remove(uri);
        }
        r.map(|()| version)
    }

    /// Replaces the document's full text and bumps its version. Returns the
    /// new version (match it against [`LspEvent::Diagnostics::version`]).
    pub fn did_change(&self, uri: &str, new_text: &str) -> Result<i32, LspError> {
        let version = {
            let mut st = self.shared.lock();
            let doc = st
                .docs
                .get_mut(uri)
                .ok_or_else(|| LspError::UnknownDocument(uri.to_owned()))?;
            doc.version += 1;
            doc.text = Arc::new(DocText::new(new_text));
            doc.version
        };
        self.shared.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": uri, "version": version},
                "contentChanges": [{"text": new_text}]
            }),
        )?;
        Ok(version)
    }

    /// Announces that the document was saved (its current text is included).
    pub fn did_save(&self, uri: &str) -> Result<(), LspError> {
        let text = self
            .shared
            .doc(uri)
            .ok_or_else(|| LspError::UnknownDocument(uri.to_owned()))?;
        self.shared.notify(
            "textDocument/didSave",
            json!({"textDocument": {"uri": uri}, "text": text.text()}),
        )
    }

    /// Announces that the document was closed and forgets its text.
    pub fn did_close(&self, uri: &str) -> Result<(), LspError> {
        if self.shared.lock().docs.remove(uri).is_none() {
            return Err(LspError::UnknownDocument(uri.to_owned()));
        }
        self.shared.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        )
    }

    // ---- requests ----

    fn position_params(&self, uri: &str, pos: Position) -> Value {
        let (line, col) = match self.shared.doc(uri) {
            Some(d) => d.char_to_utf16(pos),
            None => pos,
        };
        json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": col}})
    }

    /// Requests completions at an editor position. Result: [`LspEvent::Completion`].
    pub fn completion(&self, uri: &str, pos: Position) -> RequestId {
        let params = self.position_params(uri, pos);
        self.shared.request(
            Pending::Completion { uri: uri.to_owned() },
            "textDocument/completion",
            params,
        )
    }

    /// Requests hover information. Result: [`LspEvent::Hover`].
    pub fn hover(&self, uri: &str, pos: Position) -> RequestId {
        let params = self.position_params(uri, pos);
        self.shared
            .request(Pending::Hover, "textDocument/hover", params)
    }

    /// Requests signature help. Result: [`LspEvent::SignatureHelp`].
    pub fn signature_help(&self, uri: &str, pos: Position) -> RequestId {
        let params = self.position_params(uri, pos);
        self.shared
            .request(Pending::SignatureHelp, "textDocument/signatureHelp", params)
    }

    /// Requests go-to-definition. Result: [`LspEvent::Definition`].
    pub fn definition(&self, uri: &str, pos: Position) -> RequestId {
        let params = self.position_params(uri, pos);
        self.shared
            .request(Pending::Definition, "textDocument/definition", params)
    }

    /// Requests go-to-implementation. Result: [`LspEvent::Definition`]
    /// (same payload as go-to-definition; match on the [`RequestId`]).
    pub fn implementation(&self, uri: &str, pos: Position) -> RequestId {
        let params = self.position_params(uri, pos);
        self.shared
            .request(Pending::Definition, "textDocument/implementation", params)
    }

    /// Requests go-to-type-definition. Result: [`LspEvent::Definition`].
    pub fn type_definition(&self, uri: &str, pos: Position) -> RequestId {
        let params = self.position_params(uri, pos);
        self.shared
            .request(Pending::Definition, "textDocument/typeDefinition", params)
    }

    /// Requests go-to-declaration. Result: [`LspEvent::Definition`].
    pub fn declaration(&self, uri: &str, pos: Position) -> RequestId {
        let params = self.position_params(uri, pos);
        self.shared
            .request(Pending::Definition, "textDocument/declaration", params)
    }

    /// Requests all references to the symbol at `pos`; `include_declaration`
    /// also returns the declaration itself. Result: [`LspEvent::References`].
    pub fn references(&self, uri: &str, pos: Position, include_declaration: bool) -> RequestId {
        let mut params = self.position_params(uri, pos);
        params["context"] = json!({"includeDeclaration": include_declaration});
        self.shared
            .request(Pending::References, "textDocument/references", params)
    }

    /// Asks whether the symbol at `pos` can be renamed and what range it
    /// spans. Result: [`LspEvent::PrepareRename`].
    pub fn prepare_rename(&self, uri: &str, pos: Position) -> RequestId {
        let params = self.position_params(uri, pos);
        self.shared.request(
            Pending::PrepareRename { uri: uri.to_owned() },
            "textDocument/prepareRename",
            params,
        )
    }

    /// Renames the symbol at `pos` to `new_name`. Result: [`LspEvent::Rename`]
    /// carrying the edits; nothing is applied by the client.
    pub fn rename(&self, uri: &str, pos: Position, new_name: &str) -> RequestId {
        let mut params = self.position_params(uri, pos);
        params["newName"] = json!(new_name);
        self.shared
            .request(Pending::Rename, "textDocument/rename", params)
    }

    /// Requests code actions for `range` (char columns). `diagnostics` are the
    /// diagnostics overlapping the range (pass those last published for the
    /// document); they are converted back to UTF-16 and sent as the request
    /// context. Result: [`LspEvent::CodeActions`].
    pub fn code_action(
        &self,
        uri: &str,
        range: TextRange,
        diagnostics: &[Diagnostic],
    ) -> RequestId {
        let doc = self.shared.doc(uri);
        let diags: Vec<Value> = diagnostics
            .iter()
            .map(|d| convert::diagnostic_to_lsp(doc.as_deref(), d))
            .collect();
        let params = json!({
            "textDocument": {"uri": uri},
            "range": convert::range_to_lsp(doc.as_deref(), range),
            "context": {"diagnostics": diags, "triggerKind": 1}
        });
        self.shared
            .request(Pending::CodeAction, "textDocument/codeAction", params)
    }

    /// Asks the server to fill in the edit of an action returned with a
    /// [`resolve_token`](CodeAction::resolve_token). Result:
    /// [`LspEvent::CodeActionResolved`]. An action without a token (or one
    /// from an older code-action response) fails immediately with
    /// [`LspEvent::RequestFailed`].
    pub fn resolve_code_action(&self, action: &CodeAction) -> RequestId {
        let raw = action
            .resolve_token
            .and_then(|t| self.shared.lock().code_action_raw.get(&t).cloned());
        match raw {
            Some(raw) => self
                .shared
                .request(Pending::CodeActionResolve, "codeAction/resolve", raw),
            None => self.shared.fail_request("code action cannot be resolved"),
        }
    }

    /// Formats the whole document. Result: [`LspEvent::Formatting`].
    pub fn formatting(&self, uri: &str, tab_size: u32, insert_spaces: bool) -> RequestId {
        let params = json!({
            "textDocument": {"uri": uri},
            "options": {"tabSize": tab_size, "insertSpaces": insert_spaces}
        });
        self.shared.request(
            Pending::Formatting { uri: uri.to_owned() },
            "textDocument/formatting",
            params,
        )
    }

    /// Formats `range` (char columns). Result: [`LspEvent::Formatting`].
    pub fn range_formatting(
        &self,
        uri: &str,
        range: TextRange,
        tab_size: u32,
        insert_spaces: bool,
    ) -> RequestId {
        let doc = self.shared.doc(uri);
        let params = json!({
            "textDocument": {"uri": uri},
            "range": convert::range_to_lsp(doc.as_deref(), range),
            "options": {"tabSize": tab_size, "insertSpaces": insert_spaces}
        });
        self.shared.request(
            Pending::Formatting { uri: uri.to_owned() },
            "textDocument/rangeFormatting",
            params,
        )
    }

    /// Requests the document outline. Result: [`LspEvent::DocumentSymbols`].
    pub fn document_symbols(&self, uri: &str) -> RequestId {
        let params = json!({"textDocument": {"uri": uri}});
        self.shared.request(
            Pending::DocumentSymbols { uri: uri.to_owned() },
            "textDocument/documentSymbol",
            params,
        )
    }

    // ---- shutdown ----

    /// Politely stops the server (`shutdown` + `exit`), killing it if it has
    /// not exited after [`DEFAULT_SHUTDOWN_TIMEOUT`]. Returns the exit code
    /// (`None` if killed by a signal). Idempotent.
    pub fn shutdown(&self) -> Option<i32> {
        self.shutdown_timeout(DEFAULT_SHUTDOWN_TIMEOUT)
    }

    /// Like [`shutdown`](LspClient::shutdown) with an explicit total budget
    /// for the graceful part. The process is always reaped before returning.
    pub fn shutdown_timeout(&self, timeout: Duration) -> Option<i32> {
        let sh = &self.shared;
        let deadline = Instant::now() + timeout;

        // Let a handshake in progress settle: `shutdown` is invalid before it.
        sh.wait_until(deadline, |s| s.phase != Phase::Starting || s.exit.is_some());

        let sent = {
            let mut st = sh.lock();
            if st.exit.is_none() && st.phase == Phase::Ready {
                let id = st.next_id;
                st.next_id += 1;
                st.pending.insert(id, Pending::Shutdown);
                let msg = json!({"jsonrpc": "2.0", "id": id, "method": "shutdown"});
                let _ = sh.out.send(frame(&msg));
                true
            } else {
                false
            }
        };
        if sent {
            sh.wait_until(deadline, |s| s.shutdown_acked || s.exit.is_some());
        }
        if sh.lock().exit.is_none() {
            let _ = sh.out.send(frame(&json!({"jsonrpc": "2.0", "method": "exit"})));
        }
        if !sh.wait_until(deadline, |s| s.exit.is_some()) {
            let _ = self.child.lock().unwrap_or_else(|e| e.into_inner()).kill();
            sh.wait_until(Instant::now() + Duration::from_secs(2), |s| s.exit.is_some());
        }
        sh.lock().exit.flatten()
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        if self.shared.lock().exit.is_none() {
            self.shutdown();
        }
    }
}

impl fmt::Debug for LspClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LspClient").field("pid", &self.pid).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_deserialize_into_typed_lsp_types() {
        let caps: lsp_types::ClientCapabilities =
            serde_json::from_value(client_capabilities()).expect("typed capabilities");
        let td = caps.text_document.expect("textDocument");
        assert_eq!(
            td.completion
                .and_then(|c| c.completion_item)
                .and_then(|i| i.snippet_support),
            Some(true)
        );
        assert!(td.hover.is_some() && td.signature_help.is_some());
        assert_eq!(td.definition.and_then(|d| d.link_support), Some(true));
        assert!(td.publish_diagnostics.is_some());
    }

    #[test]
    fn action_capabilities_are_advertised() {
        let caps: lsp_types::ClientCapabilities =
            serde_json::from_value(client_capabilities()).expect("typed capabilities");
        let td = caps.text_document.expect("textDocument");
        assert_eq!(td.rename.and_then(|r| r.prepare_support), Some(true));
        assert!(td.references.is_some());
        assert!(td.formatting.is_some() && td.range_formatting.is_some());
        assert_eq!(
            td.document_symbol.and_then(|d| d.hierarchical_document_symbol_support),
            Some(true)
        );
        let ca = td.code_action.expect("codeAction");
        assert!(ca.code_action_literal_support.is_some());
        assert_eq!(ca.is_preferred_support, Some(true));
        assert!(ca.resolve_support.is_some());
        assert_eq!(td.implementation.and_then(|d| d.link_support), Some(true));
        assert_eq!(td.type_definition.and_then(|d| d.link_support), Some(true));
        assert_eq!(td.declaration.and_then(|d| d.link_support), Some(true));
        let ws = caps.workspace.expect("workspace");
        assert_eq!(ws.apply_edit, Some(true));
        assert_eq!(ws.workspace_edit.and_then(|w| w.document_changes), Some(true));
    }

    #[test]
    fn initialize_params_deserialize_into_typed_lsp_types() {
        let p: lsp_types::InitializeParams =
            serde_json::from_value(initialize_params("file:///work")).expect("typed params");
        assert_eq!(p.process_id, Some(std::process::id()));
        assert_eq!(p.workspace_folders.map(|w| w.len()), Some(1));
    }

    #[test]
    fn spawn_of_missing_binary_is_a_spawn_error() {
        let err = LspClient::spawn(ServerSpec {
            command: "definitely-not-a-real-language-server-binary".into(),
            args: vec![],
            env: vec![],
            root: std::env::temp_dir(),
        })
        .unwrap_err();
        assert!(matches!(err, LspError::Spawn { .. }));
        assert!(err.to_string().contains("definitely-not"));
    }
}
