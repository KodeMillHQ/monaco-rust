//! Integration tests: drive `LspClient` against `tests/mock_server.py`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use editor_lsp::*;

const WAIT: Duration = Duration::from_secs(15);

fn mock_path() -> String {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/mock_server.py").to_owned()
}

/// A fresh scratch directory for one test.
fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lsp-it").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn spec(root: &Path, flags: &[&str]) -> ServerSpec {
    let mut args = vec![mock_path()];
    args.extend(flags.iter().map(|s| s.to_string()));
    ServerSpec {
        command: "python3".into(),
        args,
        env: vec![],
        root: root.to_path_buf(),
    }
}

fn spawn(name: &str, flags: &[&str]) -> (LspClient, PathBuf) {
    let root = scratch(name);
    let c = LspClient::spawn(spec(&root, flags)).expect("spawn mock server");
    (c, root)
}

/// Waits for the first event `f` maps to `Some`, panicking with everything
/// seen on timeout. Returns the mapped value and all events seen before it.
fn wait_with<T>(
    c: &LspClient,
    what: &str,
    mut f: impl FnMut(&LspEvent) -> Option<T>,
) -> (T, Vec<LspEvent>) {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match c.recv_timeout(left.max(Duration::from_millis(1))) {
            Some(ev) => {
                if let Some(v) = f(&ev) {
                    return (v, seen);
                }
                seen.push(ev);
            }
            None => panic!("timed out waiting for {what}; saw {seen:#?}"),
        }
        if Instant::now() > deadline {
            panic!("timed out waiting for {what}; saw {seen:#?}");
        }
    }
}

fn wait_for<T>(c: &LspClient, what: &str, f: impl FnMut(&LspEvent) -> Option<T>) -> T {
    wait_with(c, what, f).0
}

fn wait_ready(c: &LspClient) {
    wait_for(c, "Ready", |e| matches!(e, LspEvent::Ready).then_some(()));
}

fn wait_log(c: &LspClient, needle: &str) {
    wait_for(c, &format!("log containing {needle:?}"), |e| match e {
        LspEvent::Log(l) if l.contains(needle) => Some(()),
        _ => None,
    });
}

fn wait_diagnostics(c: &LspClient, uri: &str) -> (Option<i32>, Vec<Diagnostic>) {
    wait_for(c, "Diagnostics", |e| match e {
        LspEvent::Diagnostics { uri: u, version, items } if u == uri => {
            Some((*version, items.clone()))
        }
        _ => None,
    })
}

fn doc_uri(root: &Path, name: &str) -> String {
    path_to_uri(&root.join(name))
}

fn process_gone(pid: u32) -> bool {
    !Path::new(&format!("/proc/{pid}")).exists()
}

const EMOJI_DOC: &str = "😀ab\n";

#[test]
fn handshake_reaches_ready_and_exposes_server_info() {
    let (c, _root) = spawn("handshake", &[]);
    // Ready, plus the forwarded stderr line and the server's note that it saw
    // `initialized`; arrival order between these streams is not defined.
    let mut missing = vec!["mock: starting", "mock: initialized"];
    let mut ready = false;
    wait_for(&c, "Ready + starting/initialized logs", |e| {
        match e {
            LspEvent::Ready => ready = true,
            LspEvent::Log(l) => missing.retain(|m| !l.contains(m)),
            _ => {}
        }
        (ready && missing.is_empty()).then_some(())
    });
    assert!(c.is_ready());
    assert_eq!(c.completion_trigger_characters(), vec![".", ":"]);
    assert_eq!(c.signature_trigger_characters(), vec!["(", ","]);
}

#[test]
fn server_initiated_requests_are_answered() {
    let (c, _root) = spawn("server-requests", &[]);
    wait_log(&c, "config-reply:2"); // workspace/configuration -> two nulls
    wait_log(&c, "register-reply:None"); // client/registerCapability -> null
    wait_log(&c, "odd-reply:-32601"); // unknown method -> MethodNotFound
}

#[test]
fn diagnostics_columns_are_converted_for_astral_chars() {
    let (c, root) = spawn("diag", &[]);
    let uri = doc_uri(&root, "a.rs");
    // `let s = "😀"; BAD`: BAD starts at char 13 (UTF-16 column 14).
    let text = "let s = \"😀\"; BAD\nWARN here\n";
    assert_eq!(c.did_open(&uri, "rust", text).unwrap(), 1);
    let (version, items) = wait_diagnostics(&c, &uri);
    assert_eq!(version, Some(1));
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].severity, Severity::Error);
    assert_eq!(items[0].range, TextRange { start: (0, 13), end: (0, 16) });
    assert_eq!(items[0].message, "found BAD");
    assert_eq!(items[0].source.as_deref(), Some("mock"));
    assert_eq!(items[0].code.as_deref(), Some("E001"));
    assert_eq!(items[1].severity, Severity::Warning);
    assert_eq!(items[1].range, TextRange { start: (1, 0), end: (1, 4) });
    assert_eq!(items[1].code.as_deref(), Some("42")); // numeric code stringified
}

