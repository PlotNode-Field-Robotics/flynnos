//! The hub: the registry of devices and the op router (devices.md §3, §4.4,
//! §5). Checks happen in this order, before any plugin method runs: the
//! device and op exist, the door is configured, the class is allowed yet,
//! the caller's scope covers the op, the arguments fit the op's schema.

use crate::config::DeviceConfig;
use crate::holds::DeviceHolds;
use crate::mask::Masker;
use crate::plugin::{
    Credentials, Ctx, DevicePlugin, Door, Grant, OpSpec, Outcome, Preview, Problem, Risk,
};
use crate::schema;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Why the hub would not start.
#[derive(Debug, PartialEq, Eq)]
pub enum HubError {
    /// A device names a plugin nobody registered.
    UnknownPlugin { device: String, plugin: String },
    /// The plugin refused its own config section.
    Settings { device: String, message: String },
    /// A plugin is malformed (duplicate or bad op name, a door it does not
    /// have, an unsupported schema keyword, two plugins with one name).
    Plugin { plugin: String, message: String },
}

impl std::fmt::Display for HubError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HubError::UnknownPlugin { device, plugin } => {
                write!(f, "device {device}: no plugin named {plugin:?}")
            }
            HubError::Settings { device, message } => write!(f, "device {device}: {message}"),
            HubError::Plugin { plugin, message } => write!(f, "plugin {plugin}: {message}"),
        }
    }
}

impl std::error::Error for HubError {}

struct Device {
    cfg: DeviceConfig,
    plugin: Arc<dyn DevicePlugin>,
}

/// A device call as the caller wrote it.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    pub device: &'a str,
    pub action: &'a str,
    pub args: &'a Value,
}

/// A call that passed every check, with its preview.
#[derive(Clone, Debug)]
pub struct Checked {
    pub device: String,
    pub op: OpSpec,
    pub preview: Preview,
}

/// The device hub.
pub struct Hub {
    devices: BTreeMap<String, Device>,
    creds: Arc<dyn Credentials>,
    holds: DeviceHolds,
    /// (device, op) -> when it last started, for the per-op rate limit.
    last: Mutex<BTreeMap<(String, String), i64>>,
    /// Where those times are kept, so a restart does not reset the limits.
    rate_file: Option<std::path::PathBuf>,
}

fn valid_op_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.split('.').all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        && s.contains('.')
}

