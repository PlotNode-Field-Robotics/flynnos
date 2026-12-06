//! `scripts/flynnos-run`, the forced command on a managed host. Only
//! refusals and one harmless read are run here: never a restart, update
//! or reboot.

use std::process::Command;

fn script() -> String {
    format!("{}/../../scripts/flynnos-run", env!("CARGO_MANIFEST_DIR"))
}

fn run(mode: &str, original: &str) -> (i32, String, String) {
    let o = Command::new("sh")
        .arg(script())
        .arg(mode)
        .env("SSH_ORIGINAL_COMMAND", original)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn refuses_anything_that_is_not_an_allowed_verb_with_clean_arguments() {
    for (mode, cmd) in [
        ("ops", "rm -rf /"),
        ("ops", "disk.usage; id"),
        ("ops", "disk.usage $(id)"),
        ("ops", "service.restart"),
        ("ops", "service.restart a;b"),
        ("ops", "service.restart -x"),
        ("ops", "service.restart a b"),
        ("ops", "service.restart reboot.target"),
        ("ops", "service.restart ssh.socket"),
        ("ops", "service.restart .service"),
        ("ops", "service.restart ssh"),
        ("ops", "   "),
        ("ops", "logs.tail ssh 5"),
        ("ops", "nonsense"),
        ("ops", ""),
        ("logs", "disk.usage"),
        ("logs", "logs.tail ssh.service 0"),
        ("logs", "logs.tail ssh.service 501"),
        ("logs", "logs.tail ssh.service x"),
        ("logs", "logs.tail a;b 5"),
        ("logs", "logs.tail -f 5"),
        ("other", "disk.usage"),
    ] {
        let (code, out, _) = run(mode, cmd);
        assert_eq!(code, 64, "{mode} {cmd:?} should be refused");
        assert!(out.is_empty(), "{mode} {cmd:?} printed {out:?}");
    }
}

#[test]
fn disk_usage_runs() {
    let (code, out, err) = run("ops", "disk.usage");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("Mounted on"), "{out}");
}
