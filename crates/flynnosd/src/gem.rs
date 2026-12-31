//! Lists `gem-check` reads (docs/gem/README.md). Flynn reviews changes to this
//! file (.github/CODEOWNERS).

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
        "service manager state plus the health endpoint; exit 3 if not running, 4 if the store is read-only",
    ),
    (
        "verify",
        "verify",
        "custody check, read-only: re-hash the DISC chain, check every blob against its sha256, check every signed checkpoint against the chain, compare the head with every witness; exit 0 ok, 1 on any mismatch",
    ),
    (
        "export",
        "export FILE [--despite-checkpoint-failure]",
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
        "check-config",
        "check-config",
        "check the config file run would use, without starting the service",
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
    (
        "secrets list",
        "secrets list",
        "names, kinds, ages and lengths of the device secrets (never values)",
    ),
    (
        "secrets show-meta",
        "secrets show-meta NAME",
        "one secret's details, never its value",
    ),
    (
        "secrets add",
        "secrets add NAME [--kind KIND]",
        "store a new device secret, value read from stdin",
    ),
    (
        "secrets edit",
        "secrets edit NAME",
        "replace a secret's value, read from stdin",
    ),
    (
        "secrets rotate",
        "secrets rotate NAME [--generate]",
        "replace a value and keep the old one masked for 7 days",
    ),
    (
        "secrets remove",
        "secrets remove NAME",
        "delete a secret; its value stays masked for 7 days",
    ),
    (
        "owner add-category",
        "owner add-category CODE LABEL",
        "add a top-level ticket category as the owner (local root only)",
    ),
    (
        "owner approval-device",
        "owner approval-device [SESSION | clear]",
        "list the signed-in Portal sessions and bind one (Flynn's iPhone) as the only one that may approve or deny a power-equipment change, or clear it (local root only)",
    ),
    (
        "owner kora",
        "owner kora [keys | accept DEVICE FP | refuse DEVICE FP | revoke DEVICE | grants | grant accept WATCHER FP | grant refuse WATCHER FP | grant revoke WATCHER]",
        "list Kora's Tentacle keys, accept a waiting one for a ready device record, refuse one, or revoke a device's key; list watcher grants, accept or refuse a waiting one by its whole fingerprint, or end a watcher's grant (local root only)",
    ),
    (
        "owner apply",
        "owner apply FILE",
        "plan and apply a JSON list of ops as the owner (local root only)",
    ),
    (
        "owner backfill-status-links",
        "owner backfill-status-links [apply]",
        "count, or with apply make, the links old status updates are missing to what their text names (local root only)",
    ),
    (
        "owner confirm",
        "owner confirm ID [DIGEST|v:N]",
        "confirm a proposed rule, instruction or procedure as the owner (local root only); a procedure needs the digest from owner show",
    ),
    (
        "owner portal-enrol-link",
        "owner portal-enrol-link [--recovery] [--keep-other-passkeys]",
        "print a one-time Portal enrol link as the owner (local root only): the first passkey, or with --recovery a way back in that signs out every session and removes the other passkeys",
    ),
    (
        "owner show",
        "owner show ID [PATH]",
        "print a procedure as the owner would confirm it: every file, digest, front-matter keys, hidden characters made visible (local root only)",
    ),
    (
        "sextant keygen",
        "sextant keygen [--rotate]",
        "make the card signing key in the secrets store; prints only the key id and the public key",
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
    (
        "--despite-checkpoint-failure",
        ": export a rescue copy although the signed checkpoints are missing or disagree; the archive is not vouched for",
    ),
    ("--no-start", ": install without starting"),
    ("--scopes", "SCOPES: grants approve, the scopes to grant"),
    ("--label", "NAME: grants approve, the grant's label"),
    ("--all", ": grants revoke, every grant"),
    (
        "--kind",
        "KIND: secrets add, one of token, password, key, other (default token)",
    ),
    (
        "--generate",
        ": secrets rotate, make a random value and print it once",
    ),
    (
        "--rotate",
        ": sextant keygen, replace the card key and keep the old public key listed",
    ),
    (
        "--recovery",
        ": owner portal-enrol-link, make a recovery link (signs out every session and removes the other passkeys) instead of the first-passkey link",
    ),
    (
        "--keep-other-passkeys",
        ": owner portal-enrol-link --recovery, keep the existing passkeys (add a device) instead of removing them",
    ),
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
        "remote.profile",
        "full|scoped, default full; scoped limits the remote door to reads, comment and capture; the rest is on the SSH door",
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
    (
        "portal.listen",
        "address, required in [portal]; loopback only (127.0.0.1:PORT); [portal] absent = no Portal listener",
    ),
    (
        "portal.web_dir",
        "absolute path, default none: the web build in use; its build.json names the build id /api/v1/build reports",
    ),
    (
        "portal.code_folder",
        "absolute folder path, default none: where a ticket's Claude Code link opens its session; none = the item answer has no code_link",
    ),
    (
        "portal.cert_dir",
        "absolute folder path, default none: Caddy's certificate storage (its `certificates` folder); set, /health reports the Portal certificate's days left under portal_cert, read from the public .crt files only",
    ),
    (
        "portal.cert_warn_days",
        "whole number 1 to 60, default 14: /health, flynnosd status and the service log warn when the Portal certificate has fewer days left",
    ),
    (
        "portal.hosts",
        "list of up to 8 host names, default none (loopback names only); any other Host header is refused with 421; the first name is the sign-in host (the passkey relying party, https://NAME), and with none no one can sign in",
    ),
    (
        "portal.show",
        "bool, default true: \"Show me\" (FT-283); show requests appended to <data>/show/requests.jsonl go to the open Portal tabs as a show event (look-only pages only, at most one per 2 s and 30 an hour); false = the file is not read",
    ),
    (
        "portal.extension_ids",
        "list of up to 4 Chrome extension ids (32 letters a to p), default none: the extensions that may open the authorize page and get a 30-minute scoped token after a passkey tap; none = no extension can connect",
    ),
    (
        "ssh.allowed_from",
        "list of addresses, CIDR blocks or host-name patterns, default empty: where an SSH key line may be pinned to with from= (flynnos bridge doctor warns on any managed line outside it)",
    ),
    (
        "ssh.device_at_once",
        "number 1..4, default 2: how many commands of the device tool are sent to one device at once; more wait in line",
    ),
    (
        "ssh.allow_addresses",
        "list of IPs or CIDRs the service unit may reach besides the devices' own",
    ),
    (
        "sextant.gate",
        "off|warn|enforce, default warn; restart to change",
    ),
    (
        "sextant.stale_after_min",
        "1..10080 minutes, default 240: a session whose last brief is older is stale",
    ),
    (
        "sextant.stale_after_events",
        "1..1000000, default 200: events by others since a session's cursor that make it stale",
    ),
    (
        "sextant.drift_quiet",
        "1..1000000, default 20: the drift count the footer stays quiet below",
    ),
    (
        "sextant.peers_window_min",
        "1..30 minutes, default 30: another session not heard from within this is left out of the brief's others line",
    ),
    (
        "sextant.retention_days",
        "1..3650, default 90: day files of the operational store older than this leave the live set (replayed at start)",
    ),
    (
        "sextant.archive",
        "bool, default true: keep the day files that leave the live set in sextant/archive/; false deletes them",
    ),
    (
        "sextant.journal",
        "bool, default true: note refused calls and advice, shape only, in journal/ (kept like the day files above) and put one hash a day of it and of the read log in the ledger",
    ),
    (
        "sextant.budget_default",
        "400..100000 tokens, default 8000: the brief budget when none is given",
    ),
    (
        "sextant.goal",
        "one line of text up to 200 characters, default empty: owner text on the card",
    ),
    (
        "sextant.principals",
        "list of agent names, default desk-a desk-b code hook phone runner: the known surfaces",
    ),
    (
        "sextant.exempt_agents",
        "list of agent names, default none: agents the gate never refuses",
    ),
    (
        "sextant.card_key",
        "secret name, default sextant-card-key: the card signing key in the secrets store (never the key)",
    ),
    (
        "sextant.ssh_identity",
        "off|warn|enforce, default warn: what the SSH key check does (warn serves a listed key's agent and flags the rest; enforce refuses an unlisted or mismatched key)",
    ),
    (
        "sextant.ssh_keys",
        "table of agent = \"SHA256:...\" (ssh-keygen -lf key.pub), default empty: which SSH key is which surface, one key each; flynn = the --human door",
    ),
    (
        "sextant.ssh_expires",
        "table of agent = \"YYYY-MM-DD\", default empty: the day a worker key stops being accepted (the expiry-time option of its authorized_keys line); the agent must be in ssh_keys",
    ),
    (
        "sextant.periscope_state",
        "absolute path, default none: PERISCOPE's state.json; when set, brief shows a github block from it",
    ),
    (
        "sextant.portal_origin",
        "origin like https://portal.example, default none: the Portal the MCP Apps cockpit links to (https, or http on loopback; no path); unset means no links",
    ),
    (
        "sextant.open_pr_cap",
        "0..1000, default 0 (off): when more than this many pull requests are open, brief-checked claims on build tickets are refused until some merge",
    ),
    (
        "records.quiet_min",
        "1..10080 minutes, default 30: a session that wrote and was quiet this long gets one mechanical checkpoint",
    ),
    (
        "records.handoff_expire_h",
        "1..8760 hours, default 72: an open handoff older than this shows as expired",
    ),
    (
        "records.import_agents",
        "list of agent names, default copy and importer: the agents that may update imported legacy decisions",
    ),
    (
        "records.rule_scopes",
        "table of principal = list of scopes (all, code, pm or PJ-n), default desk-a/desk-b/phone all+pm, code/hook/runner all+code",
    ),
    (
        "custody.origin",
        "log name (signed-note key name: no spaces, no +, up to 200 characters, not starting with flynnos-card), default flynnos/disc: the origin line of every signed checkpoint and the name of its key",
    ),
    (
        "custody.checkpoint_every",
        "1..10000000 records, default 1000: a signed checkpoint every this many records, plus one a day regardless",
    ),
    (
        "memory.trim",
        "bool, default true: hand freed memory back to the system now and then (Linux with glibc); false never trims",
    ),
    (
        "memory.trim_every_s",
        "60..3600 seconds, default 300: the time between two trims",
    ),
    (
        "devices.inbox",
        "list of SSH host key fingerprints (SHA256:..., each optionally followed by # a note), default empty: the machines device_copy may put a text file on; empty turns it off; a malformed or repeated entry is ignored and check-config says so",
    ),
    (
        "device[].id",
        "string, required: the device's id (lower-case words)",
    ),
    (
        "device[].plugin",
        "string, required: the plugin that drives it, e.g. arcade",
    ),
    ("device[].native.url", "http(s) base URL, no user info"),
    ("device[].native.mcp", "path of the device's MCP endpoint"),
    ("device[].native.mqtt", "host:port of an MQTT broker"),
    (
        "device[].native.credential",
        "name of a secret in the store, never the value",
    ),
    (
        "device[].ssh.host",
        "host name or address, required for the ssh door",
    ),
    ("device[].ssh.port", "1..65535, default 22"),
    (
        "device[].ssh.user",
        "login name on the device, default flynnos",
    ),
    (
        "device[].arcade.units",
        "list of systemd unit names the arcade tools may read (logs, status); default FlynnOS's own units",
    ),
    (
        "device[].arcade.max_lines",
        "1..500, default 200: the most log lines one arcade.logs.tail returns",
    ),
    (
        "device[].arcade.backup_unit",
        "a .service unit, default sea-backup.service: what arcade.backup.now starts",
    ),
    (
        "device[].arcade.backup_dir",
        "absolute path, default /var/backups/flynnos: where the nightly backups are",
    ),
    (
        "device[].arcade.bin_dir",
        "absolute path, default /usr/local/bin: where deploys install binaries and .prev",
    ),
    (
        "device[].arcade.deploy_state",
        "absolute path, default /usr/local/share/flynnos/arcade-build: the last deploy's build",
    ),
    (
        "up.interval_s",
        "30..60 seconds between checks of a healthy target, default 30",
    ),
    (
        "up.backoff_max_s",
        "30..900, default 300: the longest gap while a target is down",
    ),
    (
        "up.down_alert_s",
        "30..86400, default 300: an important target bad this long goes to waiting on Flynn",
    ),
    (
        "up.timeout_ms",
        "200..10000, default 2000: how long a connect may take",
    ),
    (
        "target[].id",
        "string, required: the target's id (lower-case words); the same id as a built-in example replaces it",
    ),
    ("target[].name", "short name shown in the Up list"),
    (
        "target[].host",
        "host name or address; default from its device or the example",
    ),
    (
        "target[].port",
        "1..65535; default from its device or the example",
    ),
    (
        "target[].device",
        "a [[device]] id whose plugin answers logged in, doing its job and fresh",
    ),
    ("target[].enabled", "bool, default true; false shows Off"),
    (
        "target[].important",
        "bool, default false: down for long goes to waiting on Flynn",
    ),
    (
        "target[].stale_after_s",
        "30..604800: data older than this is Stale (plugin targets)",
    ),
    (
        "target[].down_alert_s",
        "30..86400: this target's own alert delay",
    ),
    (
        "target[].asset",
        "asset id like AS-12 that gets last seen and the change record",
    ),
    (
        "ha_export.enabled",
        "true or false, default false; publish FlynnOS status to Home Assistant over MQTT",
    ),
    (
        "ha_export.host",
        "string, required when enabled; the MQTT broker's host name or address (plain MQTT, no TLS)",
    ),
    (
        "ha_export.port",
        "integer 1 to 65535, default 1883; the broker's port",
    ),
    (
        "ha_export.username",
        "string, default none; the broker login (the password comes from password_file)",
    ),
    (
        "ha_export.password_file",
        "absolute path, default none; a file holding only the broker password, not readable by group or others (needs username)",
    ),
    (
        "ha_export.topic_prefix",
        "string, default flynnos/arcade; the state and availability topics sit under it (no wildcards, no leading or trailing /)",
    ),
    (
        "ha_export.discovery_prefix",
        "string, default homeassistant; Home Assistant's MQTT discovery prefix",
    ),
    (
        "ha_export.portal_url",
        "https URL, default none; the Portal's address, shown as the Visit link on the FlynnOS device page in Home Assistant (no query, no fragment, no login in it; none means no link)",
    ),
    (
        "ha_export.install_unit",
        "systemd service name like flynnos-update.service, default none; turns on the Install button in Home Assistant, which starts this one unit (the one inbound MQTT command); none means FlynnOS subscribes to nothing",
    ),
    (
        "ha_export.latest_file",
        "absolute path, default /usr/local/share/flynnos/arcade-latest when install_unit is set; a file holding `<short sha> <build epoch>` of the newest signed build, so Home Assistant can show installed against latest (needs install_unit)",
    ),
    (
        "ci_mqtt.enabled",
        "true or false, default false; publish live CI (from PERISCOPE) to Home Assistant over MQTT",
    ),
    (
        "ci_mqtt.host",
        "string, required when enabled; the MQTT broker's host name or address (plain MQTT, no TLS)",
    ),
    (
        "ci_mqtt.port",
        "integer 1 to 65535, default 1883; the broker's port",
    ),
    (
        "ci_mqtt.username",
        "string, default none; the broker login (the password comes from password_file)",
    ),
    (
        "ci_mqtt.password_file",
        "absolute path, default none; a file holding only the broker password, not readable by group or others (needs username)",
    ),
    (
        "ci_mqtt.topic_prefix",
        "string, default flynnos/ci; the state and availability topics sit under it (no wildcards, no leading or trailing /)",
    ),
    (
        "ci_mqtt.discovery_prefix",
        "string, default homeassistant; Home Assistant's MQTT discovery prefix",
    ),
    (
        "ci_mqtt.interval_s",
        "integer 15 to 3600, default 60; seconds between reads and publishes of PERISCOPE's saved state",
    ),
    (
        "ci_mqtt.stale_after_s",
        "integer 60 to 86400, default 600, at least twice interval_s; a repository whose last PERISCOPE poll is older than this, or failed, is shown as unavailable and no state is published for it",
    ),
    (
        "ci_mqtt.state_file",
        "absolute path, default [sextant].periscope_state; PERISCOPE's saved state.json",
    ),
    (
        "ha_read.enabled",
        "true or false, default false; read allowlisted Home Assistant entities for the Portal tiles (read-only)",
    ),
    (
        "ha_read.host",
        "string, required when enabled; Home Assistant's host name or address (plain ws, LAN only)",
    ),
    (
        "ha_read.port",
        "integer 1 to 65535, required when enabled, no default; the port Home Assistant serves on (80 on the Yellow, 8123 elsewhere)",
    ),
    (
        "ha_read.token_file",
        "absolute path, required when enabled; a file holding only a long-lived token of a non-admin Home Assistant user, not readable by group or others",
    ),
    (
        "ha_read.tile[].id",
        "string, required: the tile's short id (a-z, 0-9, _ and -, up to 32); unique",
    ),
    (
        "ha_read.tile[].label",
        "string, default the id; the tile's title (up to 40 characters)",
    ),
    (
        "ha_read.tile[].entities",
        "list of Home Assistant entity ids (like sensor.battery_percent), each a string or { id, label }; the allowlist, at most 8 per tile and 64 in all; none listed = the tile shows nothing",
    ),
    (
        "notify.ha_service",
        "string like notify.mobile_app_example_phone, default none; the Home Assistant notify service of the iPhone's Companion app (none = the iPhone gets nothing from the HA path)",
    ),
    (
        "notify.ha_event_entity",
        "string, default event.arcade_flynnos_alert; the entity id of the FlynnOS alert event in Home Assistant that the iPhone automation listens to",
    ),
    (
        "ha_read.meter[].entity",
        "Home Assistant entity id (like sensor.pump_runtime), required: the counter to read; added to the allowlist; one entity feeds one meter",
    ),
    (
        "ha_read.meter[].asset",
        "asset id like AS-1, required: the asset that owns the meter (it must exist when a reading is written)",
    ),
    (
        "ha_read.meter[].meter",
        "string, required: the asset's meter name (a-z, 0-9 and -, up to 40), like runtime; the meter must already exist on the asset",
    ),
    (
        "ha_read.meter[].unit",
        "string, optional (up to 16 characters): the unit the readings are written in; must match the meter's unit, else the write is refused and the meter is parked",
    ),
    (
        "ha_read.meter[].step",
        "number above 0, default 1: the smallest rise over the last reading worth recording (in the meter's unit)",
    ),
    (
        "ha_read.meter[].every_min",
        "integer 15 to 10080, default 60: at most one reading per this many minutes",
    ),
    (
        "ha_read.meter[].scale",
        "decimal number above 0, default 1: Home Assistant's value times scale is the value in the meter's unit (seconds to hours: 0.000277778)",
    ),
    (
        "ha_registry.enabled",
        "true or false, default false; read Home Assistant's device, area and floor registries (read-only) to suggest assets and import places",
    ),
    (
        "ha_registry.host",
        "string, required when enabled; Home Assistant's host name or address (plain ws, LAN only)",
    ),
    (
        "ha_registry.port",
        "integer 1 to 65535, required when enabled, no default; the port Home Assistant serves on",
    ),
    (
        "ha_registry.token_file",
        "absolute path, required when enabled; a file holding only a long-lived token of an administrator user in Home Assistant (the registry lists need it), not readable by group or others",
    ),
    (
        "ha_registry.places",
        "true or false, default true; import Home Assistant's floors and areas as places, once (after that FlynnOS is the source)",
    ),
    (
        "ha_registry.every_min",
        "integer 5 to 10080, default 360; minutes between looks for new Home Assistant devices to suggest",
    ),
    (
        "kora.enabled",
        "true or false, default false; run Kora: the Tentacle ingest listener, incidents, the warn-mode planner, silence alerts and the scorecard",
    ),
    (
        "kora.listen",
        "loopback address and port, default 127.0.0.1:7841; where the ingest listener takes signed Tentacle batches (Caddy proxies /kora/v1/ingest here over HTTPS)",
    ),
    (
        "kora.retention_days",
        "integer 1 to 365, default 30; days raw events and heartbeats are kept (would-haves are kept 90 days; incidents and scores for good)",
    ),
    (
        "kora.raw_mb_per_day",
        "integer 1 to 65536, default 256; MiB of raw events and heartbeats stored per UTC day (past it events are dropped, counted, and Kora opens one incident about it that day)",
    ),
    (
        "kora.heartbeat_misses",
        "integer 1 to 20, default 3; heartbeats a Tentacle may miss before Kora opens a silence incident and alerts",
    ),
    (
        "kora.sleepy_devices",
        "list of device ids, default empty; devices that sleep or leave home, such as laptops: their silence shows as asleep with when they were last seen, opens a ticket only after 7 days and never alerts the phone",
    ),
    (
        "kora.off_on_purpose",
        "list of device ids, default empty; devices switched off on purpose: while one is off Kora opens no silence incident, alert or ticket for it and its health row says it is listed as off on purpose; while it is on its events count, its silence does not (a watcher saying only that it is unreachable is kept raw and makes no incident)",
    ),
    (
        "kora.accepted_settings",
        "table of device id to list of security settings (sip, filevault, firewall, gatekeeper), default empty; a setting that is off and accepted on that device makes no incident, plan or ticket (its events stay stored, the health view lists it); any other setting that goes off still counts",
    ),
    (
        "kora.batches_per_min",
        "integer 1 to 600, default 30; signed batches one device may send per minute (more are answered 429)",
    ),
    (
        "kora.events_per_min",
        "integer 10 to 100000, default 5000; events one device may send per minute (more are answered 429)",
    ),
    (
        "kora.incident_window_min",
        "integer 1 to 1440, default 30; minutes a quiet incident stays open for related events to join it",
    ),
    (
        "kora.cross_min_devices",
        "integer 2 to 64, default 2; devices with the same problem at once that make one cross-device incident",
    ),
    (
        "kora.phone",
        "true or false, default false; send Kora's short list of problems to the phone as Home Assistant companion app notices (needs phone_service)",
    ),
    (
        "kora.phone_service",
        "a notify.mobile_app_... service, required with phone; the Home Assistant companion app service of the phone that gets Kora's notices",
    ),
    (
        "kora.portal_url",
        "https address, optional; the Portal's address, so a phone notice opens the incident's page",
    ),
    (
        "kora.alerts",
        "true or false, default true; urgent incidents and silences go to the phone through the Home Assistant alert event; not raised while phone is on",
    ),
    (
        "kora.alert_cooldown_min",
        "integer 1 to 10080, default 120; minutes before the same incident fingerprint may alert the phone again",
    ),
    (
        "kora.tickets",
        "true or false, default true; one bug ticket (tag kora) per incident fingerprint, its count updated instead of duplicates",
    ),
    (
        "kora.tickets_per_hour",
        "integer 1 to 1000, default 10; most new tickets Kora makes in one hour across all devices (past it one rollup ticket counts the rest)",
    ),
    (
        "kora.maps_dir",
        "absolute path, optional; a folder of dependency maps, one <device id>.toml per device (for example DV-13.toml)",
    ),
    (
        "kora.lab_repo",
        "owner/name, optional; the public Proving Ground repository whose bundle-* artifacts the lab pull scores (empty: no lab pull)",
    ),
    (
        "kora.lab_token_file",
        "absolute path, required with lab_repo; a file holding only a read-only GitHub token (artifact downloads need one), not readable by group or others",
    ),
    (
        "kora.lab_every_min",
        "integer 30 to 10080, default 360; minutes between Proving Ground pulls",
    ),
    (
        "kora.lab_max_bundles",
        "integer 1 to 200, default 20; most new bundles scored in one pull",
    ),
    (
        "kora.explain",
        "true or false, default false; add an AI-written plain-words explain line to incidents, written by Cloudflare Workers AI from pseudonymised, scrubbed log text (needs explain_token_file; warn only, never changes anything)",
    ),
    (
        "kora.explain_token_file",
        "absolute path, required with explain; a file holding only a Cloudflare API token for Workers AI, not readable by group or others",
    ),
    (
        "kora.explain_users",
        "list of names, default empty; the household's user names, which are always masked before any text is sent to Workers AI (every device name in FlynnOS is masked too)",
    ),
    (
        "kora.explain_model",
        "Workers AI model name such as @cf/google/gemma-4-26b-a4b-it, default @cf/google/gemma-4-26b-a4b-it; the hosted model that writes the explain line",
    ),
    (
        "kora.explain_allow_addresses",
        "list of IPs or CIDRs, default empty, at most 64; with explain on, the service unit may reach these addresses (IPAddressAllow) so it can call Workers AI; Cloudflare's published ranges and the resolver are the usual value; the unit changes at the next flynnosd install",
    ),
    (
        "kora.explain_calls_per_day",
        "integer 1 to 10000, default 50; most Workers AI calls Kora makes per UTC day (an incident is explained once, so this is also the most new incidents explained per day)",
    ),
    (
        "kora.explain_timeout_s",
        "integer 2 to 120, default 60; seconds one Workers AI call may take before it is given up (the incident is left as it is)",
    ),
];
