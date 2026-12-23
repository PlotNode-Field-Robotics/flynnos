//! Answers to a playbook's confirm checks, read from this device (FT-1367).
//!
//! Before an event leaves the Tentacle, the checks of the playbooks it
//! matches are answered here, so the Tentacle's own plan and Kora's plan
//! can both see whether the problem is still there. A check **passes** when
//! the problem is real (`unit_failed:x.service` passes when x is failed)
//! and **fails** when it is not (the problem went away).
//!
//! Safe on a small device:
//!
//! - every answer is a read: a file in `/proc`, `/sys` or `/run`, a symlink
//!   under `/dev/disk`, `systemctl show`, `df -P`, one `GET` to the Docker
//!   socket. Nothing is changed and nothing is installed;
//! - every program has a time limit and is killed with its process group
//!   when it runs over; a Docker read has a connect-free socket, a read
//!   timeout and a size cap;
//! - a call gives up after [`CALL_BUDGET`] in all, and no more than
//!   [`MAX_SPAWNS_PER_MIN`] programs or sockets are started in a minute;
//!   answers are kept for [`CACHE_TTL`] so a burst of events asks once;
//! - package-manager state is never queried here (that is slow on a Pi):
//!   the packages collector's own last result is used, while it is no older
//!   than [`FACT_MAX_AGE_MS`].
//!
//! **A check that cannot be answered is not answered**: no systemd, no
//! Docker, no such file, a time limit, an exhausted budget, a check this
//! module does not know, a Mac. [`Prober::answers`] leaves it out, and the
//! planner reads a missing answer as "not run", never as yes.
//!
//! Check arguments come from the event through the playbook's placeholder
//! rules (`kora_core::wire::safe_arg`), and are checked again here before
//! they go anywhere near a program or a path.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::collectors::metrics::{
    ZPOOL_LIST, arc_reclaimable_kb, parse_zpool, pool_of, pool_order, says_read_only, short_of_room,
};
use crate::util::run_cmd;

/// Longest time one call to [`Prober::answers`] may take in all.
pub const CALL_BUDGET: Duration = Duration::from_secs(6);
/// Time limit of one program or one Docker read.
pub const PROBE_LIMIT: Duration = Duration::from_secs(3);
/// Most programs or sockets started in one minute.
pub const MAX_SPAWNS_PER_MIN: usize = 30;
/// How long an answer is kept.
pub const CACHE_TTL: Duration = Duration::from_secs(15);
/// After a program ran out of its time, no program is started for this long:
/// a hung `systemctl` (a unit stuck in a state change) costs one time limit,
/// not one per event.
pub const BREAKER: Duration = Duration::from_secs(60);
/// Most checks answered for one event.
pub const MAX_CHECKS_PER_EVENT: usize = 8;
/// How old a package fact may be and still answer.
pub const FACT_MAX_AGE_MS: i64 = 24 * 3600 * 1000;
/// Most bytes read from the Docker socket for one container.
const DOCKER_MAX_BYTES: u64 = 256 * 1024;

/// The window of `unit_restarts_above` (the playbook dialect's ten minutes).
pub const RESTART_WINDOW_MS: i64 = 10 * 60 * 1000;
/// History this much short of the window still answers "no": a poll is never
/// on the second.
const RESTART_SLACK_MS: i64 = 60_000;
/// A sample older than the newest by more than this means the clock went
/// back; by less, two readers crossed and it is left out.
const RESTART_CLOCK_BACK_MS: i64 = 2 * 60 * 1000;
/// Most samples kept for one unit, and most units.
const RESTART_SAMPLES: usize = 64;
const RESTART_UNITS: usize = 1024;

/// `(time ms, NRestarts)`, oldest first.
type Restarts = VecDeque<(i64, u64)>;

/// What the collectors last saw, for the checks: the packages collector's
/// update counts and the systemd collector's restart counts.
#[derive(Debug, Clone, Default)]
pub struct Facts(
    Arc<Mutex<BTreeMap<&'static str, (i64, u64)>>>,
    Arc<Mutex<BTreeMap<String, Restarts>>>,
);

