//! The two ways procedures leave FlynnOS onto a disk, both read through the
//! door: [`pin`] (a worker clone) and [`plugin`] (a Claude Code plugin). The
//! command line for both is still `flynnos-copy`.
#![forbid(unsafe_code)]

pub(crate) use flynnos_door as door;

pub mod pin;
pub mod plugin;

/// The commands that are not in [`pin`] or [`plugin`] (the nightly copy and the importer): name, synopsis, help,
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
