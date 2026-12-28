//! What a press does on key types with no press meaning of their own: a game action or a shortcut.

use serde_json::Value;

use crate::style;

pub mod keys {
    pub const PRESS_KIND: &str = "press_kind";
    pub const PRESS_ACTION: &str = "press_action";
    pub const PRESS_KEYS: &str = "press_keys";
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PressSettings {
    pub kind: Option<String>,
    pub action: Option<String>,
    pub keys: Option<String>,
}

impl PressSettings {
    #[must_use]
    pub fn from_settings(settings: &Value) -> Self {
        let owned = |key: &str| style::text(settings, key).map(str::to_owned);
        Self {
            kind: owned(keys::PRESS_KIND),
            action: owned(keys::PRESS_ACTION),
            keys: owned(keys::PRESS_KEYS),
        }
    }

    #[must_use]
    pub fn action(&self) -> PressAction {
        let game = || self.action.clone().map(PressAction::Game);
        let keys = || {
            self.keys
                .as_deref()
                .map(|text| match Shortcut::parse(text) {
                    Ok(shortcut) => PressAction::Keys(shortcut),
                    Err(error) => PressAction::Invalid(error),
                })
        };
        let chosen = match self.kind.as_deref() {
            Some("game") => game(),
            Some("keys") => keys(),
            Some("none") => None,
            _ => game().or_else(keys),
        };
        chosen.unwrap_or(PressAction::Nothing)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PressAction {
    Nothing,
    Game(String),
    Keys(Shortcut),
    Invalid(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    Scan(u16),
    Named(Named),
}

/// Keys that share a scan code with another key, so a raw scan code can press the wrong one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Up,
    Down,
    Left,
    Right,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    RightCtrl,
    RightAlt,
    Num0,
    Num1,
    Num2,
    Num3,
    Num4,
    Num5,
    Num6,
    Num7,
    Num8,
    Num9,
    NumDecimal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub modifiers: Vec<Stroke>,
    pub key: Stroke,
}

impl Shortcut {
    /// `Ctrl+Shift+F5`, `Alt+1`, `F`, `Num7`, `Ctrl+Up`. Case-insensitive; spaces ignored.
    pub fn parse(text: &str) -> Result<Self, String> {
        let parts: Vec<&str> = text
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        // A bare `+` is the plus key; `Ctrl++` is Ctrl and plus.
        let parts: Vec<&str> = if text.trim().ends_with("++") || text.trim() == "+" {
            let mut parts = parts;
            parts.push("+");
            parts
        } else {
            parts
        };
        let Some((last, modifiers)) = parts.split_last() else {
            return Err("the shortcut is empty".to_owned());
        };
        let modifiers = modifiers
            .iter()
            .map(|name| {
                stroke(name)
                    .filter(|_| is_modifier(name))
                    .ok_or_else(|| format!("`{name}` is not a modifier (Ctrl, Shift or Alt)"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let key = stroke(last).ok_or_else(|| format!("`{last}` is not a key this plugin knows"))?;
        Ok(Self { modifiers, key })
    }
}

fn is_modifier(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "ctrl"
            | "control"
            | "lctrl"
            | "rctrl"
            | "shift"
            | "lshift"
            | "rshift"
            | "alt"
            | "lalt"
            | "ralt"
    )
}

fn stroke(name: &str) -> Option<Stroke> {
    use Stroke::{Named as X, Scan};
    let lower = name.to_ascii_lowercase();
    let scan = |code: u16| Some(Scan(code));

    if lower.len() == 1 {
        let ch = lower.as_bytes()[0];
        let rows: [(&[u8], u16); 3] = [
            (b"qwertyuiop", 0x10),
            (b"asdfghjkl", 0x1e),
            (b"zxcvbnm", 0x2c),
        ];
        for (row, first) in rows {
            if let Some(index) = row.iter().position(|&c| c == ch) {
                return scan(first + u16::try_from(index).ok()?);
            }
        }
        if ch.is_ascii_digit() {
            return scan(if ch == b'0' {
                0x0b
            } else {
                0x01 + u16::from(ch - b'0')
            });
        }
    }
    if let Some(number) = lower.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()) {
        return match number {
            1..=10 => scan(0x3a + number),
            11 => scan(0x57),
            12 => scan(0x58),
            13..=23 => scan(0x64 + (number - 13)),
            24 => scan(0x76),
            _ => None,
        };
    }
    if let Some(rest) = lower.strip_prefix("num") {
        return match rest {
            "0" => Some(X(Named::Num0)),
            "1" => Some(X(Named::Num1)),
            "2" => Some(X(Named::Num2)),
            "3" => Some(X(Named::Num3)),
            "4" => Some(X(Named::Num4)),
            "5" => Some(X(Named::Num5)),
            "6" => Some(X(Named::Num6)),
            "7" => Some(X(Named::Num7)),
            "8" => Some(X(Named::Num8)),
            "9" => Some(X(Named::Num9)),
            "add" | "plus" | "+" => scan(0x4e),
            "sub" | "minus" | "-" => scan(0x4a),
            "mul" | "*" => scan(0x37),
            "dot" | "decimal" | "." => Some(X(Named::NumDecimal)),
            "lock" => scan(0x45),
            _ => None,
        };
    }
    match lower.as_str() {
        "esc" | "escape" => scan(0x01),
        "-" | "minus" => scan(0x0c),
        "=" | "equals" | "+" | "plus" => scan(0x0d),
        "backspace" => scan(0x0e),
        "tab" => scan(0x0f),
        "[" => scan(0x1a),
        "]" => scan(0x1b),
        "enter" | "return" => scan(0x1c),
        "ctrl" | "control" | "lctrl" => scan(0x1d),
        ";" => scan(0x27),
        "'" => scan(0x28),
        "`" | "grave" => scan(0x29),
        "shift" | "lshift" => scan(0x2a),
        "\\" => scan(0x2b),
        "," => scan(0x33),
        "." => scan(0x34),
        "/" => scan(0x35),
        "rshift" => scan(0x36),
        "alt" | "lalt" => scan(0x38),
        "space" => scan(0x39),
        "capslock" => scan(0x3a),
        "scrolllock" => scan(0x46),
        "up" => Some(X(Named::Up)),
        "down" => Some(X(Named::Down)),
        "left" => Some(X(Named::Left)),
        "right" => Some(X(Named::Right)),
        "insert" | "ins" => Some(X(Named::Insert)),
        "delete" | "del" => Some(X(Named::Delete)),
        "home" => Some(X(Named::Home)),
        "end" => Some(X(Named::End)),
        "pageup" | "pgup" => Some(X(Named::PageUp)),
        "pagedown" | "pgdn" => Some(X(Named::PageDown)),
        "rctrl" => Some(X(Named::RightCtrl)),
        "ralt" => Some(X(Named::RightAlt)),
        _ => None,
    }
}

pub const HOLD_MS: u64 = 60;

/// Send `shortcut`. Blocks for about [`HOLD_MS`]; call it off the event loop.
#[cfg(windows)]
pub fn send(shortcut: &Shortcut) -> Result<(), String> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    let mut enigo = Enigo::new(&Settings::default()).map_err(|error| error.to_string())?;
    let mut stroke = |stroke: Stroke, direction: Direction| -> Result<(), String> {
        match stroke {
            Stroke::Scan(code) => enigo.raw(code, direction),
            Stroke::Named(key) => enigo.key(
                match key {
                    Named::Up => Key::UpArrow,
                    Named::Down => Key::DownArrow,
                    Named::Left => Key::LeftArrow,
                    Named::Right => Key::RightArrow,
                    Named::Insert => Key::Insert,
                    Named::Delete => Key::Delete,
                    Named::Home => Key::Home,
                    Named::End => Key::End,
                    Named::PageUp => Key::PageUp,
                    Named::PageDown => Key::PageDown,
                    Named::RightCtrl => Key::RControl,
                    Named::RightAlt => Key::RMenu,
                    Named::Num0 => Key::Numpad0,
                    Named::Num1 => Key::Numpad1,
                    Named::Num2 => Key::Numpad2,
                    Named::Num3 => Key::Numpad3,
                    Named::Num4 => Key::Numpad4,
                    Named::Num5 => Key::Numpad5,
                    Named::Num6 => Key::Numpad6,
                    Named::Num7 => Key::Numpad7,
                    Named::Num8 => Key::Numpad8,
                    Named::Num9 => Key::Numpad9,
                    Named::NumDecimal => Key::Decimal,
                },
                direction,
            ),
        }
        .map_err(|error| error.to_string())
    };

    for &modifier in &shortcut.modifiers {
        stroke(modifier, Direction::Press)?;
    }
    let result = stroke(shortcut.key, Direction::Press).and_then(|()| {
        std::thread::sleep(std::time::Duration::from_millis(HOLD_MS));
        stroke(shortcut.key, Direction::Release)
    });
    // Modifiers come up whatever happened to the key, or they would stay held down.
    for &modifier in shortcut.modifiers.iter().rev() {
        let _ = stroke(modifier, Direction::Release);
    }
    result
}

#[cfg(not(windows))]
pub fn send(_shortcut: &Shortcut) -> Result<(), String> {
    Err("keyboard shortcuts are only sent on Windows".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shortcuts_parse_to_scan_codes() {
        let shortcut = Shortcut::parse("Ctrl+Shift+F5").expect("parses");
        assert_eq!(shortcut.modifiers, [Stroke::Scan(0x1d), Stroke::Scan(0x2a)]);
        assert_eq!(shortcut.key, Stroke::Scan(0x3f));

        for (text, key) in [
            ("a", Stroke::Scan(0x1e)),
            ("Q", Stroke::Scan(0x10)),
            ("m", Stroke::Scan(0x32)),
            ("1", Stroke::Scan(0x02)),
            ("0", Stroke::Scan(0x0b)),
            ("F11", Stroke::Scan(0x57)),
            ("F13", Stroke::Scan(0x64)),
            ("space", Stroke::Scan(0x39)),
            ("Up", Stroke::Named(Named::Up)),
            ("PgDn", Stroke::Named(Named::PageDown)),
        ] {
            assert_eq!(Shortcut::parse(text).expect(text).key, key, "{text}");
        }
        assert_eq!(
            Shortcut::parse(" alt + 1 ")
                .expect("spaces are fine")
                .modifiers,
            [Stroke::Scan(0x38)]
        );
    }

    #[test]
    fn numpad_keys_that_double_as_navigation_are_sent_by_name() {
        for (text, key) in [
            ("Num0", Named::Num0),
            ("Num1", Named::Num1),
            ("Num2", Named::Num2),
            ("Num3", Named::Num3),
            ("Num4", Named::Num4),
            ("Num5", Named::Num5),
            ("Num6", Named::Num6),
            ("Num7", Named::Num7),
            ("Num8", Named::Num8),
            ("Num9", Named::Num9),
            ("Num.", Named::NumDecimal),
            ("numdecimal", Named::NumDecimal),
        ] {
            assert_eq!(
                Shortcut::parse(text).expect(text).key,
                Stroke::Named(key),
                "{text}"
            );
        }
        assert_eq!(
            Shortcut::parse("NumAdd").expect("parses").key,
            Stroke::Scan(0x4e)
        );
    }

    #[test]
    fn nonsense_is_refused_with_a_reason() {
        assert!(Shortcut::parse("").is_err());
        assert!(Shortcut::parse("Ctrl+Banana").is_err());
        assert!(Shortcut::parse("F+G").is_err(), "F is not a modifier");
        assert!(Shortcut::parse("F25").is_err());
    }

    #[test]
    fn the_kind_picks_and_absent_kind_infers() {
        let action = |settings| PressSettings::from_settings(&settings).action();
        assert_eq!(action(json!({})), PressAction::Nothing);
        assert_eq!(
            action(json!({ "press_action": "v_lights" })),
            PressAction::Game("v_lights".to_owned())
        );
        assert!(matches!(
            action(json!({ "press_keys": "F5" })),
            PressAction::Keys(_)
        ));
        assert!(matches!(
            action(json!({ "press_kind": "keys", "press_action": "v_lights", "press_keys": "F5" })),
            PressAction::Keys(_)
        ));
        assert_eq!(
            action(json!({ "press_kind": "none", "press_action": "v_lights" })),
            PressAction::Nothing
        );
        assert!(matches!(
            action(json!({ "press_kind": "keys", "press_keys": "Ctrl+Banana" })),
            PressAction::Invalid(_)
        ));
    }
}
