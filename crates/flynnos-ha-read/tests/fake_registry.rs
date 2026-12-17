//! The registry reader against a fake Home Assistant. Synthetic data only.

use flynnos_ha_read::registry::fetch;
use flynnos_ha_read::{Host, Level, Timing};
use serde_json::{Value, json};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tungstenite::{Message, accept};

struct H;
impl Host for H {
    fn sleep(&self, _: Duration) -> bool {
        false
    }
    fn stopping(&self) -> bool {
        false
    }
    fn now_ms(&self) -> i64 {
        0
    }
    fn log(&self, _: Level, _: &str) {}
}

fn token_file(name: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("ha-reg-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("tok");
    std::fs::write(&p, "synthetic-admin-token\n").unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    p
}

/// Serve one connection; `deny` refuses the lists (a non-admin token).
fn serve(deny: bool) -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    std::thread::spawn(move || {
        let (st, _) = l.accept().unwrap();
        let mut ws = accept(st).unwrap();
        let put = |ws: &mut tungstenite::WebSocket<_>, v: Value| {
            ws.send(Message::text(v.to_string())).unwrap()
        };
        put(&mut ws, json!({"type": "auth_required"}));
        loop {
            let Ok(Message::Text(t)) = ws.read() else {
                return;
            };
            let m: Value = serde_json::from_str(t.as_str()).unwrap();
            let ty = m["type"].as_str().unwrap().to_owned();
            s2.lock().unwrap().push(ty.clone());
            let result = match ty.as_str() {
                "auth" => {
                    assert_eq!(m["access_token"], "synthetic-admin-token");
                    put(&mut ws, json!({"type": "auth_ok"}));
                    continue;
                }
                "config/device_registry/list" => {
                    json!([{"id": "d1", "name": "Test Plug", "disabled_by": null}])
                }
                "config/area_registry/list" => {
                    json!([{"area_id": "yard", "name": "Yard", "floor_id": null}])
                }
                "config/floor_registry/list" => json!([]),
                _ => return,
            };
            if deny {
                put(
                    &mut ws,
                    json!({"id": m["id"], "type": "result", "success": false,
                    "error": {"code": "unauthorized"}}),
                );
            } else {
                put(
                    &mut ws,
                    json!({"id": m["id"], "type": "result", "success": true,
                    "result": result}),
                );
            }
        }
    });
    (port, seen)
}

fn timing() -> Timing {
    Timing {
        setup: Duration::from_secs(2),
        connect: Duration::from_secs(2),
        ..Timing::default()
    }
}

#[test]
fn it_reads_the_three_registries_and_sends_nothing_else() {
    let (port, seen) = serve(false);
    let r = fetch("127.0.0.1", port, &token_file("ok"), &H, &timing()).unwrap();
    assert_eq!(r.devices.len(), 1);
    assert_eq!(r.areas[0].name, "Yard");
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "auth",
            "config/device_registry/list",
            "config/area_registry/list",
            "config/floor_registry/list"
        ]
    );
}

#[test]
fn a_token_without_admin_rights_is_said_plainly() {
    let (port, _) = serve(true);
    let e = fetch("127.0.0.1", port, &token_file("deny"), &H, &timing()).unwrap_err();
    assert!(e.contains("administrator"), "{e}");
    assert!(!e.contains("synthetic-admin-token"));
}
