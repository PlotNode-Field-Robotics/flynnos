//! FT-1578: an append cut short by a full disk. Its own test binary, because
//! the file size limit that stands in for the full disk is the process's.

use kora_core::Severity;
use tentacle::spool::{Kind, Spool};

#[cfg(unix)]
#[allow(unsafe_code)]
fn file_size_limit(bytes: libc::rlim_t) -> libc::rlim_t {
    // SAFETY: plain libc calls on a local struct; SIGXFSZ is ignored so that
    // a write past the limit fails instead of killing the test.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        let mut l: libc::rlimit = std::mem::zeroed();
        assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut l), 0);
        let old = l.rlim_cur;
        l.rlim_cur = bytes;
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &l), 0);
        old
    }
}

#[cfg(unix)]
#[test]
fn a_half_written_item_does_not_swallow_the_next() {
    let dir = std::env::temp_dir().join(format!("tentacle-fulldisk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let push = |s: &mut Spool, m: &str| {
        let body = serde_json::json!({ "message": m });
        s.push(Kind::Event, Severity::Error, body)
    };
    let mut s = Spool::open(&dir, 1 << 20).unwrap();
    push(&mut s, "one").unwrap();
    let len = std::fs::metadata(dir.join("spool.jsonl")).unwrap().len();
    // room for only the start of the next line
    let old = file_size_limit(len as libc::rlim_t + 10);
    let cut = push(&mut s, "two");
    file_size_limit(old);
    assert!(cut.is_err());
    push(&mut s, "three").unwrap();
    drop(s);
    let s = Spool::open(&dir, 1 << 20).unwrap();
    let got: Vec<&str> = s
        .peek(10)
        .iter()
        .map(|i| i.body["message"].as_str().unwrap())
        .collect();
    assert_eq!(got, ["one", "three"]);
    let _ = std::fs::remove_dir_all(&dir);
}