impl Facts {
    /// Remember a value seen at `at_ms`.
    pub fn set(&self, key: &'static str, at_ms: i64, value: u64) {
        if let Ok(mut g) = self.0.lock() {
            g.insert(key, (at_ms, value));
        }
    }

    /// Remember a unit's restart counter as read at `at_ms`. A clock that
    /// went back starts the history again.
    pub fn note_restarts(&self, unit: &str, at_ms: i64, count: u64) {
        let Ok(mut g) = self.1.lock() else {
            return;
        };
        if !g.contains_key(unit) && g.len() >= RESTART_UNITS {
            let cutoff = at_ms - RESTART_WINDOW_MS - RESTART_SLACK_MS;
            g.retain(|_, h| h.back().is_some_and(|(t, _)| *t >= cutoff));
            if g.len() >= RESTART_UNITS {
                return;
            }
        }
        let h = g.entry(unit.to_string()).or_default();
        if let Some(&(t, _)) = h.back()
            && t > at_ms
        {
            if t - at_ms <= RESTART_CLOCK_BACK_MS {
                return;
            }
            h.clear();
        }
        h.push_back((at_ms, count));
        while h.len() > RESTART_SAMPLES
            || h.front()
                .is_some_and(|(t, _)| at_ms - *t > RESTART_WINDOW_MS + RESTART_SLACK_MS)
        {
            h.pop_front();
        }
    }

    /// Were there at least `n` restarts of `unit` in the ten minutes before
    /// `now_ms`? A counter that went down was reset and counted from zero.
    /// `None` while the history is too short to say no.
    pub fn restarted_at_least(&self, unit: &str, n: u64, now_ms: i64) -> Option<bool> {
        let g = self.1.lock().ok()?;
        let h = g.get(unit)?;
        let cutoff = now_ms - RESTART_WINDOW_MS - RESTART_SLACK_MS;
        let mut recent = h.iter().filter(|(t, _)| *t >= cutoff);
        let &(first_ms, mut last) = recent.next()?;
        let mut climbed = 0u64;
        for &(_, c) in recent {
            climbed = climbed.saturating_add(if c >= last { c - last } else { c });
            last = c;
        }
        if climbed >= n {
            return Some(true);
        }
        (now_ms - first_ms >= RESTART_WINDOW_MS - RESTART_SLACK_MS).then_some(false)
    }

    /// The value, when it was seen within `max_age_ms` before `now_ms`.
    pub fn get(&self, key: &str, now_ms: i64, max_age_ms: i64) -> Option<u64> {
        let g = self.0.lock().ok()?;
        let (at, v) = g.get(key)?;
        (*at <= now_ms.saturating_add(60_000) && now_ms.saturating_sub(*at) <= max_age_ms)
            .then_some(*v)
    }
}

/// Where the probes look. Tests point these at a temporary directory.
#[derive(Debug, Clone)]
pub struct ProbeCfg {
    /// `systemctl`.
    pub systemctl: String,
    /// The Docker socket.
    pub docker_socket: PathBuf,
    /// `/` (a root for `run/`, `var/` and `dev/`).
    pub root: PathBuf,
    /// `/proc`.
    pub proc_root: PathBuf,
    /// `/sys`.
    pub sys_root: PathBuf,
}

#[derive(Debug, Default)]
struct State {
    cache: BTreeMap<String, (Instant, Option<bool>)>,
    spawns: VecDeque<Instant>,
    /// No program is started before this.
    quiet_until: Option<Instant>,
}

/// The prober. Cheap to clone (the state is shared).
#[derive(Debug, Clone)]
pub struct Prober {
    cfg: Arc<ProbeCfg>,
    facts: Facts,
    state: Arc<Mutex<State>>,
    /// The `zpool` program.
    zpool: Arc<str>,
    /// The `df` program.
    df: Arc<str>,
}

impl Prober {
    /// A prober over these places and package facts.
    pub fn new(cfg: ProbeCfg, facts: Facts) -> Prober {
        Prober {
            cfg: Arc::new(cfg),
            facts,
            state: Arc::new(Mutex::new(State::default())),
            zpool: ZPOOL_LIST[0].into(),
            df: "df".into(),
        }
    }

    /// Run `program` as `df` (tests).
    pub fn with_df(mut self, program: &str) -> Prober {
        self.df = program.into();
        self
    }