#[test]
fn did_change_bumps_version_and_republishes() {
    let (c, root) = spawn("change", &[]);
    let uri = doc_uri(&root, "b.rs");
    c.did_open(&uri, "rust", "fine\n").unwrap();
    let (v1, items) = wait_diagnostics(&c, &uri);
    assert_eq!((v1, items.len()), (Some(1), 0));
    assert_eq!(c.did_change(&uri, "😀😀 BAD\n").unwrap(), 2);
    let (v2, items) = wait_diagnostics(&c, &uri);
    assert_eq!(v2, Some(2));
    // Two emoji + space = 3 chars before BAD, though 5 UTF-16 units.
    assert_eq!(items[0].range.start, (0, 3));
    assert_eq!(c.did_change(&uri, "x").unwrap(), 3);
}

#[test]
fn close_clears_diagnostics_and_document_errors_are_reported() {
    let (c, root) = spawn("close", &[]);
    let uri = doc_uri(&root, "c.rs");
    assert!(matches!(c.did_change(&uri, "x"), Err(LspError::UnknownDocument(_))));
    assert!(matches!(c.did_save(&uri), Err(LspError::UnknownDocument(_))));
    assert!(matches!(c.did_close(&uri), Err(LspError::UnknownDocument(_))));
    c.did_open(&uri, "rust", "BAD\n").unwrap();
    assert!(matches!(c.did_open(&uri, "rust", "again"), Err(LspError::AlreadyOpen(_))));
    let (_, items) = wait_diagnostics(&c, &uri);
    assert_eq!(items.len(), 1);
    c.did_close(&uri).unwrap();
    let (version, items) = wait_diagnostics(&c, &uri);
    assert_eq!((version, items.len()), (None, 0));
}

#[test]
fn did_save_sends_current_text() {
    let (c, root) = spawn("save", &[]);
    let uri = doc_uri(&root, "s.rs");
    c.did_open(&uri, "rust", "abc").unwrap();
    c.did_change(&uri, "abcdef").unwrap();
    c.did_save(&uri).unwrap();
    wait_log(&c, "len=6"); // text of the *changed* document, not the opened one
}

#[test]
fn completion_list_form_with_positions_and_edits_converted() {
    let (c, root) = spawn("completion-list", &[]);
    let uri = doc_uri(&root, "list.txt");
    c.did_open(&uri, "plaintext", EMOJI_DOC).unwrap();
    // End of line: char col 3 == UTF-16 col 4.
    let id = c.completion(&uri, (0, 3));
    let items = wait_for(&c, "Completion", |e| match e {
        LspEvent::Completion { id: i, items } if *i == id => Some(items.clone()),
        _ => None,
    });
    assert_eq!(items.len(), 2);
    let it = &items[0];
    assert_eq!(it.label, "println");
    assert_eq!(it.kind, CompletionKind::Function);
    assert_eq!(it.detail.as_deref(), Some("pos=0:4")); // request used UTF-16
    assert_eq!(it.documentation.as_deref(), Some("Prints **text**"));
    assert_eq!(it.insert_text, "println!");
    assert_eq!(it.filter_text, "print");
    assert_eq!(it.sort_text, "0001");
    // Server edit is UTF-16 [2,4); in chars that is [1,3).
    assert_eq!(
        it.text_edit,
        Some((TextRange { start: (0, 1), end: (0, 3) }, "println".to_string()))
    );
    assert_eq!(items[1].kind, CompletionKind::Other);
    assert_eq!(items[1].insert_text, "weird");
}

#[test]
fn completion_array_form() {
    let (c, root) = spawn("completion-array", &[]);
    let uri = doc_uri(&root, "array.txt");
    c.did_open(&uri, "plaintext", "x").unwrap();
    let id = c.completion(&uri, (0, 1));
    let items = wait_for(&c, "Completion", |e| match e {
        LspEvent::Completion { id: i, items } if *i == id => Some(items.clone()),
        _ => None,
    });
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "only");
    assert_eq!(items[0].insert_text, "only");
    assert_eq!(items[0].kind, CompletionKind::Other);
    assert!(items[0].text_edit.is_none());
}

#[test]
fn hover_markdown_becomes_text() {
    let (c, root) = spawn("hover", &[]);
    let uri = doc_uri(&root, "h.txt");
    c.did_open(&uri, "plaintext", EMOJI_DOC).unwrap();
    let id = c.hover(&uri, (0, 2));
    let text = wait_for(&c, "Hover", |e| match e {
        LspEvent::Hover { id: i, text } if *i == id => Some(text.clone()),
        _ => None,
    });
    assert_eq!(text.as_deref(), Some("**bold** pos=0:3"));
}

#[test]
fn hover_null_is_none() {
    let (c, root) = spawn("hover-null", &[]);
    let uri = doc_uri(&root, "nohover.txt");
    let id = c.hover(&uri, (0, 0));
    let text = wait_for(&c, "Hover", |e| match e {
        LspEvent::Hover { id: i, text } if *i == id => Some(text.clone()),
        _ => None,
    });
    assert_eq!(text, None);
}

