//! Kora on ARCADE (FT-793), daemon side: thin wiring around the `kora`
//! crate, which holds all the logic.
//!
//! * [`open`]: Kora's state under `<data>/kora/`, when `[kora] enabled`.
//! * [`start`]: the ingest listener (loopback; Caddy proxies
//!   `/kora/v1/ingest` to it), the tick (silence checks, incidents closing,
//!   tickets, pruning) and the Proving Ground lab pull.
//! * [`Directory`]: device records from the ledger (only a `ready` device
//!   may enrol a Tentacle).
//! * [`Tickets`]: one bug ticket per incident fingerprint, written through
//!   TRON as the `kora` connector.
//! * [`PortalKora`]: the Portal's `/api/v1/kora/*` routes.
//!
//! Warn mode only: nothing here acts on a device.

use crate::daemon::Runtime;

/// Where each applied Kora scoring plan leaves its one ledger comment: the
/// Kora epic, so the agent, session, door and counts are on the record.
const SCORE_LOG_TICKET: &str = "FT-1359";
use crate::logging;
use disc_store_file::FileStore;
use flynnos_items::ids::display;
use flynnos_platform::HomeZone;
use flynnos_platform::signals::Shutdown;
use flynnos_tron::interim::{ApplyErr, Done};
use flynnos_tron::{Principal, Tron};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The connector name Kora writes tickets as.
pub const AGENT: &str = "kora";
/// The line of a ticket's body that says which problem it is about.
const FINGERPRINT_LINE: &str = "kora-fingerprint: ";
/// The line `kora::ticket_job` ends a ticket's text with.
const OLD_FINGERPRINT_LINE: &str = "incident fingerprint: ";
/// How a comment about a problem seen again begins.
const SEEN: &str = "Seen again";
/// How often the tick runs.
pub const TICK: Duration = Duration::from_secs(30);
/// How often the explain pass looks for incidents to explain (FT-1144).
pub const EXPLAIN_EVERY: Duration = Duration::from_secs(120);
/// How long the pass leaves a refused token file alone before reading it again.
pub const EXPLAIN_RETRY_AFTER_REFUSAL: Duration = Duration::from_secs(3600);

fn now_ms() -> i64 {
    crate::up::now_ms()
}

/// Kora's phone notices through Home Assistant (FT-2014).
struct Phone<S: disc::Store> {
    tron: Arc<Tron<S>>,
    key: std::path::PathBuf,
    shutdown: Shutdown,
}

impl<S: disc::Store> kora::phone::PhoneSink for Phone<S>
where
    S::Error: std::fmt::Debug,
{
    fn send(&self, service: &str, data: &Value) -> Result<(), String> {
        flynnos_mcp::kora_phone::send(&self.tron, &self.key, service, data)
    }

    fn stopping(&self) -> bool {
        self.shutdown.is_requested()
    }
}

/// Device records, read from the ledger.
pub struct Directory {
    tron: Arc<Tron<FileStore>>,
}

impl kora::DeviceDirectory for Directory {
    fn device(&self, id: &str) -> Option<kora::DeviceInfo> {
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .find(|it| {
                    it.kind == flynnos_records::kinds::DEVICE
                        && !it.voided
                        && it.closed.is_none()
                        && display(it.id) == id
                })
                .map(|it| {
                    let f = |k: &str| it.fields.get(k).and_then(Value::as_str).unwrap_or("");
                    kora::DeviceInfo {
                        id: id.to_string(),
                        name: f("name").to_string(),
                        ready: f("state") == "ready",
                    }
                })
        })
    }

    fn all(&self) -> Result<Vec<kora::DeviceInfo>, String> {
        Ok(self.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|it| it.kind == flynnos_records::kinds::DEVICE)
                .map(|it| {
                    let f = |k: &str| it.fields.get(k).and_then(Value::as_str).unwrap_or("");
                    kora::DeviceInfo {
                        id: display(it.id),
                        name: f("name").to_string(),
                        ready: f("state") == "ready",
                    }
                })
                .collect()
        }))
    }
}

