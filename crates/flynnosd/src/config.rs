//! The config file (TOML). Every key is optional; unknown keys are an error so
//! a typo is never silently ignored. A missing file means all defaults.
//!
//! ```toml
//! # data_dir = "/var/lib/flynnos"   # absolute; flag and env override it
//! # time_zone = "America/Phoenix"   # IANA name; how times are shown to people
//!
//! [log]
//! level = "info"                    # error | warn | info | debug
//! format = "json"                   # json | text
//!
//! [health]
//! enabled = true
//! listen = "127.0.0.1:7870"         # loopback only unless you know why not
//!
//! [store]
//! sync = "always"                   # always (fdatasync per batch) | manual
//! recovery = "truncate"             # torn tail at start: truncate (keeping a copy) | refuse
//! verify_on_start = true            # replay the whole hash chain at start
//!
//! [remote]                          # remote MCP with OAuth (docs/design/remote-mcp.md); absent = off
//! enabled = true
//! listen = "127.0.0.1:8790"         # loopback only
//! public_url = "https://mcp.example"
//! grant_max_days = 365              # absolute grant lifetime; 0 = none
//! profile = "full"                  # full | scoped (reads, comment, capture only)
//!
//! [[remote.client]]                 # one per client app
//! client_id = "https://…"           # the exact CIMD URL
//! name = "Claude"
//! agent = "claude"                  # grants write as remote-claude[.label]
//! redirect_uris = ["https://…"]     # exact; http on localhost/127.0.0.1 may vary the port
//! scopes = ["flynnos:read", "flynnos:write"]
//! preselect = ["flynnos:read"]      # default: scopes
//! enabled = true
//!
//! [portal]                          # the Portal's API listener (Stage 1); absent = off
//! listen = "127.0.0.1:8791"         # loopback only; the reverse proxy connects here
//! web_dir = "/srv/flynnos-portal/current"  # optional: the web build in use (its build.json)
//! hosts = ["portal.example"]        # Host names answered besides localhost (the proxy passes the public name)
//! code_folder = "/work/repo"        # optional: the folder a ticket's Claude Code link opens in
//! show = true                       # "Show me": Claude may put a look-only page on the open tab
//! extension_ids = []                # Chrome extension ids that may ask for a scoped token (F-064.5)
//! cert_dir = "/var/lib/caddy/.local/share/caddy/certificates"  # optional: Caddy's certificate store, for the days-left health check
//! cert_warn_days = 14               # warn when fewer days are left (default 14)
//!
//! [sextant]                         # orientation: sessions, the freshness gate, the signed card
//! gate = "warn"                     # off | warn | enforce (needs a restart)
//! stale_after_min = 240
//! stale_after_events = 200
//! drift_quiet = 20
//! peers_window_min = 30
//! retention_days = 90
//! archive = true                    # keep older day files in sextant/archive/; false deletes them
//! journal = true                    # note refusals and advice in journal/; one hash a day in the ledger
//! budget_default = 8000
//! goal = ""                         # owner text on the card, up to 200 characters
//! principals = ["desk-a", "desk-b", "code", "hook", "phone", "runner"]
//! exempt_agents = []
//! card_key = "sextant-card-key"     # the secret's NAME; the value is never in this file
//! periscope_state = "/var/lib/flynnos-periscope/state.json"  # absent = no `github` block in brief
//! portal_origin = "https://portal.example"  # the Portal's origin for the MCP cockpit's links; absent = no links
//! open_pr_cap = 0                   # 0 = off; N = refuse new build claims while more than N pull requests are open
//!
//! [records]                         # the record types (checkpoints, rules, imports)
//! quiet_min = 30                    # a session that wrote and went quiet this long gets a checkpoint
//! handoff_expire_h = 72             # an open handoff older than this shows as expired
//! import_agents = ["copy", "importer"]  # agents that may update imported legacy decisions
//! [records.rule_scopes]             # principal -> rule scopes (others get ["all"])
//! desk-a = ["all", "pm"]
//! code = ["all", "code"]
//!
//! [custody]                         # signed C2SP checkpoints of the chain (needs the card key)
//! origin = "flynnos/disc"           # the log's name on every checkpoint and its key
//! checkpoint_every = 1000           # records between checkpoints (and one a day regardless)
//!
//! [memory]                          # handing freed memory back (Linux with glibc)
//! trim = true                       # false: never trim
//! trim_every_s = 300                # 60..3600
//!
//! [devices]                         # which machines `device_copy` may put a text file on
//! inbox = []                        # SSH host key fingerprints; empty = off
//! ```

use crate::logging::{Format, Level};
use disc_store_file::{Recovery, SyncPolicy};
use flynnos_auth::{ClientConfig, ScopeSet};
use flynnos_platform::HomeZone;
use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub const DEFAULT_LISTEN: &str = "127.0.0.1:7870";
pub const DEFAULT_REMOTE_LISTEN: &str = "127.0.0.1:8790";

/// The default name of the card signing key in the secrets store.
pub const DEFAULT_CARD_KEY: &str = "sextant-card-key";
/// The longest `[sextant].goal`, in characters.
pub const MAX_GOAL_CHARS: usize = 200;
/// The most names in `[sextant].principals` or `exempt_agents`.
pub const MAX_PRINCIPALS: usize = 32;

/// `[sextant]`: orientation (sessions, the freshness gate, the signed card).
/// Every field has a default, so an absent section behaves exactly like the
/// defaults. The gate defaults to `warn`, never to `enforce`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sextant {
    pub gate: flynnos_sextant::gate::GateMode,
    /// A session whose last brief is older than this is stale (minutes).
    pub stale_after_min: u32,
    /// More than this many events by others since a session's cursor is stale.
    pub stale_after_events: u32,
    /// The drift count the footer stays quiet below.
    pub drift_quiet: u32,
    /// Another session is listed in the brief's `others` only if heard from within this many minutes.
    pub peers_window_min: u32,
    /// Day files older than this leave the live set (replayed at start).
    pub retention_days: u32,
    /// Keep those files in `sextant/archive/`; `false` deletes them.
    pub archive: bool,
    /// Write the journal of refusals and advice (`<data>/journal/`, kept and
    /// archived like the day files above) and hash each day of it and of the
    /// read log into the ledger.
    pub journal: bool,
    /// The token budget `brief` uses when it is not given one.
    pub budget_default: u32,
    /// Owner text on the card.
    pub goal: String,
    /// The known surface names; one not listed is served, but flagged.
    pub principals: Vec<String>,
    /// Agents the gate never refuses.
    pub exempt_agents: Vec<String>,
    /// The NAME of the card signing key in the secrets store.
    pub card_key: String,
    /// Stage 6: what the SSH key check does (`off`, `warn`, `enforce`).
    pub key_identity: flynnos_mcp::keyid::KeyMode,
    /// Stage 6: `[sextant.ssh_keys]`, agent name to the SHA256 fingerprint of
    /// its one SSH key (`ssh-keygen -lf key.pub`). Public, never a key.
    pub keys: Vec<(String, String)>,
    /// FT-191: `[sextant.ssh_expires]`, agent name to the `YYYY-MM-DD` a
    /// worker key stops being accepted (written into its `expiry-time`).
    pub key_expires: Vec<(String, String)>,
    /// PERISCOPE's saved `state.json` (absolute); `brief` shows its
    /// `github` block. `None`: no block.
    pub periscope_state: Option<PathBuf>,
    /// FT-477: the Portal's origin (`https://host`), which the MCP Apps
    /// cockpit links to. Owner config, so one client's environment cannot
    /// set the links every client of the shared hub sees. `None`: no links.
    pub portal_origin: Option<String>,
    /// FT-1130 (Bosun): refuse a new claim on a build ticket while more than
    /// this many pull requests are open in the repositories PERISCOPE watches.
    /// `0`: off (the default).
    pub open_pr_cap: u32,
}

impl Default for Sextant {
    fn default() -> Sextant {
        Sextant {
            gate: flynnos_sextant::gate::GateMode::Warn,
            stale_after_min: 240,
            stale_after_events: 200,
            drift_quiet: 20,
            peers_window_min: 30,
            retention_days: 90,
            archive: true,
            journal: true,
            budget_default: 8000,
            goal: String::new(),
            principals: ["desk-a", "desk-b", "code", "hook", "phone", "runner"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            exempt_agents: Vec::new(),
            card_key: DEFAULT_CARD_KEY.to_string(),
            key_identity: flynnos_mcp::keyid::KeyMode::Warn,
            keys: Vec::new(),
            key_expires: Vec::new(),
            periscope_state: None,
            portal_origin: None,
            open_pr_cap: 0,
        }
    }
}

impl Sextant {
    /// The `[sextant]` keys as the library reads them.
    pub fn library(&self) -> flynnos_sextant::SextantConfig {
        flynnos_sextant::SextantConfig {
            retention_days: self.retention_days,
            archive: self.archive,
        }
    }
}

/// The most scopes one principal may list in `[records.rule_scopes]`.
pub const MAX_SCOPES: usize = 8;

/// `[records]`: the record types of Stage 3. Every field has a default, so an
/// absent section behaves exactly like the defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Records {
    /// A session that wrote and has made no call for this long (minutes) gets
    /// one mechanical checkpoint.
    pub quiet_min: u32,
    /// An open handoff older than this (hours) is shown as expired.
    pub handoff_expire_h: u32,
    /// Principal -> the rule scopes it is served, in file order of the names.
    pub rule_scopes: Vec<(String, Vec<String>)>,
    /// Agents that may update imported legacy decisions (the importer's name).
    pub import_agents: Vec<String>,
}

impl Default for Records {
    fn default() -> Records {
        let scopes = |l: &[&str]| l.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        Records {
            quiet_min: 30,
            handoff_expire_h: 72,
            rule_scopes: vec![
                ("desk-a".into(), scopes(&["all", "pm"])),
                ("desk-b".into(), scopes(&["all", "pm"])),
                ("phone".into(), scopes(&["all", "pm"])),
                ("remote-claude".into(), scopes(&["all", "pm"])),
                ("code".into(), scopes(&["all", "code"])),
                ("hook".into(), scopes(&["all", "code"])),
                ("runner".into(), scopes(&["all", "code"])),
            ],
            import_agents: vec!["copy".into(), "importer".into()],
        }
    }
}

impl Records {
    /// The quiet time as milliseconds.
    pub fn quiet_ms(&self) -> i64 {
        i64::from(self.quiet_min) * 60_000
    }
}

/// `[custody]`: the signed checkpoints (FT-201). Every field has a default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Custody {
    /// The checkpoint origin, also the signed-note key name.
    pub origin: String,
    /// Records between two checkpoints (one a day is written regardless).
    pub checkpoint_every: u32,
}

impl Default for Custody {
    fn default() -> Custody {
        Custody {
            origin: crate::custody::DEFAULT_ORIGIN.to_string(),
            checkpoint_every: crate::custody::DEFAULT_EVERY,
        }
    }
}

/// `[remote]`: the remote MCP endpoints (off unless the section is present
/// and `enabled`). Checked as a whole when parsed: a bad client, a
/// non-loopback listen address or a bad public URL refuses the config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub enabled: bool,
    pub listen: SocketAddr,
    pub public_url: String,
    pub grant_max_days: u32,
    /// What tools the remote door offers (`remote.profile`, FT-138).
    pub profile: RemoteProfile,
    pub clients: Vec<ClientConfig>,
}

/// `remote.profile`: the tool set behind the remote door.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RemoteProfile {
    /// Every tool the grant's scopes allow (the behaviour before the key
    /// existed, and the default).
    #[default]
    Full,
    /// Reads, `comment` and `apply` with capture ops only; the rest is on
    /// the SSH door.
    Scoped,
}

