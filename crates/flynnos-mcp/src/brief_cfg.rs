//! Filling [`BriefCfg`] from the owner's `[sextant]` settings and the card key.
//!
//! The service parses its config file and holds the secrets store, so it
//! builds the [`BriefCfg`] itself ([`build`]). A hub forked per SSH client
//! has neither the parser nor a handle on the service, so the service leaves
//! the plain settings in `<data>/sextant/brief.json` ([`BriefFile`], no key
//! material, mode 0644) and the hub reads that file ([`for_hub`]) and loads
//! the key from the same secrets directory the service uses. A missing file
//! or key falls back to the defaults and an unsigned card, never an error.

use crate::brief::BriefCfg;
use crate::keyid::KeyMode;
use flynnos_devices::plugin::Credentials;
use flynnos_devices::secrets::SecretStore;
use flynnos_sextant::card::{CardKey, Seed};
use flynnos_sextant::gate::GateMode;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The settings file the service writes beside the day files.
pub const BRIEF_FILE: &str = "brief.json";
/// Present while `[sextant] ssh_identity = "enforce"`: a hub that sees it
/// stays in enforce even when `brief.json` is missing or unreadable (fail
/// closed, never a silent drop to warn).
pub const SSH_ENFORCE_FILE: &str = "ssh_enforce";
/// The sextant store directory under the data dir.
pub const SEXTANT_DIR: &str = "sextant";
/// The secret values directory under the data dir (the service's layout).
pub const SECRET_VALUES: [&str; 2] = ["secrets", "values"];
/// The default NAME of the card key secret.
pub const DEFAULT_CARD_KEY: &str = "sextant-card-key";
/// The file is a few hundred bytes; anything larger is not ours.
const MAX_FILE_BYTES: u64 = 16 * 1024;
/// The most principal names read from the file.
const MAX_PRINCIPALS: usize = 32;
/// The most replaced keys read from the file.
const MAX_PREV_KEYS: usize = 16;
/// The longest kid or public key text read from the file.
const MAX_KEY_TEXT: usize = 128;
/// The longest path read from the file.
const MAX_PATH_TEXT: usize = 1024;

/// The `[sextant]` keys that `brief` uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BriefFile {
    pub goal: String,
    pub budget_default: usize,
    pub gate: GateMode,
    pub principals: Vec<String>,
    pub drift_quiet: u64,
    /// Minutes of quiet after which another session is not listed in `others`.
    pub peers_window_min: u32,
    /// The NAME of the card key secret (never the key).
    pub card_key: String,
    /// Gate: minutes since the last brief before a write is stale.
    pub stale_after_min: u32,
    /// Gate: foreign events since the cursor before a write is stale.
    pub stale_after_events: u64,
    /// Agents the gate never refuses.
    pub exempt_agents: Vec<String>,
    /// Replaced card keys, oldest first: `(kid, public key)`. Public halves
    /// only, never a seed.
    pub prev_keys: Vec<(String, String)>,
    /// `[records].rule_scopes`: principal to rule scopes.
    pub rule_scopes: Vec<(String, Vec<String>)>,
    /// `[records].handoff_expire_h`.
    pub handoff_expire_h: u64,
    /// `[sextant].ssh_identity`.
    pub key_identity: KeyMode,
    /// `[sextant].ssh_keys`: `(agent, SHA256 fingerprint)`. Public fingerprints
    /// only.
    pub keys: Vec<(String, String)>,
    /// `[sextant].periscope_state`: PERISCOPE's saved `state.json` (an
    /// absolute path). `None`: no `github` block.
    pub periscope_state: Option<PathBuf>,
    /// `[sextant].portal_origin` (FT-477): the origin the cockpit links to.
    /// Only a [`valid_origin`](crate::apps::valid_origin) is kept.
    pub portal_origin: Option<String>,
    /// `[sextant].open_pr_cap` (FT-1130): `0` is off.
    pub open_pr_cap: u32,
}

impl Default for BriefFile {
    fn default() -> Self {
        let d = BriefCfg::default();
        BriefFile {
            goal: String::new(),
            budget_default: d.budget_default,
            gate: d.gate,
            principals: Vec::new(),
            drift_quiet: d.drift_quiet,
            peers_window_min: d.peers_window_min,
            card_key: DEFAULT_CARD_KEY.to_string(),
            stale_after_min: d.stale_after_min,
            stale_after_events: d.stale_after_events,
            exempt_agents: Vec::new(),
            prev_keys: Vec::new(),
            rule_scopes: d.rule_scopes,
            handoff_expire_h: d.handoff_expire_h,
            key_identity: d.keys.mode,
            keys: Vec::new(),
            periscope_state: None,
            portal_origin: None,
            open_pr_cap: 0,
        }
    }
}

