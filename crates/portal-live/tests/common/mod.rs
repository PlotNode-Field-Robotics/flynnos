//! Finds (or builds) a workspace binary for the tests that run the real service.
//!
//! `cargo test --workspace` builds every binary, but a narrower run (cargo-mutants
//! shards test a few packages) does not, and the ARCADE twins have prebuilt
//! binaries under `release/` and no cargo. So: look next to the test executable,
//! then in `release/` beside it and in `/tmp/target/release` (the twins), and as
//! a last resort build it with the cargo that is running the tests.

use std::path::{Path, PathBuf};
use std::process::Command;

pub fn workspace_bin(name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().expect("test exe");
    // <target>/<profile>/deps/<test> -> <target>/<profile>; the twins: <bin dir>/tests/<test>
    let dir = exe.parent().and_then(Path::parent).expect("test exe dir");
    let found = |dir: &Path| {
        [dir.join(&file), dir.join("release").join(&file)]
            .into_iter()
            .find(|p| p.is_file())
    };
    if let Some(p) = found(dir).or_else(|| found(Path::new("/tmp/target"))) {
        return p;
    }
    let target = dir.parent().expect("target dir");
    let release = dir.file_name().is_some_and(|n| n == "release");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.args(["build", "--locked", "-p", name, "--target-dir"])
        .arg(target);
    if release {
        cmd.arg("--release");
    }
    let status = cmd.status().expect("run cargo build");
    let built = dir.join(&file);
    assert!(
        status.success() && built.is_file(),
        "{} is missing and `cargo build -p {name}` did not make it",
        built.display()
    );
    built
}
