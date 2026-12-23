//! The service loop: poll eero's cloud, publish, back off on errors.

use crate::api::{ApiError, Eero, Session, id_from_link};
use crate::config::Config;
use crate::http::{Https, Transport};
use crate::log;
use crate::model::{Network, parse_network};
use crate::mqtt;
use crate::publish::{Publisher, ReaderState, Sink, iso_utc};
use crate::session::{FileStore, Store};
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ACCOUNT_EVERY: Duration = Duration::from_secs(6 * 3600);
pub const MAX_BACKOFF: Duration = Duration::from_secs(30 * 60);
/// A dead session is rechecked this often (the file may have a new login).
const LOGIN_RECHECK: Duration = Duration::from_secs(60);
/// Failed polls in a row after which the last good read is no longer shown.
pub const STALE_AFTER: u32 = 3;

/// The last good read, for as long as it may be shown as current.
#[derive(Default)]
struct Reading {
    net: Option<Network>,
    at: Option<String>,
    failures: u32,
}

impl Reading {
    /// Take one poll's result. A dead login drops the read at once, other
    /// errors after [`STALE_AFTER`] in a row; only a good poll brings one back.
    fn take(&mut self, result: Result<Network, ApiError>, now: String) -> ReaderState {
        match result {
            Ok(net) => {
                self.net = Some(net);
                self.at = Some(now);
                self.failures = 0;
                ReaderState::Ok
            }
            Err(ApiError::NeedsLogin) => {
                self.net = None;
                ReaderState::LoginRequired
            }
            Err(_) => {
                self.failures = self.failures.saturating_add(1);
                if self.failures >= STALE_AFTER {
                    self.net = None;
                }
                ReaderState::CloudError
            }
        }
    }

    fn publish<S: Sink>(&self, to: &mut Publisher<S>, state: ReaderState, generation: u64) {
        if let Some(net) = &self.net {
            to.publish_network(net, self.at.as_deref().unwrap_or(""), generation);
        }
        to.publish_reader(state, self.at.as_deref(), self.net.is_some(), generation);
    }
}

/// Wait before the next poll after `failures` errors in a row: the poll
/// interval doubled each time, at most 30 minutes.
pub fn backoff(poll: Duration, failures: u32) -> Duration {
    if failures == 0 {
        return poll;
    }
    let shift = failures.min(10);
    poll.checked_mul(1u32 << shift)
        .unwrap_or(MAX_BACKOFF)
        .min(MAX_BACKOFF)
}

pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub struct Poller<T: Transport, S: Store> {
    pub session: Session<T, S>,
    networks: Vec<(String, String)>,
    account_at: Option<Instant>,
    want: Option<String>,
}

impl<T: Transport, S: Store> Poller<T, S> {
    pub fn new(session: Session<T, S>, want: Option<String>) -> Self {
        Poller {
            session,
            networks: Vec::new(),
            account_at: None,
            want,
        }
    }

    fn pick(&self) -> Result<(String, String), ApiError> {
        let hit = match &self.want {
            None => self.networks.first(),
            Some(w) => {
                let w = w.to_ascii_lowercase();
                self.networks.iter().find(|(u, n)| {
                    n.to_ascii_lowercase() == w || id_from_link(u).is_some_and(|i| i == w)
                })
            }
        };
        hit.cloned()
            .ok_or_else(|| ApiError::Parse("no matching network on the account".into()))
    }

    /// One poll: two requests (network, devices), plus the account list at
    /// start and every six hours.
    pub fn poll(&mut self) -> Result<Network, ApiError> {
        if self.networks.is_empty() || self.account_at.is_none_or(|t| t.elapsed() > ACCOUNT_EVERY) {
            self.networks = self.session.with_refresh(|a, t| a.account(t))?;
            self.account_at = Some(Instant::now());
        }
        let (link, _) = self.pick()?;
        let net = match self.session.with_refresh(|a, t| a.get(t, &link)) {
            Ok(n) => n,
            Err(e) => {
                // a network that vanished: look at the account again next time
                if matches!(e, ApiError::Status { code: 404, .. }) {
                    self.networks.clear();
                }
                return Err(e);
            }
        };
        let devices_link = net
            .pointer("/resources/devices")
            .and_then(Value::as_str)
            .map_or_else(|| format!("{link}/devices"), str::to_string);
        let devices = self.session.with_refresh(|a, t| a.get(t, &devices_link))?;
        // nodes ride inside the network reply; fetch them only if they do not
        let eeros = if net.pointer("/eeros/data").is_some_and(Value::is_array) {
            None
        } else {
            let l = net
                .pointer("/resources/eeros")
                .and_then(Value::as_str)
                .map_or_else(|| format!("{link}/eeros"), str::to_string);
            Some(self.session.with_refresh(|a, t| a.get(t, &l))?)
        };
        Ok(parse_network(&link, &net, eeros.as_ref(), &devices))
    }

