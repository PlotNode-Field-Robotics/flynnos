//! Lists `gem-check` reads (docs/gem/README.md). Flynn reviews changes to this
//! file (.github/CODEOWNERS).

/// The built-in `get` registries and each one's spec version, for GEM
/// (`gem-check`): bump a number when what the registry returns changes.
pub const REGISTRIES: &[(&str, u32)] = &[
    (crate::core::SYSTEM_REGISTRY, 3),
    (crate::logs::REGISTRY, 1),
    ("@devices", 1),
    ("@device", 1),
    ("@health", 1),
    // `@said` and `@said/cm-<n>` (FT-1913)
    (crate::said::REGISTRY, 1),
    ("@sessions", 1),
    // the ledger build's registries: `@now`, `@session/<handle>`, `@status`
    // and `@status/<SU-n>`
    ("@now", 1),
    ("@session", 1),
    ("@status", 1),
    // `@kora` and `@kora/{incidents,would-haves,health,unexplained,score,scorecard,inc-<id>}`
    // (FT-1002; 2: `health`, FT-1239; 3: `unexplained`, FT-1360; 4: `score`,
    // `scorecard`, FT-1363)
    ("@kora", 4),
    (crate::view::REGISTRY, 1),
    (crate::orientation::REGISTRY, 1),
    // `@skill` and `@skill/<name>[@sha256:<hex>]` (2: the list's load counts)
    (crate::skills::REGISTRY, 2),
    ("@gem", 4),
    // `@gem/<kind>/<slug>`
    ("@gem/page", 3),
    ("@activity", 1),
    // `@rule` and `@rule/<id>`
    ("@rule", 1),
    // `@sessions`, `@sessions/live` and `@sessions/all`
    (crate::sessions::REGISTRY, 1),
    ("@card", 1),
];

/// Every flag of the binary and its value, for GEM (`gem-check`). A test keeps
/// it in step with [`parse_args`] and [`USAGE`].
pub const FLAGS: &[(&str, &str, &str)] = &[
    (
        "--data",
        "FILE",
        "the ledger file; with --hub it is the shared service's",
    ),
    (
        "--http",
        "ADDR",
        "serve Streamable HTTP on a loopback address instead of stdio",
    ),
    ("--agent", "NAME", "the agent name writes are stamped with"),
    (
        "--human",
        "flynn",
        "this connection is the owner as a person: writes are stamped flynn with role human, never owner",
    ),
    ("--session", "LABEL", "the session label of this connection"),
    ("--read-only", "true|false", "refuse every write tool"),
    (
        "--http-token-env",
        "VAR",
        "the environment variable holding the HTTP bearer token",
    ),
    (
        "--allowed-host",
        "HOST",
        "an extra Host header accepted over HTTP (repeatable)",
    ),
    (
        "--allowed-origin",
        "ORIGIN",
        "an extra Origin accepted over HTTP (repeatable)",
    ),
    (
        "--time-zone",
        "IANA_NAME",
        "the home time zone dates are shown in",
    ),
    ("--hub", "", "run as the shared ledger service for --data"),
    (
        "--hub-idle",
        "SECS",
        "seconds the shared service stays up with no client",
    ),
    (
        "--join",
        "",
        "only join a ledger service that is already running; never start one",
    ),
    (
        "--join-wait",
        "SECS",
        "with --join, how long to wait for a service that is away, at the start and in the middle; default 0, only a moment",
    ),
    (
        "--blobs",
        "DIR",
        "the blob store upload writes to; default blobs beside --data",
    ),
    (
        "--blob-quota",
        "BYTES",
        "the most bytes the blob store may hold; default 8 GiB",
    ),
    (
        "--upload-root",
        "DIR",
        "a directory upload may read local files from (repeatable; stdio without --data only)",
    ),
    (
        "--allow-tools",
        "LIST",
        "a narrow door: only these tools (comma-separated) for this connection; others are refused not_permitted and logged",
    ),
    (
        "--allow-ops",
        "LIST",
        "with plan or apply in --allow-tools: the only op kinds their ops may carry (comma-separated); apply takes only this connection's own plans",
    ),
    (
        "--limit",
        "OP:name=value:...",
        "with that op in --allow-ops, narrow it: create (kind, category, fields), update (fields), reopen, close, void (kind, tag, by of the one item acted on); repeatable, one per op; anything else is refused not_permitted",
    ),
    (
        "--shortcut",
        "card|capture",
        "an iPhone Shortcut's door: one fixed verb, a narrow door set by the verb (card prints the signed card; capture files one line of text); not MCP on the wire",
    ),
];
