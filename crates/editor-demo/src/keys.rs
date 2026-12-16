//! Translating winit input into the editor's host-neutral `InputEvent`s, and
//! parsing the `--keys` script used for headless runs.

use editor_view::{InputEvent, Key, Mods};
use winit::event::KeyEvent;
use winit::keyboard::{Key as WKey, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

/// Command (macOS) or Control (elsewhere) is the editor's "ctrl".
pub fn mods_from(state: ModifiersState) -> Mods {
    Mods {
        ctrl: if cfg!(target_os = "macos") { state.super_key() } else { state.control_key() },
        shift: state.shift_key(),
        alt: state.alt_key(),
    }
}

/// One key press as the editor wants it: a named key or chord (`Key`), or text.
pub fn translate(ev: &KeyEvent, mods: Mods) -> Option<InputEvent> {
    let named = |key| Some(InputEvent::Key { key, mods });
    match &ev.logical_key {
        WKey::Named(n) => match n {
            NamedKey::Enter => named(Key::Enter),
            NamedKey::Tab => named(Key::Tab),
            NamedKey::Backspace => named(Key::Backspace),
            NamedKey::Delete => named(Key::Delete),
            NamedKey::Escape => named(Key::Escape),
            NamedKey::ArrowLeft => named(Key::Left),
            NamedKey::ArrowRight => named(Key::Right),
            NamedKey::ArrowUp => named(Key::Up),
            NamedKey::ArrowDown => named(Key::Down),
            NamedKey::Home => named(Key::Home),
            NamedKey::End => named(Key::End),
            NamedKey::PageUp => named(Key::PageUp),
            NamedKey::PageDown => named(Key::PageDown),
            NamedKey::Space if mods.ctrl || mods.alt => named(Key::Char(' ')),
            NamedKey::Space => Some(InputEvent::Text(" ".into())),
            NamedKey::F1 => named(Key::F(1)),
            NamedKey::F2 => named(Key::F(2)),
            NamedKey::F3 => named(Key::F(3)),
            NamedKey::F4 => named(Key::F(4)),
            NamedKey::F5 => named(Key::F(5)),
            NamedKey::F6 => named(Key::F(6)),
            NamedKey::F7 => named(Key::F(7)),
            NamedKey::F8 => named(Key::F(8)),
            NamedKey::F9 => named(Key::F(9)),
            NamedKey::F10 => named(Key::F(10)),
            NamedKey::F11 => named(Key::F(11)),
            NamedKey::F12 => named(Key::F(12)),
            _ => None,
        },
        WKey::Character(_) => {
            if mods.ctrl || mods.alt {
                // A chord: use the key as printed without modifiers (Ctrl+Shift+[ is `[`).
                match ev.key_without_modifiers() {
                    WKey::Character(c) => c.chars().next().map(|ch| InputEvent::Key { key: Key::Char(ch.to_lowercase().next().unwrap_or(ch)), mods }),
                    _ => None,
                }
            } else {
                ev.text.as_ref().filter(|t| t.chars().all(|c| !c.is_control())).map(|t| InputEvent::Text(t.to_string()))
            }
        }
        _ => None,
    }
}

/// Parse one token of a key script: `ctrl+shift+f`, `enter`, `f7`, `type:hello~world`
/// (`~` is a space). Used by `--keys` for headless runs.
pub fn parse_token(tok: &str) -> Result<InputEvent, String> {
    if let Some(t) = tok.strip_prefix("type:") {
        return Ok(InputEvent::Text(t.replace('~', " ")));
    }
    let mut mods = Mods::NONE;
    let mut parts: Vec<&str> = tok.split('+').collect();
    // a literal '+' key is written `ctrl++`, which splits into an empty last part
    let name = match parts.pop() {
        Some("") => "+",
        Some(n) => n,
        None => return Err(format!("empty key token `{tok}`")),
    };
    for m in parts.into_iter().filter(|p| !p.is_empty()) {
        match m.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" => mods.ctrl = true,
            "shift" => mods.shift = true,
            "alt" => mods.alt = true,
            other => return Err(format!("unknown modifier `{other}` in `{tok}`")),
        }
    }
    let lower = name.to_ascii_lowercase();
    let key = match lower.as_str() {
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "esc" | "escape" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "space" => Key::Char(' '),
        f if f.starts_with('f') && f.len() > 1 && f[1..].chars().all(|c| c.is_ascii_digit()) => Key::F(f[1..].parse().map_err(|_| format!("bad function key `{tok}`"))?),
        s if s.chars().count() == 1 => Key::Char(s.chars().next().unwrap_or(' ')),
        _ => return Err(format!("unknown key `{tok}`")),
    };
    Ok(InputEvent::Key { key, mods })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_parse() {
        assert_eq!(parse_token("ctrl+f").unwrap(), InputEvent::Key { key: Key::Char('f'), mods: Mods::CTRL });
        assert_eq!(parse_token("ctrl+shift+[").unwrap(), InputEvent::Key { key: Key::Char('['), mods: Mods::CTRL_SHIFT });
        assert_eq!(parse_token("f7").unwrap(), InputEvent::Key { key: Key::F(7), mods: Mods::NONE });
        assert_eq!(parse_token("shift+F7").unwrap(), InputEvent::Key { key: Key::F(7), mods: Mods::SHIFT });
        assert_eq!(parse_token("type:a~b").unwrap(), InputEvent::Text("a b".into()));
        assert_eq!(parse_token("ctrl++").unwrap(), InputEvent::Key { key: Key::Char('+'), mods: Mods::CTRL });
        assert!(parse_token("hyper+x").is_err());
        assert!(parse_token("nonsense").is_err());
    }
}
