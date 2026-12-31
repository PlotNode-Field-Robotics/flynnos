//! Unit tests for every rule in spec sections 1, 1.1, 5 and 6 (R7).
//! Synthetic data only.

use crate::model::*;
use crate::ojson::Ordered;
use crate::state::{AckResult, Sextant, SextantConfig, Unacked, parse_handle};
use crate::store::*;
use flynnos_items::store::{Clock, CounterRng, ManualClock};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

const H: i64 = 3_600_000;
const MIN: i64 = 60_000;

fn t0() -> i64 {
    days_from_civil(2026, 12, 8) * MS_PER_DAY + 12 * H
}

struct Rig {
    clock: Arc<ManualClock>,
    mem: MemOpStore,
    sx: Sextant,
}

fn open_over(clock: &Arc<ManualClock>, mem: &MemOpStore) -> Sextant {
    Sextant::open(
        Box::new(mem.clone()),
        clock.clone(),
        Arc::new(CounterRng::default()),
        SextantConfig::default(),
    )
    .expect("open")
}

fn rig() -> Rig {
    let clock = Arc::new(ManualClock::new(t0()));
    let mem = MemOpStore::new(clock.clone());
    let sx = open_over(&clock, &mem);
    Rig { clock, mem, sx }
}

fn kinds(mem: &MemOpStore, k: &str) -> usize {
    mem.lines()
        .iter()
        .filter(|l| l.contains(&format!("\"k\":\"{k}\"")))
        .count()
}

fn retraction(session: &str, item: u64, seq: u64, class: RClass) -> Retraction {
    Retraction {
        id: format!("r:{seq}:FT-{item}"),
        session: session.to_string(),
        item,
        class,
        seen_v: 3,
        seen_m: 1100,
        now_v: 5,
        seq,
        changed: vec!["status".into()],
        was: "status=discussing".into(),
        is: "status=decided".into(),
        by: "desk-b".into(),
        state: RState::Undelivered,
        delivered_ms: None,
        acked_ms: None,
    }
}

// ------------------------------------------------------------ days

#[test]
fn civil_day_round_trip() {
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    for d in [-1, 1, 59, 60, 365, 11_000, 20_000, 20_800, 40_000] {
        let (y, m, dd) = civil_from_days(d);
        assert_eq!(days_from_civil(y, m, dd), d);
    }
    assert_eq!(file_name(days_from_civil(2026, 12, 8)), "2026-12-08.jsonl");
    assert_eq!(day_of(-1), -1);
    assert_eq!(day_of(MS_PER_DAY), 1);
}

#[test]
fn file_names_parse_strictly() {
    let d = days_from_civil(2026, 2, 28);
    assert_eq!(parse_file_name(&file_name(d)), Some(d));
    for bad in [
        "card.json",
        "2026-12-08.json",
        "2026-13-01.jsonl",
        "2026-02-30.jsonl",
        "26-12-08.jsonl",
        "2026-12-08.jsonl.tmp",
        "x026-12-08.jsonl",
    ] {
        assert_eq!(parse_file_name(bad), None, "{bad}");
    }
}

// ------------------------------------------------------------ lines

fn sample_lines() -> Vec<Line> {
    vec![
        Line::Mint {
            s: "s-1-0123".into(),
            a: "desk-a".into(),
            d: Door::Ssh,
            c: "stdio".into(),
            t: 5,
            kf: Some("SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0".into()),
            gate: false,
        },
        Line::Brief {
            s: "s-1-0123".into(),
            m: Some(1254),
            t: 6,
            f: Some("PJ-2".into()),
            w: Some("wake-1".into()),
            gate: false,
        },
        Line::Brief {
            s: "s-1-0123".into(),
            m: Some(1255),
            t: 7,
            f: None,
            w: None,
            gate: false,
        },
        Line::Shown {
            s: "s-1-0123".into(),
            i: 12,
            v: 3,
            m: 1100,
        },
        Line::Retract {
            s: "s-1-0123".into(),
            r: "r:1250:FT-12".into(),
            st: RStep::Delivered,
            t: 8,
            detail: Some(Box::new(RDetail {
                class: RClass::Behavioural,
                item: 12,
                seen_v: 3,
                now_v: 5,
                seq: 1250,
                seen_m: 1100,
                changed: vec!["status".into(), "due".into()],
                was: "status=discussing".into(),
                is: "status=decided".into(),
                by: "desk-b".into(),
            })),
        },
        Line::Retract {
            s: "s-1-0123".into(),
            r: "r:1250:FT-12".into(),
            st: RStep::Acked,
            t: 9,
            detail: None,
        },
        Line::Touch {
            s: "s-1-0123".into(),
            t: 10,
            w: true,
        },
        Line::Touch {
            s: "s-1-0123".into(),
            t: 11,
            w: false,
        },
        Line::Fail {
            a: "desk-a".into(),
            o: "apply".into(),
            y: "no_session".into(),
            t: 12,
        },
        Line::Mint {
            s: "s-2-0456".into(),
            a: "desk-b".into(),
            d: Door::Ssh,
            c: "stdio".into(),
            t: 13,
            kf: None,
            gate: true,
        },
        Line::Brief {
            s: "s-2-0456".into(),
            m: Some(1256),
            t: 14,
            f: None,
            w: None,
            gate: true,
        },
        Line::Gate {
            a: "desk-a".into(),
            o: "apply".into(),
            y: GateVerdict::Refused,
            t: 15,
        },
        Line::Gate {
            a: "desk-a".into(),
            o: "claim".into(),
            y: GateVerdict::Warned,
            t: 16,
        },
        Line::Snap(Box::new(SnapRec {
            s: "s-1-0123".into(),
            a: "desk-a".into(),
            d: Door::Remote,
            c: "grant-7".into(),
            created: 5,
            last_call: 20,
            last_brief: Some(18),
            cursor: Some(1300),
            focus: Some("PJ-2".into()),
            focus_ms: Some(18),
            wake: None,
            key_fp: Some("SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0".into()),
            briefs: 4,
            calls: 9,
            writes: 2,
        })),
    ]
}

#[test]
fn line_round_trip() {
    for l in sample_lines() {
        let text = l.encode();
        assert!(!text.contains('\n'));
        assert_eq!(Line::decode(&text), Some(l), "{text}");
    }
}

#[test]
fn lines_are_flat_json_with_short_keys() {
    for l in sample_lines() {
        let v: serde_json::Value = serde_json::from_str(&l.encode()).unwrap();
        for (k, val) in v.as_object().unwrap() {
            assert!(k.len() <= 2, "key {k}");
            // flat: scalars, or arrays of scalars
            match val {
                serde_json::Value::Object(_) => panic!("nested object at {k}"),
                serde_json::Value::Array(a) => {
                    assert!(a.iter().all(|x| !x.is_array() && !x.is_object()))
                }
                _ => {}
            }
        }
    }
    let mint = Line::Mint {
        s: "s-1-0123".into(),
        a: "desk-a".into(),
        d: Door::Local,
        c: "stdio".into(),
        t: 5,
        kf: None,
        gate: false,
    };
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&mint.encode()).unwrap(),
        json!({"k":"s","s":"s-1-0123","a":"desk-a","d":"local","c":"stdio","t":5})
    );
}

