//! Lists `gem-check` reads (docs/gem/README.md). Changing this file needs the
//! `flynn-approved` label on the PR (.github/gem-protected-paths.txt).

/// The tickets plugin's `get` registries and each one's spec version, for GEM
/// (`gem-check`): bump a number when what the registry returns changes.
pub const REGISTRIES: &[(&str, u32)] = &[("@kinds", 1), ("@categories", 1), ("@tags", 1)];