#[test]
fn request_failure_is_an_event() {
    let (c, root) = spawn("req-err", &[]);
    let uri = doc_uri(&root, "fail.txt");
    let id = c.hover(&uri, (0, 0));
    let msg = wait_for(&c, "RequestFailed", |e| match e {
        LspEvent::RequestFailed { id: i, message } if *i == id => Some(message.clone()),
        _ => None,
    });
    assert!(msg.contains("hover failed"), "{msg}");
    assert!(msg.contains("-32803"), "{msg}");
    // The client is still usable afterwards.
    let id2 = c.hover(&doc_uri(&root, "ok.txt"), (0, 0));
    assert_ne!(id, id2);
    wait_for(&c, "second Hover", |e| {
        matches!(e, LspEvent::Hover { id, .. } if *id == id2).then_some(())
    });
}

#[test]
fn signature_help_with_offset_and_string_labels() {
    let (c, root) = spawn("sig", &[]);
    let uri = doc_uri(&root, "sig.txt");
    c.did_open(&uri, "plaintext", "x").unwrap();
    let id = c.signature_help(&uri, (0, 1));
    let help = wait_for(&c, "SignatureHelp", |e| match e {
        LspEvent::SignatureHelp { id: i, help } if *i == id => Some(help.clone()),
        _ => None,
    })
    .expect("help");
    assert_eq!(help.active_signature, 0);
    assert_eq!(help.active_parameter, 1);
    let s = &help.signatures[0];
    assert_eq!(s.label, "😀(a: i32, b)");
    assert_eq!(s.documentation.as_deref(), Some("sig docs"));
    // UTF-16 offsets [3,9) -> chars [2,8); string label "b" found at char 10.
    assert_eq!(s.parameters, vec![(2, 8), (10, 11)]);
}

fn definition(c: &LspClient, uri: &str) -> Vec<Location> {
    let id = c.definition(uri, (0, 0));
    wait_for(c, "Definition", |e| match e {
        LspEvent::Definition { id: i, locations } if *i == id => Some(locations.clone()),
        _ => None,
    })
}

#[test]
fn definition_scalar_array_and_link() {
    let (c, root) = spawn("definition", &[]);
    // Target text: `target` is at UTF-16 [5,11) = chars [4,10).
    let target_text = "😀fn target() {}\n";
    std::fs::write(root.join("target.rs"), target_text).unwrap();
    let want = TextRange { start: (0, 4), end: (0, 10) };

    let scalar = doc_uri(&root, "scalar.txt");
    c.did_open(&scalar, "plaintext", target_text).unwrap();
    assert_eq!(
        definition(&c, &scalar),
        vec![Location { path: root.join("scalar.txt"), range: want }]
    );

    let array = doc_uri(&root, "many.txt");
    c.did_open(&array, "plaintext", target_text).unwrap();
    let locs = definition(&c, &array);
    assert_eq!(locs.len(), 2);
    assert!(locs.iter().all(|l| l.range == want && l.path == root.join("many.txt")));

    // LocationLink into a file that is NOT open: converted from disk contents.
    let link = doc_uri(&root, "link.txt");
    assert_eq!(
        definition(&c, &link),
        vec![Location { path: root.join("target.rs"), range: want }]
    );
}

// ---- actions: rename, references, code actions, formatting, symbols, applyEdit ----

/// `😀` is two UTF-16 units, so every char column after it is shifted by one.
const ACTION_DOC: &str = "😀abcd\n";

fn open_action_doc(c: &LspClient, root: &Path, name: &str) -> String {
    let uri = doc_uri(root, name);
    c.did_open(&uri, "plaintext", ACTION_DOC).unwrap();
    uri
}

fn rename_edit(c: &LspClient, uri: &str, new_name: &str) -> Option<WorkspaceEdit> {
    let id = c.rename(uri, (0, 1), new_name);
    wait_for(c, "Rename", |e| match e {
        LspEvent::Rename { id: i, edit } if *i == id => Some(edit.clone()),
        _ => None,
    })
}

fn prepare_rename(c: &LspClient, uri: &str) -> Option<RenameTarget> {
    let id = c.prepare_rename(uri, (0, 1));
    wait_for(c, "PrepareRename", |e| match e {
        LspEvent::PrepareRename { id: i, target } if *i == id => Some(target.clone()),
        _ => None,
    })
}

#[test]
fn rename_changes_form_converts_open_and_unreadable_files() {
    let (c, root) = spawn("rename", &[]);
    let uri = open_action_doc(&c, &root, "rename.rs");
    let edit = rename_edit(&c, &uri, "better").expect("an edit");
    assert!(edit.resource_ops.is_empty());
    // Files come back sorted by URI: other.rs, rename.rs.
    assert_eq!(edit.files.len(), 2);
    // Not open and not on disk: columns pass through unconverted (utf16 2..5).
    assert_eq!(edit.files[0].path, root.join("other.rs"));
    assert_eq!(edit.files[0].version, None);
    assert_eq!(
        edit.files[0].edits,
        vec![(TextRange { start: (0, 2), end: (0, 5) }, "better".to_string())]
    );
    // Open document: utf16 2..5 -> chars 1..4.
    assert_eq!(edit.files[1].path, root.join("rename.rs"));
    assert_eq!(edit.files[1].uri, uri);
    assert_eq!(
        edit.files[1].edits,
        vec![(TextRange { start: (0, 1), end: (0, 4) }, "better".to_string())]
    );
}

