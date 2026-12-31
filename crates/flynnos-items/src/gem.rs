//! Lists `gem-check` reads (docs/gem/README.md). Flynn reviews changes to this
//! file (.github/CODEOWNERS).

/// The core plan/apply op types and each one's spec version, for GEM
/// (`gem-check`). Bump an op's number when its arguments or behaviour change:
/// that makes `gem-check` demand an updated GEM page. `OP_NAMES` is the same
/// list as the text of the "one of" fix; tests keep the two equal and keep
/// every name known to the parser.
pub const OPS: &[(&str, u32)] = &[
    ("create", 3),
    ("capture", 3),
    ("update", 4),
    ("move", 1),
    ("link", 2),
    ("unlink", 3),
    ("attach", 1),
    ("detach", 1),
    ("revise", 1),
    ("close", 3),
    ("reopen", 2),
    ("void", 3),
    ("unvoid", 1),
    ("tag", 2),
    ("untag", 2),
    ("ask", 2),
    ("answer", 1),
    ("for_each", 1),
    // Ops of `apply`, the comment tool and the server, not of the plan parser
    // below: see `OUTSIDE_THE_PARSER` in plan.rs (FT-718).
    // 2: an agent's `Flynn <date> <time>: "..."` comment is kept as data
    ("comment", 2),
    ("confirm_words", 1),
    ("device", 1),
    ("mark_seen", 1),
    // FT-1913: what Flynn was asked and what he answered, as one comment
    // 2: `to` an asked round, `weight`, `pos`; one comment per answer
    ("relay_answer", 2),
    ("ask_round", 1),
    // the owner's one tap on the Portal, never an agent's
    ("confirm_said", 1),
    ("dispute_said", 1),
    // FT-1363: Kora scoring, routed by the MCP server (plan, then apply)
    ("kora_score", 1),
    ("kora_miss", 1),
    ("undo", 2),
];