/// Tickets through TRON as the `kora` connector: one per incident
/// fingerprint; a closed one is followed by a new one. Every write goes
/// through plan, then apply (FT-991): a new bug ticket is not a create the
/// inline apply takes, so it was refused on every tick.
pub struct Tickets<S: disc::Store = FileStore> {
    tron: Arc<Tron<S>>,
    who: Principal,
    keys: AtomicU64,
    tag: String,
}

impl<S: disc::Store> Tickets<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(tron: Arc<Tron<S>>) -> Tickets<S> {
        let tag = format!("kora-{}", now_ms());
        Tickets {
            who: Principal::connector(AGENT, &tag),
            tron,
            keys: AtomicU64::new(0),
            tag,
        }
    }

    fn run(&self, ops: Value) -> Result<flynnos_items::store::Committed, String> {
        let n = self.keys.fetch_add(1, Ordering::SeqCst);
        let key = format!("{}-{n}", self.tag);
        let plan = self.tron.plan(&self.who, &ops, None).map_err(|r| {
            format!("refused: {:?}", r.problems)
                .chars()
                .take(300)
                .collect::<String>()
        })?;
        match self.tron.apply(&self.who, plan.n, &key) {
            Ok(Done::Applied(a)) => Ok(a.committed),
            Ok(_) => Err("the ledger took it for a repeat".into()),
            Err(ApplyErr::Refused(r)) => Err(format!("refused: {:?}", r.problems)
                .chars()
                .take(300)
                .collect()),
            Err(ApplyErr::Failed { failure, .. }) => {
                Err(format!("{}: {}", failure.code, failure.message))
            }
            Err(e) => Err(format!("{e:?}").chars().take(300).collect()),
        }
    }

    /// An open ticket Kora made about the same problem, to which she holds
    /// no link any more (FT-2007): the newest with the job's fingerprint
    /// line, or, from before there were such lines, with exactly its
    /// subject. With its id and version: how often it was seen again.
    fn open_same(&self, job: &kora::TicketJob) -> Option<(String, u32, usize)> {
        let line = format!("{FINGERPRINT_LINE}{}", job.fingerprint);
        self.tron.reader().read(|v, _| {
            let text = |it: &flynnos_items::model::ItemState, f: &str| {
                it.fields
                    .get(f)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            let ours = v.items.values().filter(|it| {
                !it.voided && it.closed.is_none() && it.kind == "bug" && it.created.agent == AGENT
            });
            let marked = ours
                .clone()
                .filter(|it| text(it, "body").lines().any(|l| l == line))
                .max_by_key(|it| it.id);
            let found = marked.or_else(|| {
                ours.filter(|it| {
                    text(it, "subject") == job.subject
                        && !text(it, "body").lines().any(|l| {
                            l.starts_with(FINGERPRINT_LINE)
                                // older tickets name their fault this way:
                                // another fault's text is never written over
                                || l.strip_prefix(OLD_FINGERPRINT_LINE)
                                    .is_some_and(|f| f != job.fingerprint)
                        })
                })
                .max_by_key(|it| it.id)
            })?;
            let seen = v
                .comments
                .get(&found.id)
                .map_or(0, |c| c.iter().filter(|c| c.body.starts_with(SEEN)).count());
            Some((display(found.id), found.version, seen))
        })
    }

    /// Write `job` over the open ticket `id`, with a comment if one is given.
    fn rewrite(
        &self,
        id: &str,
        ver: u32,
        job: &kora::TicketJob,
        body: &str,
        comment: Option<&str>,
    ) -> Result<(), String> {
        let mut ops = vec![json!({
            "op": "update", "id": id,
            "expected_version": format!("v:{ver}"),
            "set": {"subject": job.subject, "body": body},
        })];
        if let Some(c) = comment {
            ops.push(json!({"op": "comment", "id": id, "body": c}));
        }
        self.run(Value::Array(ops)).map(|_| ())
    }

    /// The open ticket `id`'s version, `None` when closed or gone.
    fn open_version(&self, id: &str) -> Option<u32> {
        self.tron.reader().read(|v, _| {
            v.items
                .values()
                .find(|it| display(it.id) == id && !it.voided && it.closed.is_none())
                .map(|it| it.version)
        })
    }
}