    /// Run `program` for `zpool` (tests).
    pub fn with_zpool(mut self, program: &str) -> Prober {
        self.zpool = program.into();
        self
    }

    /// Answer what can be answered of `checks` (rendered, `verb:arg:arg`).
    /// The result holds only checks that were answered, in order, at most
    /// [`MAX_CHECKS_PER_EVENT`] of them looked at.
    pub fn answers(&self, checks: &[String], now_ms: i64) -> Vec<(String, bool)> {
        let started = Instant::now();
        let mut out = Vec::new();
        for c in checks.iter().take(MAX_CHECKS_PER_EVENT) {
            if started.elapsed() >= CALL_BUDGET {
                break;
            }
            if let Some(v) = self.answer(c, now_ms) {
                out.push((c.clone(), v));
            }
        }
        out
    }

    fn cached(&self, check: &str) -> Option<Option<bool>> {
        let g = self.state.lock().ok()?;
        g.cache
            .get(check)
            .filter(|(at, _)| at.elapsed() < CACHE_TTL)
            .map(|(_, v)| *v)
    }

    fn remember(&self, check: &str, v: Option<bool>) {
        if let Ok(mut g) = self.state.lock() {
            if g.cache.len() >= 256 {
                g.cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
                if g.cache.len() >= 256 {
                    g.cache.clear();
                }
            }
            g.cache.insert(check.to_string(), (Instant::now(), v));
        }
    }

