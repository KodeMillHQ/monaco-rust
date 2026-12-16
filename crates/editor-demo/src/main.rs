//! Demo for the editor: opens a file (or two, as a diff) in a native window.
//! `--screenshot` renders one frame without a window, for testing.

mod app;
mod files;
mod keys;
mod lsp_glue;
mod session;

use editor_view::raster;
use session::{Content, Session};
use std::path::PathBuf;

const HELP: &str = "\
Kodemill editor demo

USAGE
  editor-demo [OPTIONS] [FILE...]         edit files, one tab each (an empty buffer if none)
  editor-demo [OPTIONS] --diff A B        compare two files

OPTIONS
  --light                 light theme
  --inline                (diff) start in inline mode
  --collapse              (diff) collapse unchanged regions
  --edit                  (diff) make the right-hand file editable (Ctrl+S saves it)
  --no-lsp                do not start a language server
  --ligatures             draw the font's ligatures (->, !=, www ...); needs a font that has them
  --font-file FILE.ttf    add a font file and use it (repeatable)
  --screenshot OUT.png    render one frame to a PNG and exit (no window)
  --gpu                   (with --screenshot) render on the GPU instead of the software reference
  --size WxH              (with --screenshot) frame size in pixels, default 1200x800
  --scale N               (with --screenshot) display scale factor, default 1
  --keys \"ctrl+f type:abc enter\"
                          (with --screenshot) input to play before the frame is taken;
                          `type:` text uses `~` for a space
  -h, --help              this text

Press F1 for the command palette, Ctrl+P for files, Ctrl+F to find, F12 for definition.";

struct Args {
    files: Vec<PathBuf>,
    diff: Option<(PathBuf, PathBuf)>,
    light: bool,
    inline: bool,
    collapse: bool,
    edit: bool,
    ligatures: bool,
    fonts: Vec<PathBuf>,
    lsp: bool,
    screenshot: Option<PathBuf>,
    gpu: bool,
    size: (u32, u32),
    scale: f32,
    keys: String,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut a = Args { files: Vec::new(), diff: None, light: false, inline: false, collapse: false, edit: false, ligatures: false, fonts: Vec::new(), lsp: true, screenshot: None, gpu: false, size: (1200, 800), scale: 1.0, keys: String::new() };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--light" => a.light = true,
            "--inline" => a.inline = true,
            "--collapse" => a.collapse = true,
            "--edit" => a.edit = true,
            "--no-lsp" => a.lsp = false,
            "--ligatures" => a.ligatures = true,
            "--font-file" => a.fonts.push(value("--font-file")?.into()),
            "--gpu" => a.gpu = true,
            "--screenshot" => a.screenshot = Some(value("--screenshot")?.into()),
            "--keys" => a.keys = value("--keys")?,
            "--scale" => a.scale = value("--scale")?.parse().map_err(|_| "--scale needs a number")?,
            "--size" => {
                let v = value("--size")?;
                let (w, h) = v.split_once('x').ok_or("--size needs WxH")?;
                a.size = (w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?);
            }
            "--diff" => {
                let (x, y) = (value("--diff")?, value("--diff")?);
                a.diff = Some((x.into(), y.into()));
            }
            s if s.starts_with('-') => return Err(format!("unknown option `{s}` (try --help)")),
            s => a.files.push(s.into()),
        }
    }
    Ok(Some(a))
}

fn build_session(a: &Args, w: f32, h: f32, scale: f32, headless: bool) -> Session {
    let mut s = Session::new(w, h, scale, !headless);
    if !a.fonts.is_empty() {
        let mut data = Vec::new();
        for p in &a.fonts {
            match std::fs::read(p) {
                Ok(d) => data.push(d),
                Err(e) => eprintln!("cannot read font {}: {e}", p.display()),
            }
        }
        s.set_fonts(data);
    }
    s.set_ligatures(a.ligatures);
    if let Some((x, y)) = &a.diff {
        s.open_diff(x, y);
        if let Content::Diff(v) = s.content_mut() {
            if a.inline {
                v.set_mode(editor_view::DiffMode::Inline);
            }
            v.set_collapse_unchanged(a.collapse);
            v.set_editable(a.edit);
        }
    } else {
        for f in &a.files {
            s.open_file(f, a.lsp && !headless);
        }
    }
    s.set_light(a.light);
    s
}

fn screenshot(a: &Args, out: &PathBuf) -> Result<(), String> {
    let (w, h) = a.size;
    let mut s = build_session(a, w as f32, h as f32, a.scale, true);
    for tok in a.keys.split_whitespace() {
        s.input(keys::parse_token(tok)?);
    }
    let frame = s.paint();
    let img = if a.gpu {
        let (img, adapter) = gpu_offscreen(&frame, s.glyphs())?;
        eprintln!("rendered on GPU adapter: {adapter}");
        img
    } else {
        raster::render(&frame, s.glyphs())
    };
    img.save_png(out).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    eprintln!("wrote {} ({w}x{h})", out.display());
    Ok(())
}

fn gpu_offscreen(frame: &editor_view::Frame, glyphs: &mut editor_view::GlyphCache) -> Result<(raster::Image, String), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| format!("no GPU adapter: {e}"))?;
    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("no GPU device: {e}"))?;
    let mut r = editor_gpu::GpuRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    let img = r.render_to_image(&device, &queue, frame, glyphs);
    Ok((img, format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type)))
}

fn main() {
    let args = match parse_args() {
        Ok(Some(a)) => a,
        Ok(None) => {
            println!("{HELP}");
            return;
        }
        Err(e) => {
            eprintln!("editor-demo: {e}");
            std::process::exit(2);
        }
    };
    let result = match &args.screenshot {
        Some(out) => screenshot(&args, out),
        None => app::run(build_session(&args, 1200.0, 800.0, 1.0, false)),
    };
    if let Err(e) = result {
        eprintln!("editor-demo: {e}");
        std::process::exit(1);
    }
}
