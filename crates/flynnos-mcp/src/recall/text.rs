//! Text helpers for `recall` (FT-854): words and light stemming, splitting
//! Markdown into sections (never inside a code fence), status-update items,
//! and excerpts that keep a code block whole.

/// Words that say nothing about what is being looked for.
const STOP: &[&str] = &[
    "a", "about", "after", "again", "all", "an", "and", "any", "are", "as", "at", "be", "before",
    "but", "by", "can", "check", "did", "do", "does", "done", "for", "from", "had", "has", "have",
    "how", "i", "in", "into", "is", "it", "its", "just", "last", "like", "me", "my", "not", "of",
    "on", "or", "our", "past", "so", "stuff", "that", "the", "then", "thing", "things", "this",
    "time", "to", "us", "was", "we", "were", "what", "when", "where", "which", "who", "why",
    "will", "with", "you", "your",
];

/// The words of `s` as they are written (split on anything that is not a
/// letter or a digit), with their byte offsets.
pub fn raw_words(s: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        if c.is_alphanumeric() {
            start.get_or_insert(i);
        } else if let Some(b) = start.take() {
            out.push((b, &s[b..i]));
        }
    }
    if let Some(b) = start {
        out.push((b, &s[b..]));
    }
    out
}

/// One word as the index keeps it: lower case and lightly stemmed, or None
/// for a stop word or a lone letter.
pub fn term(raw: &str) -> Option<String> {
    let w = raw.to_lowercase();
    if STOP.contains(&w.as_str()) {
        return None;
    }
    if w.chars().count() < 2 && !w.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(stem(&w))
}

/// The index terms of `s`, in order.
pub fn terms(s: &str) -> Vec<String> {
    raw_words(s)
        .into_iter()
        .filter_map(|(_, w)| term(w))
        .collect()
}

/// A light English stemmer: plurals, -ing, -ed and a final e, so `cards`
/// finds `card` and `writing` finds `write`. Digits and short words stay.
pub fn stem(w: &str) -> String {
    if !w.is_ascii() || w.len() <= 3 || w.bytes().any(|b| b.is_ascii_digit()) {
        return w.to_owned();
    }
    let mut s = w.to_owned();
    if let Some(b) = s.strip_suffix("ies").filter(|b| b.len() >= 2) {
        s = format!("{b}y");
    } else if s.ends_with("sses") {
        s.truncate(s.len() - 2);
    } else if s.ends_with('s') && !s.ends_with("ss") && !s.ends_with("us") && !s.ends_with("is") {
        s.truncate(s.len() - 1);
    }
    if s.len() > 5 && s.ends_with("ing") {
        s.truncate(s.len() - 3);
        undouble(&mut s);
    } else if s.len() > 4 && s.ends_with("ed") {
        s.truncate(s.len() - 2);
        undouble(&mut s);
    }
    if s.len() > 4 && s.ends_with('e') {
        s.truncate(s.len() - 1);
    }
    s
}

/// `runn` -> `run` (after -ing or -ed was cut).
fn undouble(s: &mut String) {
    let b = s.as_bytes();
    let n = b.len();
    if n >= 2 && b[n - 1] == b[n - 2] && !b"aeiouls".contains(&b[n - 1]) {
        s.truncate(n - 1);
    }
}

/// A heading's anchor: lower case, words joined by `-`.
pub fn slug(s: &str) -> String {
    let words: Vec<String> = raw_words(s)
        .into_iter()
        .map(|(_, w)| w.to_lowercase())
        .collect();
    let out = words.join("-");
    if out.is_empty() {
        return "section".to_owned();
    }
    // 60 characters, not bytes: a heading may be in any script
    out.chars().take(60).collect()
}

/// Is this line a code fence (``` or ~~~), and with which marker?
fn fence(line: &str) -> Option<&'static str> {
    let t = line.trim_start();
    if t.starts_with("```") {
        Some("```")
    } else if t.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

