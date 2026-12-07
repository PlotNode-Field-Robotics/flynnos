//! Fixed sample data in the shapes flynnos-mcp really returns (captured from
//! the real server). Used by the lens tests and the `fake-arcade` test
//! server. All values are synthetic.

use serde_json::{Value, json};

/// `get {ids:["@system"], view:"full"}` on a Raspberry Pi: the `fields`.
pub fn system_fields() -> Value {
    json!({
        "component": "recognizer", "source": "linux", "collector": "gridd",
        "at_ms": 1_800_000_000_000u64,
        "cpu": {"pct": 23.0, "load": [0.41, 0.38, 0.30]},
        "memory": {"used_bytes": 3_543_348_019u64, "total_bytes": 8_589_934_592u64, "pct": 41.2},
        "disk": {"path": "/", "used_bytes": 37_000_000_000u64, "total_bytes": 64_000_000_000u64,
                 "avail_bytes": 22_000_000_000u64, "pct": 62.7},
        "temp": {"soc_c": 58.0},
        "power": {"ok": true, "raw": "0x50000",
                  "now": {"under_voltage": false, "freq_capped": false, "throttled": false, "soft_temp_limit": false},
                  "since_boot": {"under_voltage": true, "freq_capped": false, "throttled": false, "soft_temp_limit": false}},
        "uptime_s": 12 * 86_400 + 4 * 3_600,
        "os": {"name": "Debian GNU/Linux 13", "kernel": "6.12.0", "arch": "aarch64"},
        "net": [{"name": "eth0", "up": true}, {"name": "wlan0", "up": true}],
        "failed_units": {"count": 0, "names": []},
        "clock": {"synced": true},
        "collected_ms": {},
        "not_collected": ["plugins"],
        "updates": {"pending": 7},
        "top_processes": {"total": 143,
            "by_cpu": [{"name": "flynnos-mcp", "cpu_pct": 12.4, "rss_bytes": 188_743_680u64},
                       {"name": "gridd", "cpu_pct": 4.1, "rss_bytes": 100_663_296u64},
                       {"name": "sshd", "cpu_pct": 0.6, "rss_bytes": 12_582_912u64}],
            "by_mem": [{"name": "flynnos-mcp", "cpu_pct": 12.4, "rss_bytes": 188_743_680u64},
                       {"name": "gridd", "cpu_pct": 4.1, "rss_bytes": 100_663_296u64}]},
        "backup": {"date": "2026-12-05", "modified_ms": 1_800_000_000_000u64 - 14 * 3_600_000},
        "devices": {"configured": 2},
        "knowledge": {"built": false},
        "history": {"capacity": 60,
                    "cpu_pct": [12.0, 18.0, 25.0, 31.0, 22.0, 40.0, 55.0, 38.0, 20.0, 15.0, 23.0],
                    "memory_pct": [41.0, 41.2], "temp_c": [57.0, 58.0]}
    })
}

/// A `get` reply: `{items:[{id, kind:"registry", fields}], view}`.
pub fn registry_reply(id: &str, fields: Value) -> Value {
    json!({"items": [{"id": id, "kind": "registry", "fields": fields}], "view": "full"})
}

/// `brief {}` on a ledger with tickets (the keys PORTAL reads).
pub fn brief_reply() -> Value {
    json!({
        "today": "2026-12-06", "marker": "m:412",
        "counts": {"task": {"open": 20, "closed": 80}, "question": {"open": 2, "closed": 3},
                   "maintenance": {"open": 12, "closed": 9}},
        "needs_flynn_total": 2,
        "needs_flynn": [
            {"id": "FT-97", "kind": "question", "title": "Approve freezer import"},
            {"id": "FT-98", "kind": "decision", "title": "Pick the new charger"}],
        "overdue_total": 3,
        "overdue": [{"id": "FT-1", "kind": "task", "title": "Kia oil change", "due": "2026-12-04"}],
        "due_soon_total": 1, "due_soon": [], "blocked_total": 1, "in_progress": [],
        "new_ideas": {"count": 0, "newest": []}
    })
}

/// `find` with the lane count queries and the due list.
pub fn find_reply() -> Value {
    let count = |label: &str, n: u64| {
        json!({"label": label, "query": 0, "state": "open",
        "counts": {"by_kind": {}, "total": n}})
    };
    json!({"queries": 4, "results": [
        count("blocked_waiting", 1), count("todo", 23), count("in_progress", 5),
        {"label": "due", "query": 3, "state": "open", "counts": {"total": 5, "by_kind": {}},
         "rows": [
            {"id": "FT-1", "kind": "task", "subject": "Kia oil change", "due": "2026-12-04", "v": "v:1"},
            {"id": "FT-4", "kind": "task", "subject": "Truck registration", "due": "2026-12-14", "v": "v:1"},
            {"id": "FT-3", "kind": "task", "subject": "Solar charger firmware", "due": "2026-12-03", "v": "v:2"},
            {"id": "FT-2", "kind": "task", "subject": "Water filter swap", "due": "2026-12-08", "v": "v:1"},
            {"id": "FT-9", "kind": "task", "subject": "No date really", "v": "v:1"}],
         "shown": 5}
    ]})
}