#[test]
fn rename_document_changes_form_has_version_and_resource_ops() {
    let (c, root) = spawn("rename-doc-changes", &[]);
    let uri = open_action_doc(&c, &root, "docchanges.rs");
    let edit = rename_edit(&c, &uri, "n").expect("an edit");
    assert_eq!(edit.files.len(), 1);
    assert_eq!(edit.files[0].version, Some(1));
    assert_eq!(edit.files[0].edits[0].0, TextRange { start: (0, 1), end: (0, 4) });
    assert_eq!(edit.resource_ops, vec![ResourceOp::Create { path: root.join("created.rs") }]);
}

#[test]
fn rename_null_and_prepare_rename_shapes() {
    let (c, root) = spawn("prepare-rename", &[]);
    let none = open_action_doc(&c, &root, "norename.rs");
    assert_eq!(rename_edit(&c, &none, "x"), None);

    let ok = open_action_doc(&c, &root, "prep.rs");
    assert_eq!(
        prepare_rename(&c, &ok),
        Some(RenameTarget {
            range: Some(TextRange { start: (0, 1), end: (0, 4) }),
            placeholder: Some("old".into()),
        })
    );
    let default = open_action_doc(&c, &root, "defaultb.rs");
    assert_eq!(prepare_rename(&c, &default), Some(RenameTarget::default()));
    let null = open_action_doc(&c, &root, "noprep.rs");
    assert_eq!(prepare_rename(&c, &null), None);
}

#[test]
fn references_respect_include_declaration_and_convert_columns() {
    let (c, root) = spawn("references", &[]);
    let uri = open_action_doc(&c, &root, "refs.rs");
    let refs = |include| {
        let id = c.references(&uri, (0, 1), include);
        wait_for(&c, "References", |e| match e {
            LspEvent::References { id: i, locations } if *i == id => Some(locations.clone()),
            _ => None,
        })
    };
    let reference = Location {
        path: root.join("refs.rs"),
        range: TextRange { start: (0, 1), end: (0, 2) },
    };
    assert_eq!(refs(false), vec![reference.clone()]);
    let with_decl = refs(true);
    assert_eq!(with_decl.len(), 2);
    // Declaration utf16 0..2 (the emoji) -> chars 0..1.
    assert_eq!(with_decl[0].range, TextRange { start: (0, 0), end: (0, 1) });
    assert_eq!(with_decl[1], reference);
}

fn code_actions(
    c: &LspClient,
    uri: &str,
    range: TextRange,
    diags: &[Diagnostic],
) -> Vec<CodeAction> {
    let id = c.code_action(uri, range, diags);
    wait_for(c, "CodeActions", |e| match e {
        LspEvent::CodeActions { id: i, actions } if *i == id => Some(actions.clone()),
        _ => None,
    })
}

#[test]
fn code_actions_send_diagnostics_and_parse_all_shapes() {
    let (c, root) = spawn("code-actions", &[]);
    let uri = open_action_doc(&c, &root, "actions.rs");
    let diag = Diagnostic {
        range: TextRange { start: (0, 1), end: (0, 3) },
        severity: Severity::Warning,
        message: "m".into(),
        source: Some("mock".into()),
        code: Some("7".into()),
    };
    let range = TextRange { start: (0, 1), end: (0, 3) };
    let actions = code_actions(&c, &uri, range, &[diag]);
    // The malformed fifth entry is skipped.
    assert_eq!(actions.len(), 4, "{actions:#?}");

    // 1: eager quick fix. The title echoes what the server received: one
    // diagnostic, numeric code 7, UTF-16 columns 2..4.
    let fix = &actions[0];
    assert_eq!(fix.title, "fix:1:m:7:2:4");
    assert_eq!(fix.kind.as_deref(), Some("quickfix"));
    assert!(fix.is_preferred);
    assert_eq!(fix.resolve_token, None);
    let edit = fix.edit.as_ref().expect("eager edit");
    assert_eq!(edit.files[0].path, root.join("actions.rs"));
    assert_eq!(
        edit.files[0].edits,
        vec![(TextRange { start: (0, 1), end: (0, 3) }, "FIXED".to_string())]
    );

    // 2: bare Command.
    let cmd = &actions[1];
    assert_eq!(cmd.title, "Run mock");
    assert_eq!(
        cmd.command,
        Some(Command {
            title: "Run mock".into(),
            command: "mock.run".into(),
            arguments_json: Some("[1,\"x\"]".into()),
        })
    );
    assert!(cmd.edit.is_none() && !cmd.is_preferred && cmd.disabled.is_none());

    // 4: disabled, with a nested command object.
    let off = &actions[3];
    assert_eq!(off.disabled.as_deref(), Some("not here"));
    assert_eq!(off.command.as_ref().map(|c| c.command.as_str()), Some("mock.noop"));
    assert_eq!(off.command.as_ref().unwrap().arguments_json, None);

    // 3: lazy action -> resolve fills in the edit.
    let lazy = &actions[2];
    assert_eq!(lazy.title, "Lazy refactor");
    assert!(lazy.edit.is_none());
    assert!(lazy.resolve_token.is_some());
    let id = c.resolve_code_action(lazy);
    let resolved = wait_for(&c, "CodeActionResolved", |e| match e {
        LspEvent::CodeActionResolved { id: i, action } if *i == id => Some(action.clone()),
        _ => None,
    });
    assert_eq!(resolved.title, "Lazy refactor");
    assert_eq!(resolved.kind.as_deref(), Some("refactor.extract"));
    let edit = resolved.edit.expect("resolved edit");
    assert_eq!(edit.files[0].path, root.join("resolved.rs"));
    assert_eq!(edit.files[0].edits[0].1, "id=7");

    // An action that cannot be resolved fails immediately.
    let id = c.resolve_code_action(fix);
    wait_for(&c, "RequestFailed", |e| match e {
        LspEvent::RequestFailed { id: i, .. } if *i == id => Some(()),
        _ => None,
    });
}