/// The heading text of a line outside a code fence: `# x` to `###### x`,
/// or a line that is bold and nothing else (`**Done**`), as status updates
/// write them.
fn heading(line: &str) -> Option<&str> {
    let t = line.trim();
    let hashes = t.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
        return Some(t[hashes..].trim().trim_end_matches('#').trim());
    }
    let inner = t.strip_prefix("**")?.strip_suffix("**")?;
    (!inner.is_empty() && inner.len() <= 80 && !inner.contains("**")).then_some(inner.trim())
}

/// One part of a Markdown text: under one heading (or before the first).
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub heading: Option<String>,
    pub anchor: String,
    pub text: String,
}

/// The most characters of one passage; a longer section is cut at blank
/// lines outside code fences.
pub const PASSAGE_MAX: usize = 2400;

/// Split Markdown into sections at its headings. A `#` line inside a code
/// fence is code, not a heading, so a fence is never split. Text before the
/// first heading gets the anchor `first`. Empty sections are left out; a
/// section longer than [`PASSAGE_MAX`] is cut at blank lines (outside code
/// fences) into parts anchored `name`, `name-2`, ...
pub fn sections(md: &str, first: &str) -> Vec<Section> {
    let mut raw: Vec<(Option<String>, Vec<&str>)> = vec![(None, Vec::new())];
    let mut open: Option<&str> = None;
    for line in md.lines() {
        if let Some(m) = open {
            if line.trim_start().starts_with(m) {
                open = None;
            }
        } else if let Some(m) = fence(line) {
            open = Some(m);
        } else if let Some(h) = heading(line) {
            raw.push((Some(h.to_owned()), Vec::new()));
            continue;
        }
        if let Some(last) = raw.last_mut() {
            last.1.push(line);
        }
    }
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for (h, lines) in raw {
        let body = lines.join("\n").trim().to_owned();
        if body.is_empty() {
            continue;
        }
        let base = h.as_deref().map_or_else(|| first.to_owned(), slug);
        let n = seen.entry(base.clone()).or_default();
        *n += 1;
        let base = if *n == 1 { base } else { format!("{base}-{n}") };
        for (i, part) in chunks(&body, PASSAGE_MAX).into_iter().enumerate() {
            out.push(Section {
                heading: h.clone(),
                anchor: if i == 0 {
                    base.clone()
                } else {
                    format!("{base}-part{}", i + 1)
                },
                text: part,
            });
        }
    }
    out
}

/// Cut `text` into parts of about `max` characters at blank lines outside
/// code fences. A fence (or a paragraph) longer than `max` stays one part.
fn chunks(text: &str, max: usize) -> Vec<String> {
    if text.chars().count() <= max {
        return vec![text.to_owned()];
    }
    let mut paras: Vec<String> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut open: Option<&str> = None;
    for line in text.lines() {
        if let Some(m) = open {
            if line.trim_start().starts_with(m) {
                open = None;
            }
        } else if let Some(m) = fence(line) {
            open = Some(m);
        } else if line.trim().is_empty() {
            if !cur.is_empty() {
                paras.push(cur.join("\n"));
                cur.clear();
            }
            continue;
        }
        cur.push(line);
    }
    if !cur.is_empty() {
        paras.push(cur.join("\n"));
    }
    let mut out: Vec<String> = Vec::new();
    for p in paras {
        match out.last_mut() {
            Some(last) if last.chars().count() + p.chars().count() + 2 <= max => {
                last.push_str("\n\n");
                last.push_str(&p);
            }
            _ => out.push(p),
        }
    }
    out
}