/// One `find {view:"logs"}` reply (oldest first, as the server sends it).
pub fn logs_find_reply() -> Value {
    let e = |seq: u64, t: &str, source: &str, level: &str, message: &str| {
        // 2026-12-06T14:00:00-07:00 is 21:00:00Z
        let secs: u64 = t
            .split(':')
            .map(|x| x.parse::<u64>().unwrap_or(0))
            .fold(0, |a, x| a * 60 + x);
        json!({"seq": seq, "t": 1_796_590_800_000u64 + (secs - 14 * 3600) * 1000, "t_local": format!("2026-12-06T{t}.000-07:00"),
               "source": source, "level": level, "message": message})
    };
    let mut dedup = e(
        4,
        "14:20:12",
        "arcade.power",
        "warn",
        "undervoltage seen since boot (not now)",
    );
    dedup["count"] = json!(3);
    // the same line again two minutes later: 14:22:12
    dedup["last_t"] = json!(dedup["t"].as_u64().unwrap_or(0) + 120_000);
    let mut dropped = e(
        1,
        "14:12:00",
        "plugin.cal",
        "debug",
        "120 debug lines dropped (rate limit)",
    );
    dropped["dropped"] = json!(120);
    json!({"queries": 1, "results": [{"query": 0, "view": "logs", "feed": "I/O TOWER", "floor": "info",
        "cursor": 6, "more": false, "entries": [
            dropped,
            e(2, "14:15:44", "backup", "info", "snapshot ok · 1.8 GB"),
            e(3, "14:18:03", "plugin.cal", "warn", "sync slow: 4.2s (limit 3s)"),
            dedup,
            e(5, "14:21:58", "mcp", "error", "assets.update AS-7: conflict, version moved"),
            e(6, "14:22:07", "usb", "info", "radio attached on usb0")]}]})
}

/// `get @logs` fields.
pub fn logs_registry_fields() -> Value {
    json!({"feed": "I/O TOWER", "cursor": 6, "floor": "info", "retained": 6, "unacked": 1,
        "lines": {"info": 2, "warn": 2, "error": 1}, "dropped": 120, "evicted": 0, "pins_lost": 0,
        "sources": [
            {"source": "arcade.power", "lines": {"warn": 1}, "dropped": 0, "below_floor": 0, "unacked": 0, "last_t": 1},
            {"source": "backup", "lines": {"info": 1}, "dropped": 0, "below_floor": 0, "unacked": 0, "last_t": 1},
            {"source": "mcp", "lines": {"error": 1}, "dropped": 0, "below_floor": 0, "unacked": 1, "last_t": 1},
            {"source": "plugin.cal", "lines": {"warn": 1}, "dropped": 120, "below_floor": 0, "unacked": 0, "last_t": 1},
            {"source": "radio", "lines": {}, "dropped": 0, "below_floor": 0, "unacked": 0, "last_t": 1},
            {"source": "usb", "lines": {"info": 1}, "dropped": 0, "below_floor": 0, "unacked": 0, "last_t": 1}]})
}

/// `get @activity` fields: Claude's turn 41 (a find, a failed claim, a plan,
/// an apply still running, and a second find), mixed with PORTAL's own polls.
/// Times are the feed's own milliseconds; the newest event is at +20 s.
pub fn activity_fields() -> Value {
    const T0: u64 = 1_800_000_000_000;
    let ev = |seq: u64, dt: u64, turn: &str, call: &str, rest: Value| {
        let mut o = json!({"seq": seq, "t": T0 + dt, "turn": turn, "call": call});
        for (k, v) in rest.as_object().unwrap() {
            o[k] = v.clone();
        }
        o
    };
    let start = |group: &str, tool: &str, agent: &str| json!({"k": "start", "group": group, "tool": tool, "agent": agent});
    let done = |ms: u64, summary: &str| json!({"k": "done", "ok": true, "ms": ms, "summary": summary, "bytes": 800});
    json!({"feed": "LIGHTCYCLE", "epoch": 1, "cursor": 30, "window": 150, "events": [
        // an older turn that used `claims`
        ev(1, 0, "t-1.40", "c-1.90", start("claims", "claim", "claude")),
        ev(2, 40, "t-1.40", "c-1.90", done(40, "cl-2, 1 items")),
        // PORTAL polling (hidden)
        ev(3, 50, "t-1.2", "c-1.91", start("system", "get", "portal")),
        ev(4, 60, "t-1.2", "c-1.91", done(8, "@system")),
        // turn 41
        ev(10, 10_000, "t-1.41", "c-1.1", start("items", "find", "claude")),
        ev(11, 10_020, "t-1.41", "c-1.1", done(20, "12 rows")),
        ev(12, 10_500, "t-1.41", "c-1.2", start("items", "get", "claude")),
        ev(13, 10_530, "t-1.41", "c-1.2", done(30, "FT-3")),
        ev(14, 11_000, "t-1.41", "c-1.3", start("items", "plan", "claude")),
        ev(15, 11_100, "t-1.41", "c-1.3", json!({"k": "plan", "plan_id": "pl-9", "more_ops": 0,
            "ops": [{"g": "items", "o": "update", "t": "FT-3"}, {"g": "items", "o": "close", "t": "FT-4"}, {"g": "items", "o": "tag", "t": "FT-5"}]})),
        ev(16, 11_110, "t-1.41", "c-1.3", done(110, "pl-9, 3 ops")),
        ev(17, 11_500, "t-1.41", "c-1.4", start("system", "brief", "claude")),
        ev(18, 11_700, "t-1.41", "c-1.4", json!({"k": "fail", "ms": 200, "code": "conflict", "message": "a version moved"})),
        ev(19, 18_000, "t-1.41", "c-1.5", start("items", "apply", "claude")),
        // PORTAL polling during the turn (hidden), the newest event overall
        ev(20, 19_000, "t-1.2", "c-1.92", start("system", "get", "portal")),
        ev(21, 20_000, "t-1.2", "c-1.92", done(9, "@activity"))
    ]})
}