impl Remote {
    /// The authorization engine for this config.
    pub fn engine(&self) -> Result<flynnos_auth::Engine, String> {
        flynnos_auth::Engine::new(self.clients.clone(), &self.public_url, self.grant_max_days)
    }
}

/// `[portal]`: the Portal's API listener (`flynnos-portal-api`), off unless
/// the section is present. Loopback only, checked when parsed (RL-57).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Portal {
    pub listen: SocketAddr,
    /// The web build in use (the updater's `current` link): its `build.json`
    /// names the build id `GET /api/v1/build` reports.
    pub web_dir: Option<PathBuf>,
    /// The public host names the listener answers to besides the loopback
    /// names (lowercase, no port). Any other `Host` header is refused (421).
    pub hosts: Vec<String>,
    /// The folder a ticket's "open in Claude Code" link starts the session in
    /// (FT-196). Absent: the item answer carries no `code_link`.
    pub code_folder: Option<String>,
    /// "Show me" (FT-283): whether show requests in `<data>/show/requests.jsonl`
    /// go out to the open Portal tabs. Default on; `false` reads nothing.
    pub show: bool,
    /// The browser extension ids that may connect (F-064.5): each may open
    /// the authorize page and get a short-lived scoped token after a
    /// passkey tap. Empty: no extension can connect.
    pub extension_ids: Vec<String>,
    /// Caddy's `certificates` storage folder. Set: `/health` reports the
    /// Portal certificate's days left (reads only the public `.crt` files).
    pub cert_dir: Option<PathBuf>,
    /// Warn when fewer days than this are left.
    pub cert_warn_days: u32,
}

pub use crate::gem::KEYS;

/// The commented template written by `flynnosd install` when no config exists.
pub const TEMPLATE: &str = "\
# FlynnOS service config. Every key is optional; these are the defaults.

# Absolute path of the data dir (the thing you copy to move machines).
# The --data-dir flag and FLYNNOS_DATA_DIR override this.
# data_dir = \"/var/lib/flynnos\"

# IANA name of the home time zone: how dates and times are shown to people
# (status, human-readable logs). Stored times stay UTC, so changing this never
# rewrites history. America/Phoenix is UTC-7 all year (no daylight saving).
time_zone = \"America/Phoenix\"

[log]
level = \"info\"      # error | warn | info | debug
format = \"json\"     # json | text

[health]
enabled = true
listen = \"127.0.0.1:7870\"

[store]
sync = \"always\"            # always | manual
recovery = \"truncate\"      # truncate | refuse (what to do with a torn last write at start)
verify_on_start = true     # replay the whole hash chain at start

# Remote MCP with OAuth (off while this section is absent). See
# docs/design/remote-mcp.md; set the PIN first with `flynnosd grants set-pin`.
# [remote]
# listen = \"127.0.0.1:8790\"          # loopback only; the tunnel connects here
# public_url = \"https://mcp.example\"
# grant_max_days = 365
# profile = \"full\"                    # full | scoped: scoped offers reads, comment and capture only
#
# [up]                               # the Up checker (docs/design/plugins.md)
# interval_s = 30                    # 30..60
#
# [[target]]                         # examples ship switched off: arcade, ha-yellow,
# id = \"ha-yellow\"                 #   macbook-a, macbook-b, nuc, solar-pi, pikvm
# enabled = true                     # same id as an example: this replaces it
#
# Orientation: sessions, the freshness gate and the signed card (defaults shown;
# the card key is made once with `flynnosd sextant keygen`). A gate change needs
# a restart. The gate is `warn` unless the owner turns it to `enforce`.
# [sextant]
# gate = \"warn\"                     # off | warn | enforce
# stale_after_min = 240
# stale_after_events = 200
# drift_quiet = 20
# peers_window_min = 30
# retention_days = 90               # day files replayed at start
# archive = true                    # keep older ones in sextant/archive/; false deletes them
# journal = true                    # refusals and advice, shape only, in journal/
# budget_default = 8000
# goal = \"\"                         # owner text on the card, up to 200 characters
# principals = [\"desk-a\", \"desk-b\", \"code\", \"hook\", \"phone\", \"runner\"]
# exempt_agents = []
# card_key = \"sextant-card-key\"     # the secret's NAME, never the key
# ssh_identity = \"warn\"           # off | warn | enforce: the SSH key check
# periscope_state = \"/var/lib/flynnos-periscope/state.json\"  # GitHub in brief; absent = off
# portal_origin = \"https://portal.example\"  # the MCP cockpit's Portal links; absent = none
# open_pr_cap = 0                   # 0 = off; N = no new build claims while more than N PRs are open
# [sextant.ssh_keys]                 # agent = fingerprint (ssh-keygen -lf key.pub)
# code = \"SHA256:...\"
# [sextant.ssh_expires]              # agent = YYYY-MM-DD a worker key stops working
# runner = \"2027-01-31\"
#
# The Portal's API listener (off while this section is absent). Loopback only:
# the reverse proxy (deploy/caddy) is the only door. Until sign-in lands every
# route but health and build answers 401.
# [portal]
# listen = \"127.0.0.1:8791\"
# web_dir = \"/srv/flynnos-portal/current\"   # optional: names the web build in use
# hosts = [\"portal.example\"]               # Host names answered besides localhost
# code_folder = \"/work/repo\"               # optional: where a ticket's Claude Code link opens
# show = true                              # \"Show me\": Claude may put a look-only page on the open tab
# extension_ids = []                        # Chrome extension ids that may connect (F-064.5)
# cert_dir = \"/var/lib/caddy/.local/share/caddy/certificates\"  # optional: days-left check
# cert_warn_days = 14                       # warn under this many days left
#
# Records: the mechanical checkpoint and who may update imported decisions
# (defaults shown). A session that wrote and was quiet this long gets one.
# [records]
# quiet_min = 30
# handoff_expire_h = 72
# import_agents = [\"copy\", \"importer\"]
# [records.rule_scopes]               # principal -> scopes; others get [\"all\"]
# desk-a = [\"all\", \"pm\"]
#
# Custody: signed C2SP checkpoints of the chain under <data dir>/checkpoints,
# signed with the card key (defaults shown). One every checkpoint_every
# records and one a day regardless; `flynnosd verify` checks them all.
# [custody]
# origin = \"flynnos/disc\"            # the log's name; changing it starts a new key name
# checkpoint_every = 1000
#
# [[remote.client]]
# client_id = \"https://...\"          # the app's exact client id URL
# name = \"Claude\"
# agent = \"claude\"                   # grants write as remote-claude[-label]
# redirect_uris = [\"https://...\"]
# scopes = [\"flynnos:read\", \"flynnos:write\"]

# Publish FlynnOS status to Home Assistant over MQTT (off while enabled is
# false). Read-only: it publishes and subscribes to nothing. The password is
# never written here: password_file names a file that holds it, owned
# by the service user (flynnos) and mode 0600.
# [ha_export]
# enabled = false
# host = \"mqtt.example\"             # the broker (plain MQTT, LAN only)
# port = 1883
# username = \"flynnos\"
# password_file = \"/etc/flynnos/mqtt-password\"   # chown flynnos, chmod 600
# topic_prefix = \"flynnos/arcade\"
# discovery_prefix = \"homeassistant\"
# portal_url = \"https://portal.example.test/\"   # optional: the device page links here
# install_unit = \"flynnos-update.service\"   # optional: turns on HA's Install button (the one inbound command)
# latest_file = \"/usr/local/share/flynnos/arcade-latest\"   # default with install_unit: the newest signed build

# Publish live CI to Home Assistant over MQTT: per watched repository the queue
# depth, the running jobs (name and runner label), and each workflow's colour
# on main, from PERISCOPE's saved state (off while enabled is false). Only
# measured values, retained, with an availability topic that goes offline when
# the data is stale. Read-only. The password is never written here:
# password_file names a file that holds it, owned by the service user
# (flynnos) and mode 0600.
# [ci_mqtt]
# enabled = false
# host = \"mqtt.example\"             # the broker (plain MQTT, LAN only)
# port = 1883
# username = \"flynnos-ci\"
# password_file = \"/etc/flynnos/mqtt-ci-password\"   # chown flynnos, chmod 600
# topic_prefix = \"flynnos/ci\"
# discovery_prefix = \"homeassistant\"
# interval_s = 60                   # 15..=3600
# stale_after_s = 600               # 60..=86400
# state_file = \"/var/lib/flynnos-periscope/state.json\"  # default: [sextant].periscope_state

# Notifications (F-063.5). The iPhone is told through Home Assistant's
# Companion app: FlynnOS fires its HA alert event and one HA automation calls
# this notify service. The service name is whatever Home Assistant calls the
# phone (notify.mobile_app_<device name>); leave it unset and the HA path is
# off. Generic text only: a count, never a name.
# [notify]
# ha_service = \"notify.mobile_app_example_phone\"
# ha_event_entity = \"event.arcade_flynnos_alert\"

# The Portal's Home tiles read these Home Assistant entities, and only these
# (off while enabled is false; nothing shows until entities are listed).
# Read-only: one WebSocket, subscribe only. The token is never written here:
# token_file names a file that holds a long-lived token of a non-admin Home
# Assistant user, owned by the service user (flynnos) and mode 0600. The port
# has no default (the Yellow serves on 80).
# [ha_read]
# enabled = false
# host = \"ha.example\"
# port = 80
# token_file = \"/etc/flynnos/ha-read-token\"   # chown flynnos, chmod 600
#
# [[ha_read.tile]]
# id = \"power\"
# label = \"Power\"
# entities = [\"sensor.battery_percent\", { id = \"sensor.solar_power\", label = \"Solar\" }]
#
# A run-time counter can become maintenance meter readings (\"hours nobody
# typed\"): at most one reading per every_min, only a rise of at least step,
# never a stale, unknown or lower value (a reset is for a person to record).
# The asset and its meter must already exist. The entity joins the allowlist.
# [[ha_read.meter]]
# entity = \"sensor.example_runtime\"
# asset = \"AS-1\"
# meter = \"runtime\"
# unit = \"h\"              # optional; must match the meter's unit
# step = 1                  # smallest rise worth recording
# every_min = 60            # 15 or more
# scale = 1                 # Home Assistant's value times this is the meter's unit

# Freed memory is handed back to the system now and then (Linux with glibc;
# defaults shown). A change needs a restart.
# [memory]
# trim = true
# trim_every_s = 300                # 60..3600

# The machines that may receive a text file (`device_copy` with `text`), by
# the SHA256 fingerprint of their SSH host key; empty or missing means off.
# `# a note` may follow inside the quotes. A change needs a restart.
# [devices]
# inbox = [\"SHA256:0000000000000000000000000000000000000000000 # example pi\"]

# Home Assistant's device, area and floor registries, read once in a while:
# each device with no asset yet is suggested as an unconfirmed asset (Flynn
# confirms by swipe), and floors and areas are imported as places once. Read
# only. The registry lists need an administrator's token in Home Assistant, so
# token_file is its own file (owner flynnos, mode 0600), not the tiles' one.
# [ha_registry]
# enabled = false
# host = \"ha.example\"
# port = 80
# token_file = \"/etc/flynnos/ha-registry-token\"
# places = true
# every_min = 360

