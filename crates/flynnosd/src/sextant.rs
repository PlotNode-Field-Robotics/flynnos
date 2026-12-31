//! Orientation in the service: the operational store under `<data>/sextant`,
//! the signed anchor card file, and `flynnosd sextant keygen`.
//!
//! - The service opens the day-file store (`flynnos_sextant::FileStore`), which
//!   prunes at start; a daily tick prunes again at each day roll.
//! - `<data>/sextant/card.json` is the session-less card (no session, no
//!   actor), rewritten atomically when the ledger head moved and at most once a
//!   minute, for readers that cannot call MCP (the bridge, Shortcuts).
//! - The card key is a 32-byte seed in the secrets store, made by
//!   `flynnosd sextant keygen`. Only the key id and the public key are ever
//!   printed or logged. Without a key the card is served unsigned and the
//!   health endpoint says so.

use crate::cli::SextantCmd;
use crate::commands::Ctx;
use crate::config::Config;
use crate::devices::secret_paths;
use crate::grants::{Io, wipe};
use crate::logging;
use flynnos_devices::plugin::Credentials;
use flynnos_devices::secrets::SecretStore;
use flynnos_items::store::{Clock, OsRng, Rng, SystemClock};
use flynnos_platform::Shutdown;
use flynnos_sextant::Sextant;
use flynnos_sextant::card::{Card, CardInput, CardKey, CardSafe, Seed};
use flynnos_sextant::rules::RuleRow;
use flynnos_sextant::store::{FileStore, day_of};
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// The operational store's directory under the data dir.
pub const SEXTANT_DIR: &str = "sextant";
/// The session-less card, beside the day files.
pub const CARD_FILE: &str = "card.json";
/// The public keys of replaced card keys (`prev`), beside the day files.
pub const PREV_FILE: &str = "card-keys.json";
/// The card file is rewritten at most this often.
pub const CARD_MIN_INTERVAL_MS: i64 = 60_000;
/// How often the card thread looks at the ledger head.
const TICK: Duration = Duration::from_secs(10);
/// The secret kind a card key is stored under (the store's own kind list has
/// no more specific one).
const KEY_KIND: &str = "key";

pub fn dir(data: &Path) -> PathBuf {
    data.join(SEXTANT_DIR)
}

fn now_ms() -> i64 {
    SystemClock.now_ms()
}

/// What the health endpoint says about the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardState {
    /// The store did not open: no cards at all.
    Off,
    /// No usable key: cards carry `kid` and `sig` as null.
    Unsigned,
    Signed,
}

impl CardState {
    pub fn as_str(self) -> &'static str {
        match self {
            CardState::Off => "off",
            CardState::Unsigned => "unsigned",
            CardState::Signed => "signed",
        }
    }
}

/// The card key as the secrets store has it.
pub enum KeyLoad {
    Loaded(CardKey),
    /// No secret of that name.
    Missing,
    /// Present but unusable. The text never holds key material.
    Bad(String),
}

/// Load the card key `name` from `creds`.
pub fn load_key(creds: &dyn Credentials, name: &str) -> KeyLoad {
    if !creds.has(name) {
        return KeyLoad::Missing;
    }
    let Some(secret) = creds.get(name) else {
        return KeyLoad::Bad("the secret cannot be read (file mode or format)".into());
    };
    match Seed::from_b64(secret.expose()).and_then(|s| CardKey::from_seed(&s)) {
        Ok(k) => KeyLoad::Loaded(k),
        Err(_) => KeyLoad::Bad("the secret is not a 32-byte seed".into()),
    }
}

/// The secret that holds the public halves of the card keys `keygen
/// --rotate` retired, one `<kid> <public key base64>` per line. It lives in
/// the secrets store (0700 directory, 0600 file, the service user's), not in
/// the data dir, so only that user or root can add a key `verify` trusts.
pub fn retired_name(card_key: &str) -> Result<String, String> {
    let n = format!("{card_key}-retired");
    if flynnos_devices::secrets::valid_name(&n) {
        Ok(n)
    } else {
        Err(format!(
            "the card key name {card_key} is too long to keep its retired keys beside it"
        ))
    }
}