impl<S: disc::Store + Send + Sync + 'static> kora::TicketSink for Tickets<S>
where
    S::Error: std::fmt::Debug,
{
    fn upsert(&self, existing: Option<&str>, job: &kora::TicketJob) -> Result<String, String> {
        let body = format!("{}\n\n{FINGERPRINT_LINE}{}", job.body, job.fingerprint);
        if let Some(id) = existing
            && let Some(ver) = self.open_version(id)
        {
            self.rewrite(id, ver, job, &body, job.comment.as_deref())?;
            return Ok(id.to_string());
        }
        // A forgotten link must not make a second ticket. If the one found
        // cannot be written, file as before: nothing is lost.
        if let Some((id, ver, seen)) = self.open_same(job) {
            // the ticket itself is the first sighting
            let mut note = format!("{SEEN} ({} times in all).", seen + 2);
            if let Some(c) = &job.comment {
                note.push('\n');
                note.push_str(c);
            }
            if self.rewrite(&id, ver, job, &body, Some(&note)).is_ok() {
                return Ok(id);
            }
        }
        let c = self.run(json!([{
            "op": "create", "kind": "bug",
            "fields": {
                "subject": job.subject,
                "body": body,
                "priority": job.priority,
                "tags": ["kora"],
            },
        }]))?;
        c.created
            .iter()
            .find(|(_, k)| k == "bug")
            .map(|(id, _)| display(*id))
            .ok_or_else(|| "the new ticket has no id".to_string())
    }
}

/// Open Kora when `[kora] enabled = true`. `None` (with the reason logged)
/// otherwise; the service runs on without it.
pub fn open(
    cfg: &kora::KoraConfig,
    zone: &HomeZone,
    data: &Path,
    tron: &Arc<Tron<FileStore>>,
) -> Option<Arc<kora::Kora>> {
    if !cfg.enabled {
        return None;
    }
    let zone = zone.clone();
    let home = zone.clone();
    let offset: kora::OffsetFn = Arc::new(move |ms| home.offset_seconds(ms));
    let day: kora::DayFn = Arc::new(move |ms| zone.date(ms));
    let log: kora::Log = Arc::new(|l, m| match l {
        kora::Level::Info => logging::info(m, &[]),
        kora::Level::Warn => logging::warn(m, &[]),
        kora::Level::Error => logging::error(m, &[]),
    });
    let dir = Arc::new(Directory {
        tron: Arc::clone(tron),
    });
    match kora::Kora::open(cfg.clone(), &data.join("kora"), dir, day, log, now_ms()) {
        Ok(k) => {
            k.set_home_offset(offset);
            logging::info(
                "kora up (warn mode)",
                &[
                    ("kora_key", &k.public_key()),
                    ("listen", &cfg.listen.to_string()),
                ],
            );
            Some(Arc::new(k))
        }
        Err(e) => {
            logging::error("kora off", &[("error", &e)]);
            None
        }
    }
}

/// How long between two tries for a busy ingest port.
const BIND_RETRY: Duration = Duration::from_secs(2);

/// Serve the ingest port, trying for it until it is free (FT-1471). While it
/// is not, Kora says "ingest off" in her health view. `first` is the outcome
/// of the try made at start.
fn ingest(
    k: Arc<kora::Kora>,
    addr: std::net::SocketAddr,
    first: std::io::Result<std::net::TcpListener>,
    stop: impl Fn(Duration) -> bool,
) {
    let mut tried = first;
    let mut said = false;
    loop {
        match tried {
            Ok(listener) => {
                k.set_ingest(None);
                if said {
                    logging::info("kora ingest is listening", &[]);
                }
                kora::http::serve(listener, k, stop);
                return;
            }
            Err(e) => {
                let why = format!("cannot listen on {addr}: {e}");
                k.set_ingest(Some(why.clone()));
                if !said {
                    said = true;
                    logging::error("kora ingest off, trying again", &[("error", &why)]);
                }
            }
        }
        if stop(BIND_RETRY) {
            return;
        }
        tried = std::net::TcpListener::bind(addr);
    }
}

