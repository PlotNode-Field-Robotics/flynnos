//! The plugin model (devices.md §4): doors, typed ops, risk classes, scopes.

use crate::config::DeviceConfig;
use serde_json::Value;

/// The two doors of a device (D4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Door {
    /// The device's own API, MCP server or MQTT broker.
    Native,
    /// ssh with a short-lived certificate: repairs, updates, logs.
    Ssh,
    /// This box itself (the `arcade` plugin): fixed programs run by the
    /// service, no network. Always configured.
    Local,
}

impl Door {
    pub fn as_str(self) -> &'static str {
        match self {
            Door::Native => "native",
            Door::Ssh => "ssh",
            Door::Local => "local",
        }
    }
}

/// How a door is spoken, for the registry listing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DoorSpec {
    pub door: Door,
    /// `http`, `ws`, `mcp`, `mqtt`, `ssh` or `local`.
    pub via: &'static str,
}

/// Risk classes (devices.md §4.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// Changes nothing.
    R0Read,
    /// Reversible software config; a snapshot is taken.
    R1Config,
    /// Interrupts a service or is hard to reverse (restart, update, reboot).
    R2Service,
    /// Creates, changes or reveals a credential.
    R3Secret,
    /// Any command (its own tool, a later step).
    Shell,
    /// Writes a setting on an EG4 charge controller or inverter (the only
    /// approval-gated class, a later step).
    Eg4Setting,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::R0Read => "R0",
            Risk::R1Config => "R1",
            Risk::R2Service => "R2",
            Risk::R3Secret => "R3",
            Risk::Shell => "SH",
            Risk::Eg4Setting => "EG4",
        }
    }

    /// The scope a call of this class needs (§4.4).
    pub fn scope(self) -> Scope {
        match self {
            Risk::R0Read => Scope::Read,
            Risk::R1Config | Risk::R2Service | Risk::R3Secret | Risk::Eg4Setting => Scope::Write,
            Risk::Shell => Scope::Shell,
        }
    }

    /// Does a call of this class change anything?
    pub fn writes(self) -> bool {
        self != Risk::R0Read
    }
}

/// A devices scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    Read,
    Write,
    Shell,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Read => "devices:read",
            Scope::Write => "devices:write",
            Scope::Shell => "devices:shell",
        }
    }
}

/// The devices scopes a caller holds. A local caller holds all of them; a
/// remote one holds what its grant says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grant {
    pub read: bool,
    pub write: bool,
    pub shell: bool,
    /// The caller came through the remote connector (OAuth), not a local
    /// door (the SSH bridge, PORTAL, ARCADE itself). Ops marked
    /// [`OpSpec::local_only`] refuse it whatever its scopes.
    pub remote: bool,
}

impl Grant {
    pub fn all() -> Grant {
        Grant {
            read: true,
            write: true,
            shell: true,
            remote: false,
        }
    }

    pub fn none() -> Grant {
        Grant::default()
    }

    /// A remote caller's grant, from its scopes (so `remote` is set).
    pub fn from_scopes<'a>(scopes: impl IntoIterator<Item = &'a str>) -> Grant {
        let mut g = Grant {
            remote: true,
            ..Grant::none()
        };
        for s in scopes {
            match s {
                "devices:read" => g.read = true,
                "devices:write" => g.write = true,
                "devices:shell" => g.shell = true,
                _ => {}
            }
        }
        g
    }

    pub fn has(&self, s: Scope) -> bool {
        match s {
            Scope::Read => self.read,
            Scope::Write => self.write,
            Scope::Shell => self.shell,
        }
    }
}

/// A refusal or failure, in the closed error vocabulary of the MCP layer
/// (`invalid_argument`, `not_found`, `not_permitted`, `not_supported`,
/// `illegal_state`, `locked`, `too_many`, `unavailable`, `internal_error`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub code: &'static str,
    pub message: String,
    pub fix: Option<String>,
}

