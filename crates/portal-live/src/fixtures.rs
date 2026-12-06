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