#[test]
fn code_actions_without_diagnostics_and_null_result() {
    let (c, root) = spawn("code-actions-empty", &[]);
    let uri = open_action_doc(&c, &root, "actions.rs");
    let actions = code_actions(&c, &uri, TextRange::default(), &[]);
    assert_eq!(actions[0].title, "fix:0:None:None:None:None");
    let none = open_action_doc(&c, &root, "noactions.rs");
    assert!(code_actions(&c, &none, TextRange::default(), &[]).is_empty());
}

#[test]
fn formatting_and_range_formatting_convert_edits() {
    let (c, root) = spawn("formatting", &[]);
    let uri = open_action_doc(&c, &root, "fmt.rs");
    let id = c.formatting(&uri, 4, true);
    let edits = wait_for(&c, "Formatting", |e| match e {
        LspEvent::Formatting { id: i, edits } if *i == id => Some(edits.clone()),
        _ => None,
    });
    // utf16 0..2 (the emoji) -> chars 0..1.
    assert_eq!(
        edits,
        vec![(TextRange { start: (0, 0), end: (0, 1) }, "fmt tab=4 spaces=True".to_string())]
    );

    let range = TextRange { start: (0, 1), end: (0, 3) };
    let id = c.range_formatting(&uri, range, 2, false);
    let edits = wait_for(&c, "Formatting (range)", |e| match e {
        LspEvent::Formatting { id: i, edits } if *i == id => Some(edits.clone()),
        _ => None,
    });
    // The server saw utf16 2..4 and echoed it; the client maps it back.
    assert_eq!(edits, vec![(range, "rng 0:2-0:4 tab=2".to_string())]);
}

fn symbols(c: &LspClient, uri: &str) -> Vec<Symbol> {
    let id = c.document_symbols(uri);
    wait_for(c, "DocumentSymbols", |e| match e {
        LspEvent::DocumentSymbols { id: i, symbols } if *i == id => Some(symbols.clone()),
        _ => None,
    })
}

#[test]
fn document_symbols_hierarchical_are_flattened_with_depth() {
    let (c, root) = spawn("symbols-tree", &[]);
    let uri = open_action_doc(&c, &root, "outline.rs");
    let syms = symbols(&c, &uri);
    let summary: Vec<_> = syms
        .iter()
        .map(|s| (s.name.as_str(), s.kind, s.depth, s.container.as_deref()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Outer", SymbolKind::Class, 0, None),
            ("inner", SymbolKind::Function, 1, Some("Outer")),
            ("leaf", SymbolKind::Variable, 2, Some("inner")),
            ("sib", SymbolKind::Field, 1, Some("Outer")),
            ("Top2", SymbolKind::Other, 0, None),
        ]
    );
    assert_eq!(syms[0].detail.as_deref(), Some("class"));
    // utf16 0..5 / 2..3 -> chars 0..4 / 1..2.
    assert_eq!(syms[0].range, TextRange { start: (0, 0), end: (0, 4) });
    assert_eq!(syms[0].selection_range, TextRange { start: (0, 1), end: (0, 2) });
    assert_eq!(syms[1].selection_range, TextRange { start: (0, 3), end: (0, 4) });
}

#[test]
fn document_symbols_flat_symbol_information_and_null() {
    let (c, root) = spawn("symbols-flat", &[]);
    let uri = open_action_doc(&c, &root, "flat.rs");
    let syms = symbols(&c, &uri);
    assert_eq!(syms.len(), 2);
    assert_eq!(syms[0].name, "S");
    assert_eq!(syms[0].kind, SymbolKind::Struct);
    assert_eq!((syms[0].depth, syms[0].container.as_deref(), &syms[0].detail), (0, None, &None));
    assert_eq!(syms[0].range, TextRange { start: (0, 0), end: (0, 4) });
    assert_eq!(syms[0].selection_range, syms[0].range);
    assert_eq!(syms[1].name, "m");
    assert_eq!(syms[1].kind, SymbolKind::Method);
    assert_eq!(syms[1].container.as_deref(), Some("S"));
    assert_eq!(syms[1].depth, 0);
    assert_eq!(syms[1].range, TextRange { start: (0, 1), end: (0, 3) });

    let none = open_action_doc(&c, &root, "nosym.rs");
    assert!(symbols(&c, &none).is_empty());
}