/// The ingest listener, the tick and the lab pull.
pub fn start(rt: &Runtime) -> Result<Vec<JoinHandle<()>>, String> {
    let Some(k) = rt.kora.clone() else {
        return Ok(Vec::new());
    };
    spawn(
        k,
        &rt.config.kora,
        &rt.shutdown,
        Arc::clone(&rt.tron),
        crate::devices::ha_key(&rt.dirs.data),
    )
}

fn spawn<S>(
    k: Arc<kora::Kora>,
    cfg: &kora::KoraConfig,
    shutdown: &Shutdown,
    tron: Arc<Tron<S>>,
    phone_key: std::path::PathBuf,
) -> Result<Vec<JoinHandle<()>>, String>
where
    S: disc::Store + Send + Sync + 'static,
    S::Error: std::fmt::Debug,
{
    let mut handles = Vec::new();
    if !cfg.listen.ip().is_loopback() {
        return Err("kora.listen must be a loopback address".into());
    }
    {
        let (k, stop, addr) = (Arc::clone(&k), shutdown.clone(), cfg.listen);
        // a busy port holds back only the listener: the tick, the lab pull
        // and the explain pass start all the same
        let first = std::net::TcpListener::bind(addr);
        if let Err(e) = &first {
            k.set_ingest(Some(format!("cannot listen on {addr}: {e}")));
        }
        handles.push(
            std::thread::Builder::new()
                .name("kora-ingest".into())
                .spawn(move || ingest(k, addr, first, |d| stop.sleep(d)))
                .map_err(|e| format!("cannot start the kora listener: {e}"))?,
        );
    }
    {
        let (k, stop) = (Arc::clone(&k), shutdown.clone());
        let phone = Phone {
            tron: Arc::clone(&tron),
            key: phone_key,
            shutdown: shutdown.clone(),
        };
        let sink = Tickets::new(tron);
        let tickets = cfg.tickets;
        handles.push(
            std::thread::Builder::new()
                .name("kora-tick".into())
                .spawn(move || {
                    // at once, not after the first tick: a process in a
                    // crash loop may not live that long
                    k.phone_started(now_ms());
                    k.phone_tick(now_ms(), &phone);
                    while !stop.sleep(TICK) {
                        let s: Option<&dyn kora::TicketSink> =
                            if tickets { Some(&sink) } else { None };
                        k.tick(now_ms(), s);
                        // nothing unless `[kora] phone` is on
                        k.phone_tick(now_ms(), &phone);
                    }
                    k.phone_stopped();
                })
                .map_err(|e| format!("cannot start the kora tick: {e}"))?,
        );
    }
    if let (Some(_), Some(token)) = (cfg.lab_repo.clone(), cfg.lab_token_file.clone()) {
        let (k, stop) = (Arc::clone(&k), shutdown.clone());
        let every = Duration::from_secs(u64::from(cfg.lab_every_min) * 60);
        handles.push(
            std::thread::Builder::new()
                .name("kora-lab".into())
                .spawn(move || {
                    // a first pull a minute after start, then on the schedule
                    let mut wait = Duration::from_secs(60);
                    while !stop.sleep(wait) {
                        wait = every;
                        let pulled = kora::lab::github::GitHub::new(&token)
                            .and_then(|mut gh| k.lab_pull(&mut gh, now_ms()));
                        match pulled {
                            Ok(n) => logging::info("kora lab pull", &[("scored", &n.to_string())]),
                            Err(e) => logging::warn("kora lab pull failed", &[("error", &e)]),
                        }
                    }
                })
                .map_err(|e| format!("cannot start the kora lab pull: {e}"))?,
        );
    }
    if let (true, Some(token)) = (cfg.explain, cfg.explain_token_file.clone()) {
        let (k, stop) = (Arc::clone(&k), shutdown.clone());
        let (model, timeout) = (
            cfg.explain_model.clone(),
            Duration::from_secs(u64::from(cfg.explain_timeout_s)),
        );
        handles.push(
            std::thread::Builder::new()
                .name("kora-explain".into())
                .spawn(move || {
                    // a refused token file or model is logged once per
                    // distinct reason and then left alone for an hour
                    let mut last_err = String::new();
                    let mut quiet_until: Option<std::time::Instant> = None;
                    while !stop.sleep(EXPLAIN_EVERY) {
                        if quiet_until.is_some_and(|t| std::time::Instant::now() < t) {
                            continue;
                        }
                        // a client (and so the token read and the account
                        // lookup) only when something is waiting and the
                        // day's calls are not used up
                        if k.explain_pending(now_ms()) == 0 {
                            continue;
                        }
                        match kora::explain::WorkersAi::new(&token, &model, timeout) {
                            Ok(mut ai) => {
                                last_err.clear();
                                quiet_until = None;
                                let n = k.explain_pass(&mut ai, now_ms());
                                if n > 0 {
                                    logging::info("kora explain", &[("explained", &n.to_string())]);
                                }
                            }
                            Err(e) => {
                                if e != last_err {
                                    logging::warn(
                                        "kora explain off (retrying hourly, quietly)",
                                        &[("error", &e)],
                                    );
                                    last_err = e;
                                }
                                quiet_until =
                                    Some(std::time::Instant::now() + EXPLAIN_RETRY_AFTER_REFUSAL);
                            }
                        }
                    }
                })
                .map_err(|e| format!("cannot start the kora explain pass: {e}"))?,
        );
    }
    Ok(handles)
}

