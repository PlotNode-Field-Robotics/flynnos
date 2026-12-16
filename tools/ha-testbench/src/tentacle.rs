//! The checks for the Tentacle app (FT-821 H4). The app image runs the way
//! the Supervisor runs it (options in `/data/options.json`, the token in
//! `SUPERVISOR_TOKEN`, the host journal read-only at `/var/log/journal`),
//! against the fake Supervisor ([`crate::supervisor`]) and the real Kora
//! ingest behind TLS ([`crate::kora_tls`]). These functions read what the
//! fakes logged and say what passed.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::report::Report;
use crate::supervisor::{ALLOWLIST, OPTIONS_PATH};

/// Kora's ingest path.
pub const INGEST: &str = "/kora/v1/ingest";

/// Supervisor events the synthetic replies must produce, by message start.
pub const SUPERVISOR_EVENTS: [(&str, &str); 7] = [
    ("Core update", "core update available"),
    ("OS update", "os update available"),
    ("app update", "app tb_other_app update available"),
    (
        "app in the error state",
        "app tb_example_app is in the error state",
    ),
    ("unhealthy reason", "supervisor unhealthy: docker"),
    ("Supervisor issue", "supervisor issue added: free_space"),
    ("old backup", "no backup in "),
];

/// Journal fixture lines written after the app started (must arrive).
pub const JOURNAL_NEW: [(&str, &str); 3] = [
    (
        "HA Core line",
        "tb-journal core: Setup failed for integration example_fake",
    ),
    (
        "Supervisor line",
        "tb-journal supervisor: synthetic warning",
    ),
    ("kernel line", "tb-journal kernel: synthetic line"),
];

/// The journal fixture line written before the app started (must not
/// arrive: a first start begins at `--since now`).
pub const JOURNAL_OLD: &str = "tb-journal old: written before the app started";

