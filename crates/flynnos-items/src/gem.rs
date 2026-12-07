//! Lists `gem-check` reads (docs/gem/README.md). Flynn reviews changes to this
//! file (.github/CODEOWNERS).

/// The core plan/apply op types and each one's spec version, for GEM
/// (`gem-check`). Bump an op's number when its arguments or behaviour change:
/// that makes `gem-check` demand an updated GEM page. `OP_NAMES` is the same
/// list as the text of the "one of" fix; tests keep the two equal and keep
/// every name known to the parser.
pub const OPS: &[(&str, u32)] = &[
    ("create", 1),
    ("capture", 1),
    ("update", 1),
    ("move", 1),
    ("link", 1),
    ("unlink", 1),
    ("attach", 1),
    ("detach", 1),
    ("revise", 1),
    ("close", 1),
    ("reopen", 1),
    ("void", 1),
    ("tag", 1),
    ("untag", 1),
    ("ask", 1),
    ("answer", 1),
    ("for_each", 1),
];