/// The Portal's view of Kora.
pub struct PortalKora(pub Arc<kora::Kora>);

fn num(p: &BTreeMap<String, String>, k: &str, default: usize, max: usize) -> usize {
    p.get(k)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(default)
        .min(max)
}

impl flynnos_portal_api::KoraSource for PortalKora {
    fn view(&self, what: &str, p: &BTreeMap<String, String>) -> Option<Value> {
        let ns = p.get("ns").map_or(kora::model::REAL, String::as_str);
        let now = now_ms();
        Some(match what {
            "health" => self.0.health_view(now),
            "incidents" => self.0.incidents_view(
                p.contains_key("open") && p["open"] != "0",
                ns,
                num(p, "limit", 50, kora::views::MAX_ROWS),
                now,
            ),
            "would-haves" => self.0.would_haves_view(&kora::views::WouldHaveQuery {
                ns: Some(ns.to_string()),
                device: p.get("device").cloned(),
                day: p.get("day").cloned(),
                playbook: p.get("playbook").cloned(),
                unscored: p.get("unscored").is_some_and(|v| v != "0"),
                limit: Some(num(p, "limit", 100, kora::views::MAX_ROWS)),
                ..kora::views::WouldHaveQuery::default()
            }),
            "page" => self.0.page_view(now),
            "for-you" => self.0.for_you_view(),
            "scorecard" => self.0.scorecard(ns, num(p, "days", 14, 90)),
            "grants" => self.0.grants_view(now),
            "unexplained" => self.0.unexplained_view(now),
            _ => return None,
        })
    }

    fn score(
        &self,
        ns: &str,
        target: &str,
        verdict: &str,
        note: &str,
        by: &str,
        occurrence: Option<i64>,
    ) -> Result<Value, String> {
        let v = kora::model::Verdict::parse(verdict)
            .ok_or("verdict is agreed, missed, wrong or noise")?;
        let m = self
            .0
            .mark_shown(ns, target, v, note, by, occurrence, now_ms())?;
        serde_json::to_value(m).map_err(|e| e.to_string())
    }

