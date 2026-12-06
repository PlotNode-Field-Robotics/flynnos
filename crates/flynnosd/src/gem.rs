//! Lists `gem-check` reads (docs/gem/README.md). Changing this file needs the
//! `flynn-approved` label on the PR (.github/gem-protected-paths.txt).

/// Every command and its synopsis, for GEM (`gem-check`). A test keeps it in
/// step with [`parse`] and [`USAGE`].
pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("run", "run", "run the service in the foreground"),
    (
        "install",
        "install [--user NAME] [--no-start]",
        "install and start the service",
    ),
    (
        "uninstall",
        "uninstall",
        "stop and remove the service, keeping data and config",
    ),
    (
        "status",
        "status",
        "service manager state plus the health endpoint; exit 3 if not running",
    ),
    (
        "export",
        "export FILE",
        "copy the data dir into one verified archive",
    ),
    (
        "import",
        "import FILE [--sha256 HEX]",
        "verify an archive and unpack it into an empty data dir",
    ),
    (
        "paths",
        "paths",
        "print the config file and the data, config and log dirs",
    ),
    (
        "grants set-pin",
        "grants set-pin",
        "set or change the owner PIN typed on the consent page",
    ),
    (
        "grants unlock",
        "grants unlock",
        "unlock the PIN and blocked sources",
    ),
    (
        "grants list",
        "grants list",
        "every grant: client, label, agent, scopes, last use, expiry",
    ),
    (
        "grants pending",
        "grants pending",
        "consent pages waiting now",
    ),
    (
        "grants approve",
        "grants approve ID [--scopes S] [--label NAME]",
        "approve a waiting consent page from here",
    ),
    (
        "grants revoke",
        "grants revoke GRANT | --all",
        "revoke one grant, or all",
    ),
    ("version", "version", "print the version"),
    ("help", "help", "print the usage"),
];

/// Every flag with its value and meaning, for GEM (`gem-check`).
pub const FLAGS: &[(&str, &str)] = &[
    ("--config", "FILE: the config file"),
    ("--data-dir", "DIR: the data dir; beats the config file"),
    ("--config-dir", "DIR: the config dir"),
    ("--log-dir", "DIR: the log dir"),
    (
        "--user",
        "NAME: Linux service account for install (default flynnos)",
    ),
    (
        "--sha256",
        "HEX: import refuses unless the archive digest matches",
    ),
    ("--no-start", ": install without starting"),
    ("--scopes", "SCOPES: grants approve, the scopes to grant"),
    ("--label", "NAME: grants approve, the grant's label"),
    ("--all", ": grants revoke, every grant"),
];

/// Every key the file reads (`section.key`; top-level keys have no section;
/// `remote.client[].key` is one `[[remote.client]]` table), for GEM
/// (`gem-check`). A test keeps it in step with [`Config::parse`].
pub const KEYS: &[(&str, &str)] = &[
    ("data_dir", "absolute path; flag and env override it"),
    ("time_zone", "IANA zone name, default America/Phoenix"),
    ("log.level", "error|warn|info|debug, default info"),
    ("log.format", "json|text, default json"),
    ("health.enabled", "bool, default true"),
    ("health.listen", "address, default 127.0.0.1:7870"),
    ("store.sync", "always|manual, default always"),
    ("store.recovery", "truncate|refuse, default truncate"),
    ("store.verify_on_start", "bool, default true"),
    ("remote.enabled", "bool, default true"),
    ("remote.listen", "loopback address, default 127.0.0.1:8790"),
    ("remote.public_url", "string, required"),
    (
        "remote.grant_max_days",
        "0..3650, default 365; 0 is no limit",
    ),
    (
        "remote.client[].client_id",
        "string, required: the exact client id URL",
    ),
    ("remote.client[].name", "string, required"),
    (
        "remote.client[].agent",
        "string, required: grants write as remote-<agent>",
    ),
    (
        "remote.client[].redirect_uris",
        "list of strings, required, exact",
    ),
    ("remote.client[].scopes", "list of known scopes, required"),
    (
        "remote.client[].preselect",
        "list of scopes, default scopes",
    ),
    ("remote.client[].enabled", "bool, default true"),
];