#[test]
fn implementation_type_definition_and_declaration_reuse_definition_events() {
    let (c, root) = spawn("goto-variants", &[]);
    let uri = open_action_doc(&c, &root, "goto.rs");
    let ids = [
        (c.implementation(&uri, (0, 1)), 10),
        (c.type_definition(&uri, (0, 1)), 11),
        (c.declaration(&uri, (0, 1)), 12),
    ];
    for (id, line) in ids {
        let locs = wait_for(&c, "Definition", |e| match e {
            LspEvent::Definition { id: i, locations } if *i == id => Some(locations.clone()),
            _ => None,
        });
        assert_eq!(
            locs,
            vec![Location {
                path: root.join("goto.rs"),
                range: TextRange { start: (line, 1), end: (line, 4) },
            }]
        );
    }
}

#[test]
fn server_apply_edit_is_acknowledged_and_surfaced() {
    let (c, root) = spawn("apply-edit", &[]);
    let uri = open_action_doc(&c, &root, "applyedit.rs");
    let (ev, _) = wait_with(&c, "ApplyEdit", |e| match e {
        LspEvent::ApplyEdit { label, edit } => Some((label.clone(), edit.clone())),
        _ => None,
    });
    assert_eq!(ev.0.as_deref(), Some("mock edit"));
    assert_eq!(ev.1.files.len(), 1);
    assert_eq!(ev.1.files[0].uri, uri);
    // utf16 2..4 ("ab") -> chars 1..3.
    assert_eq!(
        ev.1.files[0].edits,
        vec![(TextRange { start: (0, 1), end: (0, 3) }, "Z".to_string())]
    );
    wait_log(&c, "apply-reply:{'applied': True}");
}

#[test]
fn requests_before_ready_are_queued_in_order() {
    let (c, root) = spawn("queued", &["--slow-init"]);
    let uri = doc_uri(&root, "q.rs");
    // The server delays `initialize`; these must wait for the handshake.
    c.did_open(&uri, "rust", "BAD\n").unwrap();
    let id = c.hover(&doc_uri(&root, "q.txt"), (0, 0));
    let (_, before_hover) = wait_with(&c, "Hover", |e| {
        matches!(e, LspEvent::Hover { id: i, .. } if *i == id).then_some(())
    });
    let ready_at = before_hover.iter().position(|e| matches!(e, LspEvent::Ready));
    assert!(ready_at.is_some(), "Ready must precede the queued hover: {before_hover:?}");
    let diag_at = before_hover
        .iter()
        .position(|e| matches!(e, LspEvent::Diagnostics { .. }))
        .expect("diagnostics for the queued didOpen");
    assert!(ready_at.unwrap() < diag_at);
    assert!(
        !before_hover
            .iter()
            .any(|e| matches!(e, LspEvent::Log(l) if l.contains("VIOLATION"))),
        "client sent traffic before `initialized`: {before_hover:?}"
    );
}

#[test]
fn chunky_server_output_is_reassembled() {
    let (c, root) = spawn("chunky", &["--chunky"]);
    let uri = doc_uri(&root, "chunky.rs");
    c.did_open(&uri, "rust", "😀 BAD\n").unwrap();
    let (_, items) = wait_diagnostics(&c, &uri);
    assert_eq!(items[0].range.start, (0, 2));
    let id = c.hover(&uri, (0, 0));
    wait_for(&c, "Hover", |e| {
        matches!(e, LspEvent::Hover { id: i, .. } if *i == id).then_some(())
    });
}

#[test]
fn crash_on_open_emits_exited_and_later_calls_fail_cleanly() {
    let (c, root) = spawn("crash-open", &[]);
    wait_ready(&c);
    let uri = doc_uri(&root, "crash.rs");
    c.did_open(&uri, "rust", "x").unwrap();
    let code = wait_for(&c, "Exited", |e| match e {
        LspEvent::Exited { code } => Some(*code),
        _ => None,
    });
    assert_eq!(code, Some(3));
    assert_eq!(c.exit_status(), Some(Some(3)));
    assert!(!c.is_ready());
    // Nothing follows Exited.
    assert!(c.recv_timeout(Duration::from_millis(200)).is_none());
    // New work fails fast instead of hanging.
    assert!(matches!(c.did_change(&uri, "y"), Err(LspError::NotRunning)));
    let id = c.hover(&uri, (0, 0));
    match c.recv_timeout(WAIT) {
        Some(LspEvent::RequestFailed { id: i, .. }) => assert_eq!(i, id),
        other => panic!("expected RequestFailed, got {other:?}"),
    }
    assert_eq!(c.shutdown(), Some(3)); // idempotent, returns the recorded status
}

#[test]
fn pending_requests_fail_before_exited_when_server_dies() {
    let (c, root) = spawn("crash-pending", &[]);
    wait_ready(&c);
    let id = c.hover(&doc_uri(&root, "crash-hover.txt"), (0, 0)); // server exits 4 mid-request
    let (code, seen) = wait_with(&c, "Exited", |e| match e {
        LspEvent::Exited { code } => Some(*code),
        _ => None,
    });
    assert_eq!(code, Some(4));
    assert!(
        seen.iter()
            .any(|e| matches!(e, LspEvent::RequestFailed { id: i, .. } if *i == id)),
        "pending hover must fail before Exited: {seen:?}"
    );
}