# Kora (FT-793): Tentacles post signed batches to /kora/v1/ingest (Caddy
# proxies that one path here); a new Tentacle key waits until
# `sudo flynnosd owner kora accept <device> <fingerprint>`. Warn mode only:
# Kora records what it would have done and never acts. The lab pull scores
# Proving Ground bundles; only the token file's path is written here.
# [kora]
# enabled = false
# listen = \"127.0.0.1:7841\"
# retention_days = 30
# heartbeat_misses = 3
# sleepy_devices = [\"DV-7\"]
# off_on_purpose = [\"DV-5\"]
# accepted_settings = { DV-9 = [\"firewall\", \"filevault\"] }
# alert_cooldown_min = 120
# maps_dir = \"/etc/flynnos/kora-maps\"
# lab_repo = \"owner/kora-proving-ground\"
# lab_token_file = \"/etc/flynnos/secrets/kora-lab-token\"
# explain = false
# explain_token_file = \"/etc/flynnos/secrets/cloudflare-workers-ai\"
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub data_dir: Option<PathBuf>,
    /// The home zone (F-013). Default `America/Phoenix`.
    pub time_zone: HomeZone,
    pub log_level: Level,
    pub log_format: Format,
    pub health_enabled: bool,
    pub health_listen: SocketAddr,
    pub sync: SyncPolicy,
    pub recovery: Recovery,
    pub verify_on_start: bool,
    pub remote: Option<Remote>,
    /// `[portal]`: the Portal API listener. Off when absent.
    pub portal: Option<Portal>,
    /// `[[device]]`: the devices the hub serves (docs/design/devices.md).
    pub devices: Vec<flynnos_devices::DeviceConfig>,
    /// `[up]`: how often targets are checked (docs/design/plugins.md).
    pub up: flynnos_devices::health::UpConfig,
    /// `[[target]]` over the built-in (switched off) examples: what "Up" checks.
    pub targets: Vec<flynnos_devices::health::TargetConfig>,
    /// `[ssh]`: where keys may be used from and what the unit may reach.
    pub ssh: SshSettings,
    /// Keys this file still sets that no longer do anything
    /// ([`RETIRED_SSH_KEYS`]): the service warns about them once at start.
    pub retired_keys: Vec<String>,
    /// `[ha_export]`: the Home Assistant status publisher. Off by default.
    pub ha_export: flynnos_ha_export::HaExport,
    /// `[ci_mqtt]`: live CI (from PERISCOPE) to Home Assistant over MQTT.
    /// Off by default.
    pub ci_mqtt: flynnos_ha_export::CiMqtt,
    /// `[ha_read]`: the Home Assistant read path for the Portal tiles. Off
    /// by default, and nothing shows until entities are allowlisted.
    pub ha_read: flynnos_ha_read::HaRead,
    /// `[notify]`: where the iPhone's notifications go (the HA notify service).
    pub notify: flynnos_notify::Config,
    /// `[ha_registry]`: Home Assistant's device, area and floor registries
    /// read for asset suggestions and the places import. Off by default.
    pub ha_registry: flynnos_ha_read::HaRegistry,
    /// `[kora]`: Kora, the device-watch brain (FT-793). Off by default.
    pub kora: kora::KoraConfig,
    /// `[sextant]`: orientation (docs/design: sessions, gate, signed card).
    pub sextant: Sextant,
    /// `[records]`: checkpoints, rule scopes, who may update imports.
    pub records: Records,
    /// `[custody]`: the signed C2SP checkpoints.
    pub custody: Custody,
    /// `[memory]`: the periodic trim.
    pub memory: Memory,
    /// `[devices] inbox`: who may receive a text file (FT-2027).
    pub inbox: flynnos_devices::inbox::Allowed,
}

/// `[memory]`: the periodic `malloc_trim` (FT-1913). Every field has a default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Memory {
    /// Hand freed memory back now and then.
    pub trim: bool,
    /// Seconds between two trims.
    pub trim_every_s: u32,
}

impl Default for Memory {
    fn default() -> Memory {
        Memory {
            trim: true,
            trim_every_s: 300,
        }
    }
}

/// `[ssh]` keys of the removed certificate path (FT-1723). A file that still
/// sets them is read, whatever their value, so an old file never stops the
/// service.
pub const RETIRED_SSH_KEYS: &[&str] = &[
    "source_address",
    "known_hosts",
    "run_dir",
    "ops_command",
    "logs_command",
];

/// `[ssh]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshSettings {
    /// Extra addresses or CIDRs the service may reach (`IPAddressAllow=`),
    /// for devices named by host name. IP-literal hosts are added by
    /// themselves.
    pub allow_addresses: Vec<String>,
    /// FT-191: where an SSH key may be used from: addresses, CIDR blocks or
    /// host-name patterns. Every FlynnOS-managed `authorized_keys` line
    /// should carry a `from=` inside this list (`flynnos bridge doctor`).
    pub allowed_from: Vec<String>,
    /// FT-2016: how many commands are sent to one device at once.
    pub device_at_once: Option<u8>,
}

impl SshSettings {
    /// `device_at_once`, or its default.
    pub fn at_once(&self) -> usize {
        self.device_at_once
            .map_or(flynnos_devices::line::AT_ONCE_DEFAULT, usize::from)
    }
}

impl Default for Config {
    fn default() -> Config {
        Config {
            data_dir: None,
            time_zone: HomeZone::default(),
            log_level: Level::Info,
            log_format: Format::Json,
            health_enabled: true,
            health_listen: DEFAULT_LISTEN.parse().expect("valid default address"),
            sync: SyncPolicy::Always,
            recovery: Recovery::TruncateTornTail,
            verify_on_start: true,
            remote: None,
            portal: None,
            devices: Vec::new(),
            up: flynnos_devices::health::UpConfig::default(),
            targets: flynnos_devices::health::seed_targets(),
            ssh: SshSettings::default(),
            retired_keys: Vec::new(),
            ha_export: flynnos_ha_export::HaExport::default(),
            ci_mqtt: flynnos_ha_export::CiMqtt::default(),
            ha_read: flynnos_ha_read::HaRead::default(),
            notify: flynnos_notify::Config::default(),
            ha_registry: flynnos_ha_read::HaRegistry::default(),
            kora: kora::KoraConfig::default(),
            sextant: Sextant::default(),
            records: Records::default(),
            custody: Custody::default(),
            memory: Memory::default(),
            inbox: Default::default(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    Io(String),
    Syntax(String),
    Unknown(String),
    Invalid { key: String, want: String },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "cannot read the config file: {e}"),
            ConfigError::Syntax(e) => write!(f, "config file is not valid TOML: {e}"),
            ConfigError::Unknown(k) => write!(f, "unknown config key `{k}`"),
            ConfigError::Invalid { key, want } => write!(f, "config key `{key}` must be {want}"),
        }
    }
}

impl std::error::Error for ConfigError {}

fn invalid(key: &str, want: &str) -> ConfigError {
    ConfigError::Invalid {
        key: key.into(),
        want: want.into(),
    }
}

/// Take the table `name` out of `t` (or an empty one), rejecting a non-table.
fn section(t: &mut toml::Table, name: &str) -> Result<toml::Table, ConfigError> {
    match t.remove(name) {
        None => Ok(toml::Table::new()),
        Some(toml::Value::Table(s)) => Ok(s),
        Some(_) => Err(invalid(name, "a table")),
    }
}

fn no_leftovers(t: &toml::Table, prefix: &str) -> Result<(), ConfigError> {
    match t.keys().next() {
        None => Ok(()),
        Some(k) => Err(ConfigError::Unknown(format!("{prefix}{k}"))),
    }
}

fn string(t: &mut toml::Table, key: &str, full: &str) -> Result<Option<String>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(invalid(full, "a string")),
    }
}

fn strings(t: &mut toml::Table, key: &str, full: &str) -> Result<Option<Vec<String>>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::Array(a)) => a
            .into_iter()
            .map(|v| match v {
                toml::Value::String(s) => Ok(s),
                _ => Err(invalid(full, "a list of strings")),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(invalid(full, "a list of strings")),
    }
}

fn scopes(t: &mut toml::Table, key: &str, full: &str) -> Result<Option<ScopeSet>, ConfigError> {
    match strings(t, key, full)? {
        None => Ok(None),
        Some(v) => ScopeSet::from_iter_checked(v.iter().map(String::as_str))
            .map(Some)
            .map_err(|e| invalid(full, &format!("known scopes ({e})"))),
    }
}

fn client(mut t: toml::Table, i: usize) -> Result<ClientConfig, ConfigError> {
    let p = format!("remote.client[{i}].");
    let need = |v: Option<String>, k: &str| v.ok_or_else(|| invalid(&format!("{p}{k}"), "set"));
    let client_id = need(
        string(&mut t, "client_id", &format!("{p}client_id"))?,
        "client_id",
    )?;
    let name = need(string(&mut t, "name", &format!("{p}name"))?, "name")?;
    let agent = need(string(&mut t, "agent", &format!("{p}agent"))?, "agent")?;
    let redirect_uris = strings(&mut t, "redirect_uris", &format!("{p}redirect_uris"))?
        .ok_or_else(|| invalid(&format!("{p}redirect_uris"), "set"))?;
    let max = scopes(&mut t, "scopes", &format!("{p}scopes"))?
        .ok_or_else(|| invalid(&format!("{p}scopes"), "set"))?;
    let preselect =
        scopes(&mut t, "preselect", &format!("{p}preselect"))?.unwrap_or_else(|| max.clone());
    let enabled = boolean(&mut t, "enabled", &format!("{p}enabled"))?.unwrap_or(true);
    no_leftovers(&t, &p)?;
    Ok(ClientConfig {
        client_id,
        name,
        agent,
        redirect_uris,
        scopes: max,
        preselect,
        enabled,
    })
}

