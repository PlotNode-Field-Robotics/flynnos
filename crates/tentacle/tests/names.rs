//! FT-1378: unit and container names are scrubbed on the device. Synthetic
//! data only.

use kora_core::{Event, Severity, Source};
use tentacle::pipeline::{Out, Pipeline, Settings};

fn send(p: &mut Pipeline, unit: &str, container: Option<&str>, at: i64) -> Event {
    let mut e =
        Event::new("DV-0", Source::Journal, at, Severity::Error, "it broke").with_unit(unit);
    if let Some(c) = container {
        e = e.with_container(c);
    }
    p.process(e, at)
        .into_iter()
        .find_map(|o| match o {
            Out::Event(e) if e.unit.is_some() => Some(e),
            _ => None,
        })
        .expect("an event")
}

#[test]
fn ordinary_names_and_their_fingerprints_stay() {
    let mut p = Pipeline::new(Settings::new("DV-0"), 0).unwrap();
    p.set_name_key(b"a made-up key");
    let out = send(&mut p, "user@1000.service", Some("proj-web-1"), 1);
    assert_eq!(out.unit.as_deref(), Some("user@1000.service"));
    assert_eq!(out.container.as_deref(), Some("proj-web-1"));
    let mut again = out.clone();
    again.refresh_fingerprint();
    assert_eq!(again.fingerprint, out.fingerprint);
}

#[test]
fn private_names_are_cleaned_and_two_units_stay_two() {
    let mut p = Pipeline::new(Settings::new("DV-0"), 0).unwrap();
    p.set_name_key(b"a made-up key");
    let a = send(&mut p, "sync@bob@example.com.service", None, 1);
    let b = send(&mut p, "sync@amy@example.com.service", None, 2);
    for e in [&a, &b] {
        let unit = e.unit.as_deref().unwrap();
        assert!(unit.starts_with("sync@<email>~"), "{unit}");
    }
    assert_ne!(a.unit, b.unit);
    assert_ne!(a.fingerprint, b.fingerprint);
    // another device's key gives other tags
    let mut q = Pipeline::new(Settings::new("DV-0"), 0).unwrap();
    q.set_name_key(b"another made-up key");
    assert_ne!(
        send(&mut q, "sync@bob@example.com.service", None, 1).unit,
        a.unit
    );
}
