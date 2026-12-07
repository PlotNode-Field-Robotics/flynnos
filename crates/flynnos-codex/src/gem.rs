//! Lists `gem-check` reads (docs/gem/README.md). Flynn reviews changes to this
//! file (.github/CODEOWNERS).

/// The Codex's `get` registries and each one's spec version, for GEM
/// (`gem-check`): bump a number when what the registry returns changes.
pub const REGISTRIES: &[(&str, u32)] = &[
    ("@codex", 1),
    ("@codex/tags", 1),
    ("@codex/search", 1),
    ("@codex/related", 1),
    ("@codex/versions", 1),
    ("@codex/diff", 1),
];