#[test]
fn clean_shutdown_leaves_no_process() {
    let (c, _root) = spawn("shutdown", &[]);
    wait_ready(&c);
    let pid = c.pid();
    assert_eq!(c.shutdown(), Some(0));
    let code = wait_for(&c, "Exited", |e| match e {
        LspEvent::Exited { code } => Some(*code),
        _ => None,
    });
    assert_eq!(code, Some(0));
    assert!(process_gone(pid), "process {pid} still present (zombie?)");
    assert_eq!(c.shutdown(), Some(0)); // idempotent
}

#[test]
fn unresponsive_server_is_killed_after_timeout() {
    let (c, _root) = spawn("kill", &["--ignore-exit"]);
    wait_ready(&c);
    let pid = c.pid();
    let t = Instant::now();
    let code = c.shutdown_timeout(Duration::from_millis(400));
    assert_eq!(code, None, "killed by signal has no exit code");
    assert!(t.elapsed() < Duration::from_secs(8));
    assert!(process_gone(pid), "process {pid} still present");
}

#[test]
fn drop_reaps_the_server() {
    let (c, _root) = spawn("drop", &[]);
    wait_ready(&c);
    let pid = c.pid();
    drop(c);
    assert!(process_gone(pid), "process {pid} still present after drop");
}

#[test]
fn drop_right_after_spawn_does_not_hang_or_leak() {
    let (c, _root) = spawn("drop-early", &["--slow-init"]);
    let pid = c.pid();
    drop(c); // handshake still in flight
    assert!(process_gone(pid));
}

#[test]
fn initialize_failure_is_reported() {
    let (c, root) = spawn("init-fail", &["--fail-init"]);
    let msg = wait_for(&c, "RequestFailed", |e| match e {
        LspEvent::RequestFailed { message, .. } => Some(message.clone()),
        _ => None,
    });
    assert!(msg.contains("init refused"), "{msg}");
    assert!(!c.is_ready());
    let id = c.hover(&doc_uri(&root, "x.txt"), (0, 0));
    wait_for(&c, "fast RequestFailed", |e| {
        matches!(e, LspEvent::RequestFailed { id: i, .. } if *i == id).then_some(())
    });
    let pid = c.pid();
    c.shutdown();
    assert!(process_gone(pid));
}

#[test]
fn spawn_errors() {
    let root = scratch("spawn-err");
    let missing_exe = LspClient::spawn(ServerSpec {
        command: "no-such-language-server-xyz".into(),
        args: vec![],
        env: vec![],
        root: root.clone(),
    });
    assert!(matches!(missing_exe, Err(LspError::Spawn { .. })));
    let missing_root = LspClient::spawn(spec(&root.join("does-not-exist"), &[]));
    assert!(matches!(missing_root, Err(LspError::Spawn { .. })));
}

#[test]
fn poll_is_non_blocking() {
    let (c, _root) = spawn("poll", &["--slow-init"]);
    let t = Instant::now();
    for _ in 0..1000 {
        let _ = c.poll();
    }
    assert!(t.elapsed() < Duration::from_millis(250));
}

#[test]
fn server_lookup_uses_the_tools_folder_only() {
    let root = scratch("lookup");
    // a language the folder has no server for
    assert!(matches!(server_for_language("no-such-language", &root), Err(editor_lsp::ToolsError::NoServerFor(_))));
    assert!(matches!(server_for_language("cobol", &root), Err(editor_lsp::ToolsError::NoServerFor(_))));
    // whatever resolves points into the fixed folder, never at a bare name for PATH
    if let Ok(t) = server_for_language("rust", &root) {
        let tools = editor_lsp::tools_dir().unwrap();
        assert!(Path::new(&t.command).starts_with(&tools), "{}", t.command);
    }
}

/// Drives a real server from the tools folder: it must come up, report
/// diagnostics for the broken document and offer `want` at `pos` (labels may
/// carry a signature, e.g. `push_item()`). These need
/// the folder to exist on this machine, so they only run with `--ignored`.
fn real_server(lang: &str, name: &str, files: &[(&str, &str)], doc: &str, pos: Position, want: &str) {
    let root = scratch(name);
    for (rel, text) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let t = match server_for_language(lang, &root) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("skipping {lang}: {e}");
            return;
        }
    };
    let src = std::fs::read_to_string(root.join(doc)).unwrap();
    let c = LspClient::spawn(t.with_root(root.clone())).expect("spawn the real server");
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut ready = false;
    let mut opened = false;
    let uri = doc_uri(&root, doc);
    let (mut diag, mut found, mut pending, mut asked) = (Vec::new(), None::<Vec<String>>, None, Instant::now() - Duration::from_secs(60));
    while Instant::now() < deadline && !(ready && !diag.is_empty() && found.as_ref().is_some_and(|f| f.iter().any(|l| l.starts_with(want)))) {
        if ready && !opened {
            c.did_open(&uri, lang, &src).unwrap();
            opened = true;
        }
        if opened && pending.is_none() && asked.elapsed() > Duration::from_secs(3) {
            pending = Some(c.completion(&uri, pos));
            asked = Instant::now();
        }
        match c.recv_timeout(Duration::from_millis(500)) {
            Some(LspEvent::Ready) => ready = true,
            Some(LspEvent::Diagnostics { uri: u, items, .. }) if u == uri && !items.is_empty() => diag = items,
            Some(LspEvent::Completion { id, items }) if Some(id) == pending => {
                found = Some(items.into_iter().map(|i| i.label).collect());
                pending = None;
            }
            _ => {}
        }
    }
    let labels = found.unwrap_or_default();
    eprintln!("{lang}: {} diagnostics (first: {:?}), {} completions", diag.len(), diag.first().map(|d| &d.message), labels.len());
    assert!(ready, "{lang} never became ready");
    assert!(!diag.is_empty(), "{lang} reported no diagnostics for the broken file");
    assert!(labels.iter().any(|l| l.starts_with(want)), "{lang}: {want} not offered; got {:?}", &labels[..labels.len().min(15)]);
    c.shutdown();
}