impl Hub {
    /// Keep the per-op rate-limit times in `path` (loaded now, written at
    /// every start of a limited op), so a restart does not reset them. A file
    /// that cannot be read is ignored: limits then start empty.
    ///
    /// Limits are per (device, op). Two `[[device]]` entries that point at the
    /// same host are two devices to the hub and limit separately: give one
    /// host one entry.
    pub fn persist_rates(mut self, path: std::path::PathBuf) -> Hub {
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&text)
        {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            for (k, v) in m {
                if let (Some((d, o)), Some(t)) = (k.split_once('\n'), v.as_i64()) {
                    last.insert((d.to_owned(), o.to_owned()), t);
                }
            }
        }
        self.rate_file = Some(path);
        self
    }

    fn save_rates(&self, last: &BTreeMap<(String, String), i64>) {
        let Some(path) = &self.rate_file else { return };
        let m: serde_json::Map<String, Value> = last
            .iter()
            .map(|((d, o), t)| (format!("{d}\n{o}"), json!(t)))
            .collect();
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, Value::Object(m).to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    /// Build the registry. Refuses, changing nothing, on any mistake.
    pub fn new(
        plugins: Vec<Arc<dyn DevicePlugin>>,
        configs: Vec<DeviceConfig>,
        creds: Arc<dyn Credentials>,
    ) -> Result<Hub, HubError> {
        let mut by_kind: BTreeMap<&'static str, Arc<dyn DevicePlugin>> = BTreeMap::new();
        for p in plugins {
            let bad = |m: String| HubError::Plugin {
                plugin: p.kind().to_owned(),
                message: m,
            };
            let mut seen = std::collections::BTreeSet::new();
            for o in p.ops() {
                if !valid_op_name(&o.name) {
                    return Err(bad(format!(
                        "op name {:?} is not dotted lower-case words",
                        o.name
                    )));
                }
                if !seen.insert(o.name.clone()) {
                    return Err(bad(format!("op {} is listed twice", o.name)));
                }
                if !p.doors().iter().any(|d| d.door == o.door) {
                    return Err(bad(format!(
                        "op {} uses a door the plugin does not have",
                        o.name
                    )));
                }
                schema::supported(&o.args).map_err(|e| bad(format!("op {}: {e}", o.name)))?;
            }
            if by_kind.insert(p.kind(), p.clone()).is_some() {
                return Err(bad("two plugins have this name".into()));
            }
        }
        let mut devices: BTreeMap<String, Device> = BTreeMap::new();
        for cfg in configs {
            let plugin = by_kind
                .get(cfg.plugin.as_str())
                .ok_or_else(|| HubError::UnknownPlugin {
                    device: cfg.id.clone(),
                    plugin: cfg.plugin.clone(),
                })?
                .clone();
            if plugin.one_per_box()
                && let Some(other) = devices.values().find(|o| o.cfg.plugin == cfg.plugin)
            {
                return Err(HubError::Settings {
                    device: cfg.id.clone(),
                    message: format!(
                        "only one [[device]] may use plugin {:?} (device {} already does)",
                        cfg.plugin, other.cfg.id
                    ),
                });
            }
            plugin
                .check_settings(&cfg)
                .map_err(|message| HubError::Settings {
                    device: cfg.id.clone(),
                    message,
                })?;
            if let Some(c) = cfg.native.as_ref().and_then(|n| n.credential.as_ref())
                && !plugin.credentials().contains(&c.as_str())
                && !plugin.credentials().is_empty()
            {
                return Err(HubError::Settings {
                    device: cfg.id.clone(),
                    message: format!("credential {c:?} is not one this plugin uses"),
                });
            }
            devices.insert(cfg.id.clone(), Device { cfg, plugin });
        }
        Ok(Hub {
            devices,
            creds,
            holds: DeviceHolds::new(),
            last: Mutex::new(BTreeMap::new()),
            rate_file: None,
        })
    }

    /// A masker for what the secrets store holds right now (built per call:
    /// the store can change under a running service).
    pub fn masker(&self) -> Masker {
        Masker::new(self.creds.secret_values())
    }

    fn mask_problem(m: &Masker, mut p: Problem) -> Problem {
        p.message = m.text(&p.message);
        p.fix = p.fix.map(|f| m.text(&f));
        p
    }

    /// The holds on the devices: one write at a time on each.
    pub fn holds(&self) -> &DeviceHolds {
        &self.holds
    }

    pub fn device_ids(&self) -> impl Iterator<Item = &str> {
        self.devices.keys().map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    /// The plugin's health checks for one device (docs/design/plugins.md),
    /// or `None` for an id that is no device. Each call asks the plugin; a
    /// slow plugin makes it slow, so call it off the request path.
    pub fn checks(&self, id: &str, now_ms: i64) -> Option<crate::health::HubChecks<'_>> {
        let d = self.devices.get(id)?;
        Some(crate::health::HubChecks::new(
            &*d.plugin,
            Ctx {
                device: &d.cfg,
                creds: &*self.creds,
                now_ms,
            },
        ))
    }

    /// The config of one device.
    pub fn device_config(&self, id: &str) -> Option<&DeviceConfig> {
        self.devices.get(id).map(|d| &d.cfg)
    }

    fn door_configured(d: &Device, door: Door) -> bool {
        match door {
            Door::Native => d.cfg.native.is_some(),
            Door::Ssh => d.cfg.ssh.is_some(),
            Door::Local => d.plugin.doors().iter().any(|s| s.door == Door::Local),
        }
    }

    // ----------------------------------------------------------------- reads

    /// `get @devices`, `get @device/<id>`, `.../ops`, `.../ops/<op>`: the
    /// `fields` of the registry item, or `None` for an id that is none of
    /// these or names no device. Callers check `devices:read` first.
    pub fn read(&self, id: &str) -> Option<Value> {
        if id == "@devices" {
            return Some(self.list());
        }
        let rest = id.strip_prefix("@device/")?;
        let mut parts = rest.splitn(3, '/');
        let dev = self.devices.get(parts.next()?)?;
        match (parts.next(), parts.next()) {
            (None, _) => Some(Self::summary(dev)),
            (Some("ops"), None) => Some(Self::ops_list(dev)),
            (Some("ops"), Some(op)) => dev
                .plugin
                .ops()
                .iter()
                .find(|o| o.name == op)
                .map(|o| Self::op_full(dev, o)),
            _ => None,
        }
    }

    fn list(&self) -> Value {
        let rows: Vec<Value> = self
            .devices
            .values()
            .map(|d| {
                let doors: Vec<&str> = [Door::Native, Door::Ssh, Door::Local]
                    .into_iter()
                    .filter(|x| Self::door_configured(d, *x))
                    .map(Door::as_str)
                    .collect();
                json!({"id": d.cfg.id, "plugin": d.cfg.plugin, "doors": doors, "ops": d.plugin.ops().len()})
            })
            .collect();
        json!({
            "count": rows.len(),
            "devices": rows,
            "next": "get @device/<id> for its summary; plan {op:\"device\", device, action, args, why} to act",
        })
    }

    fn summary(d: &Device) -> Value {
        let doors: Vec<Value> = d
            .plugin
            .doors()
            .iter()
            .map(|s| json!({"door": s.door.as_str(), "via": s.via, "configured": Self::door_configured(d, s.door)}))
            .collect();
        let mut groups: BTreeMap<String, (usize, std::collections::BTreeSet<&'static str>)> =
            BTreeMap::new();
        for o in d.plugin.ops() {
            let g = o.name.rsplit_once('.').map_or(o.name.as_str(), |(a, _)| a);
            let e = groups.entry(g.to_owned()).or_default();
            e.0 += 1;
            e.1.insert(o.risk.as_str());
        }
        let groups: Vec<Value> = groups
            .into_iter()
            .map(|(g, (n, r))| json!({"group": g, "ops": n, "risks": r}))
            .collect();
        let creds: Vec<Value> = d
            .cfg
            .native
            .as_ref()
            .and_then(|n| n.credential.as_ref())
            .map(|c| json!({"name": c}))
            .into_iter()
            .collect();
        json!({
            "id": d.cfg.id,
            "plugin": d.cfg.plugin,
            "doors": doors,
            "credentials": creds,
            "ops": d.plugin.ops().len(),
            "groups": groups,
            "next": format!("get @device/{}/ops for op names; .../ops/<op> for one op's arguments", d.cfg.id),
        })
    }

    fn ops_list(d: &Device) -> Value {
        let ops: Vec<Value> = d
            .plugin
            .ops()
            .iter()
            .map(|o| json!({"op": o.name, "risk": o.risk.as_str(), "door": o.door.as_str(), "hint": o.summary}))
            .collect();
        json!({"device": d.cfg.id, "count": ops.len(), "ops": ops})
    }

    fn op_full(d: &Device, o: &OpSpec) -> Value {
        json!({
            "device": d.cfg.id,
            "op": o.name,
            "version": o.version,
            "door": o.door.as_str(),
            "risk": o.risk.as_str(),
            "scope": o.scope().as_str(),
            "preview_writes": o.preview_writes,
            "undoable": o.undoable,
            "min_interval_s": o.min_interval_ms / 1000,
            "summary": o.summary,
            "args": o.args,
        })
    }

    // ------------------------------------------------------------------ ops

    fn find(&self, call: &Call<'_>) -> Result<(&Device, &OpSpec), Problem> {
        let d = self.devices.get(call.device).ok_or_else(|| {
            Problem::new("not_found", format!("no device {:?}", call.device))
                .fix("get @devices lists the devices")
        })?;
        let o = d
            .plugin
            .ops()
            .iter()
            .find(|o| o.name == call.action)
            .ok_or_else(|| {
                Problem::new(
                    "not_found",
                    format!("device {} has no op {:?}", call.device, call.action),
                )
                .fix(format!("get @device/{}/ops lists its ops", call.device))
            })?;
        Ok((d, o))
    }

    /// Everything that must hold before a preview or a run, in order. The
    /// scope is judged per op type: reads need `devices:read`, writes
    /// (and writing previews) `devices:write`, shell `devices:shell`.
    fn gate<'h>(
        &'h self,
        grant: &Grant,
        call: &Call<'_>,
    ) -> Result<(&'h Device, &'h OpSpec), Problem> {
        let (d, o) = self.find(call)?;
        if !Self::door_configured(d, o.door) {
            let fix = match o.door {
                Door::Native => "add [device.native] to its [[device]] section".to_owned(),
                Door::Ssh => "add [device.ssh] to its [[device]] section".to_owned(),
                Door::Local => format!(
                    "the {} plugin has no local door: use a plugin that runs on this box",
                    d.cfg.plugin
                ),
            };
            return Err(Problem::new(
                "not_supported",
                format!(
                    "device {} has no {} door configured",
                    call.device,
                    o.door.as_str()
                ),
            )
            .fix(fix));
        }
        match o.risk {
            Risk::Shell => {
                return Err(Problem::new(
                    "not_supported",
                    "shell commands are their own tool, which is not built yet",
                ));
            }
            Risk::R3Secret => {
                // checked before anything can preview: a preview would see
                // the secret's arguments
                return Err(Problem::new(
                    "not_supported",
                    "secret ops go through the secrets tools only, not the device hub",
                ));
            }
            Risk::Eg4Setting => {
                return Err(Problem::new(
                    "not_supported",
                    "EG4 settings need the approval gate, which is not built yet; nothing was sent",
                ));
            }
            _ => {}
        }
        if o.local_only && grant.remote {
            return Err(Problem::new(
                "not_permitted",
                format!(
                    "{} is for local callers (the SSH bridge or PORTAL), not the remote connector; nothing was done",
                    o.name
                ),
            ));
        }
        let need = o.scope();
        if !grant.has(need) {
            return Err(Problem::new(
                "not_permitted",
                format!(
                    "this connection's grant does not include {}; nothing was done",
                    need.as_str()
                ),
            ));
        }
        let bad = schema::check(&o.args, call.args);
        if !bad.is_empty() {
            let list: Vec<String> = bad
                .iter()
                .map(|b| format!("{} {}", b.at, b.message))
                .collect();
            return Err(
                Problem::new("invalid_argument", list.join("; ")).fix(format!(
                    "get @device/{}/ops/{} shows the arguments",
                    call.device, o.name
                )),
            );
        }
        Ok((d, o))
    }

    /// The checks that need no device contact: the op exists, its door is
    /// configured, its class is open, the grant covers it, the arguments
    /// fit. Apply runs this for every op of a plan before it runs any.
    pub fn authorize(&self, grant: &Grant, call: &Call<'_>) -> Result<(), Problem> {
        self.gate_masked(grant, call).map(|_| ())
    }

    /// [`gate`], with a secret an argument put into its message removed.
    fn gate_masked<'h>(
        &'h self,
        grant: &Grant,
        call: &Call<'_>,
    ) -> Result<(&'h Device, &'h OpSpec), Problem> {
        self.gate(grant, call)
            .map_err(|p| Self::mask_problem(&self.masker(), p))
    }

    /// Check a call and preview it. Nothing is changed (unless the op's
    /// preview writes, which needs the write scope, as `gate` checks).
    pub fn check(&self, grant: &Grant, call: &Call<'_>, now_ms: i64) -> Result<Checked, Problem> {
        let (d, o) = self.gate_masked(grant, call)?;
        let cx = Ctx {
            device: &d.cfg,
            creds: &*self.creds,
            now_ms,
        };
        let m = self.masker();
        let mut preview = d
            .plugin
            .preview(&cx, o, call.args)
            .map_err(|p| Self::mask_problem(&m, p))?;
        preview.summary = m.text(&preview.summary);
        preview.details = m.json(&preview.details);
        Ok(Checked {
            device: d.cfg.id.clone(),
            op: o.clone(),
            preview,
        })
    }

    /// Run a call: the same checks again (a plan can be old, and the grant
    /// can have changed), the op's rate limit, a snapshot of what it will
    /// change, then the op.
    pub fn run(&self, grant: &Grant, call: &Call<'_>, now_ms: i64) -> Result<Outcome, Problem> {
        let (d, o) = self.gate_masked(grant, call)?;
        let key = (d.cfg.id.clone(), o.name.clone());
        if o.min_interval_ms > 0 {
            let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(t) = last.get(&key)
                && now_ms < t + o.min_interval_ms as i64
            {
                let wait = (t + o.min_interval_ms as i64 - now_ms) / 1000 + 1;
                return Err(Problem::new(
                    "too_many",
                    format!(
                        "{} on {} ran recently; it can run once per {} s",
                        o.name,
                        d.cfg.id,
                        o.min_interval_ms / 1000
                    ),
                )
                .fix(format!("try again in about {wait} s")));
            }
            // stamped below, once the op ran (or may still be running): a
            // refused or failed start does not use up the window. Two runs
            // cannot race past this check: a write holds the device.
        }
        let cx = Ctx {
            device: &d.cfg,
            creds: &*self.creds,
            now_ms,
        };
        let m = self.masker();
        let snap = if o.risk.writes() {
            d.plugin
                .snapshot(&cx, o, call.args)
                .map_err(|p| Self::mask_problem(&m, p))?
        } else {
            None
        };
        let ran = d.plugin.run(&cx, o, call.args);
        if o.min_interval_ms > 0
            && matches!(
                &ran,
                Ok(_)
                    | Err(Problem {
                        code: "timeout",
                        ..
                    })
            )
        {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            last.insert(key, now_ms);
            self.save_rates(&last);
        }
        let mut out = ran.map_err(|p| Self::mask_problem(&m, p))?;
        if out.snapshot.is_none() {
            out.snapshot = snap;
        }
        // Everything that leaves the hub passes the masker, before any cut
        // to size. A snapshot is raw (undo needs the exact bytes), so one
        // that holds a secret is dropped instead of masked.
        out.summary = m.text(&out.summary);
        out.data = m.json(&out.data);
        if out.snapshot.as_ref().is_some_and(|s| m.json(s) != *s) {
            out.snapshot = None;
            out.summary.push_str(" (no snapshot: it held a secret)");
        }
        Ok(out)
    }

    /// Put back the state a write's snapshot holds.
    pub fn undo(
        &self,
        grant: &Grant,
        call: &Call<'_>,
        snapshot: &Value,
        now_ms: i64,
    ) -> Result<Outcome, Problem> {
        let (d, o) = self.gate_masked(grant, call)?;
        if !o.undoable {
            return Err(Problem::new(
                "not_supported",
                format!("{} cannot be undone", o.name),
            ));
        }
        let cx = Ctx {
            device: &d.cfg,
            creds: &*self.creds,
            now_ms,
        };
        let m = self.masker();
        let mut out = d
            .plugin
            .undo(&cx, o, snapshot)
            .map_err(|p| Self::mask_problem(&m, p))?;
        out.summary = m.text(&out.summary);
        out.data = m.json(&out.data);
        out.snapshot = None;
        Ok(out)
    }
}