impl BriefFile {
    pub fn to_json(&self) -> String {
        let mut v = json!({
            "v": 1,
            "goal": self.goal,
            "budget_default": self.budget_default,
            "gate": self.gate.as_str(),
            "principals": self.principals,
            "drift_quiet": self.drift_quiet,
            "peers_window_min": self.peers_window_min,
            "card_key": self.card_key,
            "stale_after_min": self.stale_after_min,
            "stale_after_events": self.stale_after_events,
            "exempt_agents": self.exempt_agents,
            "prev": self.prev_keys
                .iter()
                .map(|(kid, pubkey)| json!({"kid": kid, "pubkey": pubkey}))
                .collect::<Vec<_>>(),
            "rule_scopes": self.rule_scopes
                .iter()
                .map(|(n, s)| (n.clone(), json!(s)))
                .collect::<serde_json::Map<String, Value>>(),
            "handoff_expire_h": self.handoff_expire_h,
            "ssh_identity": self.key_identity.as_str(),
            "ssh_keys": self.keys
                .iter()
                .map(|(a, fp)| (a.clone(), json!(fp)))
                .collect::<serde_json::Map<String, Value>>(),
        });
        // written only when set, so a file without it reads exactly as before
        if let Some(p) = &self.periscope_state {
            v["periscope_state"] = json!(p.to_string_lossy());
        }
        if self.open_pr_cap > 0 {
            v["open_pr_cap"] = json!(self.open_pr_cap);
        }
        if let Some(o) = &self.portal_origin {
            v["portal_origin"] = json!(o);
        }
        v.to_string() + "\n"
    }

    /// Parse leniently: a wrong or missing key takes its default.
    pub fn from_json(text: &str) -> BriefFile {
        let mut f = BriefFile::default();
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return f;
        };
        if let Some(g) = v["goal"].as_str() {
            f.goal = g.to_string();
        }
        if let Some(b) = v["budget_default"].as_u64() {
            f.budget_default = usize::try_from(b).unwrap_or(f.budget_default);
        }
        if let Some(g) = v["gate"].as_str().and_then(GateMode::parse) {
            f.gate = g;
        }
        if let Some(p) = v["principals"].as_array() {
            f.principals = p
                .iter()
                .filter_map(Value::as_str)
                .take(MAX_PRINCIPALS)
                .map(str::to_string)
                .collect();
        }
        if let Some(d) = v["drift_quiet"].as_u64() {
            f.drift_quiet = d;
        }
        if let Some(m) = v["peers_window_min"]
            .as_u64()
            .and_then(|m| u32::try_from(m).ok())
        {
            f.peers_window_min = m;
        }
        if let Some(k) = v["card_key"].as_str().filter(|k| !k.is_empty()) {
            f.card_key = k.to_string();
        }
        if let Some(m) = v["stale_after_min"]
            .as_u64()
            .and_then(|m| u32::try_from(m).ok())
        {
            f.stale_after_min = m;
        }
        if let Some(e) = v["stale_after_events"].as_u64() {
            f.stale_after_events = e;
        }
        if let Some(p) = v["exempt_agents"].as_array() {
            f.exempt_agents = p
                .iter()
                .filter_map(Value::as_str)
                .take(MAX_PRINCIPALS)
                .map(str::to_string)
                .collect();
        }
        if let Some(m) = v["rule_scopes"].as_object() {
            f.rule_scopes = m
                .iter()
                .take(MAX_PRINCIPALS)
                .map(|(n, s)| {
                    let scopes = s
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .take(MAX_PRINCIPALS)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    (n.clone(), scopes)
                })
                .collect();
        }
        if let Some(h) = v["handoff_expire_h"].as_u64() {
            f.handoff_expire_h = h;
        }
        if let Some(m) = v["ssh_identity"].as_str().and_then(KeyMode::parse) {
            f.key_identity = m;
        }
        if let Some(m) = v["ssh_keys"].as_object() {
            f.keys = m
                .iter()
                .filter_map(|(a, fp)| {
                    let fp = fp.as_str().filter(|f| crate::keyid::valid_fp(f))?;
                    let ok = crate::cli::ok_local_agent(a) || a == crate::cli::HUMAN_NAME;
                    ok.then(|| (a.clone(), fp.to_string()))
                })
                .take(MAX_PRINCIPALS)
                .collect();
        }
        if let Some(p) = v["periscope_state"]
            .as_str()
            .filter(|p| p.len() <= MAX_PATH_TEXT)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            f.periscope_state = Some(p);
        }
        if let Some(n) = v["open_pr_cap"].as_u64().filter(|n| *n <= 1000) {
            f.open_pr_cap = n as u32;
        }
        if let Some(o) = v["portal_origin"]
            .as_str()
            .filter(|o| crate::apps::valid_origin(o))
        {
            f.portal_origin = Some(o.to_string());
        }
        if let Some(p) = v["prev"].as_array() {
            f.prev_keys = p
                .iter()
                .filter_map(|e| {
                    let kid = e["kid"].as_str().filter(|t| t.len() <= MAX_KEY_TEXT)?;
                    let pubkey = e["pubkey"].as_str().filter(|t| t.len() <= MAX_KEY_TEXT)?;
                    Some((kid.to_string(), pubkey.to_string()))
                })
                .take(MAX_PREV_KEYS)
                .collect();
        }
        f
    }

    /// Read `<sextant dir>/brief.json`; `None` when absent, unreadable or
    /// oversize.
    pub fn read(sextant_dir: &Path) -> Option<BriefFile> {
        let p = sextant_dir.join(BRIEF_FILE);
        if std::fs::metadata(&p).ok()?.len() > MAX_FILE_BYTES {
            return None;
        }
        Some(BriefFile::from_json(&std::fs::read_to_string(p).ok()?))
    }
}

