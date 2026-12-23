//! The Proving Ground pull (design v2 section 12).
//!
//! A scheduled job lists the public Proving Ground repository's recent
//! `bundle-*` artifacts through the GitHub REST API, downloads each new one
//! (a public artifact still needs a token to download: the config names a
//! token file, read at run time), unpacks it, and replays its raw logs
//! through the same pipeline a Tentacle and Kora run (scrub, Drain, detect,
//! plan, incidents) in the separate **lab** namespace, so lab data never
//! mixes with real devices. Each bundle is then scored against its
//! `truth.json`: detected or not, the right playbook or not, time to
//! detect, and false alarms. The results show in the scorecard as `lab`.

pub mod bundle;
#[cfg(feature = "net")]
pub mod github;
pub mod zip;

use std::collections::BTreeMap;
use std::path::Path;

use kora_core::detect::{Finding, Rarity, RarityVerdict};
use kora_core::drain::DrainConfig;
use kora_core::{Drain, Event, Scrubber};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Kora, Level, files, lock};

/// The playbook that only says "never seen before": a signal, not a
/// detection of the fault, so it is counted apart.
pub const NOVEL_PLAYBOOK: &str = "new_template";
/// How long after the repair a plan still counts as a detection.
pub const GRACE_MS: i64 = 120_000;
/// Lines replayed under one hold of Kora's lock; the lock is let go
/// between chunks so ingest is never stalled by a whole bundle.
pub const LAB_CHUNK: usize = 5000;
/// The largest artifact downloaded.
pub const MAX_ARTIFACT: u64 = 64 << 20;

/// The hosts an artifact download may be redirected to, as host-name
/// suffixes. `api.github.com` answers an artifact download with a redirect
/// to a signed storage link; GitHub serves those from its Actions hosts
/// (`*.actions.githubusercontent.com`) and from its Azure storage accounts
/// (`productionresultssa<n>.blob.core.windows.net`). A redirect anywhere
/// else is refused before any request goes out. The token is never sent on
/// the redirected request either way.
pub const REDIRECT_HOST_SUFFIXES: &[&str] =
    &[".actions.githubusercontent.com", ".blob.core.windows.net"];
/// Of the `*.blob.core.windows.net` hosts, only GitHub's own storage
/// accounts, whose names are this and at least one digit.
pub const GITHUB_BLOB_ACCOUNT_PREFIX: &str = "productionresultssa";

/// May an artifact download follow this redirect? An `https://` link on
/// the default port, no user part, to a host on
/// [`REDIRECT_HOST_SUFFIXES`] (and for Azure storage, a GitHub account).
pub fn redirect_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.contains('@') || authority.is_empty() {
        return false;
    }
    let host = match authority.split_once(':') {
        Some((h, "443")) => h,
        Some(_) => return false,
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        || host.contains("..")
    {
        return false;
    }
    REDIRECT_HOST_SUFFIXES.iter().any(|suf| {
        host.strip_suffix(suf).is_some_and(|label| {
            !label.is_empty()
                && !label.ends_with('.')
                && (*suf != ".blob.core.windows.net"
                    || (!label.contains('.')
                        && label
                            .strip_prefix(GITHUB_BLOB_ACCOUNT_PREFIX)
                            .is_some_and(|n| {
                                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                            })))
        })
    })
}

/// One artifact in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactInfo {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub expired: bool,
    /// When it was made, unix ms (0 when unknown).
    pub created_ms: i64,
}

/// Where artifacts come from: GitHub on ARCADE ([`github::GitHub`] with the
/// `net` feature), a fake in tests.
pub trait ArtifactSource {
    /// The newest artifacts of `repo` (`owner/name`).
    fn list(&mut self, repo: &str) -> Result<Vec<ArtifactInfo>, String>;
    /// One artifact's zip.
    fn download(&mut self, repo: &str, id: u64) -> Result<Vec<u8>, String>;
}

/// How one bundle scored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabResult {
    pub artifact_id: u64,
    pub artifact: String,
    pub scenario_id: String,
    pub category: String,
    /// The playbook the truth expects (`none`: no action may follow).
    pub expected_playbook: String,
    /// `ok`, or why the bundle should be read with care.
    pub status: String,
    /// The lab device name the replay used.
    pub device: String,
    pub lines: u64,
    /// Some plan (not `new_template`) between the injection and the end of
    /// the repair.
    pub detected: bool,
    /// The expected playbook planned in that window (for `none`: nothing
    /// planned at all).
    pub right_playbook: bool,
    /// From the injection to the first plan of the expected playbook (or
    /// any plan when there is no expected one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_to_detect_ms: Option<i64>,
    /// Plans before the injection, plus any plan in a `none` scenario.
    pub false_alarms: u64,
    /// "Never seen before" signals after the injection.
    pub novel: u64,
    /// Every playbook planned, with how many times.
    pub playbooks: BTreeMap<String, u64>,
    pub scored_ms: i64,
}

