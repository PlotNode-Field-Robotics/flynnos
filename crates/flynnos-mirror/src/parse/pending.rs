//! The pending register and the open-questions list: the whole file is kept
//! as an archive (byte exact), and the items still open are found so each can
//! become a question ticket.

use crate::text::{Line, lines};

/// One top-level item of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingItem {
    /// `Q12`, or the register number as `#7`; `None` for an unnumbered bullet.
    pub id: Option<String>,
    /// The first line without list markup.
    pub title: String,
    /// The nearest heading above, without `#`s.
    pub section: String,
    /// 1-based first and last line.
    pub line_start: usize,
    pub line_end: usize,
    /// The item's bytes, verbatim.
    pub text: String,
    /// A "decided", "settled", check mark or strike-through marker is present.
    pub settled: bool,
    /// Looks like a question: it has an id, or its first line has a `?`.
    pub is_question: bool,
}

/// The items of a pending or open-questions file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PendingDoc {
    pub items: Vec<PendingItem>,
}

impl PendingDoc {
    /// Questions with no settled marker: the ones that become tickets.
    pub fn open_questions(&self) -> impl Iterator<Item = &PendingItem> {
        self.items.iter().filter(|i| i.is_question && !i.settled)
    }
}

/// Find the items. A numbered bold paragraph (`**3. Title?**`) owns everything
/// up to the next one, a heading or a rule line (its sub-bullets sit at column
/// 0). Otherwise every column-0 bullet or numbered line is an item that owns
/// its indented lines.
pub fn parse_pending(src: &str) -> PendingDoc {
    let ls = lines(src);
    let mut doc = PendingDoc::default();
    let mut section = String::new();
    let mut i = 0;
    while i < ls.len() {
        let l = ls[i];
        if l.in_fence {
            i += 1;
            continue;
        }
        let t = l.text;
        if t.starts_with('#') {
            section = t.trim_start_matches('#').trim().to_string();
            i += 1;
            continue;
        }
        let bold = bold_numbered(t);
        let item_start = bold.is_some() || is_list_start(t);
        if !item_start {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < ls.len() {
            let n = ls[j];
            if !n.in_fence && ends_item(&n, bold.is_some()) {
                break;
            }
            j += 1;
        }
        // Trailing blank lines belong to the file, not to the item's text
        // for the "last line" bookkeeping, but stay in `text` (verbatim).
        let a = l.start;
        let b = ls[j - 1].end;
        let text = &src[a..b];
        let first = t.trim_end_matches('\r');
        let id = bold.clone().or_else(|| q_id(first));
        let lower = text.to_lowercase();
        let settled = lower.contains("decided")
            || lower.contains("settled")
            || text.contains("~~")
            || text.contains('✅');
        let is_question = id.is_some() || first.contains('?');
        doc.items.push(PendingItem {
            id,
            title: strip_markup(first),
            section: section.clone(),
            line_start: i + 1,
            line_end: j,
            text: text.to_string(),
            settled,
            is_question,
        });
        i = j;
    }
    doc
}

/// `**12. Title**` gives `Some("#12")`.
fn bold_numbered(t: &str) -> Option<String> {
    let r = t.strip_prefix("**")?;
    let n = r.bytes().take_while(u8::is_ascii_digit).count();
    (n > 0 && r[n..].starts_with(". ")).then(|| format!("#{}", &r[..n]))
}

fn is_list_start(t: &str) -> bool {
    if t.starts_with("- ") || t.starts_with("* ") {
        return true;
    }
    let n = t.bytes().take_while(u8::is_ascii_digit).count();
    n > 0 && t[n..].starts_with(". ")
}

fn ends_item(l: &Line<'_>, bold_item: bool) -> bool {
    let t = l.text;
    if t.starts_with('#') || t.trim() == "---" {
        return true;
    }
    if bold_item {
        return bold_numbered(t).is_some();
    }
    is_list_start(t) || bold_numbered(t).is_some()
}

/// `- Q12. text`, `- **Q55 (x)**` give `Q12`, `Q55`.
fn q_id(first: &str) -> Option<String> {
    let t = first
        .trim_start_matches(|c: char| c == '-' || c == '*' || c.is_ascii_digit() || c == '.')
        .trim_start();
    let t = t.strip_prefix("**").unwrap_or(t);
    let r = t.strip_prefix('Q')?;
    let n = r.bytes().take_while(u8::is_ascii_digit).count();
    (n > 0).then(|| format!("Q{}", &r[..n]))
}

fn strip_markup(first: &str) -> String {
    let t = first.trim_start_matches(['-', '*', ' ']);
    t.replace("**", "").replace("~~", "").trim().to_string()
}