fn portal(mut t: toml::Table) -> Result<Portal, ConfigError> {
    let listen: SocketAddr = string(&mut t, "listen", "portal.listen")?
        .ok_or_else(|| invalid("portal.listen", "set, like 127.0.0.1:8791"))?
        .parse()
        .map_err(|_| invalid("portal.listen", "an address like 127.0.0.1:8791"))?;
    if !listen.ip().is_loopback() {
        return Err(invalid(
            "portal.listen",
            "a loopback address (no listener beyond loopback without sign-in, RL-57)",
        ));
    }
    let web_dir = match string(&mut t, "web_dir", "portal.web_dir")? {
        None => None,
        Some(d) => {
            let p = PathBuf::from(d);
            if !p.is_absolute() {
                return Err(invalid("portal.web_dir", "an absolute path"));
            }
            Some(p)
        }
    };
    let hosts = strings(&mut t, "hosts", "portal.hosts")?.unwrap_or_default();
    let want =
        "a list of up to 8 host names (letters, digits, dots, dashes; no port, scheme or path)";
    if hosts.len() > 8
        || !hosts.iter().all(|h| {
            !h.is_empty()
                && h.len() <= 253
                && !h.starts_with(['.', '-'])
                && !h.ends_with(['.', '-'])
                && h.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
    {
        return Err(invalid("portal.hosts", want));
    }
    let hosts = hosts.into_iter().map(|h| h.to_ascii_lowercase()).collect();
    let code_folder = string(&mut t, "code_folder", "portal.code_folder")?;
    if let Some(f) = &code_folder
        && flynnos_items::code_link::code_link("FT-1", None, f).is_none()
    {
        return Err(invalid(
            "portal.code_folder",
            "an absolute folder path (no `..`, no hidden characters)",
        ));
    }
    let show = boolean(&mut t, "show", "portal.show")?.unwrap_or(true);
    let extension_ids =
        strings(&mut t, "extension_ids", "portal.extension_ids")?.unwrap_or_default();
    if extension_ids.len() > flynnos_auth::portal_session::ext::MAX_EXTENSIONS
        || !extension_ids
            .iter()
            .all(|id| flynnos_auth::portal_session::ext::extension_id_ok(id))
    {
        return Err(invalid(
            "portal.extension_ids",
            "a list of up to 4 Chrome extension ids (32 letters a to p each)",
        ));
    }
    let cert_dir = match string(&mut t, "cert_dir", "portal.cert_dir")? {
        None => None,
        Some(d) => {
            let p = PathBuf::from(d);
            if !p.is_absolute() {
                return Err(invalid("portal.cert_dir", "an absolute path"));
            }
            Some(p)
        }
    };
    let cert_warn_days = match int(&mut t, "cert_warn_days", "portal.cert_warn_days")? {
        None => 14,
        Some(n) if (1..=60).contains(&n) => n as u32,
        Some(_) => {
            return Err(invalid(
                "portal.cert_warn_days",
                "a whole number from 1 to 60",
            ));
        }
    };
    no_leftovers(&t, "portal.")?;
    Ok(Portal {
        listen,
        web_dir,
        hosts,
        code_folder,
        show,
        extension_ids,
        cert_dir,
        cert_warn_days,
    })
}

fn remote(mut t: toml::Table) -> Result<Remote, ConfigError> {
    let enabled = boolean(&mut t, "enabled", "remote.enabled")?.unwrap_or(true);
    let listen: SocketAddr = string(&mut t, "listen", "remote.listen")?
        .unwrap_or_else(|| DEFAULT_REMOTE_LISTEN.into())
        .parse()
        .map_err(|_| invalid("remote.listen", "an address like 127.0.0.1:8790"))?;
    if !listen.ip().is_loopback() {
        return Err(invalid(
            "remote.listen",
            "a loopback address (the tunnel connects to it)",
        ));
    }
    let public_url = string(&mut t, "public_url", "remote.public_url")?
        .ok_or_else(|| invalid("remote.public_url", "set, like https://mcp.example"))?;
    let grant_max_days = match t.remove("grant_max_days") {
        None => flynnos_auth::DEFAULT_GRANT_MAX_DAYS,
        Some(toml::Value::Integer(n)) if (0..=3650).contains(&n) => n as u32,
        Some(_) => {
            return Err(invalid(
                "remote.grant_max_days",
                "a whole number of days from 0 to 3650",
            ));
        }
    };
    let profile = match string(&mut t, "profile", "remote.profile")?.as_deref() {
        None | Some("full") => RemoteProfile::Full,
        Some("scoped") => RemoteProfile::Scoped,
        Some(_) => return Err(invalid("remote.profile", "full or scoped")),
    };
    let clients = match t.remove("client") {
        None => vec![],
        Some(toml::Value::Array(a)) => a
            .into_iter()
            .enumerate()
            .map(|(i, v)| match v {
                toml::Value::Table(c) => client(c, i),
                _ => Err(invalid("remote.client", "[[remote.client]] tables")),
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err(invalid("remote.client", "[[remote.client]] tables")),
    };
    no_leftovers(&t, "remote.")?;
    let r = Remote {
        enabled,
        listen,
        public_url,
        grant_max_days,
        profile,
        clients,
    };
    r.engine()
        .map_err(|e| invalid("remote", &format!("valid ({e})")))?;
    Ok(r)
}

/// A whole number in `lo..=hi` under `key`, or `default` when absent.
fn ranged(
    t: &mut toml::Table,
    key: &str,
    full: &str,
    lo: u32,
    hi: u32,
    default: u32,
) -> Result<u32, ConfigError> {
    match t.remove(key) {
        None => Ok(default),
        Some(toml::Value::Integer(n)) if (i64::from(lo)..=i64::from(hi)).contains(&n) => {
            Ok(n as u32)
        }
        Some(_) => Err(invalid(full, &format!("a whole number from {lo} to {hi}"))),
    }
}

fn inbox(mut t: toml::Table) -> Result<flynnos_devices::inbox::Allowed, ConfigError> {
    let list = strings(&mut t, "inbox", "devices.inbox")?.unwrap_or_default();
    no_leftovers(&t, "devices.")?;
    Ok(flynnos_devices::inbox::allowed(&list))
}

fn memory(mut t: toml::Table) -> Result<Memory, ConfigError> {
    let mut c = Memory::default();
    if let Some(b) = boolean(&mut t, "trim", "memory.trim")? {
        c.trim = b;
    }
    c.trim_every_s = ranged(
        &mut t,
        "trim_every_s",
        "memory.trim_every_s",
        60,
        3600,
        c.trim_every_s,
    )?;
    no_leftovers(&t, "memory.")?;
    Ok(c)
}

/// A list of surface names: each a local agent name, no repeats, few.
fn name_list(
    t: &mut toml::Table,
    key: &str,
    full: &str,
) -> Result<Option<Vec<String>>, ConfigError> {
    let Some(list) = strings(t, key, full)? else {
        return Ok(None);
    };
    let want = "a list of agent names (letters, digits, . _ -; up to 48 each; not remote- or human names; no repeats)";
    if list.len() > MAX_PRINCIPALS
        || !list.iter().all(|n| flynnos_mcp::cli::ok_local_agent(n))
        || list.iter().enumerate().any(|(i, n)| list[..i].contains(n))
    {
        return Err(invalid(full, want));
    }
    Ok(Some(list))
}

/// `[sextant.ssh_keys]`: `agent = "SHA256:…"`, one key per agent, no key twice.
fn key_table(v: toml::Value) -> Result<Vec<(String, String)>, ConfigError> {
    let want =
        "a table of agent = \"SHA256:…\" (ssh-keygen -lf key.pub), one key per agent, no key twice";
    let toml::Value::Table(t) = v else {
        return Err(invalid("sextant.ssh_keys", want));
    };
    if t.len() > MAX_PRINCIPALS {
        return Err(invalid("sextant.ssh_keys", want));
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for (agent, fp) in t {
        let at = format!("sextant.ssh_keys.{agent}");
        let ok_agent =
            flynnos_mcp::cli::ok_local_agent(&agent) || agent == flynnos_mcp::cli::HUMAN_NAME;
        let Some(fp) = fp.as_str().filter(|f| flynnos_mcp::keyid::valid_fp(f)) else {
            return Err(invalid(&at, want));
        };
        if !ok_agent || out.iter().any(|(_, f)| f == fp) {
            return Err(invalid(&at, want));
        }
        out.push((agent, fp.to_string()));
    }
    Ok(out)
}

/// `[sextant.ssh_expires]`: `agent = "YYYY-MM-DD"`, only for an agent that
/// has a key in `[sextant.ssh_keys]`.
fn expires_table(
    v: toml::Value,
    keys: &[(String, String)],
) -> Result<Vec<(String, String)>, ConfigError> {
    let want = "a table of agent = \"YYYY-MM-DD\" for agents listed in sextant.ssh_keys";
    let toml::Value::Table(t) = v else {
        return Err(invalid("sextant.ssh_expires", want));
    };
    let mut out = Vec::new();
    for (agent, d) in t {
        let at = format!("sextant.ssh_expires.{agent}");
        let date = d
            .as_str()
            .filter(|d| crate::sshpolicy::parse_date(d).is_some())
            .ok_or_else(|| invalid(&at, want))?;
        if !keys.iter().any(|(a, _)| *a == agent) {
            return Err(invalid(&at, want));
        }
        out.push((agent, date.to_string()));
    }
    Ok(out)
}

fn sextant(mut t: toml::Table) -> Result<Sextant, ConfigError> {
    let mut c = Sextant::default();
    if let Some(s) = string(&mut t, "gate", "sextant.gate")? {
        c.gate = flynnos_sextant::gate::GateMode::parse(&s)
            .ok_or_else(|| invalid("sextant.gate", "off, warn or enforce"))?;
    }
    c.stale_after_min = ranged(
        &mut t,
        "stale_after_min",
        "sextant.stale_after_min",
        1,
        10_080,
        c.stale_after_min,
    )?;
    c.stale_after_events = ranged(
        &mut t,
        "stale_after_events",
        "sextant.stale_after_events",
        1,
        1_000_000,
        c.stale_after_events,
    )?;
    c.drift_quiet = ranged(
        &mut t,
        "drift_quiet",
        "sextant.drift_quiet",
        1,
        1_000_000,
        c.drift_quiet,
    )?;
    c.peers_window_min = ranged(
        &mut t,
        "peers_window_min",
        "sextant.peers_window_min",
        1,
        30,
        c.peers_window_min,
    )?;
    c.retention_days = ranged(
        &mut t,
        "retention_days",
        "sextant.retention_days",
        1,
        3650,
        c.retention_days,
    )?;
    if let Some(b) = boolean(&mut t, "archive", "sextant.archive")? {
        c.archive = b;
    }
    if let Some(b) = boolean(&mut t, "journal", "sextant.journal")? {
        c.journal = b;
    }
    c.budget_default = ranged(
        &mut t,
        "budget_default",
        "sextant.budget_default",
        400,
        100_000,
        c.budget_default,
    )?;
    if let Some(g) = string(&mut t, "goal", "sextant.goal")? {
        if g.chars().count() > MAX_GOAL_CHARS || g.chars().any(char::is_control) {
            return Err(invalid(
                "sextant.goal",
                "one line of text, up to 200 characters",
            ));
        }
        c.goal = g;
    }
    if let Some(p) = name_list(&mut t, "principals", "sextant.principals")? {
        c.principals = p;
    }
    if let Some(e) = name_list(&mut t, "exempt_agents", "sextant.exempt_agents")? {
        c.exempt_agents = e;
    }
    if let Some(k) = string(&mut t, "card_key", "sextant.card_key")? {
        if !flynnos_devices::config::valid_credential_name(&k) {
            return Err(invalid(
                "sextant.card_key",
                "a secret name (letters, digits, . _ -), never the key itself",
            ));
        }
        c.card_key = k;
    }
    if let Some(m) = string(&mut t, "ssh_identity", "sextant.ssh_identity")? {
        c.key_identity = flynnos_mcp::keyid::KeyMode::parse(&m)
            .ok_or_else(|| invalid("sextant.ssh_identity", "off, warn or enforce"))?;
    }
    if let Some(v) = t.remove("ssh_keys") {
        c.keys = key_table(v)?;
    }
    if let Some(v) = t.remove("ssh_expires") {
        c.key_expires = expires_table(v, &c.keys)?;
    }
    if let Some(p) = string(&mut t, "periscope_state", "sextant.periscope_state")? {
        let p = PathBuf::from(p);
        if !p.is_absolute() || p.as_os_str().len() > 1024 {
            return Err(invalid(
                "sextant.periscope_state",
                "an absolute path to PERISCOPE's state.json",
            ));
        }
        c.periscope_state = Some(p);
    }
    if let Some(o) = string(&mut t, "portal_origin", "sextant.portal_origin")? {
        let o = o.trim().trim_end_matches('/').to_owned();
        if !flynnos_mcp::apps::valid_origin(&o) {
            return Err(invalid(
                "sextant.portal_origin",
                "an origin like https://portal.example (https, or http on loopback; no path)",
            ));
        }
        c.portal_origin = Some(o);
    }
    c.open_pr_cap = ranged(
        &mut t,
        "open_pr_cap",
        "sextant.open_pr_cap",
        0,
        1000,
        c.open_pr_cap,
    )?;
    no_leftovers(&t, "sextant.")?;
    Ok(c)
}

/// A rule scope: `all`, `code`, `pm`, or a project id (`PJ-12`).
fn ok_scope(s: &str) -> bool {
    matches!(s, "all" | "code" | "pm")
        || s.strip_prefix("PJ-")
            .is_some_and(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn records(mut t: toml::Table) -> Result<Records, ConfigError> {
    let mut c = Records::default();
    c.quiet_min = ranged(
        &mut t,
        "quiet_min",
        "records.quiet_min",
        1,
        10_080,
        c.quiet_min,
    )?;
    c.handoff_expire_h = ranged(
        &mut t,
        "handoff_expire_h",
        "records.handoff_expire_h",
        1,
        8760,
        c.handoff_expire_h,
    )?;
    if let Some(a) = name_list(&mut t, "import_agents", "records.import_agents")? {
        c.import_agents = a;
    }
    if t.contains_key("rule_scopes") {
        let rs = section(&mut t, "rule_scopes")?;
        if rs.len() > MAX_PRINCIPALS {
            return Err(invalid("records.rule_scopes", "a table of few principals"));
        }
        let mut out = Vec::new();
        for (who, v) in rs {
            let full = format!("records.rule_scopes.{who}");
            if !flynnos_mcp::cli::ok_local_agent(&who) {
                return Err(invalid(
                    "records.rule_scopes",
                    "a table keyed by local agent names",
                ));
            }
            let mut one = toml::Table::new();
            one.insert("v".into(), v);
            let list = strings(&mut one, "v", &full)?.unwrap_or_default();
            if list.is_empty()
                || list.len() > MAX_SCOPES
                || !list.iter().all(|s| ok_scope(s))
                || list.iter().enumerate().any(|(i, n)| list[..i].contains(n))
            {
                return Err(invalid(
                    &full,
                    "a list of scopes (all, code, pm or a project id like PJ-12; no repeats)",
                ));
            }
            out.push((who, list));
        }
        c.rule_scopes = out;
    }
    no_leftovers(&t, "records.")?;
    Ok(c)
}

fn custody(mut t: toml::Table) -> Result<Custody, ConfigError> {
    let mut c = Custody::default();
    if let Some(o) = string(&mut t, "origin", "custody.origin")? {
        if !crate::custody::valid_origin(&o) {
            return Err(invalid(
                "custody.origin",
                "a log name like example.org/log: up to 200 characters, no spaces, no +, not starting with flynnos-card",
            ));
        }
        c.origin = o;
    }
    c.checkpoint_every = ranged(
        &mut t,
        "checkpoint_every",
        "custody.checkpoint_every",
        1,
        10_000_000,
        c.checkpoint_every,
    )?;
    no_leftovers(&t, "custody.")?;
    Ok(c)
}

fn int(t: &mut toml::Table, key: &str, full: &str) -> Result<Option<i64>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::Integer(n)) => Ok(Some(n)),
        Some(_) => Err(invalid(full, "a whole number")),
    }
}

fn boolean(t: &mut toml::Table, key: &str, full: &str) -> Result<Option<bool>, ConfigError> {
    match t.remove(key) {
        None => Ok(None),
        Some(toml::Value::Boolean(b)) => Ok(Some(b)),
        Some(_) => Err(invalid(full, "true or false")),
    }
}

impl Config {
    /// Parse config text.
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let mut root: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| ConfigError::Syntax(e.to_string()))?;
        let mut c = Config::default();

        if let Some(d) = string(&mut root, "data_dir", "data_dir")? {
            let p = PathBuf::from(d);
            if !p.is_absolute() {
                return Err(invalid("data_dir", "an absolute path"));
            }
            c.data_dir = Some(p);
        }

        if let Some(z) = string(&mut root, "time_zone", "time_zone")? {
            c.time_zone = HomeZone::parse(&z)
                .map_err(|_| invalid("time_zone", "an IANA zone name like America/Phoenix"))?;
        }

        let mut log = section(&mut root, "log")?;
        if let Some(s) = string(&mut log, "level", "log.level")? {
            c.log_level = Level::parse(&s)
                .ok_or_else(|| invalid("log.level", "error, warn, info or debug"))?;
        }
        if let Some(s) = string(&mut log, "format", "log.format")? {
            c.log_format =
                Format::parse(&s).ok_or_else(|| invalid("log.format", "json or text"))?;
        }
        no_leftovers(&log, "log.")?;

        let mut health = section(&mut root, "health")?;
        if let Some(b) = boolean(&mut health, "enabled", "health.enabled")? {
            c.health_enabled = b;
        }
        if let Some(s) = string(&mut health, "listen", "health.listen")? {
            c.health_listen = s
                .parse()
                .map_err(|_| invalid("health.listen", "an address like 127.0.0.1:7870"))?;
        }
        no_leftovers(&health, "health.")?;

        let mut store = section(&mut root, "store")?;
        if let Some(s) = string(&mut store, "sync", "store.sync")? {
            c.sync = match s.as_str() {
                "always" => SyncPolicy::Always,
                "manual" => SyncPolicy::Manual,
                _ => return Err(invalid("store.sync", "always or manual")),
            };
        }
        if let Some(s) = string(&mut store, "recovery", "store.recovery")? {
            c.recovery = match s.as_str() {
                "truncate" => Recovery::TruncateTornTail,
                "refuse" => Recovery::Refuse,
                _ => return Err(invalid("store.recovery", "truncate or refuse")),
            };
        }
        if let Some(b) = boolean(&mut store, "verify_on_start", "store.verify_on_start")? {
            c.verify_on_start = b;
        }
        no_leftovers(&store, "store.")?;

        if root.contains_key("remote") {
            c.remote = Some(remote(section(&mut root, "remote")?)?);
        }
        if root.contains_key("portal") {
            c.portal = Some(portal(section(&mut root, "portal")?)?);
        }

        let mut ssh = section(&mut root, "ssh")?;
        for key in RETIRED_SSH_KEYS {
            if ssh.remove(*key).is_some() {
                c.retired_keys.push(format!("ssh.{key}"));
            }
        }
        if let Some(list) = strings(&mut ssh, "allow_addresses", "ssh.allow_addresses")? {
            if !list
                .iter()
                .all(|a| flynnos_platform::service::valid_allow_address(a))
            {
                return Err(invalid(
                    "ssh.allow_addresses",
                    "addresses or CIDRs (digits, hex, . : /)",
                ));
            }
            c.ssh.allow_addresses = list;
        }
        if let Some(list) = strings(&mut ssh, "allowed_from", "ssh.allowed_from")? {
            if list.len() > 32 || !list.iter().all(|a| crate::sshpolicy::valid_allowed_from(a)) {
                return Err(invalid(
                    "ssh.allowed_from",
                    "up to 32 addresses, CIDR blocks or host-name patterns (no !)",
                ));
            }
            c.ssh.allowed_from = list;
        }
        if let Some(n) = int(&mut ssh, "device_at_once", "ssh.device_at_once")? {
            let max = flynnos_devices::line::AT_ONCE_MAX;
            c.ssh.device_at_once = Some(
                u8::try_from(n)
                    .ok()
                    .filter(|n| (1..=max).contains(&usize::from(*n)))
                    .ok_or_else(|| invalid("ssh.device_at_once", "a number from 1 to 4"))?,
            );
        }
        no_leftovers(&ssh, "ssh.")?;

        if root.contains_key("ha_export") {
            use flynnos_ha_export::config::ConfigError as E;
            c.ha_export = flynnos_ha_export::config::parse(section(&mut root, "ha_export")?)
                .map_err(|e| match e {
                    E::Unknown(k) => ConfigError::Unknown(k),
                    E::Invalid { key, want } => ConfigError::Invalid { key, want },
                })?;
        }
        if root.contains_key("ci_mqtt") {
            use flynnos_ha_export::config::ConfigError as E;
            c.ci_mqtt = flynnos_ha_export::ci::parse(section(&mut root, "ci_mqtt")?).map_err(
                |e| match e {
                    E::Unknown(k) => ConfigError::Unknown(k),
                    E::Invalid { key, want } => ConfigError::Invalid { key, want },
                },
            )?;
        }
        if root.contains_key("ha_read") {
            use flynnos_ha_read::config::ConfigError as E;
            c.ha_read = flynnos_ha_read::config::parse(section(&mut root, "ha_read")?).map_err(
                |e| match e {
                    E::Unknown(k) => ConfigError::Unknown(k),
                    E::Invalid { key, want } => ConfigError::Invalid { key, want },
                },
            )?;
        }
        if root.contains_key("notify") {
            let mut t = section(&mut root, "notify")?;
            let svc = string(&mut t, "ha_service", "notify.ha_service")?;
            let ent = string(&mut t, "ha_event_entity", "notify.ha_event_entity")?;
            no_leftovers(&t, "notify.")?;
            c.notify = flynnos_notify::Config::from_values(svc, ent).map_err(|e| {
                ConfigError::Invalid {
                    key: e.key.into(),
                    want: e.want.into(),
                }
            })?;
        }
        if root.contains_key("ha_registry") {
            use flynnos_ha_read::config::ConfigError as E;
            c.ha_registry =
                flynnos_ha_read::registry_config::parse(section(&mut root, "ha_registry")?)
                    .map_err(|e| match e {
                        E::Unknown(k) => ConfigError::Unknown(k),
                        E::Invalid { key, want } => ConfigError::Invalid { key, want },
                    })?;
        }
        if root.contains_key("kora") {
            use kora::config::ConfigError as E;
            c.kora = kora::config::parse(section(&mut root, "kora")?).map_err(|e| match e {
                E::Unknown(k) => ConfigError::Unknown(k),
                E::Invalid { key, want } => ConfigError::Invalid { key, want },
            })?;
        }
        c.sextant = sextant(section(&mut root, "sextant")?)?;
        c.records = records(section(&mut root, "records")?)?;
        c.custody = custody(section(&mut root, "custody")?)?;
        c.memory = memory(section(&mut root, "memory")?)?;
        c.inbox = inbox(section(&mut root, "devices")?)?;

        // [[device]] is the device hub's own section; it checks its own keys
        if root.remove("device").is_some() {
            c.devices =
                flynnos_devices::parse_devices(text).map_err(|e| invalid(&e.at, &e.message))?;
        }

        // [up] and [[target]] belong to the health checker, which checks them
        let has_up = root.remove("up").is_some();
        let has_target = root.remove("target").is_some();
        if has_up || has_target {
            let (up, raw) = flynnos_devices::health::parse_targets(text)
                .map_err(|e| invalid(&e.at, &e.message))?;
            c.targets = flynnos_devices::health::resolve(&raw, &c.devices)
                .map_err(|e| invalid(&e.at, &e.message))?;
            c.up = up;
        }

        no_leftovers(&root, "")?;
        Ok(c)
    }

    /// Read `path`; a file that does not exist gives the defaults.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(ConfigError::Io(format!("{}: {e}", path.display()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_list_is_what_the_parser_reads() {
        // A float is never valid for any key, so a known key fails as
        // "invalid"; only an unknown key fails as "unknown".
        let unknown = |text: &str| matches!(Config::parse(text), Err(ConfigError::Unknown(_)));
        let client = "[[remote.client]]\nclient_id = \"https://c.example/id\"\nname = \"n\"\nagent = \"a\"\nredirect_uris = [\"https://c.example/cb\"]\nscopes = [\"flynnos:read\"]\n";
        for (k, _) in KEYS {
            let text = if let Some(key) = k.strip_prefix("remote.client[].") {
                // everything else valid, so an unread key reaches the leftovers check
                client
                    .lines()
                    .filter(|l| !l.starts_with(&format!("{key} =")))
                    .collect::<Vec<_>>()
                    .join("\n")
                    + &format!("\n{key} = 0.5\n[remote]\npublic_url = \"https://m.example\"")
            } else if let Some(key) = k.strip_prefix("device[].") {
                // device keys are checked by flynnos-devices, which names a
                // wrong key's place (never `Unknown`); it must still parse
                let (door, key) = key.split_once('.').unwrap_or(("", key));
                if door.is_empty() {
                    format!("[[device]]\n{key} = 0.5")
                } else {
                    format!("[[device]]\n[device.{door}]\n{key} = 0.5")
                }
            } else if let Some(key) = k.strip_prefix("target[].") {
                // checked by flynnos-devices (names the place, never `Unknown`)
                format!("[[target]]\n{key} = 0.5")
            } else if let Some(key) = k.strip_prefix("ha_read.tile[].") {
                // everything else valid, so an unread key reaches the leftovers check
                if key == "id" {
                    "[[ha_read.tile]]\nid = 0.5".to_string()
                } else {
                    format!("[[ha_read.tile]]\nid = \"a\"\n{key} = 0.5")
                }
            } else if let Some(key) = k.strip_prefix("ha_read.meter[].") {
                // everything else valid, so an unread key reaches the leftovers check
                let rest = [
                    ("entity", "\"sensor.x\""),
                    ("asset", "\"AS-1\""),
                    ("meter", "\"runtime\""),
                ]
                .iter()
                .filter(|(n, _)| *n != key)
                .map(|(n, v)| format!("{n} = {v}\n"))
                .collect::<String>();
                format!("[[ha_read.meter]]\n{rest}{key} = 0.5")
            } else if let Some(key) = k.strip_prefix("remote.") {
                format!("[remote]\npublic_url = \"https://m.example\"\n{key} = 0.5")
            } else {
                match k.split_once('.') {
                    None => format!("{k} = 0.5"),
                    Some((section, key)) => format!("[{section}]\n{key} = 0.5"),
                }
            };
            assert!(!unknown(&text), "{k} is not read by Config::parse");
        }
        // the other way: every key the template sets is listed
        let t: toml::Table = TEMPLATE.parse().unwrap();
        for (sec, v) in &t {
            match v {
                toml::Value::Table(inner) => {
                    for key in inner.keys() {
                        let full = format!("{sec}.{key}");
                        assert!(
                            KEYS.iter().any(|(k, _)| *k == full),
                            "{full} is in TEMPLATE but not KEYS"
                        );
                    }
                }
                _ => assert!(
                    KEYS.iter().any(|(k, _)| k == sec),
                    "{sec} is in TEMPLATE but not KEYS"
                ),
            }
        }
        assert!(unknown("no_such_key = 1"));
        assert!(unknown("[log]\nno_such_key = 1"));
        assert!(unknown(
            "[remote]\npublic_url = \"https://m.example\"\nno_such_key = 1"
        ));
    }

    #[test]
    fn custody_defaults_and_limits() {
        let c = Config::parse("").unwrap().custody;
        assert_eq!(c, Custody::default());
        assert_eq!(c.origin, "flynnos/disc");
        assert_eq!(c.checkpoint_every, 1000);
        let c = Config::parse("[custody]\norigin = \"log.example/a\"\ncheckpoint_every = 5\n")
            .unwrap()
            .custody;
        assert_eq!(
            (c.origin.as_str(), c.checkpoint_every),
            ("log.example/a", 5)
        );
        for bad in [
            "[custody]\norigin = \"\"",
            "[custody]\norigin = \"a b\"",
            "[custody]\norigin = \"a+b\"",
            "[custody]\norigin = \"flynnos-card/1\"",
            "[custody]\ncheckpoint_every = 0",
        ] {
            assert!(
                matches!(Config::parse(bad), Err(ConfigError::Invalid { .. })),
                "{bad}"
            );
        }
        assert!(matches!(
            Config::parse("[custody]\nevery = 3"),
            Err(ConfigError::Unknown(_))
        ));
    }

    #[test]
    fn portal_code_folder_is_optional_and_must_be_a_safe_absolute_path() {
        let c = Config::parse("[portal]\nlisten = \"127.0.0.1:8791\"").unwrap();
        assert_eq!(c.portal.unwrap().code_folder, None);
        let c =
            Config::parse("[portal]\nlisten = \"127.0.0.1:8791\"\ncode_folder = \"/work/repo\"")
                .unwrap();
        assert_eq!(c.portal.unwrap().code_folder.as_deref(), Some("/work/repo"));
        for bad in ["\"rel/dir\"", "\"/a/../b\"", "\"\"", "3"] {
            let text = format!("[portal]\nlisten = \"127.0.0.1:8791\"\ncode_folder = {bad}");
            assert!(Config::parse(&text).is_err(), "{bad}");
        }
    }

    #[test]
    fn portal_show_is_on_unless_turned_off() {
        let base = "[portal]\nlisten = \"127.0.0.1:8791\"";
        assert!(Config::parse(base).unwrap().portal.unwrap().show);
        let off = format!("{base}\nshow = false");
        assert!(!Config::parse(&off).unwrap().portal.unwrap().show);
        let bad = format!("{base}\nshow = \"no\"");
        assert!(matches!(
            Config::parse(&bad),
            Err(ConfigError::Invalid { .. })
        ));
    }

    #[test]
    fn portal_extension_ids_are_optional_and_checked() {
        let c = Config::parse("[portal]\nlisten = \"127.0.0.1:8791\"").unwrap();
        assert!(c.portal.unwrap().extension_ids.is_empty());
        let id = "abcdefghijklmnopabcdefghijklmnop";
        let c = Config::parse(&format!(
            "[portal]\nlisten = \"127.0.0.1:8791\"\nextension_ids = [\"{id}\"]"
        ))
        .unwrap();
        assert_eq!(c.portal.unwrap().extension_ids, vec![id.to_string()]);
        for bad in [
            "[\"abc\"]".to_string(),
            "[\"ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP\"]".to_string(),
            "[\"abcdefghijklmnopabcdefghijklmnoz\"]".to_string(),
            format!("\"{id}\""),
            format!("[{}]", vec![format!("\"{id}\""); 5].join(", ")),
        ] {
            let text = format!("[portal]\nlisten = \"127.0.0.1:8791\"\nextension_ids = {bad}");
            assert!(
                matches!(Config::parse(&text), Err(ConfigError::Invalid { .. })),
                "{bad}"
            );
        }
    }

    #[test]
    fn portal_cert_check_keys() {
        let c = Config::parse("[portal]\nlisten = \"127.0.0.1:8791\"").unwrap();
        let p = c.portal.unwrap();
        assert_eq!((p.cert_dir, p.cert_warn_days), (None, 14));
        let c = Config::parse(
            "[portal]\nlisten = \"127.0.0.1:8791\"\ncert_dir = \"/certs\"\ncert_warn_days = 21",
        )
        .unwrap();
        let p = c.portal.unwrap();
        assert_eq!(p.cert_dir.as_deref(), Some(std::path::Path::new("/certs")));
        assert_eq!(p.cert_warn_days, 21);
        for bad in [
            "cert_dir = \"certs\"",
            "cert_warn_days = 0",
            "cert_warn_days = 99",
            "cert_warn_days = \"14\"",
        ] {
            let text = format!("[portal]\nlisten = \"127.0.0.1:8791\"\n{bad}");
            assert!(Config::parse(&text).is_err(), "{bad}");
        }
    }

    #[test]
    fn portal_is_off_when_absent_and_loopback_only() {
        assert_eq!(Config::parse("").unwrap().portal, None);
        let c = Config::parse("[portal]\nlisten = \"127.0.0.1:8791\"\nweb_dir = \"/w/current\"")
            .unwrap();
        let p = c.portal.unwrap();
        assert_eq!(p.listen, "127.0.0.1:8791".parse().unwrap());
        assert_eq!(p.web_dir, Some(PathBuf::from("/w/current")));
        assert!(p.hosts.is_empty());
        let c = Config::parse(
            "[portal]\nlisten = \"127.0.0.1:8791\"\nhosts = [\"Portal.Example\", \"b.example\"]",
        )
        .unwrap();
        assert_eq!(c.portal.unwrap().hosts, vec!["portal.example", "b.example"]);
        for bad in [
            "hosts = [\"a.example:443\"]",
            "hosts = [\"https://a.example\"]",
            "hosts = [\"a.example/x\"]",
            "hosts = [\"\"]",
            "hosts = [\".a\"]",
            "hosts = \"a.example\"",
        ] {
            let text = format!("[portal]\nlisten = \"127.0.0.1:8791\"\n{bad}");
            assert!(
                matches!(Config::parse(&text), Err(ConfigError::Invalid { .. })),
                "{bad}"
            );
        }
        for bad in [
            "[portal]",
            "[portal]\nlisten = \"0.0.0.0:8791\"",
            "[portal]\nlisten = \"192.0.2.1:8791\"",
            "[portal]\nlisten = \"nope\"",
            "[portal]\nlisten = \"127.0.0.1:8791\"\nweb_dir = \"rel\"",
            "portal = 1",
        ] {
            assert!(
                matches!(Config::parse(bad), Err(ConfigError::Invalid { .. })),
                "{bad}"
            );
        }
        assert!(matches!(
            Config::parse("[portal]\nlisten = \"127.0.0.1:8791\"\nx = 1"),
            Err(ConfigError::Unknown(_))
        ));
    }

    #[test]
    fn up_and_targets_parse_and_the_examples_ship_off() {
        let c = Config::parse("").unwrap();
        assert!(c.targets.len() >= 7 && c.targets.iter().all(|t| !t.enabled));
        let c = Config::parse(
            "[up]\ninterval_s = 40\n[[target]]\nid = \"nuc\"\nenabled = true\n[[target]]\nid = \"nas\"\nhost = \"nas.example\"\nport = 445\n",
        )
        .unwrap();
        assert_eq!(c.up.interval_s, 40);
        assert!(c.targets.iter().find(|t| t.id == "nuc").unwrap().enabled);
        assert!(c.targets.iter().any(|t| t.id == "nas"));
        let e =
            Config::parse("[[target]]\nid = \"x\"\ndevice = \"nope\"\nhost = \"h\"\nport = 1\n");
        assert!(matches!(e, Err(ConfigError::Invalid { .. })), "{e:?}");
        assert!(Config::parse("[up]\ninterval_s = 5").is_err());
    }

    #[test]
    fn ha_export_is_off_by_default_and_parsed_when_present() {
        let c = Config::parse("").unwrap();
        assert!(!c.ha_export.enabled);
        let c = Config::parse(
            "[ha_export]\nenabled = true\nhost = \"mqtt.example\"\nusername = \"u\"\npassword_file = \"/etc/p\"\n",
        )
        .unwrap();
        assert!(c.ha_export.enabled);
        assert_eq!(c.ha_export.host, "mqtt.example");
        assert_eq!(c.ha_export.port, 1883);
        // errors keep their full key names
        assert_eq!(
            Config::parse("[ha_export]\nnope = 1"),
            Err(ConfigError::Unknown("ha_export.nope".into()))
        );
        assert!(matches!(
            Config::parse("[ha_export]\nport = 0"),
            Err(ConfigError::Invalid { key, .. }) if key == "ha_export.port"
        ));
        assert!(Config::parse("ha_export = 1").is_err());
        // the password itself has no key here, and no value is ever kept
        assert!(matches!(
            Config::parse("[ha_export]\npassword = \"x\""),
            Err(ConfigError::Unknown(_))
        ));
    }

    #[test]
    fn ha_export_portal_url_is_optional_and_https_only() {
        assert_eq!(Config::parse("").unwrap().ha_export.portal_url, None);
        let c =
            Config::parse("[ha_export]\nportal_url = \"https://portal.example.test/\"\n").unwrap();
        assert_eq!(
            c.ha_export.portal_url.as_deref(),
            Some("https://portal.example.test/")
        );
        assert!(matches!(
            Config::parse("[ha_export]\nportal_url = \"http://portal.example.test/\"\n"),
            Err(ConfigError::Invalid { key, .. }) if key == "ha_export.portal_url"
        ));
    }

    #[test]
    fn ha_export_install_button_is_off_by_default_and_needs_a_valid_unit() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.ha_export.install_unit, None);
        let c = Config::parse(
            "[ha_export]\ninstall_unit = \"flynnos-update.service\"\nlatest_file = \"/var/lib/x/latest\"\n",
        )
        .unwrap();
        assert_eq!(
            c.ha_export.install_unit.as_deref(),
            Some("flynnos-update.service")
        );
        assert!(matches!(
            Config::parse("[ha_export]\ninstall_unit = \"a b\"\n"),
            Err(ConfigError::Invalid { key, .. }) if key == "ha_export.install_unit"
        ));
    }

    #[test]
    fn ha_export_keys_are_listed_for_gem() {
        for (k, help) in flynnos_ha_export::config::KEYS {
            assert!(
                KEYS.iter().any(|(kk, h)| kk == k && h == help),
                "{k} is not in gem.rs KEYS with the same text"
            );
        }
    }

    #[test]
    fn ci_mqtt_is_off_by_default_and_parsed_when_present() {
        let c = Config::parse("").unwrap();
        assert!(!c.ci_mqtt.enabled);
        let c = Config::parse(
            "[ci_mqtt]\nenabled = true\nhost = \"mqtt.example\"\nusername = \"u\"\npassword_file = \"/etc/p\"\ninterval_s = 30\n",
        )
        .unwrap();
        assert!(c.ci_mqtt.enabled);
        assert_eq!(c.ci_mqtt.host, "mqtt.example");
        assert_eq!(c.ci_mqtt.interval_s, 30);
        assert_eq!(c.ci_mqtt.topic_prefix, "flynnos/ci");
        assert_eq!(
            Config::parse("[ci_mqtt]\nnope = 1"),
            Err(ConfigError::Unknown("ci_mqtt.nope".into()))
        );
        assert!(matches!(
            Config::parse("[ci_mqtt]\ninterval_s = 1"),
            Err(ConfigError::Invalid { key, .. }) if key == "ci_mqtt.interval_s"
        ));
        assert!(Config::parse("ci_mqtt = 1").is_err());
        // the password itself has no key here (RL-51)
        assert!(matches!(
            Config::parse("[ci_mqtt]\npassword = \"x\""),
            Err(ConfigError::Unknown(_))
        ));
    }

    #[test]
    fn ci_mqtt_keys_are_listed_for_gem() {
        for (k, help) in flynnos_ha_export::ci::KEYS {
            assert!(
                KEYS.iter().any(|(kk, h)| kk == k && h == help),
                "{k} is not in gem.rs KEYS with the same text"
            );
        }
    }

    #[test]
    fn ha_read_is_off_by_default_and_parsed_when_present() {
        let c = Config::parse("").unwrap();
        assert!(!c.ha_read.enabled && c.ha_read.tiles.is_empty());
        let c = Config::parse(
            "[ha_read]\nenabled = true\nhost = \"ha.example\"\nport = 80\ntoken_file = \"/etc/t\"\n[[ha_read.tile]]\nid = \"power\"\nentities = [\"sensor.battery\"]\n",
        )
        .unwrap();
        assert_eq!(c.ha_read.port, Some(80));
        assert_eq!(c.ha_read.entity_ids(), vec!["sensor.battery"]);
        assert_eq!(
            Config::parse("[ha_read]\nnope = 1"),
            Err(ConfigError::Unknown("ha_read.nope".into()))
        );
        // a token has no key here; only a file that holds it
        assert!(matches!(
            Config::parse("[ha_read]\ntoken = \"x\""),
            Err(ConfigError::Unknown(_))
        ));
        assert!(Config::parse("ha_read = 1").is_err());
    }

    #[test]
    fn ha_read_keys_are_listed_for_gem() {
        for (k, help) in flynnos_ha_read::config::KEYS {
            assert!(
                KEYS.iter().any(|(kk, h)| kk == k && h == help),
                "{k} is not in gem.rs KEYS with the same text"
            );
        }
    }

    #[test]
    fn notify_is_unset_by_default_and_checked() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.notify.ha_service, None);
        let c = Config::parse(
            "[notify]\nha_service = \"notify.mobile_app_example_phone\"\nha_event_entity = \"event.my_alert\"\n",
        )
        .unwrap();
        assert_eq!(
            c.notify.ha_service.as_deref(),
            Some("notify.mobile_app_example_phone")
        );
        assert_eq!(c.notify.ha_event_entity, "event.my_alert");
        assert_eq!(
            Config::parse("[notify]\nnope = 1"),
            Err(ConfigError::Unknown("notify.nope".into()))
        );
        assert!(matches!(
            Config::parse("[notify]\nha_service = \"notify.other\""),
            Err(ConfigError::Invalid { key, .. }) if key == "notify.ha_service"
        ));
        assert!(matches!(
            Config::parse("[notify]\nha_service = 5"),
            Err(ConfigError::Invalid { key, .. }) if key == "notify.ha_service"
        ));
        assert!(Config::parse("notify = 1").is_err());
    }

    #[test]
    fn notify_keys_are_listed_for_gem() {
        for (k, help) in flynnos_notify::config::KEYS {
            assert!(
                KEYS.iter().any(|(kk, h)| kk == k && h == help),
                "{k} is not in gem.rs KEYS with the same text"
            );
        }
    }

    #[test]
    fn kora_is_off_by_default_and_keys_are_listed_for_gem() {
        assert!(!Config::parse("").unwrap().kora.enabled);
        let c = Config::parse("[kora]\nenabled = true\nretention_days = 14\n").unwrap();
        assert!(c.kora.enabled);
        assert_eq!(c.kora.retention_days, 14);
        assert_eq!(
            Config::parse("[kora]\nnope = 1"),
            Err(ConfigError::Unknown("kora.nope".into()))
        );
        assert!(Config::parse("[kora]\nlisten = \"0.0.0.0:7841\"").is_err());
        for (k, help) in kora::config::KEYS {
            assert!(
                KEYS.iter().any(|(kk, h)| kk == k && h == help),
                "{k} is not in gem.rs KEYS with the same text"
            );
        }
    }

    #[test]
    fn ha_registry_is_off_by_default_and_keys_are_listed_for_gem() {
        assert!(!Config::parse("").unwrap().ha_registry.enabled);
        let c = Config::parse(
            "[ha_registry]\nenabled = true\nhost = \"ha.example\"\nport = 80\ntoken_file = \"/etc/t\"\n",
        )
        .unwrap();
        assert!(c.ha_registry.enabled && c.ha_registry.places);
        assert_eq!(
            Config::parse("[ha_registry]\nnope = 1"),
            Err(ConfigError::Unknown("ha_registry.nope".into()))
        );
        for (k, help) in flynnos_ha_read::registry_config::KEYS {
            assert!(
                KEYS.iter().any(|(kk, h)| kk == k && h == help),
                "{k} is not in gem.rs KEYS with the same text"
            );
        }
    }

    #[test]
    fn empty_is_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    /// FT-1130: the open-PR cap is off by default and a small number.
    #[test]
    fn sextant_archive_is_on_unless_switched_off() {
        assert!(Config::parse("").unwrap().sextant.library().archive);
        let c = Config::parse("[sextant]\narchive = false\n").unwrap();
        assert!(!c.sextant.library().archive);
        assert!(Config::parse("[sextant]\narchive = 1\n").is_err());
    }

    #[test]
    fn open_pr_cap_is_off_by_default_and_ranged() {
        assert_eq!(Config::parse("").unwrap().sextant.open_pr_cap, 0);
        let c = Config::parse("[sextant]\nopen_pr_cap = 8\n").unwrap();
        assert_eq!(c.sextant.open_pr_cap, 8);
        assert!(Config::parse("[sextant]\nopen_pr_cap = 5000\n").is_err());
    }

    #[test]
    fn portal_origin_is_off_by_default_and_a_valid_origin() {
        assert_eq!(Config::parse("").unwrap().sextant.portal_origin, None);
        let c = Config::parse("[sextant]\nportal_origin = \"https://portal.example/\"\n").unwrap();
        assert_eq!(
            c.sextant.portal_origin.as_deref(),
            Some("https://portal.example")
        );
        // a valid origin with a port survives the settings file
        let c =
            Config::parse("[sextant]\nportal_origin = \"https://portal.example:8443\"\n").unwrap();
        assert_eq!(
            c.sextant.portal_origin.as_deref(),
            Some("https://portal.example:8443")
        );
        for bad in [
            "\"http://portal.example\"",
            "\"https://portal.example/x\"",
            "\"https://\"",
            "\"https://a:b\"",
            "\"https://example.com:\"",
            "\"https://a\\\"><script>\"",
            "5",
        ] {
            assert!(
                matches!(
                    Config::parse(&format!("[sextant]\nportal_origin = {bad}\n")),
                    Err(ConfigError::Invalid { key, .. }) if key == "sextant.portal_origin"
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn periscope_state_is_off_by_default_and_an_absolute_path() {
        assert_eq!(Config::parse("").unwrap().sextant.periscope_state, None);
        let c = Config::parse(
            "[sextant]\nperiscope_state = \"/var/lib/flynnos-periscope/state.json\"\n",
        )
        .unwrap();
        assert_eq!(
            c.sextant.periscope_state,
            Some(PathBuf::from("/var/lib/flynnos-periscope/state.json"))
        );
        for bad in ["\"state.json\"", "\"\"", "3"] {
            assert!(
                matches!(
                    Config::parse(&format!("[sextant]\nperiscope_state = {bad}\n")),
                    Err(ConfigError::Invalid { key, .. }) if key == "sextant.periscope_state"
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_template_is_the_defaults() {
        let c = Config::parse(TEMPLATE).unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn the_inbox_list_is_off_by_default_and_a_bad_entry_is_left_out() {
        assert!(Config::parse("").unwrap().inbox.keys.is_empty());
        let key = format!("SHA256:{}", "a".repeat(43));
        let c = Config::parse(&format!(
            "[devices]\ninbox = [\"{key} # synthetic\", \"nonsense\", \"{key}\"]\n"
        ))
        .unwrap();
        assert_eq!(c.inbox.keys, [key]);
        assert_eq!(c.inbox.ignored.len(), 2);
        assert!(Config::parse("[devices]\ninbox = \"x\"\n").is_err());
        assert!(Config::parse("[devices]\nnope = 1\n").is_err());
    }

    #[test]
    fn regression_ft_1913_the_memory_trim_is_set_in_the_file_and_bounded() {
        assert_eq!(Config::parse("").unwrap().memory, Memory::default());
        let c = Config::parse("[memory]\ntrim = false\ntrim_every_s = 60\n").unwrap();
        assert!(!c.memory.trim);
        assert_eq!(c.memory.trim_every_s, 60);
        let c = Config::parse("[memory]\ntrim_every_s = 3600\n").unwrap();
        assert_eq!(c.memory.trim_every_s, 3600);
        for bad in [
            "trim = 1",
            "trim_every_s = 59",
            "trim_every_s = 3601",
            "trim_every_s = \"300\"",
        ] {
            assert!(
                matches!(
                    Config::parse(&format!("[memory]\n{bad}\n")),
                    Err(ConfigError::Invalid { .. })
                ),
                "{bad}"
            );
        }
        assert_eq!(
            Config::parse("[memory]\nnope = 1"),
            Err(ConfigError::Unknown("memory.nope".into()))
        );
    }

    #[test]
    fn full_file() {
        let c = Config::parse(
            r#"
data_dir = "/srv/flynnos"
time_zone = "America/New_York"
[log]
level = "debug"
format = "text"
[health]
enabled = false
listen = "127.0.0.1:9000"
[store]
sync = "manual"
recovery = "refuse"
verify_on_start = false
"#,
        )
        .unwrap();
        assert_eq!(c.data_dir, Some(PathBuf::from("/srv/flynnos")));
        assert_eq!(c.time_zone.name(), "America/New_York");
        assert_eq!(c.log_level, Level::Debug);
        assert_eq!(c.log_format, Format::Text);
        assert!(!c.health_enabled);
        assert_eq!(c.health_listen, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(c.sync, SyncPolicy::Manual);
        assert_eq!(c.recovery, Recovery::Refuse);
        assert!(!c.verify_on_start);
    }

    /// FT-1472: a section pasted twice makes a file that will not load once
    /// both are uncommented.
    #[test]
    fn the_template_has_each_section_once() {
        let mut seen = std::collections::BTreeSet::new();
        for line in TEMPLATE.lines() {
            let line = line.strip_prefix("# ").unwrap_or(line);
            let header = line.split_whitespace().next().unwrap_or("");
            // `[[list]]` entries repeat by design
            if header.starts_with('[') && !header.starts_with("[[") && header.ends_with(']') {
                assert!(seen.insert(header.to_string()), "{header} is there twice");
            }
        }
        assert!(seen.contains("[health]") && seen.contains("[ci_mqtt]"));
    }

    #[test]
    fn old_certificate_keys_in_ssh_are_ignored_and_a_wrong_key_is_not() {
        let c = Config::parse(
            "[ssh]\nsource_address = \"192.0.2.10\"\nknown_hosts = \"/etc/flynnos/known_hosts\"\nrun_dir = \"x\"\nops_command = \"\"\nlogs_command = 1\nallow_addresses = [\"192.0.2.0/24\"]",
        )
        .unwrap();
        // the keys beside them still count
        assert_eq!(c.ssh.allow_addresses, ["192.0.2.0/24"]);
        assert_eq!(
            c.retired_keys,
            [
                "ssh.source_address",
                "ssh.known_hosts",
                "ssh.run_dir",
                "ssh.ops_command",
                "ssh.logs_command"
            ]
        );
        assert!(Config::parse("").unwrap().retired_keys.is_empty());
        for k in RETIRED_SSH_KEYS {
            assert!(
                KEYS.iter().all(|(n, _)| *n != format!("ssh.{k}")),
                "{k} is retired but still documented"
            );
        }
        assert_eq!(
            Config::parse("[ssh]\nkey = 1").unwrap_err(),
            ConfigError::Unknown("ssh.key".into())
        );
    }

    #[test]
    fn time_zone_default_valid_and_invalid() {
        assert_eq!(
            Config::parse("").unwrap().time_zone.name(),
            "America/Phoenix"
        );
        let c = Config::parse("time_zone = \"Europe/Berlin\"").unwrap();
        assert_eq!(c.time_zone.name(), "Europe/Berlin");
        let err = |t: &str| Config::parse(t).unwrap_err();
        assert_eq!(
            err("time_zone = \"Mars/Olympus\"").to_string(),
            "config key `time_zone` must be an IANA zone name like America/Phoenix"
        );
        assert!(matches!(
            err("time_zone = \"\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(err("time_zone = 7"), ConfigError::Invalid { .. }));
        // Only a top-level key: a typo or a misplaced one is still unknown.
        assert_eq!(
            err("[log]\ntime_zone = \"UTC\""),
            ConfigError::Unknown("log.time_zone".into())
        );
        assert_eq!(
            err("timezone = \"UTC\""),
            ConfigError::Unknown("timezone".into())
        );
    }

    #[test]
    fn bad_input_is_named() {
        let err = |t: &str| Config::parse(t).unwrap_err();
        assert!(matches!(err("= nope"), ConfigError::Syntax(_)));
        assert_eq!(err("bogus = 1"), ConfigError::Unknown("bogus".into()));
        assert_eq!(
            err("[log]\nlvl = \"info\""),
            ConfigError::Unknown("log.lvl".into())
        );
        assert_eq!(err("[mcp]\nx = 1"), ConfigError::Unknown("mcp".into()));
        assert_eq!(
            err("data_dir = \"rel\"").to_string(),
            "config key `data_dir` must be an absolute path"
        );
        assert!(matches!(
            err("[log]\nlevel = \"loud\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            err("[health]\nlisten = \"nope\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            err("[health]\nenabled = \"yes\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(err("log = 3"), ConfigError::Invalid { .. }));
        assert!(matches!(
            err("[store]\nsync = \"sometimes\""),
            ConfigError::Invalid { .. }
        ));
    }

    const REMOTE: &str = r#"
[remote]
public_url = "https://mcp.example"

[[remote.client]]
client_id = "https://client.example/oauth/metadata.json"
name = "Claude"
agent = "claude"
redirect_uris = ["https://app.example/api/mcp/auth_callback"]
scopes = ["flynnos:read", "flynnos:write"]

[[remote.client]]
client_id = "https://cli.example/oauth/client.json"
name = "Claude Code"
agent = "claude-code"
redirect_uris = ["http://localhost/callback", "http://127.0.0.1/callback"]
scopes = ["flynnos:read", "flynnos:write"]
preselect = ["flynnos:read"]
enabled = false
"#;

    #[test]
    fn remote_section() {
        assert_eq!(Config::parse("").unwrap().remote, None);
        let r = Config::parse(REMOTE).unwrap().remote.unwrap();
        assert!(r.enabled);
        assert_eq!(r.listen, DEFAULT_REMOTE_LISTEN.parse().unwrap());
        assert_eq!(r.grant_max_days, 365);
        assert_eq!(r.clients.len(), 2);
        assert_eq!(
            r.clients[0].preselect,
            ScopeSet::full_agent(),
            "preselect defaults to scopes"
        );
        assert_eq!(r.clients[1].preselect, ScopeSet::read_only());
        assert!(!r.clients[1].enabled);
        let e = r.engine().unwrap();
        assert_eq!(e.resource, "https://mcp.example/mcp");
        assert!(
            e.client("https://cli.example/oauth/client.json").is_none(),
            "disabled"
        );
    }

    #[test]
    fn remote_profile_defaults_to_full_and_takes_scoped() {
        let with = |extra: &str| {
            Config::parse(&REMOTE.replace("[remote]\n", &format!("[remote]\n{extra}\n")))
        };
        let profile = |extra: &str| with(extra).unwrap().remote.unwrap().profile;
        assert_eq!(profile(""), RemoteProfile::Full);
        assert_eq!(profile("profile = \"full\""), RemoteProfile::Full);
        assert_eq!(profile("profile = \"scoped\""), RemoteProfile::Scoped);
        for bad in ["profile = \"narrow\"", "profile = true", "profile = \"\""] {
            assert!(
                matches!(with(bad), Err(ConfigError::Invalid { .. })),
                "{bad}"
            );
        }
    }

    #[test]
    fn remote_section_is_checked() {
        let err = |extra: &str| {
            Config::parse(&REMOTE.replace("[remote]\n", &format!("[remote]\n{extra}\n")))
                .unwrap_err()
        };
        assert!(matches!(
            err("listen = \"0.0.0.0:8790\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            err("grant_max_days = -1"),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(err("bogus = 1"), ConfigError::Unknown(_)));
        let bad = |from: &str, to: &str| Config::parse(&REMOTE.replacen(from, to, 1)).unwrap_err();
        assert!(matches!(
            bad("https://mcp.example", "http://mcp.example"),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            bad("\"flynnos:write\"]", "\"owner\"]"),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            bad("\"flynnos:write\"]", "\"tickets:read\"]"),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            bad("agent = \"claude\"", "agent = \"remote-claude\""),
            ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            bad("name = \"Claude\"", "nme = \"Claude\""),
            ConfigError::Unknown(_) | ConfigError::Invalid { .. }
        ));
        assert!(matches!(
            bad(
                "https://app.example/api/mcp/auth_callback",
                "http://app.example/cb"
            ),
            ConfigError::Invalid { .. }
        ));
        let dup = REMOTE.replace(
            "https://cli.example/oauth/client.json",
            "https://client.example/oauth/metadata.json",
        );
        assert!(Config::parse(&dup).is_err());
        assert!(
            Config::parse("[remote]\nenabled = true").is_err(),
            "public_url is required"
        );
    }

    #[test]
    fn missing_file_is_defaults() {
        assert_eq!(
            Config::load(Path::new("/nonexistent/flynnosd.toml")).unwrap(),
            Config::default()
        );
    }

    #[test]
    fn ssh_keys_and_identity_parse_and_refuse() {
        use flynnos_mcp::keyid::KeyMode;
        let fp_a = "SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0";
        let fp_b = "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU";
        let c = Config::parse(&format!(
            "[sextant]\nssh_identity = \"enforce\"\n[sextant.ssh_keys]\ncode = \"{fp_a}\"\nflynn = \"{fp_b}\"\n"
        ))
        .unwrap();
        assert_eq!(c.sextant.key_identity, KeyMode::Enforce);
        assert_eq!(c.sextant.keys.len(), 2);
        assert!(c.sextant.keys.contains(&("code".into(), fp_a.into())));
        assert_eq!(Config::default().sextant.key_identity, KeyMode::Warn);
        let bad = |text: &str| matches!(Config::parse(text), Err(ConfigError::Invalid { .. }));
        assert!(bad("[sextant]\nssh_identity = \"on\""));
        assert!(bad("[sextant]\nssh_keys = 1"));
        assert!(bad("[sextant.ssh_keys]\ncode = \"ssh-ed25519 AAAA\""));
        assert!(bad(&format!("[sextant.ssh_keys]\nremote-x = \"{fp_a}\"")));
        // one key cannot be two surfaces
        assert!(bad(&format!(
            "[sextant.ssh_keys]\ncode = \"{fp_a}\"\nhook = \"{fp_a}\""
        )));
    }

    #[test]
    fn ssh_limits_parse_and_refuse() {
        let fp_a = "SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0";
        let c = Config::parse(&format!(
            "[ssh]\nallowed_from = [\"192.0.2.0/24\", \"203.0.113.0/24\", \"*.lan.example\"]\n[sextant.ssh_keys]\nrunner = \"{fp_a}\"\n[sextant.ssh_expires]\nrunner = \"2027-01-31\"\n"
        ))
        .unwrap();
        assert_eq!(c.ssh.allowed_from.len(), 3);
        assert_eq!(
            c.sextant.key_expires,
            vec![("runner".to_string(), "2027-01-31".to_string())]
        );
        assert!(Config::default().ssh.allowed_from.is_empty());
        let at = |t: &str| Config::parse(t).map(|c| c.ssh.at_once());
        assert_eq!(at("").unwrap(), 2);
        assert_eq!(at("[ssh]\ndevice_at_once = 3").unwrap(), 3);
        assert!(at("[ssh]\ndevice_at_once = 0").is_err());
        assert!(at("[ssh]\ndevice_at_once = 5").is_err());
        let bad = |text: &str| matches!(Config::parse(text), Err(ConfigError::Invalid { .. }));
        assert!(bad("[ssh]\nallowed_from = [\"192.0.2.0/33\"]"));
        assert!(bad("[ssh]\nallowed_from = [\"!192.0.2.0/24\"]"));
        assert!(bad("[ssh]\nallowed_from = \"192.0.2.1\""));
        let keyed = format!("[sextant.ssh_keys]\nrunner = \"{fp_a}\"\n");
        for e in [
            "runner = \"2027-02-30\"",
            "runner = \"20270131\"",
            "runner = 5",
            "other = \"2027-01-31\"",
        ] {
            assert!(bad(&format!("{keyed}[sextant.ssh_expires]\n{e}")), "{e}");
        }
        assert!(bad("[sextant]\nssh_expires = 1"));
    }
}
