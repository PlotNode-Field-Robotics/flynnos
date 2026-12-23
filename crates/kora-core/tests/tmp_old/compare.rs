// Temporary: does the new output show anything the old one hid? Every visible
// piece of the new output must appear, in order, in the old visible output.
const HIDDEN: [&str; 11] = [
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
];

fn within(was: &str, now: &str) -> bool {
    let (mut old, mut new) = (was.to_string(), now.to_string());
    for ph in HIDDEN {
        old = old.replace(ph, "\u{1}");
        new = new.replace(ph, "\u{2}");
    }
    let mut at = 0;
    new.split('\u{2}').all(|piece| match old[at..].find(piece) {
        Some(i) => {
            at += i + piece.len();
            true
        }
        None => false,
    })
}

pub fn compare(line: &str, was: &str, now: &str, all: bool) {
    if was == now {
        return;
    }
    let shown = !within(was, now);
    let tag = if shown { "SHOWN" } else { "MOVED" };
    if all || shown {
        let p = |t: &str| {
            format!("{t:?}")
                .replace('=', "\u{2261}")
                .replace(':', "\u{A789}")
        };
        println!("{tag}\t{}\t{}\t{}", p(line), p(was), p(now));
    }
}
