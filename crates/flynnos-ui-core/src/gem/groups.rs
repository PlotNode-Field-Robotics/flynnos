//! The groups every screen's combined GEM page is split into (F-042), in
//! the one fixed order used everywhere. `gem-check` requires one of these as
//! the `group` of every ui-action page, `cargo xtask gem-combine` builds the
//! combined pages from them, and the viewer's letters jump to them.

/// One group: its `group` front-matter id, its heading on the combined
/// pages, and the letter that jumps to it in the viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: &'static str,
    pub label: &'static str,
    pub letter: char,
}

/// The groups, in the order they appear on every page.
pub const GROUPS: [Group; 8] = [
    Group {
        id: "move",
        label: "Move",
        letter: 'm',
    },
    Group {
        id: "open",
        label: "Open & read",
        letter: 'o',
    },
    Group {
        id: "create",
        label: "Create",
        letter: 'n',
    },
    Group {
        id: "change",
        label: "Change",
        letter: 'e',
    },
    Group {
        id: "filter",
        label: "Filter & views",
        letter: 'v',
    },
    Group {
        id: "questions",
        label: "Questions",
        letter: 'a',
    },
    Group {
        id: "finish",
        label: "Finish",
        letter: 'd',
    },
    Group {
        id: "global",
        label: "Global",
        letter: 'w',
    },
];

/// The group with this `group` id.
pub fn group(id: &str) -> Option<&'static Group> {
    GROUPS.iter().find(|g| g.id == id)
}

/// The anchor GitHub gives a heading: lower case, spaces to `-`, anything
/// but letters, digits, `-` and `_` dropped (so `Open & read` is
/// `open--read`). The combined pages link to these and the viewer finds them.
pub fn anchor(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_letters_are_unique() {
        for (i, a) in GROUPS.iter().enumerate() {
            for b in &GROUPS[i + 1..] {
                assert_ne!(a.id, b.id);
                assert_ne!(a.letter, b.letter);
            }
        }
    }

    #[test]
    fn anchors_follow_github() {
        assert_eq!(anchor("Open & read"), "open--read");
        assert_eq!(anchor("Filter & views"), "filter--views");
        assert_eq!(anchor("Move"), "move");
        assert_eq!(anchor("Tickets keys"), "tickets-keys");
    }
}