/// A status update section split into its items: each top-level bullet
/// (`-`, `*`, `1.`) with its continuation lines, and each paragraph that is
/// not a bullet. Code fences stay inside their item.
pub fn items(text: &str) -> Vec<String> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    let mut open: Option<&str> = None;
    let mut new_item = true;
    for line in text.lines() {
        if let Some(m) = open {
            if line.trim_start().starts_with(m) {
                open = None;
            }
            if let Some(last) = out.last_mut() {
                last.push(line);
            }
            continue;
        }
        if line.trim().is_empty() {
            new_item = true;
            continue;
        }
        if is_bullet(line) {
            new_item = true;
        }
        open = fence(line);
        if new_item || out.is_empty() {
            out.push(Vec::new());
            new_item = false;
        }
        if let Some(last) = out.last_mut() {
            last.push(line);
        }
    }
    out.into_iter()
        .map(|l| l.join("\n").trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_bullet(line: &str) -> bool {
    if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
        return true;
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && line[digits..].starts_with(". ")
}

/// The byte spans of the code fences in `text`, each from its opening line
/// to the end of its closing line (or the end of the text).
fn fence_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut open: Option<(&str, usize)> = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let end = at + line.len();
        match open {
            Some((m, s)) if line.trim_start().starts_with(m) => {
                spans.push((s, end));
                open = None;
            }
            Some(_) => {}
            None => {
                if let Some(m) = fence(line) {
                    open = Some((m, at));
                }
            }
        }
        at = end;
    }
    if let Some((_, s)) = open {
        spans.push((s, text.len()));
    }
    spans
}

/// The shortest and longest excerpt of prose, in characters.
pub const EXCERPT_MIN: usize = 300;
pub const EXCERPT_MAX: usize = 400;
/// A code block longer than this is not put in an excerpt; a short note
/// stands in for it (the block is never cut).
pub const CODE_IN_EXCERPT_MAX: usize = 1200;

