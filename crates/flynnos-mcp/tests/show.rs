//! FT-283: `get` with `show: true` leaves exactly one valid request in the
//! Portal's drop file, refuses what is not one item, is a no-op with a note
//! when `[portal] show` is off, and stays under a narrow door's `--allow-tools`.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use flynnos_mcp::hub::allow::AllowSpec;
use flynnos_mcp::show::{OFF_FILE, REQUESTS_FILE, SHOW_DIR};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

fn data(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("flynnos-mcp-show-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let s = d.join(SHOW_DIR);
    std::fs::create_dir_all(&s).unwrap();
    std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o700)).unwrap();
    let f = s.join(REQUESTS_FILE);
    std::fs::write(&f, "").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
    d
}

fn lines(d: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(d.join(SHOW_DIR).join(REQUESTS_FILE))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn show_writes_exactly_one_valid_request() {
    let d = data("one");
    let core = core_of(rich_schema()).with_show_dir(&d);
    let w = RecordingDoor::new(&core, agent("desk"));
    let a = w.capture("Pump A history", "k-show-0001");
    let got = w.ok("get", json!({"ids": [a], "show": true}));
    assert_eq!(got["show"]["sent"], true, "{got}");
    assert_eq!(got["show"]["path"], format!("/i/{a}"));
    let l = lines(&d);
    assert_eq!(l.len(), 1, "{l:?}");
    assert_eq!(l[0]["path"], format!("/i/{a}"));
    assert_eq!(l[0]["label"], "Pump A history");
    assert_eq!(l[0]["agent"], "desk");
    // the line passes the Portal's own check
    flynnos_portal_api::show::check(l[0]["path"].as_str().unwrap()).unwrap();
    // without the option nothing is written, and an immediate second show is
    // held by the rate limit
    w.ok("get", json!({"ids": [a]}));
    let again = w.ok("get", json!({"ids": [a], "show": true}));
    assert_eq!(again["show"]["sent"], false, "{again}");
    assert_eq!(lines(&d).len(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn show_refuses_lists_registries_and_missing_items() {
    let d = data("refuse");
    let core = core_of(rich_schema()).with_show_dir(&d);
    let w = RecordingDoor::new(&core, agent("desk"));
    let a = w.capture("one", "k-show-0002");
    let b = w.capture("two", "k-show-0003");
    for ids in [
        json!([a, b]),
        json!(["@system"]),
        json!(["@kinds"]),
        json!([]),
    ] {
        let (r, err) = w.call("get", json!({"ids": ids, "show": true}));
        assert!(err, "{r}");
        assert_eq!(r["error"]["code"], "invalid_argument", "{r}");
    }
    // an item that does not exist is not_found and shows nothing
    let (r, err) = w.call("get", json!({"ids": ["FT-99999"], "show": true}));
    assert!(err, "{r}");
    // no argument can name a path
    let (_, err) = w.call(
        "get",
        json!({"ids": [a], "show": true, "path": "/security"}),
    );
    assert!(err);
    assert!(lines(&d).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn show_is_a_no_op_with_a_note_when_off_or_without_a_portal() {
    let d = data("off");
    std::fs::write(d.join(SHOW_DIR).join(OFF_FILE), "").unwrap();
    let core = core_of(rich_schema()).with_show_dir(&d);
    let w = RecordingDoor::new(&core, agent("desk"));
    let a = w.capture("one", "k-show-0004");
    let got = w.ok("get", json!({"ids": [a], "show": true}));
    assert_eq!(got["show"]["sent"], false, "{got}");
    assert!(
        got["show"]["note"].as_str().unwrap().contains("off"),
        "{got}"
    );
    assert_eq!(got["items"][0]["id"], a, "the read itself still answers");
    assert!(lines(&d).is_empty());
    // no show folder at all
    let bare = std::env::temp_dir().join(format!("flynnos-mcp-show-bare-{}", std::process::id()));
    let core = core_of(rich_schema()).with_show_dir(&bare);
    let w = RecordingDoor::new(&core, agent("desk"));
    let a = w.capture("one", "k-show-0005");
    let got = w.ok("get", json!({"ids": [a], "show": true}));
    assert_eq!(got["show"]["sent"], false, "{got}");
    assert!(!bare.exists(), "nothing is created");
    // a core with no data folder
    let w2 = core_of(rich_schema());
    let w2 = RecordingDoor::new(&w2, agent("desk"));
    let a = w2.capture("one", "k-show-0006");
    assert_eq!(
        w2.ok("get", json!({"ids": [a], "show": true}))["show"]["sent"],
        false
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_narrow_door_without_get_cannot_show() {
    let d = data("door");
    let wide = core_of(rich_schema()).with_show_dir(&d);
    let narrow = wide
        .for_client(wide.cfg.clone())
        .with_door_allow(Some(AllowSpec::parse("brief,comment", None).unwrap()));
    let w = RecordingDoor::new(&wide, agent("desk"));
    let n = RecordingDoor::new(&narrow, agent("periscope"));
    let a = w.capture("one", "k-show-0007");
    let (r, err) = n.call("get", json!({"ids": [a], "show": true}));
    assert!(err, "{r}");
    assert_eq!(r["error"]["code"], "not_permitted", "{r}");
    assert!(lines(&d).is_empty());
    // a door that lists get may show, like any other get
    let ok = wide
        .for_client(wide.cfg.clone())
        .with_door_allow(Some(AllowSpec::parse("brief,get", None).unwrap()));
    let o = RecordingDoor::new(&ok, agent("periscope"));
    let got = o.ok("get", json!({"ids": [a], "show": true}));
    assert_eq!(got["show"]["sent"], true, "{got}");
    assert_eq!(lines(&d).len(), 1);
    let _ = std::fs::remove_dir_all(&d);
}
