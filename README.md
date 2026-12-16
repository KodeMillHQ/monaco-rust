# Kodemill editor (Rust)

A native, GPU-rendered code editor widget with a demo app. Layers (dependencies point down):

| crate | role |
|---|---|
| `editor-core` | headless text engine: rope buffer, multi-cursor selections, undo, commands, find |
| `editor-syntax` | tree-sitter highlighting (12 languages), bracket matching |
| `editor-diff` | line + word diff, side-by-side/inline rows |
| `editor-lsp` | language-server client (std threads, no async runtime) |
| `editor-view` | `EditorView` / `DiffView`: layout, input, widgets, display list, software rasterizer |
| `editor-gpu` | wgpu renderer for the display list |
| `editor-demo` | winit window, clipboard, LSP wiring, Quick Open, headless screenshots |

## Try it

```sh
cargo run --release -p editor-demo -- path/to/file.rs
cargo run --release -p editor-demo -- --diff old.rs new.rs      # --inline, --collapse
cargo run --release -p editor-demo -- --help
```

Keys follow VS Code: F1 / Ctrl+Shift+P palette, Ctrl+P files, Ctrl+F / Ctrl+H find and replace
(Alt+C/W/R toggles), Ctrl+G go to line, Ctrl+D next occurrence, Alt+Up/Down move line,
Ctrl+/ comment, Ctrl+Shift+[ / ] fold, Ctrl+Space completion, F12 definition, F8 next problem,
F7 next change in a diff, Ctrl+= / Ctrl+- zoom.

Language intelligence needs the server on `PATH` (e.g. `rust-analyzer`); without it the editor still works
and the title bar says so.

## Headless (what the tests use)

```sh
editor-demo --screenshot out.png [--gpu] [--light] --keys "ctrl+f type:foo enter" file.rs
RUSTFLAGS="-D warnings" cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

## Known limits (v1)

No soft wrap. Diff view is read-only. Folding is indentation-based. Find rescans the whole document.
`rustfmt`/`clippy` are not run in this environment.