impl Problem {
    pub fn new(code: &'static str, message: impl Into<String>) -> Problem {
        Problem {
            code,
            message: message.into(),
            fix: None,
        }
    }

    pub fn fix(mut self, f: impl Into<String>) -> Problem {
        self.fix = Some(f.into());
        self
    }
}

/// One typed op of a plugin (devices.md §4.1).
#[derive(Clone, Debug)]
pub struct OpSpec {
    /// `ha.dashboard.set`: the plugin's short name, then dotted words.
    pub name: String,
    pub version: u32,
    pub door: Door,
    pub risk: Risk,
    /// One line for the ops catalogue.
    pub summary: String,
    /// The arguments as a JSON schema (checked by [`crate::schema`]).
    pub args: Value,
    /// The preview changes state (an HA config flow): it needs the write
    /// scope like the op itself.
    pub preview_writes: bool,
    /// The plugin can undo it from the snapshot it saves.
    pub undoable: bool,
    /// The least time between two runs on one device, in ms (0 = none).
    /// R2 ops use it as their rate limit (one reboot per 10 minutes).
    pub min_interval_ms: u64,
    /// The longest the op can take, in ms: the hold on the device lives this
    /// long plus a margin, so it cannot lapse under a running op.
    pub timeout_ms: u64,
    /// A read that still leaves one ledger record (who, the arguments, the
    /// summary; never the data), like a log read.
    pub audited: bool,
    /// Only local callers may run it (not the remote connector).
    pub local_only: bool,
}

impl OpSpec {
    pub fn new(name: &str, door: Door, risk: Risk, summary: &str) -> OpSpec {
        OpSpec {
            name: name.to_owned(),
            version: 1,
            door,
            risk,
            summary: summary.to_owned(),
            args: serde_json::json!({"type": "object", "additionalProperties": false, "properties": {}}),
            preview_writes: false,
            undoable: false,
            min_interval_ms: 0,
            timeout_ms: 30_000,
            audited: false,
            local_only: false,
        }
    }

    pub fn audited(mut self) -> OpSpec {
        self.audited = true;
        self
    }

    pub fn local_only(mut self) -> OpSpec {
        self.local_only = true;
        self
    }

    pub fn args(mut self, schema: Value) -> OpSpec {
        self.args = schema;
        self
    }

    pub fn undoable(mut self) -> OpSpec {
        self.undoable = true;
        self
    }

    pub fn min_interval_ms(mut self, ms: u64) -> OpSpec {
        self.min_interval_ms = ms;
        self
    }

    pub fn timeout_ms(mut self, ms: u64) -> OpSpec {
        self.timeout_ms = ms;
        self
    }

    pub fn preview_writes(mut self) -> OpSpec {
        self.preview_writes = true;
        self
    }

    /// The scope the op needs: its class's, or write if its preview writes.
    pub fn scope(&self) -> Scope {
        let s = self.risk.scope();
        if self.preview_writes && s == Scope::Read {
            Scope::Write
        } else {
            s
        }
    }
}

/// What a plugin shows before an op runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    /// One sentence: what will happen.
    pub summary: String,
    /// The diff or details, as JSON.
    pub details: Value,
}

/// What an op did.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub summary: String,
    pub data: Value,
    /// The state before the write, for undo. `None` for reads.
    pub snapshot: Option<Value>,
}

/// A secret value. It has no `Display`, and its `Debug` shows nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(v: impl Into<String>) -> Secret {
        Secret(v.into())
    }

    /// The value, for the one place that must send it to the device.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Where credentials come from. The hub names them; plugins ask for them
/// by name. Values never travel anywhere else.
pub trait Credentials: Send + Sync {
    fn has(&self, name: &str) -> bool;
    fn get(&self, name: &str) -> Option<Secret>;
    /// Every value the masker must hide: the live ones and the ones rotated
    /// out lately. Only the masker reads this.
    fn secret_values(&self) -> Vec<String> {
        Vec::new()
    }
}