    /// May one more program or socket be started now? Counts it if so.
    fn spawn_ok(&self) -> bool {
        let Ok(mut g) = self.state.lock() else {
            return false;
        };
        let now = Instant::now();
        if g.quiet_until.is_some_and(|t| now < t) {
            return false;
        }
        while g
            .spawns
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            g.spawns.pop_front();
        }
        if g.spawns.len() >= MAX_SPAWNS_PER_MIN {
            return false;
        }
        g.spawns.push_back(now);
        true
    }

    /// Run a program for a check, within the budget and the breaker. A time
    /// out opens the breaker; nothing here answers by guessing.
    fn run_probe(&self, argv: &[String]) -> Option<crate::util::CmdOutput> {
        if !self.spawn_ok() {
            return None;
        }
        match run_cmd(argv, PROBE_LIMIT) {
            Ok(o) => Some(o),
            Err(e) => {
                if e.contains("timed out")
                    && let Ok(mut g) = self.state.lock()
                {
                    g.quiet_until = Some(Instant::now() + BREAKER);
                }
                None
            }
        }
    }

    /// One answer, or `None` when it cannot be given.
    pub fn answer(&self, check: &str, now_ms: i64) -> Option<bool> {
        if let Some(v) = self.cached(check) {
            return v;
        }
        let v = self.compute(check, now_ms);
        self.remember(check, v);
        v
    }

    fn compute(&self, check: &str, now_ms: i64) -> Option<bool> {
        let mut parts = check.split(':');
        let verb = parts.next()?;
        let args: Vec<&str> = parts.collect();
        if args
            .iter()
            .any(|a| !kora_core::wire::safe_arg(a) || a.len() > 128)
        {
            return None;
        }
        let arg = |i: usize| args.get(i).copied();
        match verb {
            // failed is failed; a crash loop (activating, auto-restart) is
            // failed too; anything still changing state is not answered,
            // so it is never read as "gone"
            "unit_failed" => match self.unit_prop(arg(0)?, "ActiveState")?.as_str() {
                "failed" => Some(true),
                "active" | "inactive" => Some(false),
                "activating" => {
                    (self.unit_prop(arg(0)?, "SubState")? == "auto-restart").then_some(true)
                }
                _ => None,
            },
            "unit_active" => match self.unit_prop(arg(0)?, "ActiveState")?.as_str() {
                "active" => Some(true),
                "failed" | "inactive" => Some(false),
                _ => None,
            },
            "unit_restarts_above" => {
                let unit = arg(0)?;
                let n: u64 = arg(1)?.parse().ok()?;
                let r: u64 = self.unit_prop(unit, "NRestarts")?.parse().ok()?;
                self.facts.note_restarts(unit, now_ms, r);
                self.facts.restarted_at_least(unit, n, now_ms)
            }
            // a missing container, one that is starting, restarting or
            // paused, or one with no health check is not answered
            "container_stopped" => self.container(arg(0)?, |s, _| match s {
                "exited" | "dead" => Some(true),
                "running" => Some(false),
                _ => None,
            }),
            "container_running" => self.container(arg(0)?, |s, _| match s {
                "running" => Some(true),
                "exited" | "dead" => Some(false),
                _ => None,
            }),
            "container_unhealthy" => self.container(arg(0)?, |s, h| match (s, h) {
                ("running", "unhealthy") => Some(true),
                ("running", "healthy") => Some(false),
                _ => None,
            }),
            "container_healthy" => self.container(arg(0)?, |s, h| match (s, h) {
                ("running", "healthy") => Some(true),
                ("running", "unhealthy") => Some(false),
                _ => None,
            }),
            "reboot_required" => self.reboot_required(),
            "security_updates_pending" => {
                let n: u64 = arg(0)?.parse().ok()?;
                let v = self.facts.get("security", now_ms, FACT_MAX_AGE_MS)?;
                Some(v >= n)
            }
            "updates_pending" => {
                let n: u64 = arg(0)?.parse().ok()?;
                let v = self.facts.get("updates", now_ms, FACT_MAX_AGE_MS)?;
                Some(v >= n)
            }
            "dpkg_interrupted" => {
                let dpkg = self.cfg.root.join("var/lib/dpkg");
                dpkg.is_dir().then(|| {
                    std::fs::read_dir(dpkg.join("updates"))
                        .map(|mut d| d.next().is_some())
                        .unwrap_or(false)
                })
            }
            "mount_missing" => self.mount(arg(0)?).map(|m| m.is_none()),
            "mount_present" => self.mount(arg(0)?).map(|m| m.is_some()),
            "mount_readonly" => self.writable(arg(0)?).map(|m| m == Some(false)),
            "mount_writable" => self.writable(arg(0)?).map(|m| m == Some(true)),
            "block_device_present" => self.block_device(arg(0)?),
            "block_device_absent" => self.block_device(arg(0)?).map(|p| !p),
            "memory_used_above" => {
                let n: f64 = arg(0)?.parse().ok()?;
                self.memory_used_pct().map(|u| u > n)
            }
            "temperature_above" => {
                let n: f64 = arg(0)?.parse().ok()?;
                self.temperature_c().map(|t| t > n)
            }
            "disk_used_above" => {
                let n: f64 = arg(1)?.parse().ok()?;
                self.disk_used_above(arg(0)?, n)
            }
            _ => None,
        }
    }

    fn unit_prop(&self, unit: &str, prop: &str) -> Option<String> {
        if unit.starts_with('-') || !kora_core::planner::plausible_unit(unit) {
            return None;
        }
        let o = self.run_probe(&[
            self.cfg.systemctl.clone(),
            "show".into(),
            format!("--property={prop}"),
            "--value".into(),
            "--no-pager".into(),
            "--".into(),
            unit.to_string(),
        ])?;
        if o.code != Some(0) {
            return None;
        }
        let v = String::from_utf8_lossy(&o.stdout).trim().to_string();
        (!v.is_empty() && v.len() <= 64 && !v.chars().any(char::is_control)).then_some(v)
    }

    fn reboot_required(&self) -> Option<bool> {
        // The Debian way. Another family has no such file, and no file
        // there means nothing, so it is not answered.
        let r = &self.cfg.root;
        if r.join("var/run/reboot-required").exists() || r.join("run/reboot-required").exists() {
            return Some(true);
        }
        r.join("var/lib/dpkg").is_dir().then_some(false)
    }

    /// `Some(None)`: not mounted. `Some(Some(ro))`: mounted. `None`: the
    /// mount table could not be read.
    ///
    /// Asked of the host's table (PID 1's), not the sandbox's, which has
    /// mounts of its own over `/tmp`, `/root` and the like. Read-only is what
    /// the file system says (the options after ` - `): under
    /// `ProtectSystem=strict` every mount is `ro` to the Tentacle while the
    /// host writes to it.
    fn mount(&self, path: &str) -> Option<Option<MountLine>> {
        let text = self.host_mounts()?;
        Some(mount_lines(&text).filter(|m| m.target == path).last())
    }

    /// Can what is mounted there be written? `Some(None)`: nothing is.
    /// Unanswered for an ext4 that has recorded errors and shows no
    /// read-only flag: since Linux 6.12 it may have gone read-only unsaid.
    fn writable(&self, path: &str) -> Option<Option<bool>> {
        let Some(m) = self.mount(path)? else {
            return Some(None);
        };
        if !m.read_only && m.fstype == "ext4" && self.ext4_errors(&m.dev) > 0 {
            return None;
        }
        Some(Some(!m.read_only))
    }

    /// The errors ext4 has recorded on the device `major:minor`; 0 if unknown.
    fn ext4_errors(&self, dev: &str) -> u64 {
        std::fs::canonicalize(self.cfg.sys_root.join("dev/block").join(dev))
            .ok()
            .and_then(|p| p.file_name().map(std::ffi::OsStr::to_owned))
            .and_then(|name| {
                let dir = self.cfg.sys_root.join("fs/ext4").join(name);
                read_capped(&dir.join("errors_count"), 64)
            })
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0)
    }

    /// PID 1's mount table, or our own where that cannot be read.
    fn host_mounts(&self) -> Option<String> {
        read_capped(&self.cfg.proc_root.join("1/mountinfo"), 1 << 20)
            .filter(|t| !t.is_empty())
            .or_else(|| self.own_mounts())
    }

    fn own_mounts(&self) -> Option<String> {
        read_capped(&self.cfg.proc_root.join("self/mountinfo"), 1 << 20)
    }

    fn block_device(&self, uuid: &str) -> Option<bool> {
        if uuid.contains('/') {
            return None;
        }
        let dir = self.cfg.root.join("dev/disk/by-uuid");
        if !dir.is_dir() {
            return None;
        }
        let here = |n: &str| std::fs::symlink_metadata(dir.join(n)).is_ok();
        Some(here(uuid) || here(&uuid.to_ascii_lowercase()) || here(&uuid.to_ascii_uppercase()))
    }

    fn memory_used_pct(&self) -> Option<f64> {
        let text = read_capped(&self.cfg.proc_root.join("meminfo"), 64 * 1024)?;
        let kb = |k: &str| -> Option<f64> {
            text.lines()
                .find_map(|l| l.strip_prefix(k))?
                .trim_start_matches(':')
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        };
        let total = kb("MemTotal")?;
        let arc = read_capped(
            &self.cfg.proc_root.join("spl/kstat/zfs/arcstats"),
            64 * 1024,
        )
        .map_or(0, |t| arc_reclaimable_kb(&t));
        let avail = (kb("MemAvailable")? + arc as f64).min(total);
        (total > 0.0).then(|| (total - avail) / total * 100.0)
    }

    fn temperature_c(&self) -> Option<f64> {
        let rd = std::fs::read_dir(self.cfg.sys_root.join("class/thermal")).ok()?;
        let mut best: Option<f64> = None;
        for e in rd.flatten().take(32) {
            if !e.file_name().to_string_lossy().starts_with("thermal_zone") {
                continue;
            }
            if let Some(t) =
                read_capped(&e.path().join("temp"), 64).and_then(|t| t.trim().parse::<f64>().ok())
            {
                let c = t / 1000.0;
                best = Some(best.map_or(c, |b| b.max(c)));
            }
        }
        best
    }

    /// A ZFS mount is judged by its pool and by its own figure, as the disk
    /// samples are. When the pool cannot be read the dataset's own figure can
    /// say yes, never no.
    fn disk_used_above(&self, mount: &str, n: f64) -> Option<bool> {
        if !mount.starts_with('/') {
            return None;
        }
        let host = self.host_mounts().unwrap_or_default();
        let own = self.own_mounts().unwrap_or_default();
        let (on_host, seen) = (covering(&host, mount), covering(&own, mount));
        // something of the sandbox's lies over it: `df` would answer for that
        if let (Some(h), Some(s)) = (&on_host, &seen)
            && h.dev != s.dev
        {
            return None;
        }
        let Some(zfs) = on_host.filter(|m| m.fstype == "zfs") else {
            return self.disk_used_pct(mount).map(|u| u > n);
        };
        let mut argv: Vec<String> = ZPOOL_LIST.iter().map(|s| (*s).to_string()).collect();
        argv[0] = self.zpool.to_string();
        let pool = self
            .run_probe(&argv)
            .filter(|o| o.code == Some(0))
            .and_then(|o| {
                parse_zpool(&String::from_utf8_lossy(&o.stdout)).remove(pool_of(&zfs.source))
            });
        // the pool, or a dataset of it, as the samples judge it
        let name = pool_of(&zfs.source);
        let siblings: Vec<MountLine> = mount_lines(&host)
            .filter(|m| m.fstype == "zfs" && m.source != zfs.source)
            .filter(|m| pool_of(&m.source) == name)
            .collect();
        // the pool's report speaks for its datasets, so a check of the mount
        // that stands for it does too
        let asked_order = pool_order(&zfs.target, &zfs.source, name);
        let stands_for_pool = siblings
            .iter()
            .all(|m| asked_order < pool_order(&m.target, &m.source, name));
        let others: BTreeMap<String, String> = siblings
            .into_iter()
            // what the sandbox covers (`/root`) would be answered for by it
            .filter(|m| {
                let seen = covering(&own, &m.target);
                let real = covering(&host, &m.target);
                !matches!((real, seen), (Some(h), Some(s)) if h.dev != s.dev)
            })
            .filter(|m| !m.read_only)
            .map(|m| (m.source, m.target))
            .collect();
        // asked on its own: only this answer is needed
        let asked = self
            .df_rows(&[mount.to_string()])
            .and_then(|r| r.first().copied());
        let Some(pool) = pool else {
            // without the pool the dataset's own figure can say yes, never no
            return asked.filter(|r| r.0 > n).map(|_| true);
        };
        if pool.used_pct() > n {
            return Some(true);
        }
        let (fill, avail) = asked?;
        if fill > n {
            return Some(true);
        }
        if !stands_for_pool || others.is_empty() {
            return Some(false);
        }
        // a sibling `df` cannot read (Docker's layers) is left out; when `df`
        // did not run at all, nothing is known
        let others: Vec<String> = others.into_values().take(32).collect();
        let rows = self.df_rows(&others)?;
        // one that is short of room on its own has its own report
        Some(rows.iter().enumerate().any(|(i, r)| {
            let most = rows
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .fold(avail, |most, (_, o)| most.max(o.1));
            r.0 > n && !short_of_room(r.1, &pool, most)
        }))
    }

    /// `df` of these paths: how full each is (percent) and what it has free
    /// (bytes), in order. A path `df` cannot read gives no row; `None` when
    /// `df` did not run.
    fn df_rows(&self, paths: &[String]) -> Option<Vec<(f64, u64)>> {
        let mut argv = vec![self.df.to_string(), "-Pk".to_string()];
        argv.extend_from_slice(paths);
        // it exits 1 when one path fails, and still lists the rest
        let o = self.run_probe(&argv)?;
        let rows = String::from_utf8_lossy(&o.stdout)
            .lines()
            .skip(1)
            .filter_map(|line| {
                // `source total used available capacity% mount point`
                let f: Vec<&str> = line.split_whitespace().collect();
                let cap = f.iter().position(|w| w.ends_with('%'))?;
                let avail: u64 = f.get(cap.checked_sub(1)?)?.parse().ok()?;
                let used: u64 = f.get(cap.checked_sub(2)?)?.parse().ok()?;
                let all = used.saturating_add(avail);
                let fill = if all == 0 {
                    0.0
                } else {
                    used as f64 / all as f64 * 100.0
                };
                Some((fill, avail.saturating_mul(1024)))
            })
            .collect();
        Some(rows)
    }

    fn disk_used_pct(&self, mount: &str) -> Option<f64> {
        let o = self.run_probe(&[self.df.to_string(), "-P".into(), mount.to_string()])?;
        if o.code != Some(0) {
            return None;
        }
        let text = String::from_utf8_lossy(&o.stdout);
        let line = text.lines().nth(1)?;
        let pct = line
            .split_whitespace()
            .find_map(|w| w.strip_suffix('%'))?
            .parse::<f64>()
            .ok()?;
        Some(pct)
    }

    /// `f(state, health)` over a container's Docker state. A container that
    /// does not exist (it may be recreated a moment later under the same
    /// name) is not answered.
    fn container(&self, name: &str, f: impl Fn(&str, &str) -> Option<bool>) -> Option<bool> {
        let ok = !name.is_empty()
            && name.len() <= 128
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
        if !ok || !self.spawn_ok() {
            return None;
        }
        match docker_inspect(&self.cfg.docker_socket, name)? {
            None => None,
            Some((state, health)) => f(&state, &health),
        }
    }
}

