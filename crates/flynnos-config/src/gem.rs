//! Lists `gem-check` reads (docs/gem/README.md). Flynn reviews changes to this
//! file (.github/CODEOWNERS). A test keeps them in step with the parser.

/// Every `flynnos` command: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "check",
        "check",
        "check flynnos.toml for every machine against the real config types",
    ),
    (
        "show",
        "show [--machine NAME]",
        "print the files flynnos.toml generates for one machine",
    ),
    (
        "apply",
        "apply [--dry-run] [--yes] [--try SECS] [--expect HASH] [--why TEXT] [--restart] [--unrecorded] [--ledger-data DIR]",
        "preview the change, record it in the ledger, then write the generated files atomically (keeping a .prev) and record a generation",
    ),
    (
        "rollback",
        "rollback [N] [--yes] [--try SECS] [--why TEXT] [--restart] [--unrecorded] [--ledger-data DIR]",
        "put generation N (default: the one before) back as a new generation",
    ),
    (
        "gen list",
        "gen list",
        "every generation: number, time, kind, who, why",
    ),
    (
        "gen show",
        "gen show N",
        "one generation: its details and the files it wrote",
    ),
    ("keep", "keep", "keep a --try before its time runs out"),
    (
        "revert-due",
        "revert-due",
        "go back now if a --try has run out (the watcher, the boot service and the timer call this)",
    ),
    (
        "revert-now",
        "revert-now",
        "abort a waiting --try and go back to the generation before it right now",
    ),
    (
        "try-watch",
        "try-watch",
        "wait for a --try's deadline and revert it (started by --try itself)",
    ),
    (
        "bridge doctor",
        "bridge doctor [--live]",
        "check each Claude app's FlynnOS door on this Mac (key, options, user, host key, one key each); --live also connects and does the MCP handshake",
    ),
    (
        "bridge keyline",
        "bridge keyline DOOR PUBKEY-FILE [--from LIST] [--expires YYYY-MM-DD] [--worker] [--no-limits] [--read-only true|false] [--allow-tools LIST] [--allow-ops LIST] [--limit OP:name=value:...]... [--exe PATH] [--data FILE]",
        "print the full recommended authorized_keys line for a door and a public key (restrict, from=, the forced command, expiry-time for a worker key); never edits authorized_keys",
    ),
    (
        "migrate",
        "migrate [--flynnosd FILE] [--portal FILE] [--out FILE] [--force]",
        "read today's flynnosd.toml and PORTAL flynnos.toml into a starting flynnos.toml",
    ),
    (
        "config migrate",
        "config migrate [--flynnosd FILE] [--out FILE] [--why TEXT] [--undo] [--dry-run] [--unrecorded] [--ledger-data DIR]",
        "ARCADE: write flynnos.toml from the live flynnosd.toml, keep the old file, check the round trip; --undo puts it all back",
    ),
    (
        "gem",
        "gem [NAME [PART]] | gem find WORDS | gem list [SECTION]",
        "read the GEM manual in the terminal like man pages: the front page, a page (opened at a part of it), a search over every page, or the pages of one section; the short name gem does the same",
    ),
    ("version", "version", "print the version"),
    ("help", "help", "print the usage"),
];