/// No credentials at all.
pub struct NoCredentials;

impl Credentials for NoCredentials {
    fn has(&self, _: &str) -> bool {
        false
    }
    fn get(&self, _: &str) -> Option<Secret> {
        None
    }
}

/// What a plugin sees while it works on one device.
pub struct Ctx<'a> {
    pub device: &'a DeviceConfig,
    pub creds: &'a dyn Credentials,
    pub now_ms: i64,
}

/// What one health check of a plugin found (docs/design/plugins.md).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// The plugin has no such check (a plain device): the level is skipped.
    Skip,
    Ok,
    /// Failed, with a short reason that is safe to show (no secrets).
    Failed(String),
}

/// A device plugin (devices.md §4.1). Ops are typed; the hub checks the
/// scope, the arguments and the rate limit before any method here runs.
pub trait DevicePlugin: Send + Sync {
    /// The plugin name used in `[[device]] plugin = ...`.
    fn kind(&self) -> &'static str;
    fn doors(&self) -> &[DoorSpec];
    fn ops(&self) -> &[OpSpec];
    /// The credential names a device of this plugin may use, with what each is.
    fn credentials(&self) -> &[&'static str] {
        &[]
    }
    /// Check the plugin's own config sections.
    fn check_settings(&self, _cfg: &DeviceConfig) -> Result<(), String> {
        Ok(())
    }
    /// The class of a call that is not a typed op (a proxied tool, a generic
    /// service call). Unknown means R2: logged, previewed and rate-limited,
    /// never refused (devices.md §4.3).
    fn classify(&self, _op: &str, _args: &Value) -> Risk {
        Risk::R2Service
    }
    /// What the op would do. Reads only, unless the op says `preview_writes`.
    fn preview(&self, cx: &Ctx<'_>, op: &OpSpec, args: &Value) -> Result<Preview, Problem>;
    /// The state the op is about to change, saved before every write.
    fn snapshot(
        &self,
        _cx: &Ctx<'_>,
        _op: &OpSpec,
        _args: &Value,
    ) -> Result<Option<Value>, Problem> {
        Ok(None)
    }
    /// Do it.
    fn run(&self, cx: &Ctx<'_>, op: &OpSpec, args: &Value) -> Result<Outcome, Problem>;
    /// Put back what [`DevicePlugin::snapshot`] saved. A plugin that sets
    /// `undoable` on an op must implement this.
    fn undo(&self, _cx: &Ctx<'_>, op: &OpSpec, _snapshot: &Value) -> Result<Outcome, Problem> {
        Err(Problem::new(
            "not_supported",
            format!("{} cannot be undone", op.name),
        ))
    }

    // ---- health (docs/design/plugins.md): every method has a plain default,
    // so a plugin that adds nothing still gets the reachability check.

    /// Is the key still accepted? One cheap authenticated call.
    fn check_auth(&self, _cx: &Ctx<'_>) -> Step {
        Step::Skip
    }
    /// Can it do its job? One small real read.
    fn check_read(&self, _cx: &Ctx<'_>) -> Step {
        Step::Skip
    }
    /// How old is the last good reading, in ms? `None`: the plugin has no
    /// readings, so freshness is not judged.
    fn last_good_age_ms(&self, _cx: &Ctx<'_>) -> Option<u64> {
        None
    }
    /// `Some(what)` while the device is being updated or restarted on
    /// purpose: it shows "Updating", not broken.
    fn updating(&self, _cx: &Ctx<'_>) -> Option<String> {
        None
    }
    /// At most one device of this plugin per box (the box itself).
    fn one_per_box(&self) -> bool {
        false
    }
    /// The device's software version, for the details view.
    fn health_version(&self, _cx: &Ctx<'_>) -> Option<String> {
        None
    }
}
