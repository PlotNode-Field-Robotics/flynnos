// Temporary: does the new output show any word the old one hid?
use std::collections::BTreeMap;

fn words(s: &str) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    let mut rest = s.to_string();
    for ph in [
        "<secret>",
        "<private-key>",
        "<cred>",
        "<jwt>",
        "<github-token>",
        "<aws-key>",
        "<slack-token>",
        "<api-key>",
        "<email>",
        "<user>",
        "<mac>",
    ] {
        rest = rest.replace(ph, " ");
    }
    for w in rest.split(|c: char| !c.is_alphanumeric()) {
        if w.len() >= 2 {
            *m.entry(w.to_string()).or_insert(0) += 1;
        }
    }
    m
}

pub fn compare(line: &str, was: &str, now: &str, all: bool) {
    if was == now {
        return;
    }
    let old = words(was);
    let shown = words(now)
        .into_iter()
        .any(|(w, n)| n > old.get(&w).copied().unwrap_or(0));
    let tag = if shown { "SHOWN" } else { "MOVED" };
    if all || shown {
        println!("{tag}\t{line:?}\t{was:?}\t{now:?}");
    }
}