#[test]
fn decode_rejects_junk_unknown_and_incomplete() {
    for bad in [
        "",
        "not json",
        "[1,2]",
        "{\"k\":\"s\",\"s\":\"s-1-0123\"",
        r#"{"k":"zz","s":"x","t":1}"#,
        r#"{"s":"x","t":1}"#,
        r#"{"k":"b","t":1}"#,
        r#"{"k":"r","s":"x","i":1,"v":99999999999,"m":1}"#,
    ] {
        assert_eq!(Line::decode(bad), None, "{bad}");
    }
    // a brief with no marker is a brief on an empty ledger (FT-393), not junk
    let b = Line::decode(r#"{"k":"b","s":"x","t":1}"#);
    assert!(matches!(b, Some(Line::Brief { m: None, .. })), "{b:?}");
    // a missing door means local
    let l = Line::decode(r#"{"k":"s","s":"s-1-0123","a":"a","d":"zzz","c":"c","t":1}"#);
    assert!(matches!(l, Some(Line::Mint { d: Door::Local, .. })));
}

// ------------------------------------------------------------ stores

fn tmpdir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sextant-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p
}

fn replay_all(s: &dyn OpStore) -> Vec<String> {
    let mut v = Vec::new();
    s.replay(&mut |l| v.push(l.to_string())).unwrap();
    v
}

#[test]
fn file_store_appends_to_utc_day_files_and_replays_in_order() {
    let dir = tmpdir("days");
    let clock = Arc::new(ManualClock::new(t0()));
    let mut fs = FileStore::open(&dir, clock.clone()).unwrap();
    fs.append("{\"k\":\"f\",\"n\":1}").unwrap();
    fs.append("{\"k\":\"f\",\"n\":2}").unwrap();
    clock.advance(MS_PER_DAY); // day roll
    fs.append("{\"k\":\"f\",\"n\":3}").unwrap();
    fs.sync().unwrap();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["2026-12-08.jsonl", "2026-12-09.jsonl"]);
    assert_eq!(
        replay_all(&fs),
        [
            "{\"k\":\"f\",\"n\":1}",
            "{\"k\":\"f\",\"n\":2}",
            "{\"k\":\"f\",\"n\":3}"
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_store_torn_tail_does_not_glue_onto_next_line() {
    let dir = tmpdir("torn");
    std::fs::create_dir_all(&dir).unwrap();
    let day = day_of(t0());
    std::fs::write(
        dir.join(file_name(day)),
        b"{\"k\":\"f\",\"a\":\"x\",\"o\":\"p\",\"y\":\"no_session\",\"t\":1}\n{\"k\":\"f\",\"a\":\"x",
    )
    .unwrap();
    // junk bytes and a stray non-day file are ignored
    std::fs::write(dir.join("card.json"), b"{}").unwrap();
    let clock = Arc::new(ManualClock::new(t0()));
    let mut fs = FileStore::open(&dir, clock).unwrap();
    fs.append(
        &Line::Fail {
            a: "y".into(),
            o: "apply".into(),
            y: "no_session".into(),
            t: 2,
        }
        .encode(),
    )
    .unwrap();
    let lines = replay_all(&fs);
    assert_eq!(lines.len(), 3);
    assert!(Line::decode(&lines[0]).is_some());
    assert!(Line::decode(&lines[1]).is_none()); // torn
    assert!(Line::decode(&lines[2]).is_some()); // not glued
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_store_prune_keeps_ninety_days_and_foreign_files() {
    let dir = tmpdir("prune");
    let now = t0();
    let today = day_of(now);
    std::fs::create_dir_all(&dir).unwrap();
    for d in [today - 91, today - 90, today - 1, today] {
        std::fs::write(dir.join(file_name(d)), b"{\"k\":\"q\"}\n").unwrap();
    }
    std::fs::write(dir.join("card.json"), b"{}").unwrap();
    let mut fs = FileStore::open(&dir, Arc::new(ManualClock::new(now))).unwrap();
    assert_eq!(fs.prune(now, 90).unwrap(), 1);
    assert!(!dir.join(file_name(today - 91)).exists());
    assert!(dir.join(file_name(today - 90)).exists());
    assert!(dir.join("card.json").exists());
    assert_eq!(fs.prune(now, 90).unwrap(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mem_store_prune_matches_file_store() {
    let clock = Arc::new(ManualClock::new(t0()));
    let mut mem = MemOpStore::new(clock.clone());
    let today = day_of(t0());
    for d in [today - 100, today - 91, today - 90, today] {
        mem.push_raw(d, "{\"k\":\"q\"}");
    }
    assert_eq!(mem.prune(t0(), 90).unwrap(), 2);
    assert_eq!(mem.days(), [today - 90, today]);
}

// ------------------------------------------------------------ archive (FT-1913)

fn open_dir(dir: &std::path::Path, clock: &Arc<ManualClock>, archive: bool) -> Sextant {
    Sextant::open(
        Box::new(FileStore::open(dir, clock.clone()).unwrap()),
        clock.clone(),
        Arc::new(CounterRng::default()),
        SextantConfig {
            archive,
            ..SextantConfig::default()
        },
    )
    .unwrap()
}

/// A mint line, so that a replayed day file would show up as a session.
fn old_day(dir: &std::path::Path, day: i64) -> Vec<u8> {
    let line = Line::Mint {
        s: "s-7-abcd".into(),
        a: "desk-a".into(),
        d: Door::Ssh,
        c: "stdio".into(),
        t: day * MS_PER_DAY,
        kf: None,
        gate: false,
    };
    // a torn tail too: the file moves as it is
    let bytes = format!("{}\n{{\"k\":\"r", line.encode()).into_bytes();
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(file_name(day)), &bytes).unwrap();
    bytes
}

#[test]
fn ft1913_an_expired_day_file_is_archived_unchanged_and_not_replayed() {
    let dir = tmpdir("archive");
    let old = day_of(t0()) - 91;
    let bytes = old_day(&dir, old);
    let clock = Arc::new(ManualClock::new(t0()));
    // the first open replays it once, then moves it
    let first = open_dir(&dir, &clock, true);
    let kept = dir.join(ARCHIVE_DIR).join(file_name(old));
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
    assert!(!dir.join(file_name(old)).exists());
    let stats = first.replay_stats();
    assert_eq!(stats.pruned_files, 1);
    assert_eq!(stats.archived_files, 1);
    assert_eq!(stats.archived_bytes, bytes.len() as u64);
    drop(first);
    // a restart over the archive: nothing in it is read or removed
    let again = open_dir(&dir, &clock, true);
    assert!(again.session("s-7-abcd").is_none());
    let stats = again.replay_stats();
    assert_eq!((stats.pruned_files, stats.skipped), (0, 0));
    assert_eq!(stats.archived_files, 1);
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ft1913_archive_off_deletes_as_before() {
    let dir = tmpdir("noarchive");
    let old = day_of(t0()) - 91;
    old_day(&dir, old);
    let sx = open_dir(&dir, &Arc::new(ManualClock::new(t0())), false);
    assert_eq!(sx.replay_stats().pruned_files, 1);
    assert_eq!(sx.replay_stats().archived_files, 0);
    assert!(!dir.join(file_name(old)).exists());
    assert!(!dir.join(ARCHIVE_DIR).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ft1913_the_archive_is_never_written_over() {
    let dir = tmpdir("clash");
    let now = t0();
    let old = day_of(now) - 91;
    let name = file_name(old);
    std::fs::create_dir_all(&dir).unwrap();
    let mut fs = FileStore::open(&dir, Arc::new(ManualClock::new(now))).unwrap();
    for text in ["first\n", "second\n"] {
        std::fs::write(dir.join(&name), text).unwrap();
        assert_eq!(fs.archive(now, 90).unwrap(), 1);
    }
    let kept = dir.join(ARCHIVE_DIR);
    assert_eq!(
        std::fs::read_to_string(kept.join(&name)).unwrap(),
        "first\n"
    );
    let numbered = name.replace(".jsonl", ".1.jsonl");
    assert_eq!(
        std::fs::read_to_string(kept.join(numbered)).unwrap(),
        "second\n"
    );
    assert_eq!(fs.archive_totals(), (2, 13));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ft1913_a_session_in_use_and_the_gate_start_outlive_archiving() {
    let dir = tmpdir("carry");
    let clock = Arc::new(ManualClock::new(t0()));
    let sx = open_dir(&dir, &clock, true);
    let s = sx.mint("desk-a", Door::Ssh, "stdio");
    sx.record_brief(&s.id, 1, None, None);
    // in use every 12 hours for 92 days, so its mint day leaves the live set
    for _ in 0..184 {
        clock.advance(12 * H);
        assert!(sx.touch(&s.id, false));
    }
    let since = sx.coverage().gate_since_ms;
    drop(sx);
    let again = open_dir(&dir, &clock, true);
    assert_eq!(again.session(&s.id).unwrap().created_ms, t0());
    assert_eq!(again.coverage().gate_since_ms, since);
    assert!(again.replay_stats().archived_files >= 1);
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------ handles, mint, resolve

#[test]
fn mint_handle_format_is_exact_with_counter_rng() {
    let r = rig();
    let a = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let b = r.sx.mint("desk-b", Door::Local, "mac-app");
    assert_eq!(a.id, "s-1-0123");
    assert_eq!(b.id, "s-2-z012");
    assert_eq!(a.agent, "desk-a");
    assert_eq!(a.door, Door::Ssh);
    assert_eq!(a.conn, "stdio");
    assert_eq!(a.created_ms, t0());
    assert_eq!(a.cursor, None);
    assert_eq!((a.briefs, a.calls, a.writes), (0, 0, 0));
    assert!(a.id.len() <= 48);
    assert_eq!(r.sx.counters().minted, 2);
    assert_eq!(kinds(&r.mem, "s"), 2);
}

#[test]
fn handle_parser() {
    assert_eq!(parse_handle("s-17-k3p9"), Some(17));
    for bad in [
        "",
        "s-",
        "s--k3p9",
        "s-17",
        "s-17-k3p",
        "s-17-k3p99",
        "s-17-k3pu",
        "s-1x-k3p9",
        "x-17-k3p9",
        "S-17-k3p9",
    ] {
        assert_eq!(parse_handle(bad), None, "{bad}");
    }
    assert_eq!(parse_handle(&format!("s-{}-k3p9", "9".repeat(60))), None);
}

#[test]
fn session_numbers_continue_after_replay() {
    let r = rig();
    r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.mint("desk-a", Door::Ssh, "stdio");
    let again = open_over(&r.clock, &r.mem);
    let s = again.mint("desk-a", Door::Ssh, "stdio");
    assert!(s.id.starts_with("s-3-"), "{}", s.id);
}

#[test]
fn resolve_ok_missing_unknown_foreign() {
    let r = rig();
    let a = r.sx.mint("desk-a", Door::Ssh, "stdio");
    assert!(matches!(r.sx.resolve("desk-a", Some(&a.id)), Resolved::Ok(s) if s.id == a.id));
    assert_eq!(r.sx.resolve("desk-a", None), Resolved::Missing);
    assert_eq!(
        r.sx.resolve("desk-a", Some("s-9-zzzz")),
        Resolved::Unknown("s-9-zzzz".into())
    );
    assert_eq!(
        r.sx.resolve("desk-b", Some(&a.id)),
        Resolved::Foreign(a.id.clone())
    );
}

#[test]
fn principal_mints_only_for_write_capable_non_humans() {
    let p = |human, can_write| Principal {
        agent: "x".into(),
        door: Door::Local,
        human,
        can_write,
        key_fp: None,
    };
    assert!(p(false, true).mints_session());
    assert!(!p(true, true).mints_session());
    assert!(!p(false, false).mints_session());
}

#[test]
fn door_codes_round_trip() {
    for d in [Door::Ssh, Door::Local, Door::Remote, Door::Http] {
        assert_eq!(Door::parse(d.as_str()), Some(d));
    }
    assert_eq!(Door::parse("telnet"), None);
}

// ------------------------------------------------------------ cursor per session

#[test]
fn cursor_is_per_session_and_a_brief_never_moves_another() {
    let r = rig();
    let s1 = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let s2 = r.sx.mint("desk-a", Door::Ssh, "stdio");
    assert!(r.sx.record_brief(&s1.id, 100, None, None));
    assert_eq!(r.sx.session(&s1.id).unwrap().cursor, Some(100));
    assert_eq!(r.sx.session(&s2.id).unwrap().cursor, None);
    r.clock.advance(MIN);
    assert!(r.sx.record_brief(&s2.id, 140, None, None));
    r.clock.advance(MIN);
    assert!(r.sx.record_brief(&s1.id, 150, None, None));
    assert_eq!(r.sx.session(&s1.id).unwrap().cursor, Some(150));
    assert_eq!(r.sx.session(&s2.id).unwrap().cursor, Some(140));
    assert_eq!(r.sx.session(&s1.id).unwrap().briefs, 2);
    assert_eq!(r.sx.session(&s2.id).unwrap().briefs, 1);
    assert!(!r.sx.record_brief("s-9-zzzz", 1, None, None));
}

#[test]
fn latest_cursor_is_the_newest_among_the_principals_sessions() {
    let r = rig();
    let a1 = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let a2 = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let b1 = r.sx.mint("desk-b", Door::Ssh, "stdio");
    let a3 = r.sx.mint("desk-a", Door::Ssh, "stdio"); // never briefed
    r.sx.record_brief(&a1.id, 1114, None, None);
    r.sx.record_brief(&a2.id, 1200, None, None);
    r.sx.record_brief(&b1.id, 9999, None, None);
    assert_eq!(r.sx.latest_cursor("desk-a"), Some(1200));
    assert_eq!(r.sx.latest_cursor("desk-b"), Some(9999));
    assert_eq!(r.sx.latest_cursor("code"), None);
    let _ = a3;
}

#[test]
fn record_brief_sets_times_focus_and_wake_sticky() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.clock.advance(5 * MIN);
    r.sx.record_brief(&s.id, 10, Some("PJ-2"), Some("wake-1"));
    let x = r.sx.session(&s.id).unwrap();
    assert_eq!(x.last_brief_ms, Some(t0() + 5 * MIN));
    assert_eq!(x.last_call_ms, t0() + 5 * MIN);
    assert_eq!(x.focus.as_deref(), Some("PJ-2"));
    assert_eq!(x.wake.as_deref(), Some("wake-1"));
    r.sx.record_brief(&s.id, 11, None, None);
    let x = r.sx.session(&s.id).unwrap();
    assert_eq!(x.focus.as_deref(), Some("PJ-2"));
    assert_eq!(x.wake.as_deref(), Some("wake-1"));
    r.sx.record_brief(&s.id, 12, Some("FT-12"), None);
    assert_eq!(r.sx.session(&s.id).unwrap().focus.as_deref(), Some("FT-12"));
}

// ------------------------------------------------------------ touch, status

#[test]
fn touch_counts_every_call_but_logs_once_a_minute() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    for _ in 0..3 {
        assert!(r.sx.touch(&s.id, false));
    }
    // a session's first write is always logged (FT-193), the rest wait
    assert!(r.sx.touch(&s.id, true));
    assert_eq!(kinds(&r.mem, "c"), 2);
    assert!(r.sx.touch(&s.id, true));
    assert_eq!(kinds(&r.mem, "c"), 2);
    let x = r.sx.session(&s.id).unwrap();
    assert_eq!((x.calls, x.writes), (5, 2));
    r.clock.advance(MIN);
    r.sx.touch(&s.id, true);
    assert_eq!(kinds(&r.mem, "c"), 3);
    let x = r.sx.session(&s.id).unwrap();
    assert_eq!((x.calls, x.writes), (6, 3));
    assert_eq!(x.last_call_ms, t0() + MIN);
    assert!(!r.sx.touch("s-9-zzzz", false));
}

#[test]
fn quiet_sessions_are_writers_past_the_quiet_time_and_inside_the_window() {
    let r = rig();
    let writer = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let reader = r.sx.mint("desk-b", Door::Ssh, "stdio");
    let late = r.sx.mint("code", Door::Ssh, "stdio");
    r.sx.touch(&writer.id, true);
    r.sx.touch(&reader.id, false);
    r.clock.advance(20 * MIN);
    r.sx.touch(&late.id, true);
    // nobody has been quiet for 30 minutes yet
    assert!(r.sx.quiet_sessions(30 * MIN, 48 * H).is_empty());
    r.clock.advance(11 * MIN);
    let ids: Vec<String> =
        r.sx.quiet_sessions(30 * MIN, 48 * H)
            .into_iter()
            .map(|s| s.id)
            .collect();
    // the writer, never the reader (no writes) and never the one that is
    // only 11 minutes quiet
    assert_eq!(ids, vec![writer.id.clone()]);
    // past the window it is no longer listed
    r.clock.advance(48 * H);
    assert!(r.sx.quiet_sessions(30 * MIN, 48 * H).is_empty());
}

#[test]
fn status_thresholds_live_idle_ended() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let st = |r: &Rig| r.sx.status_of(&r.sx.session(&s.id).unwrap());
    assert_eq!(st(&r), SessionStatus::Live);
    r.clock.advance(30 * MIN - 1);
    assert_eq!(st(&r), SessionStatus::Live);
    r.clock.advance(1);
    assert_eq!(st(&r), SessionStatus::Idle);
    assert!(r.sx.live_sessions().is_empty());
    assert_eq!(r.sx.registry().len(), 1);
    r.clock.advance(24 * H - 30 * MIN - 1);
    assert_eq!(st(&r), SessionStatus::Idle);
    r.clock.advance(1);
    assert_eq!(st(&r), SessionStatus::Ended);
    // an ended handle is still accepted while it exists, and becomes live
    assert!(matches!(
        r.sx.resolve("desk-a", Some(&s.id)),
        Resolved::Ok(_)
    ));
}

#[test]
fn resumed_ended_session_becomes_live_again() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.record_brief(&s.id, 1, None, None);
    r.sx.record_brief(&s.id, 2, None, None); // two briefs: kept past a day roll
    r.clock.advance(2 * MS_PER_DAY);
    assert!(r.sx.touch(&s.id, false));
    assert_eq!(
        r.sx.status_of(&r.sx.session(&s.id).unwrap()),
        SessionStatus::Live
    );
    assert_eq!(r.sx.live_sessions().len(), 1);
}

#[test]
fn day_roll_drops_a_session_with_one_brief_and_no_later_call() {
    let r = rig();
    let once = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let twice = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.record_brief(&once.id, 5, None, None);
    r.sx.record_brief(&twice.id, 5, None, None);
    r.sx.record_brief(&twice.id, 6, None, None);
    r.sx.record_shown(&once.id, &[(1, 1)], 5);
    r.clock.advance(MS_PER_DAY + 2 * H); // next UTC day, > 24 h idle
    r.sx.touch(&twice.id, false); // triggers the roll
    assert_eq!(r.sx.session(&once.id), None);
    assert!(r.sx.shown(&once.id).is_empty());
    assert!(r.sx.session(&twice.id).is_some());
    assert_eq!(
        r.sx.resolve("desk-a", Some(&once.id)),
        Resolved::Unknown(once.id.clone())
    );
}

// ------------------------------------------------------------ read log

#[test]
fn read_log_keeps_latest_per_item_and_logs_only_changes() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    assert_eq!(r.sx.record_shown(&s.id, &[(12, 3), (13, 1)], 1100), 2);
    assert_eq!(kinds(&r.mem, "r"), 2);
    // same (item, v) again: nothing on disk, shown.m unchanged
    assert_eq!(r.sx.record_shown(&s.id, &[(12, 3)], 1200), 0);
    assert_eq!(kinds(&r.mem, "r"), 2);
    assert_eq!(r.sx.shown_item(&s.id, 12), Some(Shown { v: 3, m: 1100 }));
    // a new version is logged and replaces
    assert_eq!(r.sx.record_shown(&s.id, &[(12, 5)], 1300), 1);
    assert_eq!(r.sx.shown_item(&s.id, 12), Some(Shown { v: 5, m: 1300 }));
    assert_eq!(r.sx.shown(&s.id).len(), 2);
    assert_eq!(r.sx.shown_item(&s.id, 99), None);
}

#[test]
fn read_log_is_per_session_and_ignores_unknown_sessions() {
    let r = rig();
    let a = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let b = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.record_shown(&a.id, &[(1, 1)], 10);
    assert_eq!(r.sx.shown(&b.id).len(), 0);
    assert_eq!(r.sx.record_shown("s-9-zzzz", &[(1, 1)], 10), 0);
    assert_eq!(kinds(&r.mem, "r"), 1);
}

// ------------------------------------------------------------ retractions

#[test]
fn retraction_deliver_ack_and_counters() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let ret = retraction(&s.id, 12, 1250, RClass::Behavioural);
    assert!(r.sx.deliver_retraction(&ret));
    let got = r.sx.retraction(&s.id, &ret.id).unwrap();
    assert_eq!(got.state, RState::Delivered);
    assert_eq!(got.delivered_ms, Some(t0()));
    assert_eq!(got.changed, ["status"]);
    assert_eq!(r.sx.open_retractions(&s.id).len(), 1);
    // re-delivering the same id is a no-op
    assert!(r.sx.deliver_retraction(&ret));
    assert_eq!(kinds(&r.mem, "x"), 1);
    r.clock.advance(MIN);
    assert_eq!(r.sx.ack_retraction(&s.id, &ret.id), AckResult::Acked);
    let got = r.sx.retraction(&s.id, &ret.id).unwrap();
    assert_eq!(got.state, RState::Acknowledged);
    assert_eq!(got.acked_ms, Some(t0() + MIN));
    assert!(r.sx.open_retractions(&s.id).is_empty());
    assert_eq!(r.sx.counters().acked, 1);
    assert_eq!(r.sx.ack_retraction(&s.id, &ret.id), AckResult::Already);
    assert_eq!(r.sx.ack_retraction(&s.id, "r:1:FT-1"), AckResult::Unknown);
    assert_eq!(r.sx.counters().acked, 1);
}

#[test]
fn informational_ack_does_not_count_as_an_ack_of_a_required_class() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let ret = retraction(&s.id, 7, 1260, RClass::Informational);
    r.sx.deliver_retraction(&ret);
    assert_eq!(r.sx.ack_retraction(&s.id, &ret.id), AckResult::Acked);
    assert_eq!(r.sx.counters().acked, 0);
    assert!(!RClass::Informational.ack_required());
    assert!(RClass::Safety.ack_required() && RClass::Behavioural.ack_required());
}

#[test]
fn newer_retraction_supersedes_the_open_one() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let old = retraction(&s.id, 12, 1250, RClass::Behavioural);
    let new = retraction(&s.id, 12, 1300, RClass::Behavioural);
    r.sx.deliver_retraction(&old);
    r.sx.deliver_retraction(&new);
    assert_eq!(r.sx.ack_retraction(&s.id, &old.id), AckResult::Unknown);
    let open = r.sx.open_retractions(&s.id);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id, new.id);
    // the superseded state was logged
    assert!(r.mem.lines().iter().any(|l| l.contains("\"st\":\"s\"")));
}

/// FT-1705: a crash right after the first of the two writes keeps the change.
#[test]
fn a_crash_while_superseding_loses_no_open_retraction() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.deliver_retraction(&retraction(&s.id, 12, 1250, RClass::Behavioural));
    let before = r.mem.lines().len();
    r.sx.deliver_retraction(&retraction(&s.id, 12, 1300, RClass::Behavioural));
    let torn = MemOpStore::new(r.clock.clone());
    let day = r.mem.days()[0];
    for line in r.mem.lines().iter().take(before + 1) {
        torn.push_raw(day, line);
    }
    let open = open_over(&r.clock, &torn).open_retractions(&s.id);
    assert_eq!(open.len(), 1, "{open:?}");
}

/// FT-1477: a lower class never replaces an open row that needs an ack.
#[test]
fn a_lower_class_never_replaces_an_open_safety_retraction() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let old = retraction(&s.id, 12, 1250, RClass::Safety);
    let new = Retraction {
        seen_v: 5,
        seen_m: 1260,
        now_v: 6,
        changed: vec!["closed".into()],
        was: "state=open".into(),
        is: "state=closed:done".into(),
        ..retraction(&s.id, 12, 1300, RClass::Informational)
    };
    r.sx.deliver_retraction(&old);
    r.sx.deliver_retraction(&new);
    let open = r.sx.open_retractions(&s.id);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].class, RClass::Safety);
    assert_eq!(open[0].changed, ["closed", "status"]);
    assert_eq!(open[0].was, "state=open; status=discussing");
    assert_eq!(open[0].is, "state=closed:done; status=decided");
    assert_eq!(
        (open[0].seen_v, open[0].seen_m, open[0].now_v),
        (3, 1100, 6)
    );
    // the merged row is what a restart reads back
    let again = open_over(&r.clock, &r.mem);
    assert_eq!(again.open_retractions(&s.id), open);
    // once acknowledged, the next change stands alone
    assert_eq!(r.sx.ack_retraction(&s.id, &open[0].id), AckResult::Acked);
    r.sx.deliver_retraction(&retraction(&s.id, 12, 1400, RClass::Informational));
    let open = r.sx.open_retractions(&s.id);
    assert_eq!(open[0].class, RClass::Informational);
    assert_eq!(open[0].changed, ["status"]);
}