/// Every `flynnos` flag with its value and meaning.
pub const FLAGS: &[(&str, &str)] = &[
    (
        "--config",
        "FILE: the flynnos.toml (default: $FLYNNOS_CONFIG, else ~/.config/flynnos/flynnos.toml)",
    ),
    (
        "--machine",
        "NAME: which machine to resolve for (default: $FLYNNOS_MACHINE, else mac on macOS and arcade on Linux)",
    ),
    (
        "--state-dir",
        "DIR: where generations are kept (default: $FLYNNOS_STATE_DIR, else the user's state dir)",
    ),
    (
        "--flynnosd-target",
        "FILE: where the generated flynnosd.toml goes (default: the config dir's flynnosd.toml)",
    ),
    (
        "--portal-target",
        "FILE: where the generated portal.toml goes (default: beside flynnos.toml)",
    ),
    (
        "--dry-run",
        ": apply or rollback, show the preview and change nothing",
    ),
    (
        "--yes",
        ": apply or rollback, do not ask; also says yes to NEEDS-YES lines",
    ),
    (
        "--try",
        "SECS: apply or rollback, go back by itself unless `flynnos keep` comes within SECS seconds",
    ),
    (
        "--expect",
        "HASH: apply only if the plan hash is exactly this (the one a preview printed)",
    ),
    (
        "--why",
        "TEXT: the reason, recorded with the generation and in the ledger (required when the change is recorded)",
    ),
    (
        "--restart",
        ": apply or rollback, restart flynnosd.service afterwards if its file was written (not with --try)",
    ),
    (
        "--unrecorded",
        ": apply, rollback or config migrate without the ledger record; bootstrap only, for when flynnosd is not running yet; refused while the ledger service answers, and needs --yes (the reason is marked UNRECORDED)",
    ),
    (
        "--ledger-data",
        "DIR: the ledger's data dir for the record (default: data_dir in the live flynnosd.toml, else the platform default)",
    ),
    (
        "--undo",
        ": config migrate, put flynnosd.toml back as it was and set flynnos.toml aside (with --dry-run: only say what it would do)",
    ),
    ("--flynnosd", "FILE: migrate, the flynnosd.toml to read"),
    ("--portal", "FILE: migrate, the PORTAL flynnos.toml to read"),
    (
        "--out",
        "FILE: migrate, where to write the new flynnos.toml (default: print it); config migrate: default is --config",
    ),
    ("--force", ": migrate, overwrite an existing --out file"),
    (
        "--from",
        "LIST: bridge keyline, comma-separated addresses, CIDR blocks or host patterns for from= (default: all of [ssh] allowed_from; each must be inside it)",
    ),
    (
        "--expires",
        "DATE: bridge keyline, YYYY-MM-DD the key stops working (default: [sextant.ssh_expires] for that door)",
    ),
    (
        "--worker",
        ": bridge keyline, a worker key: refused unless it has an end date",
    ),
    (
        "--no-limits",
        ": bridge keyline, do not read the service config: --from is then required (and --expires for a worker key); without it, an unreadable flynnosd.toml makes the command refuse",
    ),
    (
        "--read-only",
        "true|false: bridge keyline, the door's --read-only in the forced command",
    ),
    (
        "--allow-tools",
        "LIST: bridge keyline, make a narrow door (flynnos-mcp --allow-tools)",
    ),
    (
        "--allow-ops",
        "LIST: bridge keyline, with --allow-tools, the op kinds plan and apply may carry",
    ),
    (
        "--limit",
        "OP:name=value:...: bridge keyline, with that op in --allow-ops, narrow it (repeat for more ops): create (kind, category, fields), update (fields), reopen, close, void (kind, tag, by of the one item acted on)",
    ),
    (
        "--exe",
        "PATH: bridge keyline, the flynnos-mcp program in the forced command (default /usr/local/bin/flynnos-mcp)",
    ),
    (
        "--data",
        "FILE: bridge keyline, the ledger file in the forced command (default /var/lib/flynnos/disc.seg)",
    ),
    (
        "--live",
        ": bridge doctor, also start each app's line once and wait for its first reply",
    ),
];

/// Every key `flynnos.toml` adds or documents as a section (`machine.NAME`
/// stands for any machine). The keys inside `[service]`, `[[device]]`,
/// `[connectors.arcade]` and `[portal.terminal]` are the ones documented for
/// flynnosd.toml and PORTAL.
pub const KEYS: &[(&str, &str)] = &[
    ("schema", "integer, required: 1"),
    (
        "home.time_zone",
        "IANA zone name, default America/Phoenix; the home time zone for everything",
    ),
    (
        "service",
        "table: flynnosd.toml's keys (data_dir, log, health, store, remote, portal, ssh, ha_export, sextant with sextant.ssh_keys, records, up, [[target]]: whatever flynnosd reads) except time_zone and device",
    ),
    (
        "device",
        "list of [[device]] tables: the devices the hub serves, as in flynnosd.toml",
    ),
    (
        "connectors",
        "table: [connectors.arcade], how PORTAL reaches ARCADE",
    ),
    (
        "portal",
        "table: [portal.terminal], the pop-up terminal's host",
    ),
    (
        "copy",
        "table: [copy], read by flynnos-copy (the nightly copy): mode, repo_dir, remote, branch, public_repo, door_read, door_write, on_hand_edit, push_retries, switch_marker, state_dir, deploy_key_path, known_hosts_path, sea_ticket, plugin_connector_url; no file is generated from it",
    ),
    (
        "machine.NAME",
        "table: overrides for one machine; tables merge, scalars and lists replace",
    ),
    (
        "machine.NAME.runs",
        "list of flynnosd and portal: which files this machine generates, default both",
    ),
];