fn read_capped(p: &std::path::Path, max: u64) -> Option<String> {
    let mut s = String::new();
    std::fs::File::open(p)
        .ok()?
        .take(max)
        .read_to_string(&mut s)
        .ok()?;
    Some(s)
}

/// One mountinfo line, as far as the checks read it.
struct MountLine {
    /// `major:minor`.
    dev: String,
    target: String,
    fstype: String,
    source: String,
    read_only: bool,
}

fn mount_lines(text: &str) -> impl Iterator<Item = MountLine> {
    text.lines().filter_map(|line| {
        let (mount, fs) = line.split_once(" - ")?;
        let mut m = mount.split(' ').skip(2);
        let (dev, target) = (m.next()?, m.nth(1)?);
        let mut f = fs.split(' ');
        let (fstype, source, options) = (f.next()?, f.next()?, f.next()?);
        Some(MountLine {
            dev: dev.to_string(),
            target: unescape_mount(target),
            fstype: fstype.to_string(),
            source: source.to_string(),
            read_only: says_read_only(options),
        })
    })
}

/// The mount that `path` is on: the deepest one above it, the last of those.
fn covering(text: &str, path: &str) -> Option<MountLine> {
    mount_lines(text)
        .filter(|m| std::path::Path::new(path).starts_with(&m.target))
        .max_by_key(|m| m.target.len())
}