/// Scrub a line of a unit or container: each is a writer of its own, as on a
/// Tentacle (FT-1561).
fn scrub_line(
    sc: &mut Scrubber,
    unit: Option<&str>,
    container: Option<&str>,
    message: &str,
) -> String {
    let writer = format!("{}\0{}", unit.unwrap_or(""), container.unwrap_or(""));
    sc.scrub_stream(&writer, message).text
}

fn norm(p: &str) -> String {
    p.trim().to_ascii_lowercase().replace('-', "_")
}

/// The saved results of `<lab dir>/lab_results.jsonl`.
pub fn load_results(lab_dir: &Path) -> Vec<LabResult> {
    files::read_lines(&lab_dir.join("lab_results.jsonl"))
}

fn median(mut v: Vec<i64>) -> Option<i64> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    Some(v[v.len() / 2])
}

/// The lab part of the scorecard: totals, one row per expected playbook,
/// and the newest results.
pub fn summary(results: &[LabResult]) -> Value {
    let n = results.len() as u64;
    let det = results.iter().filter(|r| r.detected).count() as u64;
    let right = results.iter().filter(|r| r.right_playbook).count() as u64;
    let fa: u64 = results.iter().map(|r| r.false_alarms).sum();
    let ttd = median(results.iter().filter_map(|r| r.time_to_detect_ms).collect());
    let mut by: BTreeMap<String, Vec<&LabResult>> = BTreeMap::new();
    for r in results {
        by.entry(norm(&r.expected_playbook)).or_default().push(r);
    }
    let rows: Vec<Value> = by
        .iter()
        .map(|(p, rs)| {
            json!({
                "expected_playbook": p,
                "runs": rs.len(),
                "detected": rs.iter().filter(|r| r.detected).count(),
                "right_playbook": rs.iter().filter(|r| r.right_playbook).count(),
                "false_alarms": rs.iter().map(|r| r.false_alarms).sum::<u64>(),
                "median_time_to_detect_s": median(rs.iter().filter_map(|r| r.time_to_detect_ms).collect()).map(|m| m / 1000),
            })
        })
        .collect();
    let recent: Vec<&LabResult> = results.iter().rev().take(20).collect();
    json!({
        "bundles": n,
        "detected": det,
        "right_playbook": right,
        "false_alarms": fa,
        "median_time_to_detect_s": ttd.map(|m| m / 1000),
        "by_playbook": rows,
        "recent": recent,
    })
}