/// Read a JSON-lines file (missing file: no lines).
pub fn jsonl(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// The fingerprint run.sh logs: `Device key fingerprint: <16 hex>`.
pub fn logged_fingerprint(log: &str) -> Option<String> {
    let i = log.find("Device key fingerprint: ")?;
    let fp: String = log[i + 24..].chars().take(16).collect();
    (fp.len() == 16 && fp.chars().all(|c| c.is_ascii_hexdigit())).then_some(fp)
}

/// Everything Kora took, flattened.
#[derive(Default)]
pub struct Taken {
    pub batches: Vec<Value>,
    pub events: Vec<Value>,
    pub heartbeats: Vec<Value>,
}

pub fn taken(kora_log: &[Value]) -> Taken {
    let mut t = Taken::default();
    for l in kora_log {
        let b = &l["batch"];
        if !b.is_object() {
            continue;
        }
        for e in b["events"].as_array().into_iter().flatten() {
            t.events.push(e.clone());
        }
        for h in b["heartbeats"].as_array().into_iter().flatten() {
            t.heartbeats.push(h.clone());
        }
        t.batches.push(b.clone());
    }
    t
}

fn msg(e: &Value) -> &str {
    e["message"].as_str().unwrap_or("")
}

pub fn has_event(t: &Taken, start: &str) -> bool {
    t.events.iter().any(|e| msg(e).starts_with(start))
}

pub fn has_text(t: &Taken, needle: &str) -> bool {
    t.events.iter().any(|e| msg(e).contains(needle))
}

/// A heartbeat in which both the journal and the Supervisor collectors are
/// running.
pub fn healthy_heartbeat(t: &Taken) -> bool {
    t.heartbeats.iter().any(|h| {
        h["collectors"]["journal"]["ok"] == Value::Bool(true)
            && h["collectors"]["supervisor"]["ok"] == Value::Bool(true)
    })
}

/// Whether everything the check waits for has arrived.
pub fn complete(sup_log: &[Value], t: &Taken) -> bool {
    ALLOWLIST
        .iter()
        .all(|p| sup_log.iter().any(|l| l["path"] == *p))
        && SUPERVISOR_EVENTS.iter().all(|(_, s)| has_event(t, s))
        && JOURNAL_NEW.iter().all(|(_, s)| has_text(t, s))
        && healthy_heartbeat(t)
}

/// The assertions on what the fakes saw.
pub fn assert_run(
    rep: &mut Report,
    device: &str,
    container_log: &str,
    sup_log: &[Value],
    kora_log: &[Value],
) {
    const G: &str = "tentacle app";
    let fp = logged_fingerprint(container_log);
    rep.check(
        G,
        "run.sh logs the device key fingerprint",
        fp.is_some(),
        fp.clone().unwrap_or_else(|| "no fingerprint line".into()),
    );

    // Kora: the key, the requests, the batches.
    let accepts: Vec<&str> = kora_log
        .iter()
        .filter_map(|l| l["accepted_key"].as_str())
        .collect();
    rep.check(
        G,
        "Kora enrolled exactly one key, the one run.sh logged",
        accepts.len() == 1 && fp.as_deref() == accepts.first().copied(),
        format!("accepted {accepts:?}, logged {fp:?}"),
    );
    let errors = kora_log.iter().filter(|l| l.get("error").is_some()).count();
    let wrong: Vec<String> = kora_log
        .iter()
        .filter(|l| l.get("method").is_some())
        .filter(|l| l["method"] != "POST" || l["path"] != INGEST)
        .map(|l| format!("{} {}", l["method"], l["path"]))
        .collect();
    rep.check(
        G,
        "every request to Kora is a TLS POST to the ingest path",
        errors == 0 && wrong.is_empty() && !kora_log.is_empty(),
        format!(
            "{} requests, {errors} unreadable or failed TLS, other: {wrong:?}",
            kora_log.len()
        ),
    );
    let keys: std::collections::BTreeSet<&str> = kora_log
        .iter()
        .filter_map(|l| l["key_fp"].as_str())
        .collect();
    rep.check(
        G,
        "every batch is signed by that one key",
        keys.len() == 1 && fp.as_deref().is_some_and(|f| keys.contains(f)),
        format!("keys seen {keys:?}"),
    );
    let t = taken(kora_log);
    let refused: Vec<String> = kora_log
        .iter()
        .filter(|l| l["status"].as_u64().is_some_and(|s| s != 200))
        .filter(|l| l["accepted_key"].is_null())
        .map(|l| format!("{} {}", l["status"], l["reply"]))
        .collect();
    rep.check(
        G,
        "the real Kora ingest (signature, Batch::check) took the batches",
        !t.batches.is_empty() && refused.is_empty(),
        format!(
            "{} batches, {} events, {} heartbeats; refused after the accept: {refused:?}",
            t.batches.len(),
            t.events.len(),
            t.heartbeats.len()
        ),
    );
    let others: Vec<&str> = t
        .batches
        .iter()
        .chain(t.events.iter())
        .chain(t.heartbeats.iter())
        .filter_map(|x| x["device"].as_str())
        .filter(|d| *d != device)
        .collect();
    rep.check(
        G,
        "everything is about this device only",
        others.is_empty(),
        format!("device {device}; others {others:?}"),
    );
    rep.check(
        G,
        "the Tentacle started in warn mode",
        has_event(&t, "tentacle started (warn mode)"),
        "self-event",
    );

    // The Supervisor: the allowlist, GET only, the token, no refusals.
    let reqs: Vec<&Value> = sup_log.iter().filter(|l| l.get("path").is_some()).collect();
    let missing: Vec<&str> = ALLOWLIST
        .iter()
        .copied()
        .filter(|p| {
            !reqs.iter().any(|l| {
                l["path"] == *p
                    && l["agent"]
                        .as_str()
                        .is_some_and(|a| a.starts_with("tentacle/"))
            })
        })
        .collect();
    rep.check(
        G,
        "the Supervisor collector read all seven allowlisted endpoints",
        missing.is_empty(),
        format!("{} requests; missing {missing:?}", reqs.len()),
    );
    // The Tentacle's own reads are the allowlist; run.sh's bashio reads the
    // app's options (`bashio::config`) and nothing else.
    let from_tentacle = |l: &Value| {
        l["agent"]
            .as_str()
            .is_some_and(|a| a.starts_with("tentacle/"))
    };
    let outside: Vec<String> = reqs
        .iter()
        .filter(|l| {
            let get = l["method"] == "GET";
            let tentacle_ok = from_tentacle(l) && get && ALLOWLIST.iter().any(|p| l["path"] == *p);
            let runsh_ok = !from_tentacle(l) && get && l["path"] == OPTIONS_PATH;
            !(tentacle_ok || runsh_ok)
        })
        .map(|l| format!("{} {} ({})", l["method"], l["path"], l["agent"]))
        .collect();
    let unreadable = sup_log.len() - reqs.len();
    rep.check(
        G,
        "the Tentacle called nothing outside the allowlist (GET only), run.sh only its options",
        outside.is_empty() && unreadable == 0,
        format!("outside: {outside:?}; unreadable requests: {unreadable}"),
    );
    rep.check(
        G,
        "run.sh read its options from the Supervisor (bashio::config)",
        reqs.iter()
            .any(|l| !from_tentacle(l) && l["path"] == OPTIONS_PATH && l["status"] == 200),
        OPTIONS_PATH,
    );
    let bad_auth = reqs.iter().filter(|l| l["auth"] != "ok").count();
    rep.check(
        G,
        "every Supervisor request carried the app's token",
        bad_auth == 0 && !reqs.is_empty(),
        format!("{bad_auth} without it"),
    );
    let denied: Vec<String> = reqs
        .iter()
        .filter(|l| l["status"] != 200)
        .map(|l| format!("{} {}", l["status"], l["path"]))
        .collect();
    rep.check(
        G,
        "the default role got no 401 or 403 (allowlist and options)",
        denied.is_empty(),
        format!("refused: {denied:?}"),
    );

    // The events.
    for (what, start) in SUPERVISOR_EVENTS {
        rep.check(
            G,
            &format!("Supervisor event reached Kora: {what}"),
            has_event(&t, start),
            start,
        );
    }
    let sample = t
        .events
        .iter()
        .find(|e| e["fields"]["sample"] == "supervisor");
    rep.check(
        G,
        "a Supervisor sample reached Kora with the parsed fields",
        sample.is_some_and(|s| {
            s["fields"]["state"] == "running"
                && s["fields"]["healthy"] == "false"
                && s["fields"]["issues"] == "1"
        }),
        sample.map_or_else(|| "none".into(), |s| s["fields"].to_string()),
    );
    for (what, needle) in JOURNAL_NEW {
        rep.check(
            G,
            &format!("journal line reached Kora: {what}"),
            has_text(&t, needle),
            needle,
        );
    }
    let core = t.events.iter().find(|e| msg(e).contains(JOURNAL_NEW[0].1));
    rep.check(
        G,
        "the HA Core journal line keeps its container name",
        core.is_some_and(|e| e["container"] == "homeassistant"),
        core.map_or_else(|| "none".into(), |e| e["container"].to_string()),
    );
    let kernel = t.events.iter().find(|e| msg(e).contains(JOURNAL_NEW[2].1));
    rep.check(
        G,
        "the kernel journal line is a kernel event",
        kernel.is_some_and(|e| e["source"] == "kmsg"),
        kernel.map_or_else(|| "none".into(), |e| e["source"].to_string()),
    );
    rep.check(
        G,
        "the journal line from before the start was not sent (since now)",
        !has_text(&t, JOURNAL_OLD),
        JOURNAL_OLD,
    );
    rep.check(
        G,
        "a heartbeat shows the journal and Supervisor collectors ok",
        healthy_heartbeat(&t),
        format!(
            "{} heartbeats; last collectors {}",
            t.heartbeats.len(),
            t.heartbeats
                .last()
                .map_or_else(|| "none".into(), |h| h["collectors"].to_string())
        ),
    );
}

/// Every regular file under `roots` (recursively; links not followed).
pub fn files(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    while let Some(p) = stack.pop() {
        let Ok(m) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if m.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                stack.extend(rd.flatten().map(|e| e.path()));
            }
        } else if m.is_file() {
            out.push(p);
        }
    }
    out.sort();
    out
}

