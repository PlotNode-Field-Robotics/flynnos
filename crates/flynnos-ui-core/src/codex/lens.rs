//! The Codex lens: registers the view's actions and routes them to the state.

use super::backend::CodexBackend;
use super::data::*;
use super::page::{Slot, Target, article_page};
use super::{OV_ARTICLE, OV_EDITOR, OV_HISTORY, OV_LANDING, OV_VIEWER};
use crate::actions::{Action, ActionId, RegistryError, Scope};
use crate::keys::{Key, KeyPress, Mods};
use crate::lens::{Lens, LensOutcome, Registrar};
use crate::theme::Role;
use crate::tickets::vm::ModalVm;
use crate::view::{Body, DocRow, DocVm, Line, Span, doc_viewport};

/// Lines of one editor field shown at once.
const MAX_FIELD_LINES: usize = 40;
const HEAD_ROWS: usize = 3;
const CHROME_ROWS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Index,
    Top,
    Last,
    Favourites,
    Needs,
}

const TABS: [(Tab, &str); 5] = [
    (Tab::Index, "INDEX"),
    (Tab::Top, "TOP 10"),
    (Tab::Last, "LAST 10"),
    (Tab::Favourites, "★ FAVOURITES"),
    (Tab::Needs, "NEEDS FLYNN"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum RowTo {
    Article(String),
    Area(String),
    Info,
}

struct Row {
    label: String,
    tag: String,
    star: bool,
    to: RowTo,
}

/// The editor's fields: label, multi-line, hint.
const FIELDS: [(&str, bool, &str); 12] = [
    ("title", false, "what it is called"),
    (
        "kind",
        false,
        "manual · job · how-to · reference · note · file",
    ),
    ("area", false, "where it files: solar.eg4"),
    ("why stored", false, "one line: why this is here"),
    (
        "tags",
        false,
        "comma separated; a new tag needs a reason from Claude",
    ),
    ("applies to", false, "EG4 6000XP · hw rev B · fw 3.2-3.4"),
    ("you'll need", false, "comma separated"),
    ("links", false, "AS-12, FT-88, CDX-4"),
    (
        "attach files",
        false,
        "comma separated paths; a file always comes with this article",
    ),
    (
        "claims",
        true,
        "one per line: tested | text | applies to | source",
    ),
    ("body", true, "Markdown"),
    ("notes", true, "side notes"),
];

struct Editor {
    id: Option<String>,
    version: Option<u32>,
    vals: Vec<String>,
    cur: usize,
    note: Option<String>,
    /// The fields as the editor opened, to tell unsaved text from none.
    orig: Vec<String>,
    /// `esc` was pressed once on unsaved text: the next one discards it.
    armed: bool,
}

impl Editor {
    fn dirty(&self) -> bool {
        self.vals != self.orig
    }
}

struct Reader {
    art: Article,
    related: Vec<Related>,
    scroll: usize,
    labels: Vec<(usize, String)>,
    typed: String,
    trail: Vec<String>,
}

struct History {
    id: String,
    version: u32,
    rows: Vec<HistoryRow>,
    sel: usize,
    diff: Option<String>,
    confirm: bool,
}

/// The Codex as a lens.
pub struct CodexLens {
    backend: Box<dyn CodexBackend>,
    cols: u16,
    rows: u16,
    landing: Option<Landing>,
    load_err: Option<String>,
    tab: Tab,
    query: String,
    typing: Option<(String, String)>,
    hits: Option<Vec<Hit>>,
    sel: usize,
    preview: Option<Article>,
    reader: Option<Reader>,
    viewer: Option<crate::viewer::Viewer>,
    /// A file editor closed with unsaved text: (article, window).
    parked_view: Option<(String, crate::viewer::Viewer)>,
    editor: Option<Editor>,
    /// Unsaved drafts of editors that were closed by a focus change or a
    /// lens switch, by article id (empty for a new article).
    parked: std::collections::BTreeMap<String, Editor>,
    hist: Option<History>,
    status: Option<(String, bool)>,
}

impl CodexLens {
    /// A lens over a service (it is also the shared viewer's source).
    pub fn new(backend: Box<dyn CodexBackend>) -> Self {
        let (cols, rows) = doc_viewport(120, 36);
        CodexLens {
            backend,
            cols,
            rows,
            landing: None,
            load_err: None,
            tab: Tab::Index,
            query: String::new(),
            typing: None,
            hits: None,
            sel: 0,
            preview: None,
            reader: None,
            viewer: None,
            parked_view: None,
            editor: None,
            parked: std::collections::BTreeMap::new(),
            hist: None,
            status: None,
        }
    }

    fn list_w(&self) -> u16 {
        let c = self.cols.max(20);
        (c * 28 / 100).clamp(18, 34).min(c.saturating_sub(12))
    }

    fn page_w(&self) -> usize {
        usize::from(self.cols.max(20).saturating_sub(self.list_w() + 1)).max(10)
    }

    fn body_rows(&self) -> usize {
        usize::from(self.rows).saturating_sub(CHROME_ROWS).max(3)
    }

    fn text_rows(&self) -> usize {
        self.body_rows().saturating_sub(HEAD_ROWS).max(1)
    }

    fn say(&mut self, s: impl Into<String>, err: bool) {
        self.status = Some((s.into(), err));
    }

    // ------------------------------------------------------------ landing

    fn load(&mut self) {
        match self.backend.landing() {
            Ok(l) => {
                self.landing = Some(l);
                self.load_err = None;
            }
            Err(e) => self.load_err = Some(e.to_string()),
        }
        self.sel = self.sel.min(self.rows_now().len().saturating_sub(1));
        self.refresh_preview();
    }

    fn brief_rows(b: &[Brief], favs: &[Brief]) -> Vec<Row> {
        b.iter()
            .map(|b| Row {
                label: format!("{}  {}", b.id, b.title),
                tag: b.note.clone(),
                star: favs.iter().any(|f| f.id == b.id),
                to: RowTo::Article(b.id.clone()),
            })
            .collect()
    }

    fn rows_now(&self) -> Vec<Row> {
        let Some(l) = &self.landing else {
            return Vec::new();
        };
        if self.tab == Tab::Index
            && let Some(h) = &self.hits
        {
            return h
                .iter()
                .map(|h| Row {
                    label: format!("{}  {}", h.id, h.title),
                    tag: h.marks.iter().map(|m| m.glyph()).collect::<String>(),
                    star: h.pinned || l.favorites.iter().any(|f| f.id == h.id),
                    to: RowTo::Article(h.id.clone()),
                })
                .collect();
        }
        match self.tab {
            Tab::Index => {
                let mut v: Vec<Row> = l
                    .pinned
                    .iter()
                    .map(|b| Row {
                        label: format!("{}  {}", b.id, b.title),
                        tag: "pinned".into(),
                        star: true,
                        to: RowTo::Article(b.id.clone()),
                    })
                    .collect();
                v.extend(l.index.iter().map(|(a, n)| Row {
                    label: format!(
                        "{}{}",
                        "  ".repeat(a.matches('.').count()),
                        a.rsplit('.').next().unwrap_or(a)
                    ),
                    tag: n.to_string(),
                    star: false,
                    to: RowTo::Area(a.clone()),
                }));
                v
            }
            Tab::Top => Self::brief_rows(&l.most_used, &l.favorites),
            Tab::Last => Self::brief_rows(&l.recent, &l.favorites),
            Tab::Favourites => Self::brief_rows(&l.favorites, &l.favorites),
            Tab::Needs => {
                let mut v: Vec<Row> = l
                    .disputed
                    .iter()
                    .map(|(id, title, text)| Row {
                        label: format!("▲ {id}  {title}"),
                        tag: text.chars().take(24).collect(),
                        star: false,
                        to: RowTo::Article(id.clone()),
                    })
                    .collect();
                if l.waiting_files > 0 {
                    v.push(Row {
                        label: format!("{} uploaded file(s) wait for an article", l.waiting_files),
                        tag: "n new".into(),
                        star: false,
                        to: RowTo::Info,
                    });
                }
                v
            }
        }
    }

    fn selected_article(&self) -> Option<String> {
        match self.rows_now().get(self.sel)?.to {
            RowTo::Article(ref id) => Some(id.clone()),
            _ => None,
        }
    }

    fn refresh_preview(&mut self) {
        self.preview = self
            .selected_article()
            .and_then(|id| self.backend.article(&id).ok());
    }

    fn select(&mut self, i: usize) {
        let n = self.rows_now().len();
        self.sel = i.min(n.saturating_sub(1));
        self.refresh_preview();
    }

    fn step(&mut self, d: isize) {
        let n = self.rows_now().len();
        if n > 0 {
            self.select((self.sel as isize + d).clamp(0, n as isize - 1) as usize);
        }
    }

    fn run_search(&mut self) {
        let q = self.query.trim().to_owned();
        if q.is_empty() {
            self.hits = None;
        } else {
            match self.backend.search(&q) {
                Ok(h) => self.hits = Some(h),
                Err(e) => {
                    self.hits = None;
                    self.say(e.to_string(), true);
                }
            }
        }
        self.tab = Tab::Index;
        self.select(0);
    }

    fn landing_vm(&self) -> DocVm {
        let l = self.landing.clone().unwrap_or_default();
        let mut vm = DocVm {
            title: "CODEX · the knowledge store".into(),
            right: format!("{} articles · {} claims · {} files", l.count, l.claims, l.files),
            tabs: TABS
                .iter()
                .map(|(t, n)| {
                    let name = if *t == Tab::Index && self.hits.is_some() {
                        "RESULTS"
                    } else {
                        n
                    };
                    (name.to_owned(), *t == self.tab)
                })
                .collect(),
            search: None,
            list: Vec::new(),
            selected: None,
            list_w: self.list_w(),
            list_focused: true,
            head: Vec::new(),
            lines: Vec::new(),
            scroll: String::new(),
            status: self.status.as_ref().map(|(s, e)| {
                Span::new(s.clone(), if *e { Role::Danger } else { Role::Accent })
            }),
            empty: String::new(),
            footer: "j k move · enter open · / search · tab next list · b star · n new · r reload · q close".into(),
        };
        if let Some((_, input)) = &self.typing {
            vm.search = Some((input.clone(), true));
        } else if !self.query.is_empty() {
            vm.search = Some((self.query.clone(), false));
        }
        if let Some(e) = &self.load_err {
            vm.empty = "the Codex could not be read from ARCADE".into();
            vm.status = Some(Span::new(format!("{e} · r tries again"), Role::Danger));
            return vm;
        }
        if self.landing.is_none() {
            vm.empty = "loading the Codex from ARCADE…".into();
            return vm;
        }
        let rows = self.rows_now();
        if rows.is_empty() {
            vm.empty = match (self.tab, &self.hits) {
                (Tab::Index, Some(_)) => format!(
                    "no article matches \"{}\" · c clears the search",
                    self.query
                ),
                (Tab::Favourites, _) => "no favourites yet · b stars the article".into(),
                (Tab::Needs, _) => "nothing needs Flynn".into(),
                _ => "the Codex is empty · n writes the first article".into(),
            };
            return vm;
        }
        let body = self.body_rows();
        let first = self.sel.saturating_sub(body.saturating_sub(1));
        vm.list = rows
            .iter()
            .skip(first)
            .take(body)
            .map(|r| DocRow {
                star: r.star,
                label: r.label.clone(),
                tag: r.tag.clone(),
                dim: false,
            })
            .collect();
        vm.selected = Some(self.sel - first);
        // the preview of the current row
        if let Some(a) = &self.preview {
            vm.head = vec![
                vec![Span::bold(format!("{}  {}", a.id, a.title), Role::Accent)],
                vec![Span::new(
                    format!("{} · {} · v{} · {}", a.kind, a.area, a.version, a.updated),
                    Role::TextDim,
                )],
                Vec::new(),
            ];
            let (mut lines, _) = article_page(a, &[], self.page_w(), &[], "");
            lines.truncate(self.text_rows());
            vm.lines = lines;
        } else if let Some(Row {
            label,
            to: RowTo::Area(a),
            ..
        }) = rows.get(self.sel)
        {
            vm.head = vec![
                vec![Span::bold(label.trim().to_owned(), Role::Accent)],
                vec![Span::new(
                    format!("area {a} · enter lists its articles"),
                    Role::TextDim,
                )],
                Vec::new(),
            ];
        }
        vm
    }

    // ------------------------------------------------------------ article

    /// Reads the article. `push` adds it to the trail (`⌫` goes back along
    /// it); the pop-up opens only when none is open yet.
    fn open_article(&mut self, id: &str, push: bool) -> LensOutcome {
        let had = self.reader.is_some();
        match self.backend.article(id) {
            Ok(art) => {
                let related = self.backend.related(id).unwrap_or_default();
                let mut trail = self.reader.take().map(|r| r.trail).unwrap_or_default();
                if push || trail.is_empty() {
                    trail.push(id.to_owned());
                }
                self.reader = Some(Reader {
                    art,
                    related,
                    scroll: 0,
                    labels: Vec::new(),
                    typed: String::new(),
                    trail,
                });
                if had {
                    LensOutcome::None
                } else {
                    LensOutcome::OpenOverlay(OV_ARTICLE.into())
                }
            }
            Err(e) => LensOutcome::Message(e.to_string()),
        }
    }

    fn page(&self) -> (Vec<Line>, Vec<Slot>) {
        match &self.reader {
            Some(r) => article_page(&r.art, &r.related, self.page_w(), &r.labels, &r.typed),
            None => (Vec::new(), Vec::new()),
        }
    }

    fn reader_max(&self) -> usize {
        self.page().0.len().saturating_sub(self.text_rows())
    }

    fn scroll_reader(&mut self, d: isize) {
        let max = self.reader_max();
        if let Some(r) = &mut self.reader {
            r.scroll = (r.scroll as isize + d).clamp(0, max as isize) as usize;
        }
    }

    fn article_vm(&self) -> DocVm {
        let Some(r) = &self.reader else {
            return DocVm {
                title: "CODEX".into(),
                right: String::new(),
                tabs: Vec::new(),
                search: None,
                list: Vec::new(),
                selected: None,
                list_w: self.list_w(),
                list_focused: false,
                head: Vec::new(),
                lines: Vec::new(),
                scroll: String::new(),
                status: None,
                empty: "no article open".into(),
                footer: "q close".into(),
            };
        };
        let a = &r.art;
        let (lines, _) = self.page();
        let text = self.text_rows();
        let max = lines.len().saturating_sub(text);
        let scroll = r.scroll.min(max);
        let pct = pct(scroll, max);
        let mut flags = String::new();
        if a.favorite {
            flags += " ★";
        }
        if a.pinned {
            flags += " ⚑ pinned";
        }
        DocVm {
            title: format!("CODEX · {}", a.id),
            right: format!("{} · {} · v{}{flags}", a.kind, a.area, a.version),
            tabs: vec![("ARTICLE".into(), true)],
            search: None,
            list: r
                .trail
                .iter()
                .map(|id| DocRow {
                    star: false,
                    label: id.clone(),
                    tag: String::new(),
                    dim: false,
                })
                .collect(),
            selected: Some(r.trail.len().saturating_sub(1)),
            list_w: self.list_w(),
            list_focused: false,
            head: vec![
                vec![Span::bold(a.title.clone(), Role::Accent)],
                vec![Span::new(a.updated.clone(), Role::TextDim)],
                Vec::new(),
            ],
            lines: lines.into_iter().skip(scroll).take(text).collect(),
            scroll: pct,
            status: self
                .status
                .as_ref()
                .map(|(s, e)| Span::new(s.clone(), if *e { Role::Danger } else { Role::Accent })),
            empty: String::new(),
            footer:
                "j k scroll · f link hints · e edit · H history · b star · P pin · ⌫ back · q close"
                    .into(),
        }
    }

    fn follow(&mut self, t: &Target) -> LensOutcome {
        match t {
            Target::Article(id) => self.open_article(id, true),
            Target::File(i) => {
                let Some(r) = &self.reader else {
                    return LensOutcome::None;
                };
                if r.art.files.get(*i).is_none() {
                    return LensOutcome::None;
                }
                self.open_viewer(*i)
            }
            Target::Other(x) => {
                LensOutcome::Message(format!("{x} lives in another view: open it there"))
            }
        }
    }

    /// Opens file `at` of the open article in the shared viewer, over the
    /// article; H and L step to the article's other files.
    fn open_viewer(&mut self, at: usize) -> LensOutcome {
        let Some(r) = &self.reader else {
            return LensOutcome::None;
        };
        let owner = r.art.id.clone();
        if let Some((o, mut v)) = self.parked_view.take() {
            if o == owner {
                v.notice("your unsaved edit is back · ctrl-s saves · esc twice discards");
                self.viewer = Some(v);
                return LensOutcome::OpenOverlay(OV_VIEWER.into());
            }
            self.parked_view = Some((o, v));
        }
        let items = r
            .art
            .files
            .iter()
            .map(|f| crate::viewer::Item {
                blob: f.blob.clone(),
                filename: f.name.clone(),
                lk: f.lk.clone(),
                owner: owner.clone(),
            })
            .collect();
        let mut v = crate::viewer::Viewer::new(items, at);
        v.load(&mut *self.backend);
        self.viewer = Some(v);
        LensOutcome::OpenOverlay(OV_VIEWER.into())
    }

    /// After a save: read the article again and point the window at the
    /// attachment that now holds the saved file.
    fn relink_viewer(&mut self) {
        self.reload_reader();
        let Some(v) = self.viewer.as_mut() else {
            return;
        };
        let Some(blob) = v.blob().map(str::to_owned) else {
            return;
        };
        if let Some(f) = self
            .reader
            .as_ref()
            .and_then(|r| r.art.files.iter().find(|f| f.blob == blob))
        {
            v.relink(&f.lk);
        }
    }

    fn back(&mut self) -> LensOutcome {
        let Some(r) = &mut self.reader else {
            return LensOutcome::None;
        };
        if r.trail.len() <= 1 {
            return LensOutcome::CloseOverlay;
        }
        r.trail.pop();
        let id = r.trail.last().cloned().unwrap_or_default();
        self.open_article(&id, false)
    }

    fn reload_reader(&mut self) {
        if let Some(id) = self.reader.as_ref().map(|r| r.art.id.clone()) {
            let scroll = self.reader.as_ref().map_or(0, |r| r.scroll);
            let _ = self.open_article(&id, false);
            if let Some(r) = &mut self.reader {
                r.scroll = scroll;
            }
        }
    }

    fn flag(&mut self, flag: &str) {
        let Some(r) = &self.reader else { return };
        let (id, v) = (r.art.id.clone(), r.art.version);
        let on = if flag == "favorite" {
            !r.art.favorite
        } else {
            !r.art.pinned
        };
        match self.backend.set_flag(&id, flag, on, v) {
            Ok(_) => {
                self.say(
                    format!("{id} {}{flag}", if on { "" } else { "no longer " }),
                    false,
                );
                self.reload_reader();
                self.load();
            }
            Err(e) => self.say(e.to_string(), true),
        }
    }

    // ------------------------------------------------------------ editor

    fn new_editor(&mut self, from: Option<&Article>) {
        let mut vals = vec![String::new(); FIELDS.len()];
        let (mut id, mut version) = (None, None);
        if let Some(a) = from {
            id = Some(a.id.clone());
            version = Some(a.version);
            vals[0] = a.title.clone();
            vals[1] = a.kind.clone();
            vals[2] = a.area.clone();
            vals[3] = a.why.clone();
            vals[4] = a.tags.join(", ");
            vals[5] = a.applies.clone();
            vals[6] = a.need.join(", ");
            vals[7] = a
                .links
                .iter()
                .map(|l| l.target.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            vals[9] = claims_text(&a.claims);
            vals[10] = a.body.clone();
            vals[11] = a.notes.clone();
        } else {
            vals[1] = "note".into();
        }
        let key = id.clone().unwrap_or_default();
        let mut ed = Editor {
            id,
            version,
            orig: vals.clone(),
            vals,
            cur: 0,
            note: None,
            armed: false,
        };
        // the unsaved text of an earlier editor on the same article comes back
        if let Some(p) = self.parked.remove(&key) {
            ed.vals = p.vals;
            ed.cur = p.cur;
            ed.note = Some("restored your unsaved draft · esc twice discards it".into());
        }
        self.editor = Some(ed);
    }

    fn draft(e: &Editor) -> Draft {
        Draft {
            id: e.id.clone(),
            version: e.version,
            title: e.vals[0].trim().to_owned(),
            kind: e.vals[1].trim().to_owned(),
            area: e.vals[2].trim().to_owned(),
            why: e.vals[3].trim().to_owned(),
            tags: split_list(&e.vals[4]),
            applies: e.vals[5].trim().to_owned(),
            need: split_list(&e.vals[6]),
            links: split_list(&e.vals[7]),
            files: split_list(&e.vals[8]),
            claims: parse_claims(&e.vals[9]),
            body: e.vals[10].trim_end().to_owned(),
            notes: e.vals[11].trim_end().to_owned(),
        }
    }

    fn save(&mut self) -> LensOutcome {
        let Some(e) = &self.editor else {
            return LensOutcome::None;
        };
        let d = Self::draft(e);
        match self.backend.save(&d) {
            Ok((id, v)) => {
                self.editor = None;
                self.say(format!("{id} saved as v{v}"), false);
                self.load();
                let had = self.reader.is_some();
                let out = self.open_article(&id, !had);
                // the editor was the top overlay: close it, show the article
                match (had, out) {
                    (true, _) => LensOutcome::CloseOverlay,
                    (false, o) => LensOutcome::Sequence(vec![LensOutcome::CloseOverlay, o]),
                }
            }
            Err(e) => {
                if let Some(ed) = &mut self.editor {
                    ed.note = Some(e.to_string());
                }
                LensOutcome::None
            }
        }
    }

    fn editor_vm(&self) -> ModalVm {
        let Some(e) = &self.editor else {
            return ModalVm {
                title: "EDIT".into(),
                prompt: Vec::new(),
                input: None,
                lines: Vec::new(),
                selected: None,
                note: None,
                footer: String::new(),
            };
        };
        let title = match &e.id {
            Some(id) => format!("EDIT {id} · saves as v{}", e.version.unwrap_or(0) + 1),
            None => "NEW ARTICLE".into(),
        };
        let mut lines: Vec<Line> = Vec::new();
        let mut selected = 0;
        for (i, (label, multi, hint)) in FIELDS.iter().enumerate() {
            let on = i == e.cur;
            let v = &e.vals[i];
            if on {
                selected = lines.len();
            }
            let caret = if on { "▏" } else { "" };
            if *multi {
                lines.push(vec![
                    Span::new(
                        format!("{label:<12}"),
                        if on { Role::Accent } else { Role::TextDim },
                    ),
                    Span::new(format!(" {hint}"), Role::TextMuted),
                ]);
                if !v.is_empty() {
                    let all: Vec<&str> = v.split('\n').collect();
                    let n = all.len();
                    // the end is where typing happens: show the last lines
                    let skip = n.saturating_sub(MAX_FIELD_LINES);
                    if skip > 0 {
                        lines.push(vec![Span::new(
                            format!("  … {skip} earlier line(s) not shown: the editor view is {MAX_FIELD_LINES} lines; nothing is cut"),
                            Role::TextMuted,
                        )]);
                    }
                    for (k, l) in all.iter().enumerate().skip(skip) {
                        lines.push(vec![Span::new(
                            format!("  {l}{}", if on && k == n - 1 { caret } else { "" }),
                            Role::Text,
                        )]);
                    }
                }
                if v.is_empty() && on {
                    lines.push(vec![Span::new(format!("  {caret}"), Role::Accent)]);
                }
            } else {
                lines.push(vec![
                    Span::new(
                        format!("{label:<12}"),
                        if on { Role::Accent } else { Role::TextDim },
                    ),
                    Span::new(format!(" {v}{caret}"), Role::Text),
                    if v.is_empty() && !on {
                        Span::new(hint.to_string(), Role::TextMuted)
                    } else {
                        Span::new(String::new(), Role::Text)
                    },
                ]);
            }
        }
        // the selection follows the current field's first line
        ModalVm {
            title,
            prompt: vec![vec![Span::new(
                "editing as flynn · every version is kept",
                Role::TextDim,
            )]],
            input: None,
            lines,
            selected: Some(selected),
            note: e.note.as_ref().map(|n| Span::new(n.clone(), Role::Danger)),
            footer: "tab next field · shift-tab previous · enter newline / next · ctrl-s save · esc cancel".into(),
        }
    }

    // ------------------------------------------------------------ history

    fn open_history(&mut self) -> LensOutcome {
        let Some(r) = &self.reader else {
            return LensOutcome::None;
        };
        let (id, version) = (r.art.id.clone(), r.art.version);
        match self.backend.history(&id) {
            Ok(rows) => {
                let sel = rows.len().saturating_sub(1);
                self.hist = Some(History {
                    id,
                    version,
                    rows,
                    sel,
                    diff: None,
                    confirm: false,
                });
                LensOutcome::OpenOverlay(OV_HISTORY.into())
            }
            Err(e) => LensOutcome::Message(e.to_string()),
        }
    }

    fn history_vm(&self) -> ModalVm {
        let Some(h) = &self.hist else {
            return ModalVm {
                title: "HISTORY".into(),
                prompt: Vec::new(),
                input: None,
                lines: Vec::new(),
                selected: None,
                note: None,
                footer: String::new(),
            };
        };
        let mut lines: Vec<Line> = h
            .rows
            .iter()
            .rev()
            .map(|r| {
                let mut s = format!("v{:<3} {:>8} · {:<8} {}", r.version, r.when, r.by, r.what);
                if !r.reason.is_empty() {
                    s += &format!(" · {}", r.reason);
                }
                vec![Span::new(s, Role::Text)]
            })
            .collect();
        let selected = h.rows.len().saturating_sub(1).saturating_sub(h.sel);
        if let Some(d) = &h.diff {
            lines.push(Vec::new());
            for l in d.lines().take(30) {
                let role = match l.chars().next() {
                    Some('+') => Role::Accent,
                    Some('-') => Role::Danger,
                    _ => Role::TextDim,
                };
                lines.push(vec![Span::new(l.to_owned(), role)]);
            }
        }
        let v = h.rows.get(h.sel).map_or(0, |r| r.version);
        ModalVm {
            title: format!("HISTORY · {} · {} versions", h.id, h.rows.len()),
            prompt: Vec::new(),
            input: None,
            lines,
            selected: Some(selected),
            note: h.confirm.then(|| {
                Span::new(
                    format!("Roll back to v{v}? Every version is kept; this makes v{}. R again confirms, esc cancels.", h.version + 1),
                    Role::Warn,
                )
            }),
            footer: "j k pick a version · d diff against now · R roll back · q close".into(),
        }
    }
}

fn gem(a: Action) -> Action {
    let g = format!("codex/1/{}", a.id);
    a.gem(&g)
}

fn ov(id: &str, title: &str, o: &str) -> Action {
    Action::new(id, title).scope(Scope::overlay(o))
}

impl Lens for CodexLens {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError> {
        r.screen("landing", "CODEX · search, index, favourites");
        r.screen("article", "CODEX · article");
        r.screen("editor", "CODEX · editor");
        let acts: Vec<Action> = vec![
            Action::new("codex.open", "Open the Codex (knowledge store)").key("p"),
            ov("codex.down", "Next article", OV_LANDING)
                .key("j")
                .key("down"),
            ov("codex.up", "Previous article", OV_LANDING)
                .key("k")
                .key("up"),
            ov("codex.top", "First article", OV_LANDING).key("g g"),
            ov("codex.bottom", "Last article", OV_LANDING).key("G"),
            ov("codex.open.article", "Open the article", OV_LANDING)
                .key("enter")
                .key("l"),
            ov(
                "codex.tab.next",
                "Next list: index, top 10, last 10, favourites, needs Flynn",
                OV_LANDING,
            )
            .key("tab"),
            ov("codex.tab.prev", "Previous list", OV_LANDING).key("backtab"),
            ov(
                "codex.search",
                "Search the Codex (words and filters)",
                OV_LANDING,
            )
            .key("/"),
            ov("codex.search.clear", "Clear the search", OV_LANDING).key("c"),
            ov(
                "codex.star",
                "Star or unstar the article (favourites)",
                OV_LANDING,
            )
            .key("b"),
            ov("codex.new", "New article", OV_LANDING).key("n"),
            ov("codex.reload", "Read the Codex again", OV_LANDING).key("r"),
            ov("codex.close", "Close the Codex", OV_LANDING).key("q"),
            // the roadmap's global P would open it under the landing and
            // leave the landing waiting beneath: leave the Codex first
            ov(
                "codex.leave",
                "Close the Codex to open the roadmap (then P again)",
                OV_LANDING,
            )
            .key("P"),
            // the article
            ov("codex.article.down", "Scroll down", OV_ARTICLE)
                .key("j")
                .key("down"),
            ov("codex.article.up", "Scroll up", OV_ARTICLE)
                .key("k")
                .key("up"),
            ov(
                "codex.article.half.down",
                "Scroll half a page down",
                OV_ARTICLE,
            )
            .key("ctrl-d"),
            ov("codex.article.half.up", "Scroll half a page up", OV_ARTICLE).key("ctrl-u"),
            ov("codex.article.page.down", "Scroll a page down", OV_ARTICLE).key("ctrl-f"),
            ov("codex.article.page.up", "Scroll a page up", OV_ARTICLE).key("ctrl-b"),
            ov("codex.article.top", "Top of the article", OV_ARTICLE).key("g g"),
            ov("codex.article.bottom", "End of the article", OV_ARTICLE).key("G"),
            ov("codex.article.edit", "Edit the article", OV_ARTICLE).key("e"),
            ov(
                "codex.article.history",
                "Versions: diff and roll back",
                OV_ARTICLE,
            )
            .key("H"),
            ov(
                "codex.article.star",
                "Star or unstar the article",
                OV_ARTICLE,
            )
            .key("b"),
            ov(
                "codex.article.pin",
                "Pin or unpin: agents read pinned articles first",
                OV_ARTICLE,
            )
            .key("P"),
            ov("codex.article.reload", "Read the article again", OV_ARTICLE).key("r"),
            ov(
                "codex.article.back",
                "Back to the article you came from",
                OV_ARTICLE,
            )
            .key("backspace"),
            ov("codex.article.close", "Close the article", OV_ARTICLE).key("q"),
            // the editor
            ov(
                "codex.editor.save",
                "Save the article as a new version",
                OV_EDITOR,
            )
            .key("ctrl-s"),
            ov("codex.editor.next", "Next field", OV_EDITOR).key("tab"),
            ov("codex.editor.prev", "Previous field", OV_EDITOR).key("backtab"),
            // history
            ov("codex.history.down", "Older version", OV_HISTORY)
                .key("j")
                .key("down"),
            ov("codex.history.up", "Newer version", OV_HISTORY)
                .key("k")
                .key("up"),
            ov(
                "codex.history.diff",
                "Diff the version against now",
                OV_HISTORY,
            )
            .key("d"),
            ov(
                "codex.history.rollback",
                "Roll back to the version (asks twice)",
                OV_HISTORY,
            )
            .key("R"),
            ov("codex.history.close", "Close the history", OV_HISTORY).key("q"),
        ];
        let mut acts = acts;
        for (name, title, keys) in crate::tickets::lens::VIEWER_KEYS {
            let mut a = ov(&format!("codex.viewer.{name}"), title, OV_VIEWER);
            for k in *keys {
                a = a.key(k);
            }
            acts.push(a);
        }
        for mut a in acts {
            if matches!(a.scope, Scope::Overlay(_)) {
                // the Codex's keys win over the main view's while it is open
                a.overrides = a.keys.iter().cloned().collect();
                a.footer = None;
            }
            r.action(gem(a))?;
        }
        Ok(())
    }

    fn overlay_body(&self, overlay: &str) -> Option<Body> {
        match overlay {
            OV_LANDING => Some(Body::Doc(Box::new(self.landing_vm()))),
            OV_ARTICLE => Some(Body::Doc(Box::new(self.article_vm()))),
            OV_VIEWER => self.viewer.as_ref().map(|v| Body::Viewer(Box::new(v.vm()))),
            OV_EDITOR => Some(Body::Modal(Box::new(self.editor_vm()))),
            OV_HISTORY => Some(Body::Modal(Box::new(self.history_vm()))),
            _ => None,
        }
    }

    fn overlay_alive(&self, overlay: &str) -> bool {
        match overlay {
            OV_ARTICLE => self.reader.is_some(),
            OV_VIEWER => self.viewer.is_some(),
            OV_EDITOR => self.editor.is_some(),
            OV_HISTORY => self.hist.is_some(),
            _ => true,
        }
    }

    fn overlay_fullscreen(&self, overlay: &str) -> bool {
        matches!(overlay, OV_LANDING | OV_ARTICLE | OV_EDITOR | OV_HISTORY)
    }

    fn cell_px(&mut self, w: u16, h: u16) {
        if let Some(v) = self.viewer.as_mut() {
            v.set_cell_px(w, h);
        }
    }

    fn screen_size(&mut self, cols: u16, rows: u16) {
        if let Some(v) = self.viewer.as_mut() {
            v.sync(&mut *self.backend, cols, rows);
        }
    }

    fn viewport(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows = rows;
    }

    fn wants_text(&self, overlay: &str) -> bool {
        (overlay == OV_LANDING && self.typing.is_some())
            || overlay == OV_EDITOR
            || (overlay == OV_VIEWER && self.viewer.as_ref().is_some_and(|v| v.wants_text()))
    }

    fn text_key(&mut self, overlay: &str, key: KeyPress) -> Option<LensOutcome> {
        let ok = Some(LensOutcome::None);
        if overlay == OV_VIEWER {
            let v = self.viewer.as_mut()?;
            return v.text_key(key, &mut *self.backend);
        }
        if overlay == OV_LANDING {
            self.typing.as_ref()?;
            match (key.key, key.mods) {
                (Key::Esc, _) => {
                    self.typing = None;
                    ok
                }
                (Key::Enter, _) => {
                    if let Some((_, input)) = self.typing.take() {
                        self.query = input.trim().to_owned();
                    }
                    self.run_search();
                    ok
                }
                (Key::Backspace, m) if m == Mods::NONE => {
                    if let Some((_, i)) = &mut self.typing {
                        i.pop();
                    }
                    ok
                }
                (Key::Char('u'), m) if m == Mods::CTRL => {
                    if let Some((_, i)) = &mut self.typing {
                        i.clear();
                    }
                    ok
                }
                (Key::Char(c), m) if m == Mods::NONE => {
                    if let Some((_, i)) = &mut self.typing
                        && !c.is_control()
                    {
                        i.push_str(&crate::gem::clean_text(&c.to_string()));
                    }
                    ok
                }
                (Key::Tab | Key::BackTab, _) => ok,
                _ => None,
            }
        } else if overlay == OV_EDITOR {
            let e = self.editor.as_mut()?;
            let multi = FIELDS[e.cur].1;
            if key.key == Key::Esc {
                if e.dirty() && !e.armed {
                    e.armed = true;
                    e.note = Some("unsaved text · esc again discards it · ctrl-s saves".into());
                    return ok;
                }
                return None; // closes (and drops) the editor
            }
            e.armed = false;
            match (key.key, key.mods) {
                (Key::Enter, m) if m == Mods::NONE => {
                    if multi {
                        e.vals[e.cur].push('\n');
                    } else {
                        e.cur = (e.cur + 1) % FIELDS.len();
                    }
                    ok
                }
                (Key::Backspace, m) if m == Mods::NONE => {
                    e.vals[e.cur].pop();
                    ok
                }
                (Key::Char('u'), m) if m == Mods::CTRL => {
                    e.vals[e.cur].clear();
                    ok
                }
                (Key::Char(c), m) if m == Mods::NONE => {
                    if !c.is_control() {
                        e.vals[e.cur].push_str(&crate::gem::clean_text(&c.to_string()));
                    }
                    e.note = None;
                    ok
                }
                (Key::Up, _) => {
                    e.cur = (e.cur + FIELDS.len() - 1) % FIELDS.len();
                    ok
                }
                (Key::Down, _) => {
                    e.cur = (e.cur + 1) % FIELDS.len();
                    ok
                }
                _ => None,
            }
        } else {
            None
        }
    }

    fn paste(&mut self, overlay: Option<&str>, text: &str) -> Option<LensOutcome> {
        if overlay == Some(OV_VIEWER) {
            return self.viewer.as_mut().and_then(|v| v.paste(text));
        }
        let t = crate::gem::clean_text(text);
        match overlay {
            Some(OV_LANDING) => {
                let (_, i) = self.typing.as_mut()?;
                i.push_str(&t.replace('\n', " "));
                Some(LensOutcome::None)
            }
            Some(OV_EDITOR) => {
                let e = self.editor.as_mut()?;
                if FIELDS[e.cur].1 {
                    e.vals[e.cur].push_str(&t);
                } else {
                    e.vals[e.cur].push_str(&t.replace('\n', " "));
                }
                Some(LensOutcome::None)
            }
            _ => None,
        }
    }

    fn link_targets(&mut self, overlay: &str) -> Vec<String> {
        if overlay != OV_ARTICLE {
            return Vec::new();
        }
        let (_, slots) = self.page();
        let (from, to) = match &self.reader {
            Some(r) => (r.scroll, r.scroll + self.text_rows()),
            None => return Vec::new(),
        };
        slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.line >= from && s.line < to)
            .map(|(i, _)| i.to_string())
            .collect()
    }

    fn link_labels(&mut self, overlay: &str, labels: &[(String, String)], typed: &str) {
        if overlay != OV_ARTICLE {
            return;
        }
        if let Some(r) = &mut self.reader {
            r.labels = labels
                .iter()
                .filter_map(|(id, l)| Some((id.parse().ok()?, l.clone())))
                .collect();
            r.typed = typed.to_owned();
        }
    }

    fn follow_link(&mut self, overlay: &str, id: &str) -> LensOutcome {
        if overlay != OV_ARTICLE {
            return LensOutcome::None;
        }
        let (_, slots) = self.page();
        match id.parse::<usize>().ok().and_then(|i| slots.get(i)) {
            Some(s) => {
                let t = s.target.clone();
                match t {
                    Target::Article(a) => self.open_article(&a, true),
                    other => self.follow(&other),
                }
            }
            None => LensOutcome::None,
        }
    }

    fn run(&mut self, action: &ActionId) -> LensOutcome {
        let half = (self.text_rows() / 2).max(1) as isize;
        let page = (self.text_rows().saturating_sub(1)).max(1) as isize;
        if let Some(name) = action.as_str().strip_prefix("codex.viewer.") {
            let Some(v) = self.viewer.as_mut() else {
                return LensOutcome::CloseOverlay;
            };
            let out = v.run(name, &mut *self.backend);
            if v.take_reload() {
                self.relink_viewer();
            }
            if out == LensOutcome::CloseOverlay {
                self.viewer = None;
                self.reload_reader();
            }
            return out;
        }
        match action.as_str() {
            "codex.open" => {
                self.status = None;
                self.typing = None;
                self.load();
                return LensOutcome::OpenOverlay(OV_LANDING.into());
            }
            "codex.down" => self.step(1),
            "codex.up" => self.step(-1),
            "codex.top" => self.select(0),
            "codex.bottom" => self.select(usize::MAX),
            "codex.tab.next" | "codex.tab.prev" => {
                let i = TABS.iter().position(|(t, _)| *t == self.tab).unwrap_or(0);
                let n = TABS.len();
                let j = if action.as_str() == "codex.tab.next" {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                };
                self.tab = TABS[j].0;
                self.select(0);
            }
            "codex.search" => self.typing = Some((self.query.clone(), self.query.clone())),
            "codex.search.clear" => {
                self.query.clear();
                self.hits = None;
                self.select(0);
            }
            "codex.open.article" => {
                let row = self.rows_now().into_iter().nth(self.sel);
                match row.map(|r| r.to) {
                    Some(RowTo::Article(id)) => return self.open_article(&id, true),
                    Some(RowTo::Area(a)) => {
                        self.query = format!("area:{a}");
                        self.run_search();
                    }
                    _ => {}
                }
            }
            "codex.star" => {
                if let Some(id) = self.selected_article() {
                    match self.backend.article(&id) {
                        Ok(a) => {
                            match self
                                .backend
                                .set_flag(&id, "favorite", !a.favorite, a.version)
                            {
                                Ok(_) => self.say(
                                    format!(
                                        "{id} {}",
                                        if a.favorite { "unstarred" } else { "starred" }
                                    ),
                                    false,
                                ),
                                Err(e) => self.say(e.to_string(), true),
                            }
                            self.load();
                        }
                        Err(e) => self.say(e.to_string(), true),
                    }
                }
            }
            "codex.new" => {
                self.new_editor(None);
                return LensOutcome::OpenOverlay(OV_EDITOR.into());
            }
            "codex.reload" => {
                self.load();
                if self.hits.is_some() {
                    self.run_search();
                }
            }
            "codex.leave" => {
                return LensOutcome::Sequence(vec![
                    LensOutcome::CloseOverlay,
                    LensOutcome::Message("Codex closed · P opens the roadmap".into()),
                ]);
            }
            "codex.close" | "codex.article.close" | "codex.history.close" => {
                return LensOutcome::CloseOverlay;
            }
            "codex.article.down" => self.scroll_reader(1),
            "codex.article.up" => self.scroll_reader(-1),
            "codex.article.half.down" => self.scroll_reader(half),
            "codex.article.half.up" => self.scroll_reader(-half),
            "codex.article.page.down" => self.scroll_reader(page),
            "codex.article.page.up" => self.scroll_reader(-page),
            "codex.article.top" => self.scroll_reader(isize::MIN / 2),
            "codex.article.bottom" => self.scroll_reader(isize::MAX / 2),
            "codex.article.edit" => {
                if let Some(a) = self.reader.as_ref().map(|r| r.art.clone()) {
                    self.new_editor(Some(&a));
                    return LensOutcome::OpenOverlay(OV_EDITOR.into());
                }
            }
            "codex.article.history" => return self.open_history(),
            "codex.article.star" => self.flag("favorite"),
            "codex.article.pin" => self.flag("pinned"),
            "codex.article.reload" => self.reload_reader(),
            "codex.article.back" => return self.back(),
            "codex.editor.save" => return self.save(),
            "codex.editor.next" => {
                if let Some(e) = &mut self.editor {
                    e.cur = (e.cur + 1) % FIELDS.len();
                }
            }
            "codex.editor.prev" => {
                if let Some(e) = &mut self.editor {
                    e.cur = (e.cur + FIELDS.len() - 1) % FIELDS.len();
                }
            }
            "codex.history.down" | "codex.history.up" => {
                if let Some(h) = &mut self.hist {
                    let n = h.rows.len();
                    h.sel = if action.as_str() == "codex.history.down" {
                        h.sel.saturating_sub(1)
                    } else {
                        (h.sel + 1).min(n.saturating_sub(1))
                    };
                    h.diff = None;
                    h.confirm = false;
                }
            }
            "codex.history.diff" => {
                if let Some(h) = &mut self.hist {
                    let v = h.rows.get(h.sel).map_or(1, |r| r.version);
                    match self.backend.diff(&h.id, v, h.version) {
                        Ok(d) => {
                            h.diff = Some(if d.trim().is_empty() {
                                "(no text change)".into()
                            } else {
                                d
                            })
                        }
                        Err(e) => h.diff = Some(e.to_string()),
                    }
                }
            }
            "codex.history.rollback" => {
                let Some(h) = &mut self.hist else {
                    return LensOutcome::None;
                };
                let to = h.rows.get(h.sel).map_or(h.version, |r| r.version);
                if to == h.version {
                    return LensOutcome::Message("that is the current version".into());
                }
                if !h.confirm {
                    h.confirm = true;
                    return LensOutcome::None;
                }
                let (id, v) = (h.id.clone(), h.version);
                return match self.backend.rollback(&id, to, v) {
                    Ok(n) => {
                        self.hist = None;
                        self.reload_reader();
                        self.load();
                        LensOutcome::Sequence(vec![
                            LensOutcome::CloseOverlay,
                            LensOutcome::Message(format!("{id} rolled back to v{to} as v{n}")),
                        ])
                    }
                    Err(e) => {
                        if let Some(h) = &mut self.hist {
                            h.confirm = false;
                        }
                        LensOutcome::Message(e.to_string())
                    }
                };
            }
            _ => {}
        }
        LensOutcome::None
    }

    fn overlay_closed(&mut self, overlay: &str) {
        match overlay {
            OV_LANDING => {
                self.typing = None;
                self.reader = None;
            }
            OV_ARTICLE => self.reader = None,
            OV_VIEWER => {
                // closed from outside: an unsaved edit is parked and offered
                // back the next time that article's file opens
                if let Some(v) = self.viewer.take()
                    && v.has_unsaved_edit()
                    && let Some(o) = v.items.get(v.at).map(|i| i.owner.clone())
                {
                    self.parked_view = Some((o, v));
                }
            }
            OV_EDITOR => {
                // closed with text unsaved and not by a second esc (a focus
                // change, another lens): keep it for the next time
                if let Some(e) = self.editor.take()
                    && e.dirty()
                    && !e.armed
                {
                    self.parked.insert(e.id.clone().unwrap_or_default(), e);
                }
            }
            OV_HISTORY => self.hist = None,
            _ => {}
        }
    }
}

/// `34%` through a page, or nothing when it fits.
fn pct(at: usize, max: usize) -> String {
    (at * 100)
        .checked_div(max)
        .map_or(String::new(), |p| format!("{p}%"))
}