impl Kora {
    /// Replay one unpacked bundle in the lab namespace and score it.
    pub fn lab_score(
        &self,
        artifact_id: u64,
        artifact: &str,
        files: &BTreeMap<String, Vec<u8>>,
        now_ms: i64,
    ) -> Result<LabResult, String> {
        let b = bundle::from_files(files)?;
        let t = &b.truth;
        let scen: String = t
            .scenario_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .take(80)
            .collect();
        let device = format!("lab/{scen}/{artifact_id}");
        // one scrubber per source, which keeps each unit's and container's
        // open private-key block to itself
        let mut streams: BTreeMap<String, Scrubber> = BTreeMap::new();
        let mut names = Scrubber::new();
        let mut drain = Drain::new(DrainConfig::default());
        let mut rarity = Rarity::default();
        let mut plans: Vec<(String, i64)> = Vec::new();
        // A bundle may hold many lines: scrub and template a chunk outside
        // Kora's lock, then replay it under the lock, and let go between
        // chunks so Tentacle ingest never waits on a whole bundle.
        for chunk in b.lines.chunks(LAB_CHUNK) {
            let mut events: Vec<Event> = Vec::with_capacity(chunk.len());
            for l in chunk {
                let clean = scrub_line(
                    streams.entry(format!("{:?}", l.source)).or_default(),
                    l.unit.as_deref(),
                    l.container.as_deref(),
                    &l.message,
                );
                if clean.trim().is_empty() {
                    continue;
                }
                let m = drain.add(&clean);
                let mut e = Event::new(&device, l.source, l.time_ms, l.severity, clean.clone())
                    .with_template(m.id.clone());
                if let Some(u) = &l.unit {
                    e = e.with_unit(names.scrub(u).text);
                } else if let Some(c) = &l.container {
                    e = e.with_container(names.scrub(c).text);
                }
                events.push(e);
                // a never-seen template after the baseline is a signal of its own
                if rarity.observe(&m.id) == RarityVerdict::New && l.time_ms >= t.inject_start_ms {
                    events.push(
                        Finding::NewTemplate {
                            template: m.id.clone(),
                            text: m.template.clone(),
                        }
                        .to_event(&device, l.time_ms),
                    );
                }
            }
            events.retain(|e| e.check().is_ok());
            let mut g = lock(&self.inner);
            for e in &events {
                let out = g.lab.process(e, e.time_ms);
                for id in out.plans {
                    if let Some(w) = g.lab.would_have(&id) {
                        plans.push((w.plan.playbook.clone(), w.plan.trigger.time_ms));
                    }
                }
            }
            drop(g);
            self.lab_chunks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let mut g = lock(&self.inner);
        let _ = g.lab.flush();
        let expected = norm(&t.expected_playbook);
        let none = expected.is_empty() || expected == "none";
        let window =
            |at: i64| at >= t.inject_start_ms && at <= t.repair_end_ms.saturating_add(GRACE_MS);
        let real: Vec<&(String, i64)> = plans.iter().filter(|(p, _)| p != NOVEL_PLAYBOOK).collect();
        let detected = real.iter().any(|(_, at)| window(*at));
        let right = if none {
            real.iter().all(|(_, at)| *at < t.inject_start_ms)
        } else {
            real.iter()
                .any(|(p, at)| norm(p) == expected && window(*at))
        };
        let first = real
            .iter()
            .filter(|(p, at)| window(*at) && (none || norm(p) == expected))
            .map(|(_, at)| *at)
            .min()
            .or_else(|| {
                real.iter()
                    .filter(|(_, at)| window(*at))
                    .map(|(_, at)| *at)
                    .min()
            });
        let mut false_alarms = real
            .iter()
            .filter(|(_, at)| *at < t.inject_start_ms)
            .count() as u64;
        if none {
            false_alarms += real.iter().filter(|(_, at)| window(*at)).count() as u64;
        }
        let mut playbooks = BTreeMap::new();
        for (p, _) in &plans {
            *playbooks.entry(p.clone()).or_insert(0u64) += 1;
        }
        let r = LabResult {
            artifact_id,
            artifact: artifact.chars().take(120).collect(),
            scenario_id: t.scenario_id.clone(),
            category: t.category.clone(),
            expected_playbook: t.expected_playbook.clone(),
            status: t.status.clone(),
            device,
            lines: b.lines.len() as u64,
            detected,
            right_playbook: right,
            time_to_detect_ms: first.map(|f| f.saturating_sub(t.inject_start_ms).max(0)),
            false_alarms,
            novel: plans
                .iter()
                .filter(|(p, at)| p == NOVEL_PLAYBOOK && *at >= t.inject_start_ms)
                .count() as u64,
            playbooks,
            scored_ms: now_ms,
        };
        let path = g.lab.store.root().join("lab_results.jsonl");
        if let Err(e) = files::append_line(&path, &r) {
            drop(g);
            self.log(Level::Warn, &format!("kora lab: result not saved: {e}"));
            g = lock(&self.inner);
        }
        g.lab_results.push(r.clone());
        g.lab_seen.insert(artifact_id);
        self.save(&g);
        Ok(r)
    }

    /// One Proving Ground pull: the newest `bundle-*` artifacts not scored
    /// yet, at most `lab_max_bundles`. Returns how many were scored.
    pub fn lab_pull(&self, src: &mut dyn ArtifactSource, now_ms: i64) -> Result<usize, String> {
        let Some(repo) = self.cfg.lab_repo.clone() else {
            return Ok(0);
        };
        let seen = lock(&self.inner).lab_seen.clone();
        let mut list: Vec<ArtifactInfo> = src
            .list(&repo)?
            .into_iter()
            .filter(|a| {
                a.name.starts_with("bundle-")
                    && !a.expired
                    && a.size <= MAX_ARTIFACT
                    && !seen.contains(&a.id)
            })
            .collect();
        list.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(b.id.cmp(&a.id)));
        list.truncate(self.cfg.lab_max_bundles as usize);
        // oldest first, so the lab's planner sees time move forward
        list.reverse();
        let mut scored = 0;
        for a in list {
            let res = src
                .download(&repo, a.id)
                .and_then(|z| zip::unpack(&z))
                .and_then(|f| self.lab_score(a.id, &a.name, &f, now_ms));
            match res {
                Ok(r) => {
                    scored += 1;
                    self.log(
                        Level::Info,
                        &format!(
                            "kora lab: {} detected={} right_playbook={} false_alarms={}",
                            r.scenario_id, r.detected, r.right_playbook, r.false_alarms
                        ),
                    );
                }
                Err(e) => {
                    // a bundle that cannot be read is not tried again
                    let mut g = lock(&self.inner);
                    g.lab_seen.insert(a.id);
                    self.save(&g);
                    drop(g);
                    self.log(
                        Level::Warn,
                        &format!("kora lab: artifact {} skipped: {e}", a.id),
                    );
                }
            }
        }
        Ok(scored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_units_open_key_block_leaves_another_units_lines() {
        let mut sc = Scrubber::new();
        let marker = ["-----", "BEGIN PRIV", "ATE KEY-----"].concat();
        scrub_line(&mut sc, Some("a.service"), None, &marker);
        let line = "worker.service: Failed with result 'exit-code'.";
        assert_eq!(scrub_line(&mut sc, Some("b.service"), None, line), line);
        assert_eq!(scrub_line(&mut sc, None, Some("web"), line), line);
        let body = ["Qm7xLp2z"; 8].concat();
        assert_eq!(
            scrub_line(&mut sc, Some("a.service"), None, &body),
            "<private-key>"
        );
    }
}
