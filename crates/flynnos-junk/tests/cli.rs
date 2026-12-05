use std::process::Command;

fn junk(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_flynnos-junk"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn writes_every_kind_and_is_repeatable() {
    let base = std::env::temp_dir().join(format!("flynnos-junk-cli-{}", std::process::id()));
    let (a, b) = (base.join("a"), base.join("b"));
    for target in ["ledger", "store"] {
        for dir in [&a, &b] {
            let o = junk(&[
                target,
                "all",
                "--out",
                dir.to_str().unwrap(),
                "--count",
                "2",
                "--seed",
                "7",
            ]);
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
    }
    let mut names: Vec<_> = std::fs::read_dir(&a)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert!(names.len() >= 2 * (18 + 16));
    for n in &names {
        assert_eq!(
            std::fs::read(a.join(n)).unwrap(),
            std::fs::read(b.join(n)).unwrap()
        );
    }
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn bad_usage_exits_2() {
    assert_eq!(junk(&[]).status.code(), Some(2));
    assert_eq!(
        junk(&["ledger", "nope", "--out", "x"]).status.code(),
        Some(2)
    );
    assert_eq!(junk(&["ledger", "valid"]).status.code(), Some(2));
    assert!(junk(&["list"]).status.success());
}