    /// Pick up a token that `eero-reader login` wrote since. True when it changed.
    pub fn reload(&mut self) -> Result<bool, String> {
        self.session.reload()
    }
}

fn sleep_watching(total: Duration, mut changed: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + total;
    while Instant::now() < end {
        if changed() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

pub fn run(cfg: &Config) -> Result<(), String> {
    log::set_level(&cfg.log_level);
    let mcfg = cfg
        .mqtt
        .as_ref()
        .ok_or("the service needs an [mqtt] section with a host")?;
    let link = mqtt::connect(mcfg)?;
    let (generation, connected) = (link.generation.clone(), link.connected.clone());
    let mut publisher = Publisher::new(
        link.sink,
        &mcfg.discovery_prefix,
        &cfg.topology_topic,
        cfg.topology_max_bytes,
        cfg.clients.clone(),
    )
    .with_state_file(cfg.session_file.with_file_name("eero-announced.txt"));
    let mut poller: Option<Poller<Https, FileStore>> = None;
    let mut reading = Reading::default();
    let mut state = ReaderState::LoginRequired;
    let mut seen_gen = 0u64;
    // eero refused the session and the refresh: do not ask eero again with the
    // same dead token, only once the session file holds a new one.
    let mut dead = false;
    let _ = seen_gen;
    let mut last_msg = String::new();
    log::info("eero-reader started (read-only)");

    loop {
        if !connected.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        // poll
        if poller.is_none() {
            match Session::open(
                Eero::new(Https::new(&cfg.api_base, 25)?),
                FileStore::new(&cfg.session_file),
            ) {
                Ok(s) => poller = Some(Poller::new(s, cfg.network.clone())),
                Err(e) => {
                    note(&mut last_msg, &format!("{e}; run `eero-reader login`"));
                    state = ReaderState::LoginRequired;
                }
            }
        }
        let mut wait = cfg.poll_interval;
        if let Some(p) = poller.as_mut() {
            if dead && p.reload().unwrap_or(false) {
                log::info("new eero session found; polling again");
                dead = false;
            }
            let result = if dead {
                Err(ApiError::NeedsLogin)
            } else {
                p.poll()
            };
            match &result {
                Ok(_) => {
                    if state != ReaderState::Ok {
                        log::info("eero poll ok");
                    }
                    last_msg.clear();
                }
                Err(e) => note(&mut last_msg, &e.to_string()),
            }
            let needs_login = matches!(result, Err(ApiError::NeedsLogin));
            state = reading.take(result, iso_utc(now_epoch()));
            if needs_login {
                wait = LOGIN_RECHECK;
                dead = true;
            } else if state == ReaderState::CloudError {
                wait = backoff(cfg.poll_interval, reading.failures);
            }
        } else {
            wait = LOGIN_RECHECK;
        }
        seen_gen = generation.load(Ordering::SeqCst);
        reading.publish(&mut publisher, state, seen_gen);
        // sleep; if the broker reconnects or HA restarts, republish from cache
        let mut remaining = wait;
        loop {
            let started = Instant::now();
            if !sleep_watching(remaining, || generation.load(Ordering::SeqCst) != seen_gen) {
                break;
            }
            seen_gen = generation.load(Ordering::SeqCst);
            reading.publish(&mut publisher, state, seen_gen);
            remaining = remaining.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                break;
            }
        }
    }
}

/// Log a message once until it changes (no 1-per-minute spam).
fn note(last: &mut String, msg: &str) {
    if last != msg {
        log::warn(msg);
        *last = msg.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::Fake;
    use crate::model::fixtures::{DEVICES, NETWORK};
    use crate::secret::Secret;
    use crate::session::mem::Mem;

    fn poller(f: Fake) -> Poller<Fake, Mem> {
        let m = Mem::default();
        m.save(&Secret::new("tok-SYNTHETIC")).unwrap();
        Poller::new(Session::open(Eero::new(f), m).unwrap(), None)
    }

    fn routes() -> Fake {
        let f = Fake::default();
        f.on("GET", "/2.2/account", 200, r#"{"meta":{"code":200},"data":{"networks":{"data":[{"url":"/2.2/networks/1001","name":"Test Mesh"}]}}}"#);
        f.on(
            "GET",
            "/2.2/networks/1001",
            200,
            &format!(r#"{{"meta":{{"code":200}},"data":{NETWORK}}}"#),
        );
        f.on(
            "GET",
            "/2.2/networks/1001/devices",
            200,
            &format!(r#"{{"meta":{{"code":200}},"data":{DEVICES}}}"#),
        );
        f
    }

    fn data_status(reading: &Reading, state: ReaderState) -> String {
        use crate::publish::{STATUS_TOPIC, tests::Rec};
        let mode = crate::config::ClientMode::All;
        let mut p = Publisher::new(Rec::default(), "ha", "t/topology", 262_144, mode);
        reading.publish(&mut p, state, 1);
        let sent = &p.sink().0;
        let status = sent.iter().rev().find(|m| m.0 == STATUS_TOPIC).unwrap();
        // nothing of a dropped read is sent again
        if status.1 == "offline" {
            assert!(
                !sent
                    .iter()
                    .any(|m| m.0.starts_with("flynnos/eero/network/"))
            );
        }
        status.1.clone()
    }

    #[test]
    fn a_dead_login_marks_the_data_offline_until_the_next_good_read() {
        let good = poller(routes()).poll().unwrap();
        let mut r = Reading::default();
        let s = r.take(Ok(good.clone()), "t1".into());
        assert_eq!(data_status(&r, s), "online");
        let s = r.take(Err(ApiError::NeedsLogin), "t2".into());
        assert_eq!(data_status(&r, s), "offline");
        // a new token but no good read yet: still nothing to show
        let s = r.take(Err(ApiError::Net("down".into())), "t3".into());
        assert_eq!(data_status(&r, s), "offline");
        let s = r.take(Ok(good), "t4".into());
        assert_eq!(data_status(&r, s), "online");
    }

    #[test]
    fn a_cloud_outage_marks_the_data_offline_after_three_failed_polls() {
        let good = poller(routes()).poll().unwrap();
        let mut r = Reading::default();
        let s = r.take(Err(ApiError::Net("down".into())), "t0".into());
        assert_eq!(data_status(&r, s), "offline", "never read");
        r.take(Ok(good), "t1".into());
        for expect in ["online", "online", "offline", "offline"] {
            let s = r.take(Err(ApiError::Net("down".into())), "t2".into());
            assert_eq!(data_status(&r, s), expect);
        }
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let p = Duration::from_secs(60);
        assert_eq!(backoff(p, 0), p);
        assert_eq!(backoff(p, 1), Duration::from_secs(120));
        assert_eq!(backoff(p, 3), Duration::from_secs(480));
        assert_eq!(backoff(p, 9), MAX_BACKOFF);
        assert_eq!(backoff(p, 1000), MAX_BACKOFF);
    }

    #[test]
    fn a_poll_is_two_requests_after_the_first() {
        let mut p = poller(routes());
        let n = p.poll().unwrap();
        assert_eq!(n.nodes.len(), 3);
        assert_eq!(n.clients.len(), 5);
        assert_eq!(p.session.api.transport.seen.lock().unwrap().len(), 3); // account + 2
        p.poll().unwrap();
        assert_eq!(p.session.api.transport.seen.lock().unwrap().len(), 5); // +2 only
        assert_eq!(p.session.api.transport.count("GET", "/2.2/account"), 1);
        assert_eq!(
            p.session
                .api
                .transport
                .count("GET", "/2.2/networks/1001/eeros"),
            0
        );
    }

    #[test]
    fn nodes_are_fetched_separately_when_the_network_has_none() {
        let f = Fake::default();
        f.on("GET", "/2.2/account", 200, r#"{"meta":{"code":200},"data":{"networks":{"data":[{"url":"/2.2/networks/7","name":"N"}]}}}"#);
        f.on("GET", "/2.2/networks/7", 200, r#"{"meta":{"code":200},"data":{"name":"N","resources":{"eeros":"/2.2/networks/7/eeros"}}}"#);
        f.on(
            "GET",
            "/2.2/networks/7/devices",
            200,
            r#"{"meta":{"code":200},"data":[]}"#,
        );
        f.on("GET", "/2.2/networks/7/eeros", 200, r#"{"meta":{"code":200},"data":[{"url":"/2.2/eeros/1","location":"Test","gateway":true}]}"#);
        let n = poller(f).poll().unwrap();
        assert_eq!(n.nodes.len(), 1);
    }

    #[test]
    fn picks_a_network_by_name_or_id() {
        let mut p = poller(routes());
        p.want = Some("test mesh".into());
        assert!(p.poll().is_ok());
        let mut p = poller(routes());
        p.want = Some("1001".into());
        assert!(p.poll().is_ok());
        let mut p = poller(routes());
        p.want = Some("other".into());
        assert!(matches!(p.poll(), Err(ApiError::Parse(_))));
    }

    #[test]
    fn errors_come_back_without_secrets() {
        let f = Fake::default();
        f.on(
            "GET",
            "/2.2/account",
            429,
            r#"{"meta":{"code":429,"error":"error.rate_limited"}}"#,
        );
        let e = poller(f).poll().unwrap_err();
        assert!(e.to_string().contains("429"));
        assert!(!e.to_string().contains("SYNTHETIC"));
    }
}
