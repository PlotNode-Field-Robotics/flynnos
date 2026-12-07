//! Server text is untrusted. Subjects, bodies, comments, reasons and error
//! messages come from agents, so before any of it reaches the view it passes
//! through [`Sanitised`]: control characters (C0 and C1, including ESC),
//! bidirectional overrides and isolates, zero-width and tag characters are
//! dropped, `\r` and `\r\n` become a line break, a tab becomes four spaces,
//! and single-line fields lose their line breaks. The terminal can then not
//! be steered by a ticket, and text cannot be made to read differently from
//! what it is.

use std::collections::BTreeMap;

use super::backend::{
    BackendError, ClaimRef, Op, Page, PickItem, PickKind, Plan, Query, Receipt, Result, SavedView,
    TicketsBackend,
};
use super::data::{Row, Ticket, Value};

/// True for a character that must not reach the screen.
fn hostile(c: char) -> bool {
    matches!(c,
        // C0 and C1 controls, DEL (line breaks and tabs are handled first).
        '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}'
        // Bidi marks, embeddings, overrides and isolates.
        | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        // Zero-width and invisible joiners, soft hyphen, BOM, word joiner.
        | '\u{ad}' | '\u{180e}' | '\u{200b}'..='\u{200d}' | '\u{2060}'..='\u{2064}' | '\u{feff}'
        // Hangul fillers and interlinear annotation marks: invisible too.
        | '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}'
        // Unicode tag characters.
        | '\u{e0000}'..='\u{e007f}')
}

/// Multi-line text (bodies, comments): line breaks kept, nothing else odd.
pub fn clean_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if hostile(c) => {}
            c => out.push(c),
        }
    }
    out
}

/// One line (subjects, statuses, names, error messages): a line break is a
/// space.
pub fn clean_line(s: &str) -> String {
    clean_text(s).replace('\n', " ")
}

fn lines(v: &[String]) -> Vec<String> {
    v.iter().map(|s| clean_line(s)).collect()
}

fn opt(v: &Option<String>) -> Option<String> {
    v.as_deref().map(clean_line)
}

fn row(r: &mut Row) {
    for f in [
        &mut r.id,
        &mut r.kind,
        &mut r.subject,
        &mut r.status,
        &mut r.category,
        &mut r.priority,
        &mut r.updated,
    ] {
        *f = clean_line(f);
    }
    r.tags = lines(&r.tags);
    r.blocked_by = lines(&r.blocked_by);
    for f in [
        &mut r.due,
        &mut r.holder,
        &mut r.waiting_on,
        &mut r.resolution,
        &mut r.recommendation,
        &mut r.sparked_by,
    ] {
        *f = opt(f);
    }
}

fn value(v: &mut Value) {
    match v {
        Value::Text(t) => *t = clean_text(t),
        Value::Int(_) => {}
        Value::Money { amount, currency } => {
            *amount = clean_line(amount);
            *currency = clean_line(currency);
        }
        Value::List(l) => *l = lines(l),
        Value::Checklist(items) => {
            for i in items {
                i.text = clean_line(&i.text);
            }
        }
    }
}

fn ticket(t: &mut Ticket) {
    row(&mut t.row);
    t.body = clean_text(&t.body);
    t.origin_note = clean_text(&t.origin_note);
    t.start = opt(&t.start);
    t.planned = opt(&t.planned);
    let fields: BTreeMap<String, Value> = std::mem::take(&mut t.fields)
        .into_iter()
        .map(|(k, mut v)| {
            value(&mut v);
            (clean_line(&k), v)
        })
        .collect();
    t.fields = fields;
    if let Some(h) = &mut t.holder {
        h.claim = clean_line(&h.claim);
        h.agent = clean_line(&h.agent);
    }
    t.epic = opt(&t.epic);
    t.project = opt(&t.project);
    for l in &mut t.links {
        l.id = clean_line(&l.id);
        l.ty = clean_line(&l.ty);
        l.other = clean_line(&l.other);
        l.label = clean_line(&l.label);
    }
    for a in &mut t.attachments {
        a.blob = clean_line(&a.blob);
        a.filename = clean_line(&a.filename);
        a.mime = clean_line(&a.mime);
        a.lk = clean_line(&a.lk);
    }
    for c in &mut t.comments {
        c.by = clean_line(&c.by);
        c.at = clean_line(&c.at);
        c.body = clean_text(&c.body);
    }
    for c in &mut t.changes {
        c.receipt = clean_line(&c.receipt);
        c.agent = clean_line(&c.agent);
        c.role = clean_line(&c.role);
        c.op = clean_line(&c.op);
        c.at = opt(&c.at);
        c.reasons = lines(&c.reasons);
        for f in &mut c.fields {
            f.field = clean_line(&f.field);
            f.from = opt(&f.from);
            f.to = opt(&f.to);
        }
    }
    t.created = clean_line(&t.created);
    t.created_by = clean_line(&t.created_by);
    t.updated_by = clean_line(&t.updated_by);
}

