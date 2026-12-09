//! Pointers from a decision to the owner's words files.

use crate::model::WordsRef;

/// Find the `docs/source/<file>.md` pointers on lines that mention "words"
/// (`Owner's words: repo docs/source/x.md (09:10, 09:15)`). A line that says
/// "same source" reuses `last_file`, the file named by the previous pointer
/// (the caller threads it through a whole document). `last_file` is updated.
pub fn words_refs(text: &str, last_file: &mut Option<String>) -> Vec<WordsRef> {
    let mut out = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("words") {
            continue;
        }
        let mut after = None;
        if let Some(i) = line.find("docs/source/") {
            let tail = &line[i + "docs/source/".len()..];
            let name_len = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
                .unwrap_or(tail.len());
            let name = tail[..name_len].trim_end_matches('.');
            if name.is_empty() {
                continue;
            }
            *last_file = Some(name.to_string());
            after = Some(&tail[name_len..]);
        } else if lower.contains("same source")
            && let Some(f) = last_file.clone()
        {
            let i = lower.find("same source").unwrap_or(0) + "same source".len();
            out.push(WordsRef {
                file: f,
                anchors: anchors(&line[i..]),
            });
            continue;
        }
        if let (Some(tail), Some(f)) = (after, last_file.clone()) {
            out.push(WordsRef {
                file: f,
                anchors: anchors(tail),
            });
        }
    }
    out
}

/// The `HH:MM` tokens in the first parenthesis group of `tail`, if the group
/// comes before any sentence end.
fn anchors(tail: &str) -> Vec<String> {
    let t = tail.trim_start_matches(['`', ' ']);
    if !t.starts_with('(') {
        return Vec::new();
    }
    let Some((inner, _)) = crate::text::paren_group(t) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let b = inner.as_bytes();
    let mut i = 0;
    while i + 5 <= b.len() {
        let w = &b[i..i + 5];
        let ok = w[..2].iter().all(u8::is_ascii_digit)
            && w[2] == b':'
            && w[3..].iter().all(u8::is_ascii_digit);
        if ok {
            out.push(inner[i..i + 5].to_string());
            i += 5;
        } else {
            i += 1;
        }
    }
    out
}