#[test]
fn open_retractions_sort_by_class_then_seq() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    for (item, seq, class) in [
        (1, 1500, RClass::Informational),
        (2, 1400, RClass::Behavioural),
        (3, 1450, RClass::Safety),
        (4, 1350, RClass::Behavioural),
    ] {
        r.sx.deliver_retraction(&retraction(&s.id, item, seq, class));
    }
    let order: Vec<u64> =
        r.sx.open_retractions(&s.id)
            .iter()
            .map(|x| x.item)
            .collect();
    assert_eq!(order, [3, 4, 2, 1]);
}

#[test]
fn retractions_for_unknown_sessions_are_refused() {
    let r = rig();
    assert!(
        !r.sx
            .deliver_retraction(&retraction("s-9-zzzz", 1, 1, RClass::Safety))
    );
    assert_eq!(
        r.sx.ack_retraction("s-9-zzzz", "r:1:FT-1"),
        AckResult::Unknown
    );
}

#[test]
fn class_and_state_codes() {
    assert!(RClass::Safety < RClass::Behavioural && RClass::Behavioural < RClass::Informational);
    for c in [RClass::Safety, RClass::Behavioural, RClass::Informational] {
        assert_eq!(RClass::parse(c.as_str()), Some(c));
    }
    assert!(RState::Undelivered.is_open() && RState::Delivered.is_open());
    for s in [RState::Acknowledged, RState::Verified, RState::Superseded] {
        assert!(!s.is_open());
    }
}