    fn unscore(
        &self,
        ns: &str,
        target: &str,
        by: &str,
        occurrence: Option<i64>,
    ) -> Result<Value, String> {
        let m = self.0.unmark(ns, target, by, occurrence, now_ms())?;
        serde_json::to_value(m).map_err(|e| e.to_string())
    }

    fn mark_alert(&self, id: &str, worth: Option<bool>) -> Result<Value, String> {
        self.0.phone_mark(id, worth)?;
        Ok(json!({"id": id, "worth": worth}))
    }

    fn snooze(&self, incident: &str, hours: Option<u32>) -> Result<Value, String> {
        let until = self.0.phone_snooze(incident, hours, now_ms())?;
        Ok(json!({"incident": incident, "snoozed_until": (hours != Some(0)).then_some(until)}))
    }
}

/// The owner socket's `kora` request: `keys`, `accept`, `refuse`, `revoke`.
pub fn owner(k: Option<&kora::Kora>, want: &Value) -> Result<Value, Value> {
    let refuse = |code: &str, m: String| json!({"ok": false, "code": code, "message": m});
    let Some(k) = k else {
        return Err(refuse(
            "unavailable",
            "Kora is off: set [kora] enabled = true and restart".into(),
        ));
    };
    let s = |f: &str| want.get(f).and_then(Value::as_str).unwrap_or("");
    let now = now_ms();
    let what = s("do");
    let (dev, fp) = (s("device"), s("fingerprint"));
    let done = match what {
        "keys" | "grants" => None,
        "accept" => Some(k.accept(dev, fp, now)),
        "refuse" => Some(k.refuse(dev, fp, now)),
        "revoke" => Some(k.revoke(dev, now)),
        "grant-accept" => Some(
            k.grant_accept(dev, fp, now)
                .map(|r| grant_said("Accepted", &r, k, now)),
        ),
        "grant-refuse" => Some(
            k.grant_refuse(dev, fp, now)
                .map(|r| grant_said("Refused", &r, k, now)),
        ),
        "grant-revoke" => Some(
            k.grant_revoke(dev, now)
                .map(|r| grant_said("Revoked", &r, k, now)),
        ),
        _ => return Err(refuse("invalid_argument", "unknown kora request".into())),
    };
    let said = match done {
        None => String::new(),
        Some(Ok(m)) => m,
        Some(Err(e)) => return Err(refuse("refused", e)),
    };
    let rows: Vec<Value> = k
        .enrolments()
        .iter()
        .map(|e| {
            json!({"device": e.device, "fingerprint": e.fingerprint, "state": e.state.as_str(),
                   "attempts": e.attempts, "last_seen_ms": e.last_seen_ms})
        })
        .collect();
    let mut out = json!({"ok": true, "message": said, "keys": rows, "kora_key": k.public_key()});
    if what.starts_with("grant") {
        out["grants"] = k.grants_view(now)["grants"].clone();
    }
    Ok(out)
}

/// What an owner grant decision says: the whole grant, so Flynn sees
/// exactly which devices and which ways of looking it covers.
fn grant_said(done: &str, r: &kora::grants::GrantRecord, k: &kora::Kora, now: i64) -> String {
    let view = k.grants_view(now);
    let name = |d: &str| {
        view["grants"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|g| g["subjects"].as_array().cloned().unwrap_or_default())
            .find(|s| s["device"] == d)
            .and_then(|s| s["name"].as_str().map(str::to_string))
            .filter(|n| !n.is_empty())
            .map_or_else(|| d.to_string(), |n| format!("{d} ({n})"))
    };
    let subjects: Vec<String> = r.grant.subjects.iter().map(|d| name(d)).collect();
    format!(
        "{done} watcher grant {}: {} reports about {}, by {}. It can only report about them, never act on them.",
        r.fingerprint,
        r.grant.watcher,
        subjects.join(", "),
        r.grant.scopes.join(", ")
    )
}

fn score_caller(c: &flynnos_mcp::brief::KoraCaller) -> kora::score::Caller {
    kora::score::Caller {
        agent: c.agent.clone(),
        session: c.session.clone(),
        door: c.door.clone(),
    }
}