/// The `brief` configuration for these settings and this key (`None`: the
/// card is served unsigned). Rules come from the `rule` records
/// ([`RecordRules`](flynnos_records::RecordRules)): only live, owner-confirmed
/// rules whose hash matches reach `brief` and the card.
pub fn build(f: &BriefFile, key: Option<Arc<CardKey>>) -> BriefCfg {
    let mut c = BriefCfg::default().with_goal(&f.goal);
    c.budget_default = f.budget_default;
    c.gate = f.gate;
    c.principals = f.principals.clone();
    c.drift_quiet = f.drift_quiet;
    c.peers_window_min = f.peers_window_min;
    c.card_key = key;
    c.stale_after_min = f.stale_after_min;
    c.stale_after_events = f.stale_after_events;
    c.exempt_agents = f.exempt_agents.clone();
    c.prev_keys = f.prev_keys.clone();
    c.rules = Arc::new(flynnos_records::RecordRules);
    c.rule_scopes = f.rule_scopes.clone();
    c.handoff_expire_h = f.handoff_expire_h;
    c.keys = crate::keyid::KeyTable {
        mode: f.key_identity,
        keys: f.keys.clone(),
    };
    c.periscope_state = f.periscope_state.clone();
    c.portal_origin = f.portal_origin.clone();
    c.open_pr_cap = f.open_pr_cap;
    c
}

/// Why the key could not be used. Never carries key material.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyProblem {
    Missing,
    Unusable(&'static str),
}

/// Load the card key `name` from `creds`.
pub fn load_key(creds: &dyn Credentials, name: &str) -> Result<CardKey, KeyProblem> {
    if !creds.has(name) {
        return Err(KeyProblem::Missing);
    }
    let secret = creds
        .get(name)
        .ok_or(KeyProblem::Unusable("the secret cannot be read"))?;
    Seed::from_b64(secret.expose())
        .and_then(|s| CardKey::from_seed(&s))
        .map_err(|_| KeyProblem::Unusable("the secret is not a 32-byte seed"))
}

/// With the enforce marker present, the key check never runs below enforce:
/// a missing or older settings file then refuses SSH clients it cannot place
/// instead of letting them in.
pub fn enforce_floor(mut f: BriefFile, marker: bool) -> BriefFile {
    if marker && f.key_identity != KeyMode::Enforce {
        eprintln!(
            "flynnos-mcp: hub: ssh_identity is enforce (marker) but the settings file says {}: staying in enforce",
            f.key_identity.as_str()
        );
        f.key_identity = KeyMode::Enforce;
    }
    f
}

/// The configuration for a forked hub whose ledger lives in `data_dir`: the
/// service's `brief.json` and the key from the service's secrets directory.
/// Anything missing gives the defaults and an unsigned card; the one-line
/// notes go to stderr and never hold key material.
pub fn for_hub(data_dir: &Path) -> BriefCfg {
    let sx_dir = data_dir.join(SEXTANT_DIR);
    let file = BriefFile::read(&sx_dir);
    if file.is_none() {
        eprintln!("flynnos-mcp: hub: no sextant settings file: brief uses its defaults");
    }
    let file = enforce_floor(
        file.unwrap_or_default(),
        sx_dir.join(SSH_ENFORCE_FILE).exists(),
    );
    let values = SECRET_VALUES
        .iter()
        .fold(data_dir.to_path_buf(), |p, s| p.join(s));
    // Only open a store that exists: opening would create the directory.
    let key = if values.is_dir() {
        match SecretStore::open(&values) {
            Ok(s) => match load_key(&s, &file.card_key) {
                Ok(k) => Some(k),
                Err(KeyProblem::Missing) => {
                    eprintln!("flynnos-mcp: hub: no card key: the card is unsigned");
                    None
                }
                Err(KeyProblem::Unusable(why)) => {
                    eprintln!("flynnos-mcp: hub: card key unusable ({why}): the card is unsigned");
                    None
                }
            },
            Err(_) => {
                eprintln!("flynnos-mcp: hub: secrets store not opened: the card is unsigned");
                None
            }
        }
    } else {
        None
    };
    build(&file, key.map(Arc::new))
}
