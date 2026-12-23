//! `flynnos-copy`: the one-time importer of the design repo into FlynnOS
//! records (Stage 3 WP-E), and later the nightly copy.
//!
//! It reads a checkout with `flynnos-mirror`'s parsers, converts the plain
//! structs to record field maps in one place ([`convert`]), and writes only
//! through the normal MCP door (`brief`, `find`, `plan`, `apply`, `upload`).
//! It never opens the store. Nothing it prints or returns carries source
//! text: the dry-run report goes to a file in the private clone.
#![forbid(unsafe_code)]

pub mod check;
pub mod config;
pub mod convert;
pub mod copy;
pub mod door;
pub mod git;
pub mod import;
pub mod lock;
pub mod pin;
pub mod plugin;
pub mod report;
pub mod source;
pub mod state;
pub mod util;

/// The commands that are not in [`pin`] or [`plugin`]: name, synopsis, help,
/// for GEM (`gem-check`). Flynn reviews changes to this list (CODEOWNERS).
pub const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "flynnos-copy import",
        "flynnos-copy import --design DIR [--path OWNED_PATH] [--config FILE] [--machine NAME] [--public DIR] [--dry-run] [--state FILE] [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] [--zone-name NAME] [--timeout-s N] -- DOOR...",
        "read a checkout of the design repo and write it into FlynnOS records through the door; prints counts only",
    ),
    (
        "flynnos-copy copy",
        "flynnos-copy copy [--allow-local-remote] [--git-program PATH] [--config FILE] [--machine NAME] [--mode verify|write] [--against REV] [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] [--zone-name NAME] [--timeout-s N] [--notify-door-json JSON] -- DOOR...",
        "the nightly copy: read the records through a read door and write them as files into the private repo, or only check them",
    ),
    (
        "flynnos-copy verify",
        "flynnos-copy verify [--allow-local-remote] [--git-program PATH] [--config FILE] [--machine NAME] [--against REV] [--report-dir DIR] [--date YYYY-MM-DD] [--zone-offset -07:00] [--zone-name NAME] [--timeout-s N] [--notify-door-json JSON] -- DOOR...",
        "the nightly copy with --mode verify: compare the records with the repo and write nothing",
    ),
    (
        "flynnos-copy check",
        "flynnos-copy check [--config FILE] [--machine NAME] [--max-age-h N]",
        "say whether the last good copy is recent and the latest write run succeeded; exits 1 when not",
    ),
    (
        "flynnos-copy check-config",
        "flynnos-copy check-config [--config FILE] [--machine NAME] [--parse-only]",
        "check the [copy] settings and what they point to, without reading a key or opening a door",
    ),
];

#[cfg(test)]
mod tests {
    /// Each listed command is one `main` really matches, and the synopsis
    /// starts with its name.
    #[test]
    fn the_commands_list_matches_main() {
        let main = include_str!("main.rs");
        for (name, synopsis, _) in super::COMMANDS
            .iter()
            .chain(super::pin::COMMANDS)
            .chain(super::plugin::COMMANDS)
        {
            assert!(synopsis.starts_with(name), "{name}");
            let word = name.strip_prefix("flynnos-copy ").expect("the program");
            assert!(main.contains(&format!("Some(\"{word}\")")), "{name}");
        }
    }
}
