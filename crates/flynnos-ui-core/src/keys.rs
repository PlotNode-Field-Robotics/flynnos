//! Keys as data: a key press, a key sequence, parsing from config-style text
//! (`cmd-k`, `ctrl-w h`, `space t`) and the label every shell shows (`⌘K`,
//! `^W h`, `space t`).

use std::fmt;

/// One key, independent of any windowing or terminal library. Shells map
/// their own key events to this. Letters carry their case: `F` is shift-f.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    /// A printable character, including `' '` for space.
    Char(char),
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Up,
    Down,
    Left,
    Right,
}

/// Modifier keys. Shift is folded into [`Key::Char`] (upper case, `?`, `+`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mods {
    /// ⌘ on the Mac (the "super" key elsewhere).
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        cmd: false,
        ctrl: false,
        alt: false,
    };
    pub const CMD: Mods = Mods {
        cmd: true,
        ctrl: false,
        alt: false,
    };
    pub const CTRL: Mods = Mods {
        cmd: false,
        ctrl: true,
        alt: false,
    };

    /// True when no modifier is held.
    pub fn is_empty(self) -> bool {
        !(self.cmd || self.ctrl || self.alt)
    }
}

/// A key with its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,
}

impl KeyPress {
    /// A key with no modifiers.
    pub const fn plain(key: Key) -> Self {
        KeyPress {
            key,
            mods: Mods::NONE,
        }
    }

    /// A plain character key.
    pub const fn ch(c: char) -> Self {
        KeyPress::plain(Key::Char(c))
    }

    /// A key with modifiers.
    pub const fn with(key: Key, mods: Mods) -> Self {
        KeyPress { key, mods }
    }

    /// Parses one key: `k`, `K`, `?`, `space`, `enter`, `esc`, `tab`,
    /// `backtab`, `backspace`, `up`, `down`, `left`, `right`, each optionally
    /// prefixed by `cmd-`, `ctrl-` or `alt-` (in any order). `cmd--` is ⌘ and
    /// minus.
    pub fn parse(text: &str) -> Result<KeyPress, KeyParseError> {
        let mut mods = Mods::NONE;
        let mut rest = text;
        loop {
            if let Some(r) = rest.strip_prefix("cmd-").filter(|r| !r.is_empty()) {
                mods.cmd = true;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("ctrl-").filter(|r| !r.is_empty()) {
                mods.ctrl = true;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("alt-").filter(|r| !r.is_empty()) {
                mods.alt = true;
                rest = r;
            } else {
                break;
            }
        }
        let key = match rest {
            "space" => Key::Char(' '),
            "enter" => Key::Enter,
            "esc" => Key::Esc,
            "tab" => Key::Tab,
            "backtab" => Key::BackTab,
            "backspace" => Key::Backspace,
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            _ => {
                let mut chars = rest.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) if !c.is_whitespace() && !c.is_control() => Key::Char(c),
                    _ => return Err(KeyParseError(text.to_string())),
                }
            }
        };
        Ok(KeyPress { key, mods })
    }
}

impl fmt::Display for KeyPress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.ctrl {
            f.write_str("^")?;
        }
        if self.mods.alt {
            f.write_str("⌥")?;
        }
        if self.mods.cmd {
            f.write_str("⌘")?;
        }
        let with_mods = !self.mods.is_empty();
        match self.key {
            Key::Char(' ') => f.write_str("space"),
            // Upper-case a letter after a modifier, as menus do (⌘K, ^W).
            Key::Char(c) if with_mods && c.is_ascii_lowercase() => {
                write!(f, "{}", c.to_ascii_uppercase())
            }
            Key::Char(c) => write!(f, "{c}"),
            Key::Enter => f.write_str("enter"),
            Key::Esc => f.write_str("esc"),
            Key::Tab => f.write_str("tab"),
            Key::BackTab => f.write_str("shift-tab"),
            Key::Backspace => f.write_str("bksp"),
            Key::Up => f.write_str("↑"),
            Key::Down => f.write_str("↓"),
            Key::Left => f.write_str("←"),
            Key::Right => f.write_str("→"),
        }
    }
}

/// A sequence of key presses, such as `ctrl-w h` or `space t`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeySeq(pub Vec<KeyPress>);

impl KeySeq {
    /// Parses whitespace-separated keys (`ctrl-w h`).
    pub fn parse(text: &str) -> Result<KeySeq, KeyParseError> {
        let keys = text
            .split_whitespace()
            .map(KeyPress::parse)
            .collect::<Result<Vec<_>, _>>()?;
        if keys.is_empty() {
            return Err(KeyParseError(text.to_string()));
        }
        Ok(KeySeq(keys))
    }

    /// The key presses.
    pub fn keys(&self) -> &[KeyPress] {
        &self.0
    }

    /// True when `self` starts with every key of `prefix`.
    pub fn starts_with(&self, prefix: &[KeyPress]) -> bool {
        self.0.starts_with(prefix)
    }
}

impl fmt::Display for KeySeq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, k) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{k}")?;
        }
        Ok(())
    }
}

/// A key string that does not parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyParseError(pub String);

impl fmt::Display for KeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a key: {:?}", self.0)
    }
}

impl std::error::Error for KeyParseError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_labels() {
        let cases = [
            ("cmd-k", "⌘K"),
            (":", ":"),
            ("f", "f"),
            ("F", "F"),
            ("cmd-`", "⌘`"),
            ("cmd--", "⌘-"),
            ("cmd-=", "⌘="),
            ("ctrl-w h", "^W h"),
            ("space t", "space t"),
            ("esc", "esc"),
            ("?", "?"),
        ];
        for (text, label) in cases {
            let seq = KeySeq::parse(text).unwrap();
            assert_eq!(seq.to_string(), label, "{text}");
        }
    }

    #[test]
    fn rejects_bad_keys() {
        for bad in ["", "  ", "cmd-", "ctrl-ww", "hyper-k", "enterr"] {
            assert!(KeySeq::parse(bad).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn modifiers_in_any_order() {
        let a = KeyPress::parse("cmd-ctrl-k").unwrap();
        let b = KeyPress::parse("ctrl-cmd-k").unwrap();
        assert_eq!(a, b);
        assert!(a.mods.cmd && a.mods.ctrl && !a.mods.alt);
    }
}
