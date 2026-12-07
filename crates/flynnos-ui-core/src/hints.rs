//! `f` link hints, computed in the core so every shell shows the same labels
//! at the same cells.

use crate::layout::{PanelId, Rect};

/// Home-row first, so the common labels are the easiest to type.
pub const HINT_ALPHABET: &str = "asdfjklghqwertyuiopzxcvbnm";

/// What a hint points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HintTarget {
    /// Focus a panel.
    Panel(PanelId),
    /// A link inside a panel (a ticket, a file, a record), filled by lenses.
    Link { panel: PanelId, id: String },
    /// A link the open overlay's lens draws its own label for (the lens
    /// knows where the link is in its text); the shell draws nothing.
    Inline { lens: String, id: String },
}

/// A labelled target and the cell where the shell draws the label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub label: String,
    pub target: HintTarget,
    pub x: u16,
    pub y: u16,
}

/// Labels for `n` targets: all the same length, so none is a prefix of
/// another and every label is complete after a fixed number of keys.
pub fn labels(n: usize) -> Vec<String> {
    let alphabet: Vec<char> = HINT_ALPHABET.chars().collect();
    let base = alphabet.len();
    if n == 0 {
        return Vec::new();
    }
    let mut len = 1usize;
    let mut cap = base;
    while cap < n {
        len += 1;
        cap = cap.saturating_mul(base);
    }
    (0..n)
        .map(|mut i| {
            let mut s = vec![alphabet[0]; len];
            for slot in s.iter_mut().rev() {
                *slot = alphabet[i % base];
                i /= base;
            }
            s.into_iter().collect()
        })
        .collect()
}

/// Hints for targets placed at cells, in reading order (top to bottom, then
/// left to right).
pub fn place(mut targets: Vec<(HintTarget, u16, u16)>) -> Vec<Hint> {
    targets.sort_by_key(|(_, x, y)| (*y, *x));
    let ls = labels(targets.len());
    targets
        .into_iter()
        .zip(ls)
        .map(|((target, x, y), label)| Hint {
            label,
            target,
            x,
            y,
        })
        .collect()
}

/// The hint cell for a panel: just inside its top-left corner.
pub fn panel_anchor(r: Rect) -> (u16, u16) {
    (r.x.saturating_add(1), r.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_unique_equal_length_and_prefix_free() {
        for n in [1usize, 4, 26, 27, 100, 700] {
            let ls = labels(n);
            assert_eq!(ls.len(), n);
            let len = ls[0].chars().count();
            for (i, a) in ls.iter().enumerate() {
                assert_eq!(a.chars().count(), len);
                for b in &ls[i + 1..] {
                    assert_ne!(a, b);
                    assert!(!b.starts_with(a.as_str()));
                }
            }
        }
        assert_eq!(labels(4), vec!["a", "s", "d", "f"]);
        assert_eq!(labels(27)[26], "sa");
    }
}
