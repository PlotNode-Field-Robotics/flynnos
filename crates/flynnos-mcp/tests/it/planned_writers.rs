//! FT-1367: every shell writer of the device marker, run for real against a
//! scratch folder. What each leaves must be a window `kora_core` believes: a
//! known kind of work, a unit, and an end ten minutes after the start; a plain
//! file nobody but its owner can write. Synthetic data only.

use kora_core::planned::{MAX_WINDOW_MS, Window};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

/// The lines of a writer from the one that takes the time to the `mv`.
fn snippet(src: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains("tentacle-planned/1"))
        .expect("a writer");
    let start = (0..=at)
        .rev()
        .find(|i| {
            let l = lines[*i].trim_start();
            l.starts_with("_now=") || l.starts_with("n=")
        })
        .expect("takes the time first");
    let end = (at..lines.len())
        .find(|i| lines[*i].contains("mv -f"))
        .expect("moves it into place");
    lines[start..=end].join("\n")
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("planned-writer-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Run `body` with `/run` and `/var/run` pointed at a scratch folder and
/// `sudo` made a no-op, then read what was left.
fn run(tag: &str, body: &str) -> (Window, u32, Vec<String>) {
    let d = scratch(tag);
    let body = body
        .replace("${pkgs.coreutils}/bin/", "")
        .replace("/var/run/", "$D/")
        .replace("/run/", "$D/");
    let script = format!("sudo() {{ shift; \"$@\"; }}\n{body}\n");
    let st = Command::new("sh")
        .arg("-c")
        .arg(&script)
        .env("D", &d)
        .status()
        .unwrap();
    assert!(st.success(), "{tag}: {script}");
    let p = d.join("tentacle-planned");
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{tag}: no marker: {e}"));
    let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
    let left: Vec<String> = std::fs::read_dir(&d)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let w = Window::parse(&text).unwrap_or_else(|e| panic!("{tag}: {e}: {text}"));
    let _ = std::fs::remove_dir_all(&d);
    (w, mode, left)
}

fn good(tag: &str, body: &str, what: &str, who: &str) {
    let (w, mode, left) = run(tag, &snippet(body));
    assert_eq!((w.what.as_str(), w.who.as_str()), (what, who), "{tag}");
    assert_eq!(w.units, vec!["tentacle.service".to_string()], "{tag}");
    assert_eq!(w.end_ms - w.start_ms, 600_000, "{tag}");
    assert!(w.end_ms - w.start_ms <= MAX_WINDOW_MS, "{tag}");
    assert!(w.check().is_ok(), "{tag}: {:?}", w.check());
    assert_eq!(mode & 0o022, 0, "{tag}: nobody else can write it");
    assert_eq!(
        left,
        vec!["tentacle-planned".to_string()],
        "{tag}: no leftovers"
    );
}

#[test]
fn the_installer_writes_a_marker_the_planner_believes() {
    good(
        "install",
        include_str!("../../../tentacle/dist/install.sh"),
        "update",
        "install",
    );
}

#[test]
fn the_macos_installer_writes_a_marker_the_planner_believes() {
    good(
        "macos",
        include_str!("../../../tentacle/dist/macos/install.sh"),
        "macos",
        "install",
    );
}

#[test]
fn the_nixos_module_writes_a_marker_the_planner_believes() {
    good(
        "nixos",
        include_str!("../../../tentacle/dist/nixos/tentacle.nix"),
        "nixos",
        "nixos",
    );
}

#[test]
fn the_home_assistant_app_writes_a_marker_the_planner_believes() {
    good(
        "haapp",
        include_str!("../../../../addons/tentacle/run.sh"),
        "ha_app",
        "ha-app",
    );
}
