//! Lists `gem-check` reads (docs/gem/README.md). Flynn reviews changes to this
//! file (.github/CODEOWNERS).

/// The tickets plugin's `get` registries and each one's spec version, for GEM
/// (`gem-check`): bump a number when what the registry returns changes.
pub const REGISTRIES: &[(&str, u32)] = &[("@kinds", 1), ("@categories", 1), ("@tags", 1)];
