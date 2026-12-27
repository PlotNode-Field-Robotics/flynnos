//! The `flynnos-pin` command line: usage and settings errors, exit codes.

use std::process::{Command, Output};

fn run(args: &[&str]) -> (Option<i32>, String) {
    let Output { status, stderr, .. } = Command::new(env!("CARGO_BIN_EXE_flynnos-pin"))
        .args(args)
        .output()
        .unwrap();
    (status.code(), String::from_utf8(stderr).unwrap())
}

#[test]
fn a_wrong_command_line_prints_the_usage_and_exits_2() {
    for args in [
        &[][..],
        &["copy"],
        &["pin"],
        &["pin", "somewhere"],
        &["pin-verify"],
        &["plugin-render", "--out", "x"],
    ] {
        let (code, err) = run(args);
        assert_eq!(code, Some(2), "{args:?}");
        assert!(err.starts_with("usage: flynnos-pin "), "{args:?}: {err}");
    }
}

#[test]
fn plugin_render_reads_its_settings_before_it_opens_a_door() {
    let config = std::env::temp_dir().join(format!("flynnos-pin-cli-{}.toml", std::process::id()));
    std::fs::write(
        &config,
        "[copy]\nplugin_connector_url = \"https://a.example.test\"\n",
    )
    .unwrap();
    let (code, err) = run(&[
        "plugin-render",
        "--out",
        "/nonexistent/out",
        "--config",
        config.to_str().unwrap(),
        "--",
        "/nonexistent/door",
    ]);
    std::fs::remove_file(&config).unwrap();
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("[plugin] section"), "{err}");
}
