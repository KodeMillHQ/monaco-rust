# monaco-rust

A Monaco-style code editor written from scratch in Rust: same feel, shortcuts and features, own code. Native window, GPU rendering, embeddable as a library.

A native, GPU-rendered code editor widget with a demo app. Layers (dependencies point down):

| crate | role |
|---|---|
| `editor-core` | headless text engine: rope buffer, multi-cursor selections, undo, commands, find |
| `editor-syntax` | tree-sitter highlighting (19 languages), bracket matching |
| `editor-diff` | line + word diff, side-by-side/inline rows |
| `editor-lsp` | language-server client (std threads, no async runtime) |
| `editor-view` | `EditorView` / `DiffView`: layout, input, widgets, display list, software rasterizer |
| `editor-gpu` | wgpu renderer for the display list |
| `editor-demo` | winit window, tabs, clipboard, LSP wiring, Quick Open, headless screenshots |

## Try it

```sh
cargo run --release -p editor-demo -- path/to/file.rs [more files...]   # one tab each
cargo run --release -p editor-demo -- --diff old.rs new.rs      # --inline, --collapse, --edit
cargo run --release -p editor-demo -- --help
```

Keys follow VS Code: F1 / Ctrl+Shift+P palette, Ctrl+P files, Ctrl+F / Ctrl+H find and replace
(Alt+C/W/R toggles, Alt+L searches only inside the selection), Ctrl+G go to line, Ctrl+D next
occurrence, Alt+Up/Down move line, Ctrl+/ comment, Ctrl+Shift+[ / ] fold, Ctrl+Space completion,
F8 next problem, F7 next change in a diff, Ctrl+= / Ctrl+- zoom, Alt+Z word wrap.

Tabs: Ctrl+Tab / Ctrl+Shift+Tab switch, Ctrl+W closes (twice for a modified file), Ctrl+N opens a new one.

Language features: F12 definition, Alt+F12 peek, Shift+F12 references, F2 rename, Ctrl+. quick fix,
Shift+Alt+F format, Ctrl+Shift+O symbols in file, plus completion, hover and error squiggles.

Language servers are read from one fixed folder, `~/.local/share/kodemill-editor/tools` (the one the
Kodemill editor installs into). There is deliberately no setting, flag or environment variable to point
elsewhere, and `PATH` is never searched for servers. Which server runs for which file:

| Files | Server in the folder |
|---|---|
| Rust | `rust-analyzer` |
| Go | `gopls` |
| Python | pyright (`pyright-langserver`) |
| Shell | `bash-language-server` |
| YAML, Dockerfile | `yaml-language-server`, `docker-langserver` |
| C#, Terraform, Dart | `csharp-ls`, `terraform-ls`, `dart language-server` |
| Java, Kotlin | `jdtls`, `kotlin-language-server` (with the Java runtimes in the folder) |
| JavaScript, TypeScript | `typescript-language-server` in `servers/typescript`, with TypeScript 5.x beside it (7.x has no `tsserver`, which the server needs) |
| JSON | `vscode-json-language-server` from `vscode-langservers-extracted` in `servers/json` |

The Node-based servers need `node` on `PATH`; the folder does not ship one. A language whose server is not
in the folder (today C, CSS, HTML and TOML) is reported in the window title, and the editor falls back to
the built-in suggestions. JSON completes values only from a schema (`"$schema"`). On Linux and macOS only; the
path is built from `$HOME`.

Syntax colours (tree-sitter) cover 19 languages: Rust, Go, Python, C, Java, Kotlin, C#, Dart,
JavaScript, TypeScript/TSX, JSON, YAML, TOML, CSS, HTML, Bash, Dockerfile/Containerfile, and Terraform/HCL.
The Kotlin and HCL highlight queries are our own (`crates/editor-syntax/queries/`); the others come with
their grammar crates.

Suggestions: with a language server they come from it. Without one the editor still lists the language's
keywords and globals, the words already in the file, and snippets as you type, and Ctrl+Space opens the list
on demand. After `console.`, `Math.`, `JSON.`, `document.`, `process.` (JavaScript/TypeScript), `os.`, `math.`
(Python), `fmt.`, `strings.` (Go) or `std::` (Rust) it lists that object's members with their signatures.
These built-in tables are small and hand-written, not a type checker: for `myObject.` you need a server.

Editing: snippets (type a prefix and Tab, or pick one from the completion list; Tab / Shift+Tab walk
the tab stops, Esc leaves), right-click menu, drag selected text to move it (hold Ctrl to copy), sticky
scroll, bracket-pair colours, breadcrumbs (palette: "Toggle Breadcrumbs"), editable diff (`--edit`, Ctrl+S saves).

Text: right-to-left scripts (Hebrew, Arabic with joined letter forms) are laid out with the Unicode
bidirectional algorithm. Ligatures are off by default; `--ligatures --font-file FiraCode-Regular.ttf`
(or any installed font that has them) turns them on, or use the palette ("Toggle Font Ligatures").

## Headless (what the tests use)

```sh
editor-demo --screenshot out.png [--gpu] [--light] --keys "ctrl+f type:foo enter" file.rs
RUSTFLAGS="-D warnings" cargo test --workspace
RUSTFLAGS="-D warnings" cargo build --workspace --all-targets
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
# the ligature tests need a font that has ligatures; without this variable they do nothing
KODEMILL_TEST_LIGATURE_FONT=/path/to/FiraCode-Regular.ttf cargo test -p editor-view
```

## Known limits

- Colour emoji are drawn in monochrome: the colour font on most Linux systems uses COLRv1, which the
  rasterizer cannot draw, so a monochrome emoji font stands in for it.
- Text is laid out on a fixed character grid. Arabic therefore shows joined letter forms but on cell
  boundaries, not with the font's natural spacing, and the Lam-Alef ligature is drawn as two letters.
  Caret keys move logically, not visually, in right-to-left text, and a soft-wrapped line is shown in
  logical order. The diff view does not do bidirectional layout.
- Ligatures come from shaping runs of symbols; only ASCII symbol runs and `www` are considered.
- Mirrored snippet placeholders are edited as the user types; choice placeholders use their first option.
- Language-server support: `workspace/executeCommand` is not implemented and rename/format resource
  operations (create/rename/delete files) are not applied.
- Folding is indentation-based. Find rescans the whole document.
- `rustfmt`/`clippy` are not run in this environment.
- Licensed under the MIT licence (see `LICENSE`).