/// The retired card keys `(kid, public key base64)`, oldest first, read
/// from the secrets store. The store directory and the file must be plain (no
/// link), private (0700, 0600) and owned by this user (or read by root,
/// for `sudo flynnosd verify`); a missing file is an
/// empty list.
pub fn retired_keys(data: &Path, card_key: &str) -> Result<Vec<(String, String)>, String> {
    use std::os::unix::fs::MetadataExt;
    let name = retired_name(card_key)?;
    let values = secret_paths(data).values;
    let me = flynnos_mcp::hub::euid();
    let private = |p: &Path, dir: bool| -> Result<bool, String> {
        let m = match fs::symlink_metadata(p) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("cannot read {}: {e}", p.display())),
        };
        let kind_ok = if dir { m.is_dir() } else { m.is_file() };
        // owned by this user; root (`sudo flynnosd verify`) may read the
        // service user's store, since root could rewrite it anyway
        let owner_ok = m.uid() == me || me == 0;
        if !kind_ok || m.mode() & 0o077 != 0 || !owner_ok {
            return Err(format!(
                "{} must be a private {} owned by this user (no link); run as the service user or root",
                p.display(),
                if dir { "directory" } else { "file" }
            ));
        }
        Ok(true)
    };
    if !private(&values, true)? {
        return Ok(Vec::new());
    }
    let file = values.join(format!("{name}.secret.json"));
    if !private(&file, false)? {
        return Ok(Vec::new());
    }
    let store = SecretStore::open(&values).map_err(|e| e.to_string())?;
    let text = store
        .get(&name)
        .ok_or_else(|| format!("the secret {name} cannot be read"))?;
    Ok(text
        .expose()
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(k, p)| (k.to_string(), p.to_string()))
        .collect())
}

/// Replaced keys' public halves, oldest first: `(kid, public key base64)`.
/// Shown in `brief`; never trusted by `verify` (see [`retired_keys`]).
pub fn prev_keys(sextant_dir: &Path) -> Vec<(String, String)> {
    let Ok(text) = fs::read_to_string(sextant_dir.join(PREV_FILE)) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    v["prev"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            Some((
                e["kid"].as_str()?.to_string(),
                e["pubkey"].as_str()?.to_string(),
            ))
        })
        .collect()
}

/// Write `bytes` to `path` through a temporary file in the same directory,
/// then rename, so a reader never sees half a file.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

/// The `[sextant]` keys that `brief` and the gate use, the `[records]` keys
/// that shape rules and handoffs in `brief`, plus the replaced keys' public
/// halves (from [`prev_keys`]).
pub fn brief_file(
    c: &crate::config::Sextant,
    records: &crate::config::Records,
    prev_keys: Vec<(String, String)>,
) -> flynnos_mcp::brief_cfg::BriefFile {
    flynnos_mcp::brief_cfg::BriefFile {
        goal: c.goal.clone(),
        budget_default: c.budget_default as usize,
        gate: c.gate,
        principals: c.principals.clone(),
        drift_quiet: u64::from(c.drift_quiet),
        peers_window_min: c.peers_window_min,
        card_key: c.card_key.clone(),
        stale_after_min: c.stale_after_min,
        stale_after_events: u64::from(c.stale_after_events),
        exempt_agents: c.exempt_agents.clone(),
        prev_keys,
        rule_scopes: records.rule_scopes.clone(),
        handoff_expire_h: u64::from(records.handoff_expire_h),
        key_identity: c.key_identity,
        keys: c.keys.clone(),
        periscope_state: c.periscope_state.clone(),
        portal_origin: c.portal_origin.clone(),
        open_pr_cap: c.open_pr_cap,
    }
}

/// Whether the card file should be rewritten now: the first time, or when the
/// ledger head moved and the last write is at least a minute old.
pub fn card_due(last: Option<(i64, u64)>, now_ms: i64, head: u64) -> bool {
    match last {
        None => true,
        Some((at, seen)) => head != seen && now_ms.saturating_sub(at) >= CARD_MIN_INTERVAL_MS,
    }
}

/// The service's orientation parts: the store and the card.
pub struct Service {
    pub sextant: Arc<Sextant>,
    /// Which procedure digests were loaded and by which session (FT-177),
    /// beside the sextant store.
    pub loads: Arc<flynnos_mcp::loads::Loads>,
    dir: PathBuf,
    key: Option<Arc<CardKey>>,
    goal: String,
    /// What `brief` uses: the `[sextant]` keys and the key, one value for both Cores.
    brief: flynnos_mcp::brief::BriefCfg,
    /// When `card.json` was last written and the head it carried.
    last_card: Mutex<Option<(i64, u64)>>,
    last_day: Mutex<i64>,
}