/// `\040` in a mount point is a space, and so on.
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            let v = (u32::from(b[i + 1] - b'0') << 6)
                | (u32::from(b[i + 2] - b'0') << 3)
                | u32::from(b[i + 3] - b'0');
            out.push(u8::try_from(v & 0xff).unwrap_or(b'?'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One read of `/containers/<name>/json`: `Some(None)` for no such
/// container, `Some(Some((status, health)))` for one, `None` when Docker
/// could not be read. Health is empty for a container without a health
/// check.
#[cfg(unix)]
fn docker_inspect(socket: &std::path::Path, name: &str) -> Option<Option<(String, String)>> {
    use std::os::unix::net::UnixStream;
    let mut s = UnixStream::connect(socket).ok()?;
    s.set_read_timeout(Some(PROBE_LIMIT)).ok()?;
    s.set_write_timeout(Some(PROBE_LIMIT)).ok()?;
    s.write_all(
        format!(
            "GET /containers/{name}/json HTTP/1.0\r\nHost: docker\r\nUser-Agent: tentacle\r\nAccept: application/json\r\n\r\n"
        )
        .as_bytes(),
    )
    .ok()?;
    let mut buf = Vec::new();
    let started = Instant::now();
    let mut chunk = [0u8; 8192];
    loop {
        if started.elapsed() >= PROBE_LIMIT || buf.len() as u64 >= DOCKER_MAX_BYTES {
            return None;
        }
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return None,
        }
    }
    let i = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&buf[..i]).into_owned();
    let status: u16 = head.split(' ').nth(1)?.parse().ok()?;
    match status {
        404 => Some(None),
        200 => {
            let v: serde_json::Value = serde_json::from_slice(&buf[i + 4..]).ok()?;
            let st = v.get("State")?;
            let status = st.get("Status")?.as_str()?.to_string();
            let health = st
                .get("Health")
                .and_then(|h| h.get("Status"))
                .and_then(|h| h.as_str())
                .unwrap_or("")
                .to_string();
            Some(Some((status, health)))
        }
        _ => None,
    }
}

#[cfg(not(unix))]
fn docker_inspect(_socket: &std::path::Path, _name: &str) -> Option<Option<(String, String)>> {
    None
}