fn score_refusal(r: kora::score::Refusal) -> flynnos_mcp::brief::KoraRefusal {
    flynnos_mcp::brief::KoraRefusal {
        code: r.code,
        message: r.message,
    }
}

/// `brief`'s settings with Kora's short block added, when Kora runs.
pub fn brief_cfg(
    mut cfg: flynnos_mcp::brief::BriefCfg,
    k: Option<&Arc<kora::Kora>>,
) -> flynnos_mcp::brief::BriefCfg {
    if let Some(k) = k {
        let b = Arc::clone(k);
        cfg.kora = Some(Arc::new(move |now| b.brief_block(now)));
        let r = Arc::clone(k);
        cfg.kora_read = Some(Arc::new(move |path, now| r.mcp_view(path, now)));
        // FT-1363: an agent scores her through plan and apply; the caller's
        // name, session and door come from the MCP connection
        let p = Arc::clone(k);
        cfg.kora_score_plan = Some(Arc::new(move |ops, who, now| {
            p.score_plan(ops, &score_caller(who), now)
                .map_err(score_refusal)
        }));
        let used = Arc::clone(k);
        cfg.kora_score_key_used = Some(Arc::new(move |agent, key| used.score_key_used(agent, key)));
        let a = Arc::clone(k);
        cfg.kora_score_log = SCORE_LOG_TICKET.to_string();
        cfg.kora_score_apply = Some(Arc::new(move |plan, key, rows, who, now| {
            a.score_apply(plan, key, rows, &score_caller(who), now)
                .map_err(score_refusal)
        }));
    }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::ManualClock;
    use flynnos_items::store::CounterRng;
    use flynnos_tron::TronConfig;
    use kora::TicketSink;

    fn boot() -> Arc<Tron<MemStore>> {
        let mut b = flynnos_tron::Plugins::builder();
        b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
            .unwrap();
        Arc::new(
            Tron::boot(
                MemStore::new(),
                b.build(),
                TronConfig {
                    owner_verifier: None,
                    exporter: None,
                    devices: None,
                },
                Arc::new(ManualClock::new(1_800_000_000_000)),
                Arc::new(CounterRng::default()),
            )
            .unwrap(),
        )
    }

    fn job(subject: &str) -> kora::TicketJob {
        kora::TicketJob {
            fingerprint: "dev:DV-1:fp-synthetic".into(),
            subject: subject.into(),
            body: "a synthetic incident".into(),
            priority: "normal",
            comment: None,
        }
    }

    /// FT-991: a new bug ticket is written (it went through the inline
    /// apply, which refuses a create of a kind that does not stand alone),
    /// and the same ticket is updated on a repeat.
    #[test]
    fn kora_writes_its_ticket_and_updates_it() {
        let tron = boot();
        let t = Tickets::new(Arc::clone(&tron));
        let id = t.upsert(None, &job("Kora: synthetic")).expect("written");
        assert!(id.starts_with("FT-"), "{id}");
        let mut more = job("Kora: synthetic again");
        more.comment = Some("Kora: also on DV-2 x.service".into());
        let again = t.upsert(Some(&id), &more).unwrap();
        assert_eq!(again, id);
        let subject = tron.reader().read(|v, _| {
            v.items
                .values()
                .find(|it| display(it.id) == id)
                .and_then(|it| it.fields.get("subject").cloned())
        });
        assert_eq!(subject, Some(json!("Kora: synthetic again")));
    }

    fn count(tron: &Tron<MemStore>) -> usize {
        tron.reader().read(|v, _| v.items.len())
    }

    /// FT-2007: a lost link (pruned or damaged state) does not make a
    /// second ticket while the first is open.
    #[test]
    fn regression_2007_a_problem_with_an_open_ticket_is_added_to_it() {
        let tron = boot();
        let t = Tickets::new(Arc::clone(&tron));
        let id = t.upsert(None, &job("Kora: synthetic")).expect("written");
        assert_eq!(
            t.upsert(None, &job("Kora: synthetic later")),
            Ok(id.clone())
        );
        assert_eq!(count(&tron), 1);
        let said = t.open_same(&job("x")).expect("found");
        assert_eq!((said.0, said.2), (id, 1));
        // another problem with the same subject has its own ticket
        let mut other = job("Kora: synthetic later");
        other.fingerprint = "dev:DV-1:fp-other".into();
        t.upsert(None, &other).expect("written");
        assert_eq!(count(&tron), 2);
    }

    /// A ticket from before the fingerprint line is found by its exact
    /// subject, if Kora made it: nobody else's text is ever written over.
    #[test]
    fn an_older_ticket_is_found_by_its_subject_only_if_kora_made_it() {
        let old = json!([{"op": "create", "kind": "bug", "fields": {
            "subject": "Kora: synthetic", "body": "as filed before",
            "priority": "normal", "tags": ["kora"]}}]);
        let tron = boot();
        let t = Tickets::new(Arc::clone(&tron));
        t.run(old.clone()).expect("written");
        t.upsert(None, &job("Kora: synthetic")).expect("written");
        assert_eq!(count(&tron), 1);

        let tron = boot();
        let mut theirs = Tickets::new(Arc::clone(&tron));
        theirs.who = Principal::connector("someone-else", "t");
        theirs.run(old).expect("written");
        let t = Tickets::new(Arc::clone(&tron));
        t.upsert(None, &job("Kora: synthetic")).expect("written");
        assert_eq!(count(&tron), 2);
    }

    /// An older ticket that names another fault is never written over,
    /// even with the same subject; one that names this fault is reused.
    #[test]
    fn regression_2007_an_older_ticket_of_another_fault_is_left_alone() {
        let old = |fp: &str| {
            json!([{"op": "create", "kind": "bug", "fields": {
                "subject": "Kora: synthetic",
                "body": format!("as filed before\n\nincident fingerprint: {fp}\n"),
                "priority": "normal", "tags": ["kora"]}}])
        };
        for (fp, tickets) in [("dev:DV-1:fp-other", 2), ("dev:DV-1:fp-synthetic", 1)] {
            let tron = boot();
            let t = Tickets::new(Arc::clone(&tron));
            t.run(old(fp)).expect("written");
            t.upsert(None, &job("Kora: synthetic")).expect("written");
            assert_eq!(count(&tron), tickets, "{fp}");
        }
    }

    /// FT-1471: a busy ingest port holds back the listener only. The tick
    /// still starts, the health view says "ingest off", and the port is
    /// taken as soon as it is free.
    #[test]
    fn a_busy_ingest_port_does_not_stop_the_rest_and_is_tried_again() {
        struct NoDevices;
        impl kora::DeviceDirectory for NoDevices {
            fn device(&self, _: &str) -> Option<kora::DeviceInfo> {
                None
            }
        }
        let dir =
            std::env::temp_dir().join(format!("kora-svc-{}-{}", std::process::id(), now_ms()));
        let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = kora::KoraConfig {
            enabled: true,
            listen: blocker.local_addr().unwrap(),
            ..kora::KoraConfig::default()
        };
        let k = Arc::new(
            kora::Kora::open(
                cfg.clone(),
                &dir,
                Arc::new(NoDevices),
                Arc::new(kora::store::utc_day),
                Arc::new(|_, _| {}),
                now_ms(),
            )
            .unwrap(),
        );
        let shutdown = Shutdown::new();
        let handles = spawn(
            Arc::clone(&k),
            &cfg,
            &shutdown,
            boot(),
            "/nonexistent".into(),
        )
        .expect("starts");
        assert_eq!(handles.len(), 2, "the listener and the tick");
        assert_eq!(k.health_view(now_ms())["ingest"], "off");
        drop(blocker);
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while k.health_view(now_ms())["ingest"] != "on" {
            assert!(std::time::Instant::now() < until, "never bound");
            std::thread::sleep(Duration::from_millis(100));
        }
        shutdown.request();
        for h in handles {
            h.join().unwrap();
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
