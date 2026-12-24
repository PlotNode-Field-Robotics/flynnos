//! A short text never waits behind long ones.

use std::sync::mpsc::channel;
use std::time::Duration;

use kora_core::scrub::{Scrubber, cut_password_values, on_long_seat};

#[test]
fn short_work_is_served_while_long_work_holds_its_thread() {
    let (started, has_started) = channel();
    let (release, released) = channel::<()>();
    let long = std::thread::spawn(move || {
        on_long_seat(move || {
            started.send(()).unwrap();
            // the time limit only ends a failing test
            released.recv_timeout(Duration::from_secs(120)).is_ok()
        })
    });
    has_started.recv().unwrap();
    for _ in 0..20 {
        assert!(!Scrubber::new().clean("password=x1y2z3").contains("x1y2z3"));
        assert!(!cut_password_values("password=x1y2z3").contains("x1y2z3"));
    }
    release.send(()).unwrap();
    assert!(long.join().unwrap(), "short work waited for long work");
}
