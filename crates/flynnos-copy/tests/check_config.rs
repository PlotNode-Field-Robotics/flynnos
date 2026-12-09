//! `flynnos-copy check-config`: exit codes and a counts-only report.

use std::process::Command;

fn run(args: &[&str]) -> (Option<i32>, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_flynnos-copy"))
        .arg("check-config")
        .args(args)
        .output()
        .unwrap();
    (o.status.code(), String::from_utf8(o.stdout).unwrap())
}

fn conf(tag: &str, text: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("fcopy-cc-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join("flynnos.toml");
    std::fs::write(&p, text).unwrap();
    p
}

#[test]
fn parse_only_accepts_a_good_file_and_refuses_a_bad_key() {
    let good = conf(
        "g",
        "[copy]\nmode = \"write\"\ndeploy_key_path = \"/k/key\"\nknown_hosts_path = \"/k/kh\"\n",
    );
    let (code, out) = run(&["--config", good.to_str().unwrap(), "--parse-only"]);
    assert_eq!(code, Some(0));
    assert!(
        out.contains("copy-config/1") && out.contains("\"write\""),
        "{out}"
    );
    let bad = conf("b", "[copy]\nnope = 1\n");
    let (code, out) = run(&["--config", bad.to_str().unwrap(), "--parse-only"]);
    assert_eq!(code, Some(2));
    assert!(out.is_empty());
}

#[test]
fn a_machine_without_the_key_reports_codes_and_exits_1() {
    let c = conf(
        "m",
        "[copy]\nmode = \"write\"\nstate_dir = \"/nonexistent/state\"\ndeploy_key_path = \"/nonexistent/key\"\nknown_hosts_path = \"/nonexistent/kh\"\n",
    );
    let (code, out) = run(&["--config", c.to_str().unwrap()]);
    assert_eq!(code, Some(1));
    assert!(
        out.contains("deploy_key_missing") && out.contains("known_hosts_missing"),
        "{out}"
    );
    assert!(!out.contains("/nonexistent"), "{out}");
}

#[test]
fn bad_usage_exits_2() {
    assert_eq!(run(&["--nope"]).0, Some(2));
    assert_eq!(run(&["--config"]).0, Some(2));
}