fn floor(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// An excerpt of `text` of about 300 to 400 characters of prose around byte
/// `at` (the first match). A code block the window touches comes whole, or,
/// when longer than [`CODE_IN_EXCERPT_MAX`], as a one-line note; a code block
/// is never cut. `…` marks text left out at either end.
pub fn excerpt(text: &str, at: usize) -> String {
    let len = text.len();
    let spans = fence_spans(text);
    if text.chars().count() <= EXCERPT_MAX
        && spans.iter().all(|(s, e)| e - s <= CODE_IN_EXCERPT_MAX)
    {
        return text.to_owned();
    }
    // the window: from a little before the match, EXCERPT_MAX characters
    let mut start = floor(text, at.saturating_sub(80));
    if start > 0 {
        // start at a line or word start when one is close
        let back = &text[floor(text, start.saturating_sub(60))..start];
        if let Some(nl) = back.rfind('\n') {
            start = start - back.len() + nl + 1;
        } else if let Some((sp, c)) = text[start..]
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .filter(|(n, _)| *n < 20)
        {
            // past the whole space, which may be more than one byte (NBSP)
            start += sp + c.len_utf8();
        }
    }
    let end_rel = text[start..]
        .char_indices()
        .nth(EXCERPT_MAX)
        .map_or(len - start, |(i, _)| i);
    let mut end = start + end_rel;
    if end < len {
        // end at a word break when one is within the last 100 characters
        let tail = &text[start..end];
        if let Some(sp) = tail.rfind(char::is_whitespace)
            && tail[..sp].chars().count() >= EXCERPT_MIN
        {
            end = start + sp;
        }
    }
    // a code block the window touches is taken whole (or noted)
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    let mut pos = start;
    let mut last_end = end;
    for &(s, e) in spans.iter().filter(|(s, e)| *e > start && *s < end) {
        if s > pos {
            out.push_str(&text[pos..s]);
        }
        let block = &text[s..e];
        if block.chars().count() <= CODE_IN_EXCERPT_MAX {
            out.push_str(block);
        } else {
            let lines = block.lines().count();
            out.push_str(&format!(
                "[code block, {lines} lines, left out whole: read the section]\n"
            ));
        }
        pos = e.max(pos);
        last_end = last_end.max(e);
    }
    if pos < end {
        out.push_str(&text[pos..end]);
    }
    let out_end = last_end.max(end);
    let mut out = out.trim_end().to_owned();
    if out_end < len {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_meet() {
        assert_eq!(stem("cards"), stem("card"));
        assert_eq!(stem("writing"), stem("write"));
        assert_eq!(stem("entries"), stem("entry"));
        assert_eq!(stem("running"), "run");
        assert_eq!(stem("status"), "status");
        assert_eq!(term("The"), None);
        assert_eq!(term("5").as_deref(), Some("5"));
        assert_eq!(terms("TABLE SD card thing"), ["tabl", "sd", "card"]);
    }

    #[test]
    fn a_heading_in_a_code_fence_does_not_split() {
        let md = "intro\n\n## Steps\n```sh\n# not a heading\necho hi\n```\nafter\n## Next\nmore";
        let s = sections(md, "top");
        let anchors: Vec<&str> = s.iter().map(|x| x.anchor.as_str()).collect();
        assert_eq!(anchors, ["top", "steps", "next"]);
        assert!(s[1].text.contains("# not a heading") && s[1].text.ends_with("after"));
    }

    #[test]
    fn long_sections_are_cut_outside_fences() {
        let para = "word ".repeat(200);
        let code = format!("```\n{}\n```", "x\n\ny ".repeat(400));
        let md = format!("## Big\n{para}\n\n{code}\n\n{para}");
        let s = sections(&md, "top");
        assert!(s.len() >= 2, "{s:?}");
        assert!(
            s.iter()
                .any(|x| x.text.starts_with("```") && x.text.ends_with("```"))
        );
        assert_eq!(s[1].anchor, "big-part2");
    }

    #[test]
    fn status_items() {
        let t = "Covers the morning.\n\n- one\n  more of one\n- two\n```\n- in code\n```\n1. three";
        let i = items(t);
        assert_eq!(i.len(), 4, "{i:?}");
        assert_eq!(i[1], "- one\n  more of one");
        assert!(i[2].contains("- in code"));
    }

    #[test]
    fn excerpt_keeps_code_whole() {
        let before = "Some words here. ".repeat(20);
        let code = "```sh\ndd if=card.img of=/dev/sdX bs=4M\nsync\n```";
        let text = format!("{before}\n{code}\nAfter the block. {}", "Tail. ".repeat(60));
        let at = text.find("dd if").unwrap();
        let e = excerpt(&text, at);
        assert!(e.contains(code), "{e}");
        assert!(e.starts_with('…') && e.ends_with('…'));
        // a match before the block, window ending inside it: still whole
        let at = text.find("here").unwrap() + 300;
        assert!(excerpt(&text, at).contains(code));
        // a huge block is noted, never cut
        let big = format!("```\n{}```", "line\n".repeat(400));
        let text = format!("Intro words. {}\n{big}\nend", "x ".repeat(100));
        let e = excerpt(&text, 0);
        assert!(
            e.contains("[code block, 402 lines") && !e.contains("line\nline"),
            "{e}"
        );
    }

    #[test]
    fn long_non_ascii_headings_slug_on_char_bounds() {
        for h in [
            "Überprüfung der Stromversorgung für die Werkbank und das Kartenlesegerät é".to_owned(),
            "Настройка карты памяти для верстака и проверка после записи образа".to_owned(),
            "作業台のカードを書き込む手順と確認と電源を入れる前の注意事項についての長い見出し"
                .repeat(2),
        ] {
            let s = slug(&h);
            assert_eq!(s.chars().count(), 60, "{s}");
            let md = format!("## {h}\nbody text");
            assert_eq!(sections(&md, "top")[0].anchor, s);
        }
        assert_eq!(slug("Ünïcödé"), "ünïcödé");
    }

    #[test]
    fn excerpt_steps_over_wide_spaces() {
        for space in ['\u{a0}', '\u{3000}', '\u{2003}'] {
            // the window starts mid-word just before a wide space
            let word = "x".repeat(10);
            let text: String = std::iter::repeat_n(format!("{word}{space}"), 80).collect();
            for at in 81..120 {
                let e = excerpt(&text, at);
                assert!(e.starts_with('…'), "{e}");
            }
        }
        let cjk = "語".repeat(300);
        let e = excerpt(&cjk, 600);
        assert!(
            e.chars().count() <= EXCERPT_MAX + 2,
            "{}",
            e.chars().count()
        );
    }

    #[test]
    fn short_text_is_its_own_excerpt() {
        assert_eq!(excerpt("short", 0), "short");
    }
}