// ------------------------------------------------------------ failures, plans, degraded

#[test]
fn note_fail_logs_and_counts() {
    let r = rig();
    r.sx.note_fail("desk-a", "apply", FailWhy::NoSession);
    r.sx.note_fail("desk-a", "plan", FailWhy::UnknownSession);
    r.sx.note_fail("desk-a", "claim", FailWhy::ForeignSession);
    assert_eq!(r.sx.counters().writes_no_session, 3);
    assert_eq!(kinds(&r.mem, "f"), 3);
    for w in [
        FailWhy::NoSession,
        FailWhy::UnknownSession,
        FailWhy::ForeignSession,
    ] {
        assert_eq!(FailWhy::parse(w.as_str()), Some(w));
    }
}

#[test]
fn gate_counters_are_persisted_and_replayed() {
    let r = rig();
    r.sx.note_gate("desk-a", "apply", GateVerdict::Warned);
    r.sx.note_gate("desk-a", "apply", GateVerdict::Warned);
    r.sx.note_gate("desk-a", "claim", GateVerdict::Refused);
    let c = r.sx.counters();
    assert_eq!((c.gate_warned, c.gate_refused), (2, 1));
    assert_eq!(kinds(&r.mem, "g"), 3);
    let again = open_over(&r.clock, &r.mem);
    let c = again.counters();
    assert_eq!((c.gate_warned, c.gate_refused), (2, 1));
}