#[test]
#[ignore = "uses the real servers in the tools folder"]
fn real_rust_analyzer_from_the_tools_folder() {
    real_server(
        "rust",
        "real-rust",
        &[
            ("Cargo.toml", "[package]\nname = \"ra-smoke\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n"),
            ("src/main.rs", "struct Bag;\nimpl Bag {\n    fn push_item(&self) {}\n}\nfn main() {\n    let x: i32 = \"text\";\n    let v = Bag;\n    v.\n}\n"),
        ],
        "src/main.rs",
        (7, 6),
        "push_item",
    );
}

#[test]
#[ignore = "uses the real servers in the tools folder"]
fn real_gopls_from_the_tools_folder() {
    real_server(
        "go",
        "real-go",
        &[("go.mod", "module smoke\n\ngo 1.21\n"), ("main.go", "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tvar n int = \"text\"\n\tfmt.\n}\n")],
        "main.go",
        (6, 5),
        "Println",
    );
}

#[test]
#[ignore = "uses the real servers in the tools folder"]
fn real_pyright_from_the_tools_folder() {
    real_server("python", "real-py", &[("main.py", "import os\nx: int = \"text\"\nos.getc\n")], "main.py", (2, 7), "getcwd");
}

#[test]
#[ignore = "uses the real servers in the tools folder"]
fn real_typescript_server_from_the_tools_folder() {
    real_server(
        "typescript",
        "real-ts",
        &[("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"), ("main.ts", "const n: number = \"text\";\nconst list: number[] = [1];\nlist.pu\n")],
        "main.ts",
        (2, 7),
        "push",
    );
}

#[test]
#[ignore = "uses the real servers in the tools folder"]
fn real_javascript_through_the_typescript_server() {
    real_server("javascript", "real-js", &[("main.js", "const text = 'abc';\ntext.toUpperC\nlet a = ;\n")], "main.js", (1, 12), "toUpperCase");
}

#[test]
#[ignore = "uses the real servers in the tools folder"]
fn real_json_server_from_the_tools_folder() {
    // JSON completes values from a schema; this one is a local file next to the document
    real_server(
        "json",
        "real-json",
        &[
            ("schema.json", "{\"type\":\"object\",\"properties\":{\"mode\":{\"enum\":[\"fast\",\"slow\"]}}}"),
            ("data.json", "{\n  \"$schema\": \"./schema.json\",\n  \"mode\": \n}\n"),
        ],
        "data.json",
        (2, 10),
        "\"fast\"",
    );
}

/// Every server the tools folder offers must start and finish the handshake.
#[test]
#[ignore = "uses the real servers in the tools folder"]
fn every_server_in_the_tools_folder_reaches_ready() {
    let mut report = Vec::new();
    for lang in ["rust", "go", "python", "typescript", "json", "shellscript", "yaml", "dockerfile", "csharp", "terraform", "dart", "kotlin", "java"] {
        let root = scratch(&format!("ready-{lang}"));
        let t = match server_for_language(lang, &root) {
            Ok(t) => t,
            Err(e) => {
                report.push((lang, format!("NOT STARTED: {e}")));
                continue;
            }
        };
        let started = Instant::now();
        let c = match LspClient::spawn(t.with_root(root.clone())) {
            Ok(c) => c,
            Err(e) => {
                report.push((lang, format!("SPAWN FAILED: {e}")));
                continue;
            }
        };
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut ready = false;
        let mut last_log = String::new();
        while Instant::now() < deadline && !ready {
            match c.recv_timeout(Duration::from_millis(500)) {
                Some(LspEvent::Ready) => ready = true,
                Some(LspEvent::Log(l)) => last_log = l,
                _ => {}
            }
        }
        report.push((lang, if ready { format!("ready in {:.1}s", started.elapsed().as_secs_f32()) } else { format!("NOT READY after 90s (last log: {last_log:?})") }));
        c.shutdown();
    }
    for (l, r) in &report {
        eprintln!("{l:12} {r}");
    }
    assert!(report.iter().all(|(_, r)| r.starts_with("ready")), "{report:#?}");
}