fn plan(p: &mut Plan) {
    p.plan_id = clean_line(&p.plan_id);
    p.preview = lines(&p.preview);
    p.knock_ons = lines(&p.knock_ons);
    p.warnings = lines(&p.warnings);
    p.ends_claim = opt(&p.ends_claim);
    for r in &mut p.replanned {
        r.id = clean_line(&r.id);
        r.others_changed = lines(&r.others_changed);
    }
}

fn receipt(r: &mut Receipt) {
    r.id = clean_line(&r.id);
    r.summary = clean_line(&r.summary);
    r.created = lines(&r.created);
}

fn error(mut e: BackendError) -> BackendError {
    e.code = clean_line(&e.code);
    e.message = clean_line(&e.message);
    e.fix = opt(&e.fix);
    // a conflict's overlap carries what another writer put in a field
    for o in &mut e.overlap {
        o.field = clean_line(&o.field);
        o.original = clean_line(&o.original);
        o.current = clean_line(&o.current);
        o.by = clean_line(&o.by);
        o.at = clean_line(&o.at);
        o.reason = opt(&o.reason);
    }
    e
}

/// A backend whose every answer is cleaned before the view sees it.
pub struct Sanitised {
    inner: Box<dyn TicketsBackend>,
}

impl Sanitised {
    pub fn new(inner: Box<dyn TicketsBackend>) -> Self {
        Sanitised { inner }
    }
}

/// The viewer's text comes cleaned from GRID; it is cleaned again here like
/// every other text the view shows (newlines and tabs kept).
impl crate::viewer::ViewSource for Sanitised {
    fn view_open(&mut self, blob: &str) -> std::result::Result<crate::viewer::ViewDoc, String> {
        let mut d = self.inner.view_open(blob).map_err(|e| clean_line(&e))?;
        if let Some(t) = &d.text {
            let c = clean_text(t);
            // an edit must save exactly what was read: text this view would
            // change to show (tabs, CRLF) is shown but not editable
            d.editable &= c == *t;
            d.text = Some(c);
        }
        d.media = clean_line(&d.media);
        d.note = d.note.as_deref().map(clean_line);
        Ok(d)
    }
    fn view_page(
        &mut self,
        blob: &str,
        page: u32,
        width: u32,
    ) -> std::result::Result<crate::viewer::Picture, String> {
        self.inner
            .view_page(blob, page, width)
            .map_err(|e| clean_line(&e))
    }
    fn view_texts(&mut self, blob: &str) -> std::result::Result<Vec<String>, String> {
        let t = self.inner.view_texts(blob).map_err(|e| clean_line(&e))?;
        Ok(t.iter().map(|x| clean_text(x)).collect())
    }
    fn view_save(
        &mut self,
        lk: &str,
        from: &str,
        filename: &str,
        text: &str,
        key: &str,
    ) -> std::result::Result<(String, String), String> {
        self.inner
            .view_save(lk, from, filename, text, key)
            .map(|(b, l)| (clean_line(&b), clean_line(&l)))
            .map_err(|e| clean_line(&e))
    }
    fn view_comment(
        &mut self,
        owner: &str,
        text: &str,
        key: &str,
    ) -> std::result::Result<(), String> {
        self.inner
            .view_comment(owner, text, key)
            .map_err(|e| clean_line(&e))
    }
}

