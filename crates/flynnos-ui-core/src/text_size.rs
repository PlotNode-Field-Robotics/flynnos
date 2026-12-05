//! Global text size: fixed steps, outside every theme, remembered per screen.
//!
//! This keeps the size for the running session only. Saving it between
//! sessions belongs to `flynnos-config` (F-017: text size lives in
//! `flynnos.toml`), which will seed and record these values.

use std::collections::BTreeMap;

/// The steps, in points. ⌘+ and ⌘- walk them; ⌘0 goes back to the default.
pub const STEPS: [u16; 12] = [10, 11, 12, 13, 14, 15, 16, 18, 20, 24, 28, 32];
/// The default step index (14 pt).
pub const DEFAULT_STEP: usize = 4;

/// Text size per screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextSize {
    per_screen: BTreeMap<&'static str, usize>,
}

impl TextSize {
    pub fn points(&self, screen: &'static str) -> u16 {
        STEPS[self.step(screen)]
    }

    pub fn step(&self, screen: &'static str) -> usize {
        self.per_screen.get(screen).copied().unwrap_or(DEFAULT_STEP)
    }

    pub fn bigger(&mut self, screen: &'static str) {
        let s = (self.step(screen) + 1).min(STEPS.len() - 1);
        self.per_screen.insert(screen, s);
    }

    pub fn smaller(&mut self, screen: &'static str) {
        let s = self.step(screen).saturating_sub(1);
        self.per_screen.insert(screen, s);
    }

    pub fn reset(&mut self, screen: &'static str) {
        self.per_screen.remove(screen);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_clamp_and_are_per_screen() {
        let mut t = TextSize::default();
        assert_eq!(t.points("main"), 14);
        for _ in 0..50 {
            t.bigger("main");
        }
        assert_eq!(t.points("main"), 32);
        assert_eq!(t.points("boot"), 14);
        for _ in 0..50 {
            t.smaller("main");
        }
        assert_eq!(t.points("main"), 10);
        t.reset("main");
        assert_eq!(t.points("main"), 14);
        assert!(STEPS.windows(2).all(|w| w[0] < w[1]));
    }
}
