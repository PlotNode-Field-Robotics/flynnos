//! The service loop: poll eero's cloud, publish, back off on errors.

use crate::api::{ApiError, Eero, Session, id_from_link};
use crate::config::Config;
use crate::http::{Https, Transport};
use crate::log;
use crate::model::{Network, parse_network};
use crate::mqtt;
use crate::publish::{Publisher, ReaderState, iso_utc};
use crate::session::{FileStore, Store};
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ACCOUNT_EVERY: Duration = Duration::from_secs(6 * 3600);
pub const MAX_BACKOFF: Duration = Duration::from_secs(30 * 60);
/// A dead session is rechecked this often (the file may have a new login).
const LOGIN_RECHECK: Duration = Duration::from_secs(60);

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
    );
    let mut poller: Option<Poller<Https, FileStore>> = None;
    let mut last: Option<Network> = None;
    let mut last_poll: Option<String> = None;
    let mut state = ReaderState::LoginRequired;
    let (mut failures, mut seen_gen) = (0u32, 0u64);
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
            match result {
                Ok(net) => {
                    if state != ReaderState::Ok {
                        log::info("eero poll ok");
                    }
                    last_msg.clear();
                    state = ReaderState::Ok;
                    failures = 0;
                    let now = iso_utc(now_epoch());
                    last_poll = Some(now);
                    last = Some(net);
                }
                Err(ApiError::NeedsLogin) => {
                    note(&mut last_msg, &ApiError::NeedsLogin.to_string());
                    state = ReaderState::LoginRequired;
                    wait = LOGIN_RECHECK;
                    dead = true;
                }
                Err(e) => {
                    note(&mut last_msg, &e.to_string());
                    state = ReaderState::CloudError;
                    failures += 1;
                    wait = backoff(cfg.poll_interval, failures);
                }
            }
        } else {
            wait = LOGIN_RECHECK;
        }
        seen_gen = generation.load(Ordering::SeqCst);
        publisher.publish_reader(state, last_poll.as_deref(), seen_gen);
        if let (Some(net), true) = (&last, state == ReaderState::Ok) {
            publisher.publish_network(net, last_poll.as_deref().unwrap_or(""), seen_gen);
        }
        // sleep; if the broker reconnects or HA restarts, republish from cache
        let mut remaining = wait;
        loop {
            let started = Instant::now();
            if !sleep_watching(remaining, || generation.load(Ordering::SeqCst) != seen_gen) {
                break;
            }
            seen_gen = generation.load(Ordering::SeqCst);
            publisher.publish_reader(state, last_poll.as_deref(), seen_gen);
            if let Some(net) = &last {
                publisher.publish_network(net, last_poll.as_deref().unwrap_or(""), seen_gen);
            }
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