impl TicketsBackend for Sanitised {
    fn is_owner(&self) -> bool {
        self.inner.is_owner()
    }
    fn views(&mut self) -> Result<Vec<SavedView>> {
        let mut v = self.inner.views().map_err(error)?;
        for x in &mut v {
            x.id = clean_line(&x.id);
            x.name = clean_line(&x.name);
        }
        Ok(v)
    }
    fn today(&self) -> String {
        clean_line(&self.inner.today())
    }
    fn find(&mut self, query: &Query) -> Result<Page> {
        let mut p = self.inner.find(query).map_err(error)?;
        p.rows.iter_mut().for_each(row);
        p.next_cursor = opt(&p.next_cursor);
        Ok(p)
    }
    fn get(&mut self, id: &str) -> Result<Ticket> {
        let mut t = self.inner.get(id).map_err(error)?;
        ticket(&mut t);
        Ok(t)
    }
    fn complete_path(&mut self, partial: &str) -> Vec<String> {
        lines(&self.inner.complete_path(partial))
    }
    fn attach_file(&mut self, id: &str, path: &str, key: &str, confirmed: bool) -> Result<String> {
        self.inner
            .attach_file(id, path, key, confirmed)
            .map(|n| clean_line(&n))
            .map_err(error)
    }
    fn categories(&mut self) -> Result<Vec<String>> {
        Ok(lines(&self.inner.categories().map_err(error)?))
    }
    fn pick(&mut self, kind: PickKind, text: &str) -> Result<Vec<PickItem>> {
        let mut v = self.inner.pick(kind, text).map_err(error)?;
        for i in &mut v {
            i.id = clean_line(&i.id);
            i.label = clean_line(&i.label);
        }
        Ok(v)
    }
    fn plan(&mut self, ops: &[Op]) -> Result<Plan> {
        let mut p = self.inner.plan(ops).map_err(error)?;
        plan(&mut p);
        Ok(p)
    }
    fn apply(&mut self, plan_id: &str, key: &str) -> Result<Receipt> {
        let mut r = self.inner.apply(plan_id, key).map_err(error)?;
        receipt(&mut r);
        Ok(r)
    }
    fn comment(&mut self, id: &str, body: &str, key: &str) -> Result<Receipt> {
        let mut r = self.inner.comment(id, body, key).map_err(error)?;
        receipt(&mut r);
        Ok(r)
    }
    fn capture(&mut self, subjects: &[String], key: &str) -> Result<Receipt> {
        let mut r = self.inner.capture(subjects, key).map_err(error)?;
        receipt(&mut r);
        Ok(r)
    }
    fn mark_seen(&mut self, items: Option<&[(String, u32)]>, key: &str) -> Result<usize> {
        self.inner.mark_seen(items, key).map_err(error)
    }
    fn release(&mut self, claims: &[ClaimRef], reason: &str, key: &str) -> Result<Receipt> {
        let mut r = self.inner.release(claims, reason, key).map_err(error)?;
        receipt(&mut r);
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::super::backend::Overlap;
    use super::*;

    #[test]
    fn strips_controls_bidi_and_zero_width() {
        let hostile = "a\u{1b}[31m\u{7}b\u{202e}c\u{200b}d\u{feff}e\u{85}f\u{2066}g";
        assert_eq!(clean_line(hostile), "a[31mbcdefg");
    }

    #[test]
    fn a_conflicts_overlap_is_cleaned_too() {
        let ov = Overlap {
            field: "pri\u{1b}ority".into(),
            original: "a\u{202e}b".into(),
            current: "x\u{1b}[2Jy\nz".into(),
            by: "cla\u{7}ude".into(),
            at: "14:\u{200b}02".into(),
            reason: Some("why\u{1b}[0m".into()),
        };
        let e = error(BackendError::new("conf\u{1b}lict", "m\u{202e}sg").overlap(vec![ov]));
        let o = &e.overlap[0];
        assert_eq!(e.code, "conflict");
        assert_eq!(
            (o.field.as_str(), o.original.as_str(), o.current.as_str()),
            ("priority", "ab", "x[2Jy z")
        );
        assert_eq!((o.by.as_str(), o.at.as_str()), ("claude", "14:02"));
        assert_eq!(o.reason.as_deref(), Some("why[0m"));
    }

    #[test]
    fn normalises_returns_and_tabs() {
        assert_eq!(clean_text("a\r\nb\rc\td"), "a\nb\nc    d");
        assert_eq!(clean_line("a\r\nb\nc"), "a b c");
    }

    #[test]
    fn plain_text_is_untouched() {
        assert_eq!(
            clean_text("Solar › home — ünïcode ✓ 日本語"),
            "Solar › home — ünïcode ✓ 日本語"
        );
    }
}
