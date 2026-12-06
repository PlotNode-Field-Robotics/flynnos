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
        "not_collected": ["updates", "top_processes", "devices", "knowledge", "last_backup", "plugins"],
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