#[test]
fn plan_targets_are_remembered_until_they_expire() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.remember_plan("pl-1", &s.id, vec![12, 13], t0() + 10 * MIN);
    assert_eq!(
        r.sx.plan_targets("pl-1"),
        Some((s.id.clone(), vec![12, 13]))
    );
    assert_eq!(r.sx.plan_targets("pl-2"), None);
    r.clock.advance(10 * MIN);
    assert_eq!(r.sx.plan_targets("pl-1"), None);
    r.sx.remember_plan("pl-3", &s.id, vec![1], t0() + 60 * MIN);
    r.sx.forget_plan("pl-3");
    assert_eq!(r.sx.plan_targets("pl-3"), None);
    // memory only: nothing on disk, nothing after a restart
    r.sx.remember_plan("pl-4", &s.id, vec![1], t0() + 60 * MIN);
    assert_eq!(kinds(&r.mem, "p"), 0);
    let again = open_over(&r.clock, &r.mem);
    assert_eq!(again.plan_targets("pl-4"), None);
}

#[test]
fn append_failure_sets_degraded_but_state_keeps_working() {
    let r = rig();
    assert!(!r.sx.degraded());
    r.mem.set_failing(true);
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    assert!(r.sx.degraded());
    assert!(matches!(
        r.sx.resolve("desk-a", Some(&s.id)),
        Resolved::Ok(_)
    ));
    r.mem.set_failing(false);
    r.sx.record_brief(&s.id, 3, None, None);
    assert!(!r.sx.degraded());
}

// ------------------------------------------------------------ replay

fn scenario(r: &Rig) -> (Session, Session) {
    let s1 = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let s2 = r.sx.mint("desk-b", Door::Remote, "grant-7");
    r.clock.advance(2 * MIN);
    r.sx.touch(&s1.id, false);
    r.sx.record_brief(&s1.id, 1114, Some("PJ-2"), Some("wake-1"));
    r.sx.record_shown(&s1.id, &[(12, 3), (13, 1), (14, 2)], 1114);
    r.clock.advance(2 * MIN);
    r.sx.touch(&s1.id, true);
    r.sx.record_shown(&s1.id, &[(12, 5)], 1200);
    r.clock.advance(2 * MIN);
    r.sx.touch(&s2.id, false);
    r.sx.record_brief(&s2.id, 1210, None, None);
    r.sx.record_brief(&s2.id, 1220, None, None);
    let a = retraction(&s1.id, 12, 1250, RClass::Safety);
    let b = retraction(&s1.id, 13, 1251, RClass::Informational);
    let c = retraction(&s1.id, 12, 1300, RClass::Safety);
    r.sx.deliver_retraction(&a);
    r.sx.deliver_retraction(&b);
    r.sx.deliver_retraction(&c); // supersedes a
    r.sx.ack_retraction(&s1.id, &b.id);
    r.sx.note_fail("desk-a", "apply", FailWhy::NoSession);
    (s1, s2)
}

#[test]
fn replay_rebuilds_a_state_equal_to_the_live_state() {
    let r = rig();
    scenario(&r);
    let live = r.sx.snapshot();
    let stats_lines = r.mem.lines().len() as u64;
    let again = open_over(&r.clock, &r.mem);
    assert_eq!(again.snapshot(), live);
    let st = again.replay_stats();
    assert_eq!(st.lines, stats_lines);
    assert_eq!(st.skipped, 0);
    assert_eq!(st.pruned_files, 0);
    assert_eq!(again.latest_cursor("desk-a"), Some(1114));
    assert_eq!(
        again
            .open_retractions(&live.sessions.keys().next().unwrap().clone())
            .len(),
        1
    );
}

#[test]
fn replay_then_continue_matches_never_restarting() {
    let a = rig();
    let b = rig();
    let (s1, _) = scenario(&a);
    scenario(&b);
    let b2 = open_over(&b.clock, &b.mem); // restart b mid-way
    for (clock, sx) in [(&a.clock, &a.sx), (&b.clock, &b2)] {
        clock.advance(5 * MIN);
        sx.touch(&s1.id, true);
        sx.record_brief(&s1.id, 1300, None, None);
        let s3 = sx.mint("desk-a", Door::Ssh, "stdio");
        assert!(s3.id.starts_with("s-3-"));
    }
    assert_eq!(a.sx.snapshot().sessions[&s1.id].briefs, 2);
    assert_eq!(
        a.sx.snapshot().sessions[&s1.id].cursor,
        b2.snapshot().sessions[&s1.id].cursor
    );
    assert_eq!(a.sx.snapshot().shown, b2.snapshot().shown);
    assert_eq!(a.sx.snapshot().retractions, b2.snapshot().retractions);
}