/// The files under `roots` that hold `canary`, and the number scanned.
pub fn canary_hits(roots: &[PathBuf], canary: &[u8]) -> (Vec<PathBuf>, usize) {
    let all = files(roots);
    let n = all.len();
    let hits = all
        .into_iter()
        .filter(|f| {
            std::fs::read(f)
                .is_ok_and(|b| !canary.is_empty() && b.windows(canary.len()).any(|w| w == canary))
        })
        .collect();
    (hits, n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_the_fingerprint_in_a_bashio_line() {
        let log = "\u{1b}[32m[12:00:00] INFO: Device key fingerprint: 0123456789abcdef\u{1b}[0m\n";
        assert_eq!(logged_fingerprint(log).as_deref(), Some("0123456789abcdef"));
        assert_eq!(logged_fingerprint("Device key fingerprint: xyz"), None);
    }

    #[test]
    fn complete_needs_everything() {
        let sup: Vec<Value> = ALLOWLIST.iter().map(|p| json!({"path": p})).collect();
        let mut events: Vec<Value> = SUPERVISOR_EVENTS
            .iter()
            .map(|(_, s)| json!({"message": format!("{s} x")}))
            .collect();
        events.extend(JOURNAL_NEW.iter().map(|(_, s)| json!({"message": s})));
        let hb = json!({"collectors": {"journal": {"ok": true}, "supervisor": {"ok": true}}});
        let log = vec![json!({"batch": {"events": events, "heartbeats": [hb]}})];
        assert!(complete(&sup, &taken(&log)));
        assert!(!complete(&sup[1..], &taken(&log)));
        let no_hb = vec![json!({"batch": {"events": [], "heartbeats": []}})];
        assert!(!complete(&sup, &taken(&no_hb)));
    }

    #[test]
    fn canary_scan_reads_nested_files() {
        let d = std::env::temp_dir().join(format!("tb-canary-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/x"), b"no secret here").unwrap();
        std::fs::write(d.join("a/y"), b"xx CANARY123 yy").unwrap();
        let (hits, n) = canary_hits(std::slice::from_ref(&d), b"CANARY123");
        assert_eq!(n, 2);
        assert_eq!(hits, vec![d.join("a/y")]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