impl Service {
    /// Open `<data>/sextant` (replaying and pruning it) and load the card key
    /// from the secrets store. A missing or bad key is not an error: the card
    /// is then unsigned. Only an unopenable store is.
    pub fn open(data: &Path, config: &Config) -> Result<Service, String> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let rng: Arc<dyn Rng> = Arc::new(OsRng);
        let creds = SecretStore::open(secret_paths(data).values);
        let key = match &creds {
            Ok(c) => match load_key(c, &config.sextant.card_key) {
                KeyLoad::Loaded(k) => Some(k),
                KeyLoad::Missing => {
                    logging::warn(
                        "sextant card key is missing: cards are unsigned; run `flynnosd sextant keygen`",
                        &[("secret", &config.sextant.card_key)],
                    );
                    None
                }
                KeyLoad::Bad(why) => {
                    logging::error(
                        "sextant card key cannot be used: cards are unsigned",
                        &[("secret", &config.sextant.card_key), ("reason", &why)],
                    );
                    None
                }
            },
            Err(e) => {
                logging::error(
                    "sextant card key cannot be loaded: cards are unsigned",
                    &[("reason", &e.to_string())],
                );
                None
            }
        };
        Service::open_with(data, config, clock, rng, key)
    }

    /// [`Service::open`] with the clock, rng and key given (tests).
    pub fn open_with(
        data: &Path,
        config: &Config,
        clock: Arc<dyn Clock>,
        rng: Arc<dyn Rng>,
        key: Option<CardKey>,
    ) -> Result<Service, String> {
        let d = dir(data);
        let store = FileStore::open(&d, Arc::clone(&clock))
            .map_err(|e| format!("cannot open {}: {e}", d.display()))?;
        let sextant = Sextant::open(
            Box::new(store),
            Arc::clone(&clock),
            rng,
            config.sextant.library(),
        )
        .map_err(|e| format!("cannot replay {}: {e}", d.display()))?;
        let stats = sextant.replay_stats();
        logging::info(
            "sextant open",
            &[
                ("lines", &stats.lines.to_string()),
                ("skipped", &stats.skipped.to_string()),
                ("ms", &stats.ms.to_string()),
                ("pruned_files", &stats.pruned_files.to_string()),
                ("archived_files", &stats.archived_files.to_string()),
                ("archived_bytes", &stats.archived_bytes.to_string()),
                ("gate", config.sextant.gate.as_str()),
                ("card", if key.is_some() { "signed" } else { "unsigned" }),
            ],
        );
        warn_upkeep(&sextant);
        let key = key.map(Arc::new);
        let file = brief_file(&config.sextant, &config.records, prev_keys(&d));
        let brief = flynnos_mcp::brief_cfg::build(&file, key.clone());
        // The forked hub reads the same settings from this file (no key in it).
        if let Err(e) = write_atomic(
            &d.join(flynnos_mcp::brief_cfg::BRIEF_FILE),
            file.to_json().as_bytes(),
            0o644,
        ) {
            logging::warn(
                "sextant brief settings not written",
                &[("error", &e.to_string())],
            );
        }
        // The enforce marker: written after the settings, removed when not
        // enforcing, so a hub never drops below enforce by losing the file.
        let marker = d.join(flynnos_mcp::brief_cfg::SSH_ENFORCE_FILE);
        if config.sextant.key_identity == flynnos_mcp::keyid::KeyMode::Enforce {
            if let Err(e) = write_atomic(&marker, b"enforce\n", 0o644) {
                logging::warn(
                    "ssh_identity enforce marker not written",
                    &[("error", &e.to_string())],
                );
            }
        } else if let Err(e) = std::fs::remove_file(&marker)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            logging::warn(
                "ssh_identity enforce marker not removed",
                &[("error", &e.to_string())],
            );
        }
        let loads_file = d.join(flynnos_mcp::loads::FILE);
        let loads = match flynnos_mcp::loads::Loads::open(&loads_file, clock.now_ms()) {
            Ok(l) => l,
            Err(e) => {
                logging::warn(
                    "procedure loads not opened: kept in memory",
                    &[
                        ("file", &loads_file.display().to_string()),
                        ("error", &e.to_string()),
                    ],
                );
                flynnos_mcp::loads::Loads::memory()
            }
        };
        Ok(Service {
            sextant: Arc::new(sextant),
            loads: Arc::new(loads),
            dir: d,
            key,
            brief,
            goal: config.sextant.goal.clone(),
            last_card: Mutex::new(None),
            last_day: Mutex::new(day_of(clock.now_ms())),
        })
    }

    pub fn card_state(&self) -> CardState {
        if self.key.is_some() {
            CardState::Signed
        } else {
            CardState::Unsigned
        }
    }

    /// The `brief` configuration for a Core: the `[sextant]` keys and the
    /// card key. Rules stay empty until the rule source exists.
    pub fn brief_cfg(&self) -> flynnos_mcp::brief::BriefCfg {
        self.brief.clone()
    }

    /// The loaded card key, if any (the custody checkpoints sign with it).
    pub fn key(&self) -> Option<Arc<CardKey>> {
        self.key.clone()
    }

    /// The loaded key's id, if any.
    pub fn kid(&self) -> Option<&str> {
        self.key.as_deref().map(CardKey::kid)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The session-less card for ledger head `head_seq`: signed when a key is
    /// loaded, else unsigned. Owner config only; nothing from items.
    pub fn build_card(
        &self,
        head_seq: u64,
        rules: &[RuleRow],
        now_ms: i64,
    ) -> Result<Card, String> {
        let marker = format!("m:{head_seq}");
        let input = CardInput {
            t: now_ms.max(0) as u64,
            marker: &marker,
            session: None,
            actor: None,
            goal: &self.goal,
            focus: None,
            rules,
            checkpoint: None,
            safe: if self.sextant.degraded() {
                CardSafe::No
            } else {
                CardSafe::Yes
            },
        };
        match &self.key {
            Some(k) => Card::build_signed(&input, k),
            None => Card::build_unsigned(&input),
        }
        .map_err(|e| e.to_string())
    }

    /// One look at the ledger head: writes `card.json` when it is due.
    /// Returns whether it wrote. Housekeeping (pruning) runs at a day roll.
    pub fn tick(&self, head_seq: u64, rules: &[RuleRow], now_ms: i64) -> Result<bool, String> {
        let day = day_of(now_ms);
        {
            let mut last = self.last_day.lock().unwrap_or_else(|e| e.into_inner());
            if day != *last {
                *last = day;
                let n = self.sextant.maintain();
                logging::info("sextant day roll", &[("pruned_files", &n.to_string())]);
                warn_upkeep(&self.sextant);
            }
        }
        let due = {
            let last = self.last_card.lock().unwrap_or_else(|e| e.into_inner());
            card_due(*last, now_ms, head_seq)
        };
        if !due {
            return Ok(false);
        }
        let card = self.build_card(head_seq, rules, now_ms)?;
        let mut text = card.to_ordered().to_text();
        text.push('\n');
        write_atomic(&self.dir.join(CARD_FILE), text.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write {}: {e}", self.dir.join(CARD_FILE).display()))?;
        *self.last_card.lock().unwrap_or_else(|e| e.into_inner()) = Some((now_ms, head_seq));
        Ok(true)
    }
}

/// Say why old day files were not moved or deleted, if they were not.
fn warn_upkeep(sextant: &Sextant) {
    if let Some(e) = sextant.upkeep_error() {
        logging::warn("sextant old day files not expired", &[("error", &e)]);
    }
}

/// Run the card tick every few seconds until `shutdown`, then make the store
/// durable. `head` reads the ledger head and the rules (none yet) in one go.
pub fn spawn(
    svc: Arc<Service>,
    head: Box<dyn Fn() -> (u64, Vec<RuleRow>) + Send>,
    shutdown: Shutdown,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("sextant".into())
        .spawn(move || {
            let mut warned = false;
            loop {
                let (seq, rules) = head();
                match svc.tick(seq, &rules, now_ms()) {
                    Ok(_) => warned = false,
                    Err(e) if !warned => {
                        logging::warn("sextant card not written", &[("error", &e)]);
                        warned = true;
                    }
                    Err(_) => {}
                }
                if shutdown.sleep(TICK) {
                    break;
                }
            }
            if let Err(e) = svc.sextant.sync() {
                logging::warn("sextant final sync failed", &[("error", &e.to_string())]);
            }
        })
}

/// The rules of the daemon's own `card.json`: the live, owner-confirmed rule
/// records of scope `all` (the file is for no one surface in particular).
pub fn rules_now(view: &flynnos_items::model::View) -> Vec<RuleRow> {
    flynnos_mcp::brief::card_file_rules(view)
}

// ---------------------------------------------------------------- keygen

fn data_dir(ctx: &Ctx) -> Result<&Path, String> {
    if ctx.dirs.data.is_dir() {
        Ok(&ctx.dirs.data)
    } else {
        Err(format!(
            "no data dir at {} (config used: {}; is this the service's user and config?)",
            ctx.dirs.data.display(),
            ctx.config_file.display()
        ))
    }
}

pub fn run(ctx: &Ctx, c: &SextantCmd) -> Result<u8, String> {
    let SextantCmd::Keygen { rotate } = c;
    let mut out = std::io::stdout();
    let mut input = std::io::empty();
    let mut io = Io {
        input: &mut input as &mut dyn std::io::BufRead,
        out: &mut out,
        tty: false,
    };
    keygen(ctx, *rotate, &mut io, now_ms())
}

/// Make (or with `rotate`, replace) the card key. Prints the key id and the
/// public key and nothing else; the seed goes from the random source into the
/// secrets store and nowhere else.
pub fn keygen(ctx: &Ctx, rotate: bool, io: &mut Io<'_>, now: i64) -> Result<u8, String> {
    let data = data_dir(ctx)?;
    let name = ctx.config.sextant.card_key.clone();
    let store = SecretStore::open_with_clock(secret_paths(data).values, Arc::new(move || now))
        .map_err(|e| e.to_string())?;
    let sdir = dir(data);

    let old = if store.has(&name) {
        match load_key(&store, &name) {
            KeyLoad::Loaded(k) => Some(k),
            KeyLoad::Missing => None,
            KeyLoad::Bad(why) if rotate => {
                // an unusable old value has no public key to keep; replace it
                logging::warn("the old card key is unusable", &[("reason", &why)]);
                None
            }
            KeyLoad::Bad(why) => {
                return Err(format!(
                    "the secret `{name}` exists but cannot be used ({why}); `flynnosd sextant keygen --rotate` replaces it"
                ));
            }
        }
    } else {
        None
    };
    let exists = store.has(&name);
    if exists && !rotate {
        let kid = old.as_ref().map_or("unknown", |k| k.kid());
        return Err(format!(
            "the card key `{name}` already exists (kid {kid}); `--rotate` replaces it, and cards signed with the old one stop verifying against the new key"
        ));
    }

    // The old key's public half goes into the secrets store first (the list
    // `verify` trusts), so a rotation that fails part way never loses it.
    if let Some(o) = &old {
        let rname = retired_name(&name)?;
        let mut retired = retired_keys(data, &name)?;
        if !retired.iter().any(|(k, _)| k == o.kid()) {
            retired.push((o.kid().to_string(), o.public_key_b64()));
            let body: String = retired.iter().map(|(k, p)| format!("{k} {p}\n")).collect();
            if store.has(&rname) {
                store.edit(&rname, &body)
            } else {
                store.add(&rname, KEY_KIND, &body)
            }
            .map_err(|e| format!("cannot keep the old public key: {e}"))?;
        }
    }

    let mut bytes = [0u8; 32];
    OsRng.fill(&mut bytes);
    let seed = Seed::from_bytes(bytes);
    bytes.fill(0);
    let key = CardKey::from_seed(&seed).map_err(|e| e.to_string())?;
    let mut text = seed.expose_b64();

    let mut prev = prev_keys(&sdir);
    if let Some(o) = &old
        && o.kid() != key.kid()
        && !prev.iter().any(|(k, _)| k == o.kid())
    {
        prev.push((o.kid().to_string(), o.public_key_b64()));
        let list: Vec<Value> = prev
            .iter()
            .map(|(k, p)| json!({"kid": k, "pubkey": p}))
            .collect();
        fs::create_dir_all(&sdir).map_err(|e| format!("{}: {e}", sdir.display()))?;
        let body = json!({"prev": list}).to_string() + "\n";
        write_atomic(&sdir.join(PREV_FILE), body.as_bytes(), 0o644)
            .map_err(|e| format!("cannot keep the old public key: {e}"))?;
    }
    let stored = if exists {
        store.rotate(&name, &text)
    } else {
        store.add(&name, KEY_KIND, &text)
    };
    wipe(std::mem::take(&mut text));
    stored.map_err(|e| e.to_string())?;

    let w = |io: &mut Io<'_>, t: String| {
        let _ = writeln!(io.out, "{t}");
    };
    w(io, format!("card key: {name}"));
    w(io, format!("kid: {}", key.kid()));
    w(io, format!("public key: {}", key.public_key_b64()));
    for (k, p) in &prev {
        w(io, format!("prev: {k} {p}"));
    }
    // card-keys.json is only shown (brief); `verify` trusts the list in the
    // secrets store. Older entries made before that list existed are not
    // carried over: say so rather than trust a data-dir file.
    let trusted = retired_keys(data, &name).unwrap_or_default();
    let untrusted = prev
        .iter()
        .filter(|(k, _)| !trusted.iter().any(|(t, _)| t == k))
        .count();
    if untrusted > 0 {
        w(
            io,
            format!(
                "note: {untrusted} older key(s) in {PREV_FILE} are not in the secrets store; `flynnosd verify` does not trust checkpoints signed by them"
            ),
        );
    }
    w(
        io,
        "restart the service to sign cards with it (`flynnosd status` shows the card as signed)"
            .into(),
    );
    logging::info("sextant card key made", &[("kid", key.kid())]);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::tmpdir;
    use flynnos_platform::Dirs;
    use flynnos_sextant::card::verify_value;

    fn ctx(name: &str) -> Ctx {
        let base = tmpdir(name);
        let data = base.join("data");
        fs::create_dir_all(&data).unwrap();
        Ctx {
            dirs: Dirs {
                data,
                config: base.join("config"),
                log: base.join("log"),
            },
            config_file: base.join("config/flynnosd.toml"),
            config: Config::default(),
            data_explicit: true,
        }
    }

    fn run_keygen(ctx: &Ctx, rotate: bool, now: i64) -> (Result<u8, String>, String) {
        let mut inp = std::io::empty();
        let mut out = Vec::new();
        let r = keygen(
            ctx,
            rotate,
            &mut Io {
                input: &mut inp as &mut dyn std::io::BufRead,
                out: &mut out,
                tty: false,
            },
            now,
        );
        (r, String::from_utf8(out).unwrap())
    }

    fn stored_seed(ctx: &Ctx) -> String {
        let s = SecretStore::open(secret_paths(&ctx.dirs.data).values).unwrap();
        s.get(&ctx.config.sextant.card_key)
            .unwrap()
            .expose()
            .to_string()
    }

    fn stored_key(ctx: &Ctx) -> CardKey {
        let s = SecretStore::open(secret_paths(&ctx.dirs.data).values).unwrap();
        match load_key(&s, &ctx.config.sextant.card_key) {
            KeyLoad::Loaded(k) => k,
            _ => panic!("no key"),
        }
    }

    #[test]
    fn keygen_prints_only_the_kid_and_the_public_key() {
        let c = ctx("sx-keygen");
        let (r, out) = run_keygen(&c, false, 1_000);
        assert_eq!(r, Ok(0));
        let seed = stored_seed(&c);
        assert_eq!(seed.len(), 44, "a 32-byte seed in base64");
        let key = stored_key(&c);
        assert!(out.contains(&format!("kid: {}", key.kid())), "{out}");
        assert!(out.contains(&key.public_key_b64()), "{out}");
        // stdout never holds the seed, in whole or in part
        assert!(!out.contains(&seed), "{out}");
        assert!(!out.contains(&seed[..16]), "{out}");
        // the second run without --rotate is refused and says nothing secret
        let (r, out2) = run_keygen(&c, false, 2_000);
        let err = r.unwrap_err();
        assert!(err.contains("--rotate") && err.contains(key.kid()), "{err}");
        assert!(!err.contains(&seed) && !out2.contains(&seed));
        assert_eq!(stored_seed(&c), seed, "refusal changed nothing");
        // the stored secret is a kind the store knows and is private
        let s = SecretStore::open(secret_paths(&c.dirs.data).values).unwrap();
        assert_eq!(s.meta("sextant-card-key").unwrap().kind, "key");
    }

    #[test]
    fn rotate_keeps_the_old_public_key_and_still_hides_every_seed() {
        let c = ctx("sx-rotate");
        run_keygen(&c, false, 1_000).0.unwrap();
        let (seed1, key1) = (stored_seed(&c), stored_key(&c));
        let (r, out) = run_keygen(&c, true, 2_000);
        assert_eq!(r, Ok(0));
        let (seed2, key2) = (stored_seed(&c), stored_key(&c));
        assert_ne!(key1.kid(), key2.kid());
        assert!(out.contains(&format!("kid: {}", key2.kid())), "{out}");
        assert!(
            out.contains(&format!("prev: {} {}", key1.kid(), key1.public_key_b64())),
            "{out}"
        );
        assert!(!out.contains(&seed1) && !out.contains(&seed2), "{out}");
        assert_eq!(
            prev_keys(&dir(&c.dirs.data)),
            vec![(key1.kid().to_string(), key1.public_key_b64())]
        );
        // the trusted list in the secrets store has it too, privately
        assert_eq!(
            retired_keys(&c.dirs.data, "sextant-card-key").unwrap(),
            vec![(key1.kid().to_string(), key1.public_key_b64())]
        );
        // a second rotation keeps both
        run_keygen(&c, true, 3_000).0.unwrap();
        assert_eq!(prev_keys(&dir(&c.dirs.data)).len(), 2);
        assert_eq!(
            retired_keys(&c.dirs.data, "sextant-card-key")
                .unwrap()
                .iter()
                .map(|(k, _)| k.clone())
                .collect::<Vec<_>>(),
            vec![key1.kid().to_string(), key2.kid().to_string()]
        );
        // --rotate with no key yet just makes one
        let c2 = ctx("sx-rotate-fresh");
        assert_eq!(run_keygen(&c2, true, 1).0, Ok(0));
        assert!(prev_keys(&dir(&c2.dirs.data)).is_empty());
    }

    #[test]
    fn a_bad_stored_value_is_named_without_its_text() {
        let c = ctx("sx-bad");
        let s = SecretStore::open(secret_paths(&c.dirs.data).values).unwrap();
        s.add("sextant-card-key", "key", "not-a-seed-not-a-seed")
            .unwrap();
        let (r, out) = run_keygen(&c, false, 1);
        let err = r.unwrap_err();
        assert!(
            err.contains("cannot be used") && err.contains("--rotate"),
            "{err}"
        );
        assert!(!err.contains("not-a-seed") && !out.contains("not-a-seed"));
        // --rotate replaces it
        assert_eq!(run_keygen(&c, true, 2).0, Ok(0));
        assert!(matches!(
            load_key(&s, "sextant-card-key"),
            KeyLoad::Loaded(_)
        ));
    }

    fn service(c: &Ctx, key: Option<CardKey>) -> Service {
        Service::open_with(
            &c.dirs.data,
            &c.config,
            Arc::new(SystemClock),
            Arc::new(OsRng),
            key,
        )
        .unwrap()
    }

    #[test]
    fn a_missing_key_gives_an_unsigned_card_and_the_state_says_so() {
        let c = ctx("sx-unsigned");
        let svc = service(&c, None);
        assert_eq!(svc.card_state(), CardState::Unsigned);
        assert_eq!(svc.card_state().as_str(), "unsigned");
        assert!(svc.tick(7, &[], 1_796_800_000_000).unwrap());
        let text = fs::read_to_string(dir(&c.dirs.data).join(CARD_FILE)).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["card"], "flynnos-card/1");
        assert_eq!(v["marker"], "m:7");
        assert!(v["kid"].is_null() && v["sig"].is_null(), "{text}");
        assert!(v["session"].is_null() && v["actor"].is_null());
    }

    #[test]
    fn a_loaded_key_signs_the_card_file_and_it_verifies() {
        let c = ctx("sx-signed");
        run_keygen(&c, false, 1).0.unwrap();
        let key = stored_key(&c);
        let public = *key.public_key();
        let kid = key.kid().to_string();
        let svc = service(&c, Some(key));
        assert_eq!(svc.card_state(), CardState::Signed);
        assert_eq!(svc.kid(), Some(kid.as_str()));
        assert!(svc.tick(12, &[], 1_796_800_000_000).unwrap());
        let text = fs::read_to_string(dir(&c.dirs.data).join(CARD_FILE)).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["kid"], kid.as_str());
        verify_value(&v, &public).unwrap();
        // no temporary file is left behind
        assert!(!dir(&c.dirs.data).join(format!(".{CARD_FILE}.tmp")).exists());
    }

    #[test]
    fn the_sextant_section_fills_the_brief_cfg_and_the_hub_file() {
        let mut c = ctx("sx-briefcfg");
        c.config.sextant.goal = "keep the lights on".into();
        c.config.sextant.budget_default = 4321;
        c.config.sextant.drift_quiet = 9;
        c.config.sextant.peers_window_min = 12;
        c.config.sextant.principals = vec!["desk-a".into()];
        c.config.sextant.gate = flynnos_sextant::gate::GateMode::Off;
        c.config.sextant.stale_after_min = 33;
        c.config.sextant.stale_after_events = 44;
        c.config.sextant.exempt_agents = vec!["runner".into()];
        c.config.records.handoff_expire_h = 12;
        c.config.records.rule_scopes = vec![("desk-a".into(), vec!["all".into(), "PJ-2".into()])];
        let state = std::path::PathBuf::from("/var/lib/flynnos-periscope/state.json");
        c.config.sextant.periscope_state = Some(state.clone());
        c.config.sextant.portal_origin = Some("https://portal.example".into());
        let svc = service(&c, None);
        let b = svc.brief_cfg();
        assert_eq!(b.periscope_state.as_ref(), Some(&state));
        assert_eq!(b.portal_origin.as_deref(), Some("https://portal.example"));
        assert_eq!(b.goal, "keep the lights on");
        assert_eq!(b.budget_default, 4321);
        assert_eq!(b.drift_quiet, 9);
        assert_eq!(b.peers_window_min, 12);
        assert_eq!(b.principals, vec!["desk-a".to_string()]);
        assert_eq!(b.gate, flynnos_sextant::gate::GateMode::Off);
        assert!(b.card_key.is_none());
        assert_eq!(b.stale_after_min, 33);
        assert_eq!(b.stale_after_events, 44);
        assert_eq!(b.exempt_agents, vec!["runner".to_string()]);
        // the [records] values reach the scopes and the handoff expiry
        assert_eq!(b.handoff_expire_h, 12);
        assert_eq!(b.scopes_for(Some("desk-a")), ["all", "PJ-2"]);
        assert_eq!(b.scopes_for(Some("runner")), ["all"]);
        // the hub's settings file carries the same values and no key
        let text = fs::read_to_string(dir(&c.dirs.data).join("brief.json")).unwrap();
        let f = flynnos_mcp::brief_cfg::BriefFile::from_json(&text);
        assert_eq!(
            f,
            brief_file(
                &c.config.sextant,
                &c.config.records,
                prev_keys(&dir(&c.dirs.data))
            )
        );
        assert_eq!(f.budget_default, 4321);
        assert_eq!(f.stale_after_events, 44);
        assert_eq!(f.exempt_agents, vec!["runner".to_string()]);
        assert_eq!(f.handoff_expire_h, 12);
        assert_eq!(f.rule_scopes, c.config.records.rule_scopes);
        assert_eq!(f.periscope_state, Some(state));
        assert_eq!(f.portal_origin.as_deref(), Some("https://portal.example"));
    }

    #[test]
    fn a_rotated_key_reaches_the_brief_cfg_and_the_hub_file() {
        let c = ctx("sx-briefprev");
        run_keygen(&c, false, 1_000).0.unwrap();
        let key1 = stored_key(&c);
        run_keygen(&c, true, 2_000).0.unwrap();
        let key2 = stored_key(&c);
        let svc = service(&c, Some(key2));
        let want = vec![(key1.kid().to_string(), key1.public_key_b64())];
        assert_eq!(svc.brief_cfg().prev_keys, want);
        let text = fs::read_to_string(dir(&c.dirs.data).join("brief.json")).unwrap();
        assert_eq!(
            flynnos_mcp::brief_cfg::BriefFile::from_json(&text).prev_keys,
            want
        );
        // public halves only: no seed in the file
        assert!(!text.contains(&stored_seed(&c)));
    }

    #[test]
    fn a_loaded_key_reaches_the_brief_cfg() {
        let c = ctx("sx-briefkey");
        run_keygen(&c, false, 1).0.unwrap();
        let key = stored_key(&c);
        let kid = key.kid().to_string();
        let svc = service(&c, Some(key));
        let b = svc.brief_cfg();
        assert_eq!(b.card_key.as_ref().map(|k| k.kid().to_string()), Some(kid));
    }

    #[test]
    fn the_card_is_written_when_the_head_moved_and_at_most_once_a_minute() {
        assert!(card_due(None, 0, 5));
        // same head: never
        assert!(!card_due(Some((0, 5)), 10 * CARD_MIN_INTERVAL_MS, 5));
        // moved but too soon
        assert!(!card_due(Some((0, 5)), CARD_MIN_INTERVAL_MS - 1, 6));
        // moved and a minute old
        assert!(card_due(Some((0, 5)), CARD_MIN_INTERVAL_MS, 6));
        let c = ctx("sx-rate");
        let svc = service(&c, None);
        let t0 = 1_796_800_000_000;
        assert!(svc.tick(1, &[], t0).unwrap());
        assert!(!svc.tick(2, &[], t0 + 30_000).unwrap(), "too soon");
        assert!(
            !svc.tick(1, &[], t0 + 120_000).unwrap(),
            "head did not move"
        );
        assert!(svc.tick(2, &[], t0 + 61_000).unwrap());
        let v: Value =
            serde_json::from_str(&fs::read_to_string(dir(&c.dirs.data).join(CARD_FILE)).unwrap())
                .unwrap();
        assert_eq!(v["marker"], "m:2");
    }

    #[test]
    fn a_day_roll_prunes() {
        let c = ctx("sx-prune");
        let svc = service(&c, None);
        // an old day file, far past any retention
        let old = dir(&c.dirs.data).join("2020-01-01.jsonl");
        fs::write(&old, "").unwrap();
        // same day: nothing pruned
        let now = now_ms();
        svc.tick(1, &[], now).unwrap();
        assert!(old.exists());
        // a day later: the roll moves it to the archive
        svc.tick(1, &[], now + 86_400_000).unwrap();
        assert!(!old.exists());
        assert!(dir(&c.dirs.data).join("archive/2020-01-01.jsonl").exists());
    }

    #[test]
    fn defaults_gate_is_warn() {
        let c = Config::default();
        assert_eq!(c.sextant.gate, flynnos_sextant::gate::GateMode::Warn);
        assert_eq!(c.sextant.card_key, "sextant-card-key");
    }
}