#[test]
fn replay_skips_torn_unknown_and_orphan_lines() {
    let clock = Arc::new(ManualClock::new(t0()));
    let mem = MemOpStore::new(clock.clone());
    let today = day_of(t0());
    let mint = Line::Mint {
        s: "s-4-abcd".into(),
        a: "desk-a".into(),
        d: Door::Ssh,
        c: "stdio".into(),
        t: t0(),
        kf: None,
        gate: false,
    };
    mem.push_raw(today, "{\"k\":\"b\",\"s\":\"s-9-orph\"");
    mem.push_raw(today, &mint.encode());
    mem.push_raw(today, r#"{"k":"z","future":1}"#);
    mem.push_raw(
        today,
        &Line::Brief {
            s: "s-77-orph".into(),
            m: Some(5),
            t: t0(),
            f: None,
            w: None,
            gate: false,
        }
        .encode(),
    );
    mem.push_raw(today, "{\"k\":\"c\",\"s\":\"s-4-abcd\",\"t\":");
    let sx = open_over(&clock, &mem);
    let st = sx.replay_stats();
    assert_eq!(st.lines, 2); // the mint and the orphan brief parsed
    assert_eq!(st.skipped, 3);
    let snap = sx.snapshot();
    assert_eq!(snap.sessions.len(), 1);
    assert_eq!(snap.next_n, 5);
    assert_eq!(snap.sessions["s-4-abcd"].cursor, None);
}

#[test]
fn start_prunes_old_days_and_keeps_live_sessions_findable() {
    let clock = Arc::new(ManualClock::new(t0()));
    let mem = MemOpStore::new(clock.clone());
    let today = day_of(t0());
    // an old unrelated line, and a session still in use whose mint line sits
    // in the day file that falls out of retention
    mem.push_raw(
        today - 100,
        &Line::Fail {
            a: "x".into(),
            o: "apply".into(),
            y: "no_session".into(),
            t: 1,
        }
        .encode(),
    );
    mem.push_raw(
        today - 91,
        &Line::Mint {
            s: "s-1-abcd".into(),
            a: "desk-a".into(),
            d: Door::Ssh,
            c: "stdio".into(),
            t: t0() - 91 * MS_PER_DAY,
            kf: None,
            gate: false,
        }
        .encode(),
    );
    mem.push_raw(
        today - 91,
        &Line::Shown {
            s: "s-1-abcd".into(),
            i: 7,
            v: 2,
            m: 9,
        }
        .encode(),
    );
    mem.push_raw(
        today,
        &Line::Touch {
            s: "s-1-abcd".into(),
            t: t0() - H,
            w: false,
        }
        .encode(),
    );
    mem.push_raw(
        today - 90,
        &Line::Fail {
            a: "x".into(),
            o: "plan".into(),
            y: "no_session".into(),
            t: 2,
        }
        .encode(),
    );
    let sx = open_over(&clock, &mem);
    assert_eq!(sx.replay_stats().pruned_files, 2);
    assert_eq!(mem.days(), [today - 90, today]);
    assert!(sx.session("s-1-abcd").is_some());
    // after a restart the carried-forward line still finds it
    let again = open_over(&clock, &mem);
    assert!(again.session("s-1-abcd").is_some());
    assert_eq!(
        again.session("s-1-abcd").unwrap().created_ms,
        t0() - 91 * MS_PER_DAY
    );
}

#[test]
fn day_roll_prunes_during_a_long_run() {
    let r = rig();
    r.sx.mint("desk-a", Door::Ssh, "stdio");
    let today = day_of(t0());
    r.mem.push_raw(today - 89, "{\"k\":\"q\"}");
    // 2 days later the day-89 file is 91 days old
    r.clock.advance(2 * MS_PER_DAY);
    r.sx.touch("s-1-0123", false);
    assert!(!r.mem.days().contains(&(today - 89)));
    // a mint more than 24 h ago with no brief was dropped by the same roll
    assert!(r.sx.session("s-1-0123").is_none());
}

// ------------------------------------------------------------ ordered writer

#[test]
fn ordered_writer_keeps_insertion_order_and_escapes() {
    let mut o = Ordered::new();
    o.push("v", json!("brief/2"))
        .push("model", json!("a \"b\"\n"))
        .push("marker", json!("m:1254"))
        .push("a", json!({"b": [1, 2]}))
        .push("home_zone", json!(null));
    assert_eq!(
        o.to_text(),
        r#"{"v":"brief/2","model":"a \"b\"\n","marker":"m:1254","a":{"b":[1,2]},"home_zone":null}"#
    );
    let back: serde_json::Value = serde_json::from_str(&o.to_text()).unwrap();
    assert_eq!(back, o.clone().into_value());
    assert_eq!(
        o.keys().collect::<Vec<_>>(),
        ["v", "model", "marker", "a", "home_zone"]
    );
    assert_eq!(o.to_map().len(), 5);
    assert_eq!(o.len(), 5);
}

#[test]
fn ordered_writer_replaces_a_repeated_key_in_place_and_removes() {
    let mut o = Ordered::new();
    assert!(o.is_empty());
    o.push("a", json!(1))
        .push("b", json!(2))
        .push("a", json!(3));
    assert_eq!(o.to_text(), r#"{"a":3,"b":2}"#);
    assert_eq!(o.get("b"), Some(&json!(2)));
    assert_eq!(o.remove("a"), Some(json!(3)));
    assert_eq!(o.remove("a"), None);
    assert_eq!(o.to_text(), r#"{"b":2}"#);
    assert_eq!(Ordered::new().to_text(), "{}");
}

#[test]
fn clock_trait_object_is_usable_by_the_file_store() {
    let c: Arc<dyn Clock> = Arc::new(ManualClock::new(5));
    assert_eq!(c.now_ms(), 5);
}

// ------------------------------------------------------------ orientation counters

#[test]
fn orientation_window_counts_every_kind_and_replays() {
    let r = rig();
    let a =
        r.sx.mint_caused("desk-a", Door::Ssh, "stdio", None, Cause::Brief);
    let ro =
        r.sx.mint_caused("desk-d", Door::Ssh, "stdio", None, Cause::Brief);
    let g =
        r.sx.mint_caused("desk-b", Door::Ssh, "stdio", None, Cause::Gate);
    // a refusal's briefing is never a re-orient; the agent's own first brief
    // is not either; its second is
    assert!(r.sx.record_brief_caused(&g.id, Some(1), None, None, Cause::Gate));
    assert!(r.sx.record_brief(&a.id, 1, None, None));
    assert!(r.sx.record_brief(&a.id, 2, None, None));
    // the brief-started session writes (twice: one oriented writer); the
    // refusal-started session writes (not an oriented write); the third
    // session only reads
    assert!(r.sx.touch(&a.id, true));
    assert!(r.sx.touch(&a.id, true));
    assert!(r.sx.touch(&g.id, true));
    assert!(r.sx.touch(&ro.id, false));
    // warn mode: desk-b writes cold three times, desk-c once: two cold agents
    for _ in 0..3 {
        r.sx.note_fail("desk-b", "apply", FailWhy::NoSession);
    }
    r.sx.note_fail("desk-c", "plan", FailWhy::NoSession);
    r.sx.note_fail("desk-b", "apply", FailWhy::UnknownSession);
    r.sx.note_fail("desk-b", "claim", FailWhy::ForeignSession);
    r.sx.note_gate("desk-b", "plan", GateVerdict::Refused);
    r.sx.note_gate("desk-b", "apply", GateVerdict::Warned);
    r.sx.note_gate("desk-b", "apply", GateVerdict::Warned);
    // two acknowledged retractions (4 and 10 minutes) and one informational
    // one, which needs no acknowledgement and is not timed
    for (item, class, wait) in [
        (1, RClass::Safety, 4 * MIN),
        (2, RClass::Behavioural, 10 * MIN),
        (3, RClass::Informational, 2 * MIN),
    ] {
        let ret = retraction(&a.id, item, 100 + item, class);
        assert!(r.sx.deliver_retraction(&ret));
        r.clock.advance(wait);
        assert_eq!(r.sx.ack_retraction(&a.id, &ret.id), AckResult::Acked);
    }
    // one still open, 7 minutes old
    assert!(r.sx.deliver_retraction(&retraction(&a.id, 4, 104, RClass::Safety)));
    r.clock.advance(7 * MIN);
    let now = r.clock.now_ms();
    assert_eq!(
        r.sx.unacked(now),
        Unacked {
            live: 1,
            live_oldest_ms: Some(7 * MIN),
            ended: 0
        }
    );

    let w = r.sx.window(0);
    assert_eq!(w.oriented_starts, 2);
    assert_eq!(w.oriented_writers, 1);
    assert_eq!(w.read_only_starts, 1);
    assert_eq!(w.cold_agents, 2);
    assert_eq!(w.cold_writes, 4);
    assert_eq!(w.gate_mints, 1);
    assert_eq!(w.unknown_handle_writes, 1);
    assert_eq!(w.foreign_handle_writes, 1);
    assert_eq!((w.gate_refused, w.gate_warned), (1, 2));
    assert_eq!(w.rebriefs, 1);
    assert_eq!(w.ack_latencies_ms, vec![4 * MIN, 10 * MIN]);
    assert_eq!(w.ack_median_ms(), Some(4 * MIN));
    assert_eq!(w.ack_max_ms(), Some(10 * MIN));
    // 1 oriented writer against 2 cold agents, the 4 cold writes counted once
    // per agent
    let rate = w.orient_first_rate().unwrap();
    assert!((rate - 1.0 / 3.0).abs() < 1e-9);

    // a restart rebuilds the same counts from the day files
    let again = open_over(&r.clock, &r.mem);
    assert_eq!(again.window(0), w);
    assert_eq!(again.unacked(now), r.sx.unacked(now));
}

#[test]
fn orientation_windows_cut_by_time_and_nothing_is_not_a_rate() {
    let r = rig();
    let w0 = r.sx.window(0);
    assert_eq!(w0.orient_first_rate(), None);
    assert_eq!(w0.ack_median_ms(), None);
    let s1 = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.touch(&s1.id, true);
    r.clock.advance(2 * 24 * H);
    let s2 = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.record_brief(&s2.id, 1, None, None);
    r.sx.touch(&s2.id, true);
    let now = r.clock.now_ms();
    assert_eq!(r.sx.window(0).oriented_writers, 2);
    assert_eq!(r.sx.window(now - 24 * H).oriented_writers, 1);
    assert_eq!(r.sx.window(now + 1).oriented_writers, 0);
    assert_eq!(r.sx.window(now - 24 * H).orient_first_rate(), Some(1.0));
}

#[test]
fn unacked_counts_live_sessions_and_reports_ended_ones_apart() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.record_brief(&s.id, 1, None, None);
    r.sx.record_brief(&s.id, 2, None, None); // kept past the day roll
    assert!(r.sx.deliver_retraction(&retraction(&s.id, 1, 101, RClass::Safety)));
    let live = r.sx.unacked(r.clock.now_ms());
    assert_eq!((live.live, live.ended), (1, 0));
    r.clock.advance(25 * H);
    let u = r.sx.unacked(r.clock.now_ms());
    assert_eq!(
        u,
        Unacked {
            live: 0,
            live_oldest_ms: None,
            ended: 1
        }
    );
}

#[test]
fn coverage_says_where_windows_and_gate_numbers_start() {
    let r = rig();
    // opening a fresh store writes the one gate-recording marker
    assert_eq!(kinds(&r.mem, "h"), 1);
    let c = r.sx.coverage();
    assert_eq!(c.gate_since_ms, Some(t0()));
    assert_eq!(c.reach_ms, Some(t0()));
    assert!(!c.capped);
    // a restart keeps it and writes no second one
    let again = open_over(&r.clock, &r.mem);
    assert_eq!(kinds(&r.mem, "h"), 1);
    assert_eq!(again.coverage().gate_since_ms, Some(t0()));
}

#[test]
fn the_gate_marker_outlives_the_prune() {
    let clock = Arc::new(ManualClock::new(t0()));
    let mem = MemOpStore::new(clock.clone());
    let today = day_of(t0());
    let old = t0() - 95 * MS_PER_DAY;
    mem.push_raw(today - 95, &Line::GateOn { t: old }.encode());
    let sx = open_over(&clock, &mem);
    assert!(!mem.days().contains(&(today - 95)));
    assert_eq!(sx.coverage().gate_since_ms, Some(old));
    let again = open_over(&clock, &mem);
    assert_eq!(again.coverage().gate_since_ms, Some(old));
    // each open re-states the old marker once, in today's file
    assert_eq!(kinds(&mem, "h"), 2);
}

#[test]
fn the_event_cap_marks_the_log_capped() {
    use crate::orient::{EVENT_CAP, EvKind, EventLog};
    let mut log = EventLog::default();
    for i in 0..EVENT_CAP as i64 {
        log.push(i, EvKind::GateWarned);
    }
    assert!(!log.capped());
    assert_eq!(log.window(0).gate_warned, EVENT_CAP as u64);
    log.push(EVENT_CAP as i64, EvKind::GateWarned);
    assert!(log.capped());
    assert_eq!(log.oldest(), Some(1));
    assert_eq!(log.window(0).gate_warned, EVENT_CAP as u64);
}

#[test]
fn old_lines_without_a_cause_count_as_the_agents_own_brief() {
    let clock = Arc::new(ManualClock::new(t0()));
    let mem = MemOpStore::new(clock.clone());
    let today = day_of(t0());
    mem.push_raw(
        today,
        r#"{"k":"s","s":"s-1-abcd","a":"desk-a","d":"ssh","c":"stdio","t":5}"#,
    );
    mem.push_raw(today, r#"{"k":"b","s":"s-1-abcd","m":9,"t":6}"#);
    mem.push_raw(
        today,
        r#"{"k":"g","a":"desk-a","o":"apply","y":"r","t":7,"z":1}"#,
    );
    // a bad verdict letter, and lines of a format this reader does not know,
    // are skipped like any other unreadable line
    mem.push_raw(
        today,
        r#"{"k":"g","a":"desk-a","o":"apply","y":"q","t":8,"z":1}"#,
    );
    mem.push_raw(
        today,
        r#"{"k":"g","a":"desk-a","o":"apply","y":"r","t":9,"z":2}"#,
    );
    mem.push_raw(today, r#"{"k":"h","t":10,"z":2}"#);
    let sx = open_over(&clock, &mem);
    let w = sx.window(0);
    assert_eq!((w.oriented_starts, w.gate_mints, w.rebriefs), (1, 0, 0));
    assert_eq!((w.gate_refused, w.gate_warned), (1, 0));
    assert_eq!(sx.replay_stats().skipped, 3);
}

#[test]
fn brief_on_an_empty_ledger_leaves_no_cursor_and_replays() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Local, "c");
    assert!(r.sx.record_brief_caused(&s.id, None, None, None, Cause::Brief));
    let got = r.sx.session(&s.id).unwrap();
    assert_eq!(got.cursor, None);
    assert!(got.last_brief_ms.is_some());
    assert_eq!(got.briefs, 1);
    // seq 0 is a real marker, distinct from none
    assert!(r.sx.record_brief(&s.id, 0, None, None));
    assert_eq!(r.sx.session(&s.id).unwrap().cursor, Some(0));
}

/// FT-1486 (MCPBR-12): an open safety retraction keeps its one-brief session
/// past the 24 h drop, until the retention time.
#[test]
fn an_unacked_retraction_keeps_its_session_until_retention() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.record_brief(&s.id, 1, None, None);
    assert!(r.sx.deliver_retraction(&retraction(&s.id, 1, 101, RClass::Safety)));
    r.clock.advance(25 * H);
    r.sx.maintain();
    assert!(r.sx.session(&s.id).is_some());
    assert_eq!(r.sx.open_retractions(&s.id).len(), 1);
    r.clock.advance(100 * MS_PER_DAY);
    r.sx.maintain();
    assert_eq!(r.sx.session(&s.id), None);
    assert!(r.sx.open_retractions(&s.id).is_empty());
}

/// FT-1486 (MCPBR-12): a session with many briefs goes too, once it has been
/// idle for the retention time.
#[test]
fn a_session_idle_past_retention_is_dropped() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.record_brief(&s.id, 1, None, None);
    r.sx.record_brief(&s.id, 2, None, None);
    r.clock.advance(100 * MS_PER_DAY);
    r.sx.maintain();
    assert_eq!(r.sx.session(&s.id), None);
}

