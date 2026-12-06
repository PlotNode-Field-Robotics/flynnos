//! winit key events to core key presses.

use flynnos_ui_core::{Key, KeyPress, Mods};
use winit::event::KeyEvent;
use winit::keyboard::{Key as WKey, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

/// Maps a pressed key. With ⌘, ctrl or ⌥ held, the key without modifiers
/// is used (so ctrl-w is `w`, not a control character, and ⌥h is `h`, not
/// the Mac's `˙`).
pub fn map(event: &KeyEvent, state: ModifiersState) -> Option<KeyPress> {
    let mods = Mods {
        cmd: state.super_key(),
        ctrl: state.control_key(),
        alt: state.alt_key(),
    };
    let logical = if mods.cmd || mods.ctrl || mods.alt {
        // That key drops shift too; put it back so ⌘⇧K is ⌘K (upper case)
        // and ⌘+ is ⌘+ rather than ⌘=.
        with_shift(event.key_without_modifiers(), state.shift_key())
    } else {
        event.logical_key.clone()
    };
    from_logical(&logical, mods, state.shift_key())
}

/// Applies shift to an unmodified key: letters go upper case, and the
/// symbol row follows the US layout (the dev Macs' layout).
pub fn with_shift(key: WKey, shift: bool) -> WKey {
    let WKey::Character(s) = &key else {
        return key;
    };
    let mut chars = s.chars();
    let (Some(c), None, true) = (chars.next(), chars.next(), shift) else {
        return key;
    };
    let shifted = match c {
        'a'..='z' => c.to_ascii_uppercase(),
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        '\\' => '|',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '`' => '~',
        _ => return key,
    };
    WKey::Character(shifted.to_string().into())
}

pub fn from_logical(key: &WKey, mods: Mods, shift: bool) -> Option<KeyPress> {
    let key = match key {
        WKey::Named(n) => match n {
            NamedKey::Enter => Key::Enter,
            NamedKey::Escape => Key::Esc,
            NamedKey::Tab if shift => Key::BackTab,
            NamedKey::Tab => Key::Tab,
            NamedKey::Backspace => Key::Backspace,
            NamedKey::ArrowUp => Key::Up,
            NamedKey::ArrowDown => Key::Down,
            NamedKey::ArrowLeft => Key::Left,
            NamedKey::ArrowRight => Key::Right,
            NamedKey::Space => Key::Char(' '),
            _ => return None,
        },
        WKey::Character(s) => {
            let mut chars = s.chars();
            let c = chars.next()?;
            if chars.next().is_some() || c.is_control() {
                return None;
            }
            Key::Char(c)
        }
        _ => return None,
    };
    Some(KeyPress::with(key, mods))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_named_and_character_keys() {
        let ch = |s: &str| WKey::Character(s.into());
        assert_eq!(
            from_logical(&ch("k"), Mods::CMD, false),
            Some(KeyPress::parse("cmd-k").unwrap())
        );
        assert_eq!(
            from_logical(&WKey::Named(NamedKey::Tab), Mods::NONE, true),
            Some(KeyPress::parse("backtab").unwrap())
        );
        assert_eq!(
            from_logical(&WKey::Named(NamedKey::Space), Mods::NONE, false),
            Some(KeyPress::ch(' '))
        );
        assert_eq!(
            from_logical(&ch("F"), Mods::NONE, true),
            Some(KeyPress::ch('F'))
        );
        assert_eq!(from_logical(&ch("\u{17}"), Mods::NONE, false), None);
        assert_eq!(
            from_logical(&WKey::Named(NamedKey::F1), Mods::NONE, false),
            None
        );
    }

    #[test]
    fn shift_survives_cmd_and_alt() {
        let ch = |s: &str| WKey::Character(s.into());
        assert_eq!(with_shift(ch("k"), true), ch("K"));
        assert_eq!(with_shift(ch("="), true), ch("+"));
        assert_eq!(with_shift(ch("/"), true), ch("?"));
        assert_eq!(with_shift(ch("k"), false), ch("k"));
        assert_eq!(
            from_logical(&with_shift(ch("="), true), Mods::CMD, true),
            Some(KeyPress::parse("cmd-+").unwrap())
        );
    }
}