#[test]
fn ft1913_a_failed_move_keeps_the_file_and_stays_degraded_until_it_works() {
    let dir = tmpdir("blocked");
    let old = day_of(t0()) - 91;
    let bytes = old_day(&dir, old);
    // a plain file where the archive folder should be (stops root too)
    let blocker = dir.join(ARCHIVE_DIR);
    std::fs::write(&blocker, b"").unwrap();
    let sx = open_dir(&dir, &Arc::new(ManualClock::new(t0())), true);
    assert_eq!(sx.replay_stats().pruned_files, 0);
    assert_eq!(std::fs::read(dir.join(file_name(old))).unwrap(), bytes);
    assert!(sx.upkeep_error().unwrap().contains(ARCHIVE_DIR));
    // a good append does not clear it
    sx.mint("desk-a", Door::Ssh, "stdio");
    assert!(sx.degraded());
    std::fs::remove_file(&blocker).unwrap();
    assert_eq!(sx.maintain(), 1);
    assert_eq!(std::fs::read(blocker.join(file_name(old))).unwrap(), bytes);
    assert!(!sx.degraded());
    assert_eq!(sx.upkeep_error(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ft1913_a_model_outlives_the_mint_day_and_an_older_line_has_none() {
    let line = Line::Model {
        s: "s-1-abcd".into(),
        md: "test-model".into(),
    };
    assert_eq!(Line::decode(&line.encode()), Some(line));
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    assert_eq!(s.model, None);
    r.sx.record_brief(&s.id, 1, None, None);
    assert!(r.sx.set_model(&s.id, "test-model"));
    assert!(!r.sx.set_model("s-9-zzzz", "test-model"));
    // in use every 12 hours for 92 days, so its first day file is gone
    for _ in 0..184 {
        r.clock.advance(12 * H);
        assert!(r.sx.touch(&s.id, false));
    }
    let again = open_over(&r.clock, &r.mem);
    assert_eq!(
        again.session(&s.id).unwrap().model.as_deref(),
        Some("test-model")
    );
}

// ------------------------------------------------------------ binding and card

#[test]
fn ft1913_bind_and_card_lines_round_trip_and_are_new_kinds() {
    let lines = [
        Line::Bind {
            s: "s-1-abcd".into(),
            w: Some(12),
            p: Some("s-2-efgh".into()),
            cl: Some("client-1".into()),
            rv: Some("r-1a2b".into()),
            bh: Some("0123456789abcdef".into()),
        },
        Line::Bind {
            s: "s-1-abcd".into(),
            w: None,
            p: None,
            cl: None,
            rv: None,
            bh: None,
        },
        Line::Card {
            s: "s-1-abcd".into(),
        },
    ];
    for line in lines {
        let text = line.encode();
        assert_eq!(Line::decode(&text), Some(line), "{text}");
        // a reader from before these lines knows none of their kinds, so it
        // takes the unknown-kind path and skips them
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let k = v["k"].as_str().unwrap();
        assert!(
            !["s", "b", "r", "m", "x", "c", "n", "f", "g", "h"].contains(&k),
            "{text}"
        );
    }
}

#[test]
fn ft1913_an_unknown_line_kind_is_skipped_and_the_rest_still_loads() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.mem.push_raw(
        day_of(t0()),
        &format!(r#"{{"k":"zz","s":"{}","w":1}}"#, s.id),
    );
    r.sx.record_brief(&s.id, 7, None, None);
    let again = open_over(&r.clock, &r.mem);
    assert_eq!(again.replay_stats().skipped, 1);
    assert_eq!(again.session(&s.id).unwrap().cursor, Some(7));
}

#[test]
fn ft1913_an_older_day_file_loads_with_nothing_bound() {
    let clock = Arc::new(ManualClock::new(t0()));
    let mem = MemOpStore::new(clock.clone());
    let t = t0();
    for line in [
        format!(r#"{{"k":"s","s":"s-1-0123","a":"desk-a","d":"ssh","c":"stdio","t":{t}}}"#),
        format!(r#"{{"k":"b","s":"s-1-0123","m":9,"t":{t}}}"#),
    ] {
        mem.push_raw(day_of(t), &line);
    }
    let sx = open_over(&clock, &mem);
    assert_eq!(sx.replay_stats().skipped, 0);
    let s = sx.session("s-1-0123").unwrap();
    assert_eq!(
        (
            s.work,
            s.parent,
            s.client,
            s.rules_v,
            s.brief_hash,
            s.carded
        ),
        (None, None, None, None, None, false)
    );
}

#[test]
fn ft1913_bind_served_and_card_survive_a_replay() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    assert!(r.sx.bind(&s.id, Some(12), Some("s-9-aaaa"), Some("client-1")));
    assert!(r.sx.set_served(&s.id, Some("r-1"), Some("hash-1")));
    assert!(r.sx.mark_carded(&s.id));
    // the same again writes nothing, and a `None` keeps what is there
    assert!(r.sx.bind(&s.id, Some(12), None, None));
    assert!(r.sx.set_served(&s.id, None, Some("hash-1")));
    assert!(r.sx.mark_carded(&s.id));
    assert_eq!((kinds(&r.mem, "w"), kinds(&r.mem, "d")), (2, 1));
    let want = r.sx.session(&s.id).unwrap();
    assert_eq!(want.work, Some(12));
    assert_eq!(want.parent.as_deref(), Some("s-9-aaaa"));
    assert_eq!(want.client.as_deref(), Some("client-1"));
    assert_eq!(want.rules_v.as_deref(), Some("r-1"));
    assert_eq!(want.brief_hash.as_deref(), Some("hash-1"));
    assert!(want.carded);
    let again = open_over(&r.clock, &r.mem);
    assert_eq!(again.session(&s.id).unwrap(), want);

    // another order: the old parent goes and the card is to be written again
    assert!(again.bind(&s.id, Some(13), None, None));
    let now = again.session(&s.id).unwrap();
    assert_eq!((now.work, now.parent, now.carded), (Some(13), None, false));
    assert_eq!(now.client.as_deref(), Some("client-1"));

    assert!(!again.bind("s-9-zzzz", Some(1), None, None));
    assert!(!again.set_served("s-9-zzzz", Some("r"), None));
    assert!(!again.mark_carded("s-9-zzzz"));
}

#[test]
fn ft1913_bind_and_card_outlive_the_mint_day() {
    let r = rig();
    let s = r.sx.mint("desk-a", Door::Ssh, "stdio");
    r.sx.record_brief(&s.id, 1, None, None);
    assert!(r.sx.bind(&s.id, Some(12), Some("s-9-aaaa"), Some("client-1")));
    assert!(r.sx.set_served(&s.id, Some("r-1"), Some("hash-1")));
    assert!(r.sx.mark_carded(&s.id));
    // in use every 12 hours for 92 days, so its first day file is gone
    for _ in 0..184 {
        r.clock.advance(12 * H);
        assert!(r.sx.touch(&s.id, false));
    }
    let again = open_over(&r.clock, &r.mem);
    let got = again.session(&s.id).unwrap();
    assert_eq!(got.work, Some(12));
    assert_eq!(got.parent.as_deref(), Some("s-9-aaaa"));
    assert_eq!(got.client.as_deref(), Some("client-1"));
    assert_eq!(got.rules_v.as_deref(), Some("r-1"));
    assert_eq!(got.brief_hash.as_deref(), Some("hash-1"));
    assert!(got.carded);
}

#[test]
fn ft1913_by_client_is_the_agents_own_and_the_latest_to_call() {
    let r = rig();
    let a = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let b = r.sx.mint("desk-a", Door::Ssh, "stdio");
    let other = r.sx.mint("desk-b", Door::Ssh, "stdio");
    for s in [&a, &b, &other] {
        assert!(r.sx.bind(&s.id, None, None, Some("client-1")));
    }
    let found = |agent: &str, client: &str| r.sx.by_client(agent, client).map(|s| s.id);
    // equal times: the newer handle
    assert_eq!(found("desk-a", "client-1"), Some(b.id.clone()));
    r.clock.advance(MIN);
    assert!(r.sx.touch(&a.id, false));
    assert_eq!(found("desk-a", "client-1"), Some(a.id));
    assert_eq!(found("desk-b", "client-1"), Some(other.id));
    assert_eq!(found("desk-a", "client-2"), None);
}
