//! The GEM viewer (U-3, #78): a lens that reads GEM pages (`docs/gem`)
//! in a full-body pop-up. A page list on the left (all pages, or your
//! favourites, or the hits of a search), the page on the right, vim keys
//! throughout, `f` labels the links on screen, `*` stars a page.
//!
//! The pages come through [`GemBackend`] (over MCP in PORTAL: `get @gem` and
//! `get @gem/<kind>/<slug>`). The backend loads the whole library once, in the
//! background; after that every read, search and scroll is local, so the
//! viewer keeps working with the link down.

pub mod groups;
mod render;
mod search;

use crate::actions::{Action, ActionId, RegistryError, Scope};
use crate::keys::{Key, KeyPress, Mods};
use crate::lens::{Lens, LensOutcome, Registrar};
use crate::theme::Role;
use crate::view::{Body, DocRow, DocVm, Line, Span};
use render::{Rendered, Seg};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

pub use render::{LinkTarget, render};

/// The viewer's overlay.
pub const OV_VIEWER: &str = "gem.viewer";

/// Kinds in the order the list shows them; others follow alphabetically.
const KIND_ORDER: &[&str] = &[
    "screens",
    "ui-lens",
    "ui-screen",
    "ui-action",
    "mcp-tool",
    "registry",
    "plan-op",
    "item-kind",
    "status",
    "link-type",
    "cli",
    "config-key",
];

/// Text from outside the process, made safe to draw: no control characters
/// (but newlines stay, tabs become spaces), no bidirectional or zero-width
/// characters.
pub fn clean_text(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            '\r' => None,
            c if c.is_control() => None,
            '\u{200E}' | '\u{200F}' | '\u{061C}' => None,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => None,
            '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' => None,
            c => Some(c),
        })
        .collect()
}

/// One GEM page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageDoc {
    /// `kind/slug`: how pages are named in links and favourites.
    pub key: String,
    pub kind: String,
    pub slug: String,
    pub id: String,
    pub summary: String,
    /// The Markdown under the front matter.
    pub body: String,
    /// Still the generated placeholder.
    pub stub: bool,
    id_lc: String,
    slug_lc: String,
    summary_lc: String,
    kind_lc: String,
    body_lc: String,
}

impl PageDoc {
    /// A page; every text is cleaned here, once.
    pub fn new(kind: &str, slug: &str, id: &str, summary: &str, body: &str, stub: bool) -> Self {
        let (kind, slug) = (clean_text(kind), clean_text(slug));
        let (id, summary, body) = (clean_text(id), clean_text(summary), clean_text(body));
        PageDoc {
            key: format!("{kind}/{slug}"),
            id_lc: id.to_lowercase(),
            slug_lc: slug.to_lowercase(),
            summary_lc: summary.to_lowercase(),
            kind_lc: kind.to_lowercase(),
            body_lc: if stub {
                String::new()
            } else {
                body.to_lowercase()
            },
            kind,
            slug,
            id,
            summary,
            body,
            stub,
        }
    }
}

/// Every page, sorted for the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pages: Vec<PageDoc>,
    /// id -> the one page with that id (None: several pages share it).
    by_id: HashMap<String, Option<usize>>,
}

fn kind_rank(k: &str) -> usize {
    KIND_ORDER
        .iter()
        .position(|x| *x == k)
        .unwrap_or(KIND_ORDER.len())
}

impl Library {
    pub fn new(mut pages: Vec<PageDoc>) -> Self {
        pages.sort_by(|a, b| {
            (kind_rank(&a.kind), &a.kind, &a.id_lc, &a.slug).cmp(&(
                kind_rank(&b.kind),
                &b.kind,
                &b.id_lc,
                &b.slug,
            ))
        });
        pages.dedup_by(|a, b| a.key == b.key);
        let mut by_id: HashMap<String, Option<usize>> = HashMap::new();
        for (i, p) in pages.iter().enumerate() {
            by_id
                .entry(p.id.clone())
                .and_modify(|e| *e = None)
                .or_insert(Some(i));
        }
        Library { pages, by_id }
    }

    pub fn pages(&self) -> &[PageDoc] {
        &self.pages
    }

    pub fn find(&self, key: &str) -> Option<usize> {
        self.pages.iter().position(|p| p.key == key)
    }

    /// The page whose id is `id`, when exactly one is.
    fn resolve_id(&self, id: &str) -> Option<String> {
        let i = (*self.by_id.get(id)?)?;
        Some(self.pages[i].key.clone())
    }
}

/// Where the pages come from and where favourites are kept.
pub trait GemBackend: Send {
    /// Starts loading every page; returns at once. Called again after a
    /// failure to retry.
    fn load(&mut self);
    /// The finished load, once. `None` while it is still running.
    fn poll(&mut self) -> Option<Result<Library, String>>;
    /// The favourites, as page keys (`kind/slug`).
    fn favourites(&mut self) -> Vec<String>;
    /// Saves the favourites.
    fn save_favourites(&mut self, keys: &[String]) -> Result<(), String>;
}

/// A backend over pages already in memory (tests and demos).
pub struct FakeGem {
    pages: Vec<PageDoc>,
    favs: Vec<String>,
    started: bool,
    /// Make the next load fail with this.
    pub fail: Option<String>,
    /// How many times `load` was called.
    pub loads: usize,
}

impl FakeGem {
    pub fn new(pages: Vec<PageDoc>) -> Self {
        FakeGem {
            pages,
            favs: Vec::new(),
            started: false,
            fail: None,
            loads: 0,
        }
    }

    pub fn with_favourites(mut self, keys: &[&str]) -> Self {
        self.favs = keys.iter().map(|k| k.to_string()).collect();
        self
    }
}

impl GemBackend for FakeGem {
    fn load(&mut self) {
        self.started = true;
        self.loads += 1;
    }

    fn poll(&mut self) -> Option<Result<Library, String>> {
        if !std::mem::take(&mut self.started) {
            return None;
        }
        Some(match self.fail.take() {
            Some(e) => Err(e),
            None => Ok(Library::new(self.pages.clone())),
        })
    }

    fn favourites(&mut self) -> Vec<String> {
        self.favs.clone()
    }

    fn save_favourites(&mut self, keys: &[String]) -> Result<(), String> {
        self.favs = keys.to_vec();
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Load {
    Idle,
    Loading,
    Failed(String),
    Ready,
}

/// The layout of the pop-up's text area.
struct Dims {
    list_w: u16,
    page_w: u16,
    /// Rows of the two panes.
    body: usize,
    /// Rows of the page below its heading.
    text: usize,
}

/// Heading lines above a page: kind and id, summary, a blank.
const HEAD_ROWS: usize = 3;
/// Rows of the pop-up the panes do not have: tabs, search line, footer.
const CHROME_ROWS: usize = 3;

/// The GEM viewer lens.
pub struct GemLens {
    backend: Box<dyn GemBackend>,
    load: Load,
    lib: Library,
    favs: BTreeSet<String>,
    only_favs: bool,
    query: String,
    /// The text being typed in the search line, with the query to go back
    /// to on esc.
    typing: Option<(String, String)>,
    /// The library indexes the list shows, and the current row in them.
    visible: Vec<usize>,
    sel: usize,
    list_top: usize,
    list_focus: bool,
    scroll: usize,
    /// Pages left behind, with where they were scrolled to.
    history: Vec<(String, usize)>,
    cols: u16,
    rows: u16,
    cache: RefCell<Option<(usize, u16, Rendered)>>,
    /// Link labels while `f` is on: (link index, label).
    labels: Vec<(usize, String)>,
    typed: String,
    /// The page to show once the library has loaded.
    want: Option<String>,
}

impl GemLens {
    pub fn new(backend: Box<dyn GemBackend>) -> Self {
        let (cols, rows) = crate::doc_viewport(120, 36);
        GemLens {
            backend,
            load: Load::Idle,
            lib: Library::default(),
            favs: BTreeSet::new(),
            only_favs: false,
            query: String::new(),
            typing: None,
            visible: Vec::new(),
            sel: 0,
            list_top: 0,
            list_focus: true,
            scroll: 0,
            history: Vec::new(),
            cols,
            rows,
            cache: RefCell::new(None),
            labels: Vec::new(),
            typed: String::new(),
            want: None,
        }
    }

    fn dims(&self) -> Dims {
        let cols = self.cols.max(20);
        let list_w = (cols * 28 / 100).clamp(18, 34).min(cols.saturating_sub(12));
        let page_w = cols.saturating_sub(list_w + 1).max(10);
        let body = usize::from(self.rows).saturating_sub(CHROME_ROWS).max(3);
        Dims {
            list_w,
            page_w,
            body,
            text: body.saturating_sub(HEAD_ROWS).max(1),
        }
    }

    // ------------------------------------------------------------ loading

    fn start_load(&mut self) {
        if matches!(self.load, Load::Idle | Load::Failed(_)) {
            self.load = Load::Loading;
            self.backend.load();
        }
    }

    fn finish_load(&mut self, r: Result<Library, String>) {
        match r {
            Ok(lib) => {
                self.lib = lib;
                self.load = Load::Ready;
                self.favs = self.backend.favourites().into_iter().collect();
                self.refresh(None);
                if let Some(k) = self.want.take() {
                    self.goto(&k, false);
                }
            }
            Err(e) => self.load = Load::Failed(clean_text(&e)),
        }
    }

    // --------------------------------------------------------------- list

    /// Rebuilds the list from the scope and the query, keeping `keep` (or
    /// the current page) selected when it is still listed.
    fn refresh(&mut self, keep: Option<String>) {
        let keep = keep.or_else(|| self.current_key());
        let base: Vec<usize> = (0..self.lib.pages.len())
            .filter(|i| !self.only_favs || self.favs.contains(&self.lib.pages[*i].key))
            .collect();
        let terms = search::terms(&self.query_text());
        self.visible = search::rank(&self.lib.pages, &base, &terms);
        let pos = keep
            .and_then(|k| self.lib.find(&k))
            .and_then(|i| self.visible.iter().position(|v| *v == i));
        self.sel = pos.unwrap_or(0);
        if pos.is_none() {
            self.scroll = 0;
        }
        self.fit_list();
    }

    /// The query in force: what is being typed, else the applied one.
    fn query_text(&self) -> String {
        match &self.typing {
            Some((_, input)) => input.clone(),
            None => self.query.clone(),
        }
    }

    fn fit_list(&mut self) {
        let rows = self.dims().body.saturating_sub(1).max(1);
        if self.sel < self.list_top {
            self.list_top = self.sel;
        } else if self.sel >= self.list_top + rows {
            self.list_top = self.sel + 1 - rows;
        }
        self.list_top = self.list_top.min(self.visible.len().saturating_sub(rows));
    }

    fn current(&self) -> Option<usize> {
        self.visible.get(self.sel).copied()
    }

    /// The page on show is one of the generated key pages (kind `screens`).
    fn on_key_page(&self) -> bool {
        self.current()
            .is_some_and(|i| self.lib.pages[i].kind == "screens")
    }

    fn current_key(&self) -> Option<String> {
        self.current().map(|i| self.lib.pages[i].key.clone())
    }

    /// Moves the list by `n` rows (wrapping), showing that page from its top.
    fn step(&mut self, n: isize) {
        let len = self.visible.len();
        if len == 0 {
            return;
        }
        self.sel = (self.sel as isize + n).rem_euclid(len as isize) as usize;
        self.scroll = 0;
        self.fit_list();
    }

    fn select(&mut self, pos: usize) {
        if self.visible.is_empty() {
            return;
        }
        self.sel = pos.min(self.visible.len() - 1);
        self.scroll = 0;
        self.fit_list();
    }

    /// Shows the page `key`, widening the list to all pages if it is not in
    /// the current one. `push` remembers where we came from (for back).
    fn goto(&mut self, key: &str, push: bool) -> bool {
        let Some(idx) = self.lib.find(key) else {
            return false;
        };
        if push
            && let Some(cur) = self.current_key()
            && cur != key
        {
            self.history.push((cur, self.scroll));
        }
        if !self.visible.contains(&idx) {
            self.only_favs = false;
            self.query.clear();
            self.refresh(Some(key.to_string()));
        }
        if let Some(pos) = self.visible.iter().position(|v| *v == idx) {
            self.select(pos);
        }
        true
    }

    // --------------------------------------------------------------- page

    /// Lays the current page out for the page pane's width, unless that is
    /// already done.
    fn ensure_render(&self) {
        let w = self.dims().page_w;
        let Some(idx) = self.current() else {
            *self.cache.borrow_mut() = None;
            return;
        };
        if self
            .cache
            .borrow()
            .as_ref()
            .is_some_and(|(i, cw, _)| *i == idx && *cw == w)
        {
            return;
        }
        let resolve = |id: &str| self.lib.resolve_id(id);
        let r = render(&self.lib.pages[idx].body, usize::from(w), &resolve);
        *self.cache.borrow_mut() = Some((idx, w, r));
    }

    fn page_lines(&self) -> usize {
        self.ensure_render();
        self.cache
            .borrow()
            .as_ref()
            .map_or(0, |(_, _, r)| r.lines.len())
    }

    fn max_scroll(&self) -> usize {
        let text = self.dims().text;
        self.page_lines().saturating_sub(text)
    }

    fn scroll_by(&mut self, n: isize) {
        let max = self.max_scroll();
        self.scroll = (self.scroll as isize + n).clamp(0, max as isize) as usize;
    }

    // ------------------------------------------------------------ outcomes

    fn open(&mut self) -> LensOutcome {
        self.start_load();
        self.list_focus = true;
        self.typing = None;
        self.labels.clear();
        self.typed.clear();
        LensOutcome::OpenOverlay(OV_VIEWER.to_string())
    }

    fn toggle_star(&mut self) -> LensOutcome {
        let Some(i) = self.current() else {
            return LensOutcome::None;
        };
        let (key, id) = (self.lib.pages[i].key.clone(), self.lib.pages[i].id.clone());
        let starred = if self.favs.remove(&key) {
            false
        } else {
            self.favs.insert(key);
            true
        };
        let keys: Vec<String> = self.favs.iter().cloned().collect();
        let saved = self.backend.save_favourites(&keys);
        if self.only_favs {
            self.refresh(None);
        }
        match saved {
            Ok(()) => LensOutcome::Message(format!(
                "{} {id}",
                if starred { "★ starred" } else { "unstarred" }
            )),
            Err(e) => LensOutcome::Message(format!(
                "kept for this session only: cannot save favourites ({})",
                clean_text(&e)
            )),
        }
    }

    fn follow(&mut self, idx: usize) -> LensOutcome {
        self.ensure_render();
        let target = self
            .cache
            .borrow()
            .as_ref()
            .and_then(|(_, _, r)| r.links.get(idx).map(|l| l.target.clone()));
        match target {
            None => LensOutcome::None,
            Some(LinkTarget::Page(key)) => {
                if self.goto(&key, true) {
                    self.list_focus = false;
                    LensOutcome::None
                } else {
                    LensOutcome::Message(format!("no GEM page {key}"))
                }
            }
            Some(LinkTarget::External(url)) => {
                LensOutcome::Message(format!("outside FlynnOS, not opened: {}", clean_text(&url)))
            }
            Some(LinkTarget::Anchor(a)) => self.jump_to(&a),
        }
    }

    /// Scrolls the page to the heading with this anchor.
    fn jump_to(&mut self, anchor: &str) -> LensOutcome {
        self.ensure_render();
        let line = self
            .cache
            .borrow()
            .as_ref()
            .and_then(|(_, _, r)| r.anchors.iter().find(|(a, _)| a == anchor).map(|(_, l)| *l));
        match line {
            Some(l) => {
                // so backspace comes back to where you were reading
                if let Some(cur) = self.current_key() {
                    self.history.push((cur, self.scroll));
                }
                self.list_focus = false;
                self.scroll = l.min(self.max_scroll());
                LensOutcome::None
            }
            None => LensOutcome::Message("this page has no such part".into()),
        }
    }

    fn back(&mut self) -> LensOutcome {
        match self.history.pop() {
            Some((k, at)) if self.goto(&k, false) => {
                self.scroll = at.min(self.max_scroll());
                LensOutcome::None
            }
            _ => LensOutcome::Message("nothing to go back to".into()),
        }
    }

    // --------------------------------------------------------------- view

    fn tabs(&self) -> Vec<(String, bool)> {
        vec![
            ("ALL".into(), !self.only_favs),
            ("★ FAVOURITES".into(), self.only_favs),
        ]
    }

    fn footer(&self) -> String {
        if self.typing.is_some() {
            return "type to search · enter keep · esc cancel · ↑↓ move".into();
        }
        if !self.labels.is_empty() {
            return "type a label to follow that link · esc cancels".into();
        }
        if self.list_focus {
            "j/k pages · l read · / search · * star · F favourites · f links · q close".into()
        } else {
            "j/k scroll · ^d/^u half · gg/G ends · h pages · / search · * star · f links · ⌫ back"
                .into()
        }
    }

    fn list_rows(&self, d: &Dims) -> (Vec<DocRow>, Option<usize>) {
        let rows = d.body.saturating_sub(1).max(1);
        let w = usize::from(d.list_w);
        let shown: Vec<DocRow> = self
            .visible
            .iter()
            .skip(self.list_top)
            .take(rows)
            .map(|&i| {
                let p = &self.lib.pages[i];
                let tag = p.kind.clone();
                // the id gets what the tag leaves
                let room = w.saturating_sub(tag.chars().count() + 5).max(4);
                let mut label: String = p.id.chars().take(room).collect();
                if p.id.chars().count() > room {
                    label.pop();
                    label.push('…');
                }
                DocRow {
                    star: self.favs.contains(&p.key),
                    label,
                    tag,
                    dim: p.stub,
                }
            })
            .collect();
        let sel = (!self.visible.is_empty()).then(|| self.sel.saturating_sub(self.list_top));
        (shown, sel)
    }

    fn page_view(&self, d: &Dims) -> (Vec<Line>, Vec<Line>, String) {
        self.ensure_render();
        let Some(idx) = self.current() else {
            return (Vec::new(), Vec::new(), String::new());
        };
        let p = &self.lib.pages[idx];
        let mut head: Vec<Line> = vec![vec![
            Span::new(format!("{} · ", p.kind), Role::TextDim),
            Span::bold(p.id.clone(), Role::Accent),
            Span::new(
                if self.favs.contains(&p.key) {
                    "  ★"
                } else {
                    ""
                },
                Role::Warn,
            ),
        ]];
        head.push(vec![Span::new(
            p.summary
                .chars()
                .take(usize::from(d.page_w))
                .collect::<String>(),
            Role::TextSoft,
        )]);
        head.push(Vec::new());
        let cache = self.cache.borrow();
        let Some((_, _, r)) = cache.as_ref() else {
            return (head, Vec::new(), String::new());
        };
        let terms = search::terms(&self.query_text());
        let end = (self.scroll + d.text).min(r.lines.len());
        let mut lines: Vec<Line> = Vec::new();
        for (n, seg_line) in r.lines[self.scroll.min(end)..end].iter().enumerate() {
            let at = self.scroll + n;
            let mut segs: Vec<Seg> = render::highlight(seg_line, &terms);
            // link labels, while `f` is on
            for (li, label) in &self.labels {
                let Some(link) = r.links.get(*li) else {
                    continue;
                };
                if link.line != at || !label.starts_with(&self.typed) {
                    continue;
                }
                let rest = &label[self.typed.len()..];
                segs = render::overlay_label(&segs, link.col, rest, Role::Warn);
            }
            lines.push(
                segs.into_iter()
                    .map(|s| {
                        if s.bold {
                            Span::bold(s.text, s.role)
                        } else {
                            Span::new(s.text, s.role)
                        }
                    })
                    .collect(),
            );
        }
        let total = r.lines.len();
        let scroll = if total <= d.text {
            String::new()
        } else if self.scroll == 0 {
            "top".into()
        } else if self.scroll >= total - d.text {
            "end".into()
        } else {
            format!("{}%", (self.scroll + d.text) * 100 / total)
        };
        (head, lines, scroll)
    }

    fn vm(&self) -> DocVm {
        let d = self.dims();
        let mut vm = DocVm {
            title: "GEM · Guide, Examples, Manual".into(),
            right: String::new(),
            tabs: self.tabs(),
            search: None,
            list: Vec::new(),
            selected: None,
            list_w: d.list_w,
            list_focused: self.list_focus,
            head: Vec::new(),
            lines: Vec::new(),
            scroll: String::new(),
            status: None,
            empty: String::new(),
            footer: self.footer(),
        };
        match &self.load {
            Load::Idle | Load::Loading => {
                vm.empty = "loading the GEM pages from ARCADE…".into();
                return vm;
            }
            Load::Failed(e) => {
                vm.empty = "the GEM pages could not be read from ARCADE".into();
                vm.status = Some(Span::new(format!("{e} · r tries again"), Role::Danger));
                vm.footer = "r retry · q close".into();
                return vm;
            }
            Load::Ready => {}
        }
        vm.right = format!("{} pages · ★ {}", self.lib.pages.len(), self.favs.len());
        let q = self.query_text();
        if self.typing.is_some() || !q.is_empty() {
            vm.search = Some((q.clone(), self.typing.is_some()));
        }
        let (list, selected) = self.list_rows(&d);
        vm.list = list;
        vm.selected = selected;
        if self.visible.is_empty() {
            vm.empty = if !q.is_empty() {
                format!("no page matches \"{q}\" · c clears the search")
            } else if self.only_favs {
                "no favourites yet · * stars the page you are reading".into()
            } else {
                "ARCADE has no GEM pages".into()
            };
            return vm;
        }
        let (head, lines, scroll) = self.page_view(&d);
        vm.head = head;
        vm.lines = lines;
        vm.scroll = scroll;
        vm
    }
}

fn gem(a: Action) -> Action {
    let g = format!("gem/1/{}", a.id);
    a.gem(&g)
}

fn viewer(id: &str, title: &str) -> Action {
    Action::new(id, title).scope(Scope::overlay(OV_VIEWER))
}

impl Lens for GemLens {
    fn id(&self) -> &'static str {
        "gem"
    }

    fn register(&self, r: &mut Registrar<'_>) -> Result<(), RegistryError> {
        r.screen("viewer", "GEM · pages");
        let acts: Vec<Action> = vec![
            Action::new("gem.open", "Open the GEM viewer (all pages)"),
            viewer("gem.down", "Next page, or scroll down")
                .key("j")
                .key("down"),
            viewer("gem.up", "Previous page, or scroll up")
                .key("k")
                .key("up"),
            viewer("gem.half.down", "Scroll half a page down").key("ctrl-d"),
            viewer("gem.half.up", "Scroll half a page up").key("ctrl-u"),
            viewer("gem.page.down", "Scroll a page down").key("ctrl-f"),
            viewer("gem.page.up", "Scroll a page up").key("ctrl-b"),
            viewer("gem.top", "Top of the page or list").key("g g"),
            viewer("gem.bottom", "End of the page or list").key("G"),
            viewer("gem.next", "Next page in the list").key("J"),
            viewer("gem.prev", "Previous page in the list").key("K"),
            viewer("gem.read", "Read the page (move to it)")
                .key("l")
                .key("enter")
                .key("right"),
            viewer("gem.list", "Back to the page list")
                .key("h")
                .key("left"),
            viewer("gem.pane", "Switch between the list and the page").key("tab"),
            viewer("gem.search", "Search every page (offline)").key("/"),
            viewer("gem.search.clear", "Clear the search").key("c"),
            viewer("gem.star", "Star or unstar the page").key("*"),
            viewer("gem.favourites", "Show all pages or only favourites").key("F"),
            viewer("gem.back", "Back to the page you came from")
                .key("backspace")
                .key("ctrl-o"),
            viewer("gem.retry", "Try loading the pages again").key("r"),
            viewer("gem.close", "Close the viewer").key("q"),
        ];
        let jumps = groups::GROUPS.iter().map(|g| {
            viewer(
                &format!("gem.group.{}", g.id),
                &format!("Jump to {} on the page", g.label),
            )
            .key(&g.letter.to_string())
        });
        let acts: Vec<Action> = acts.into_iter().chain(jumps).collect();
        for mut a in acts {
            if matches!(a.scope, Scope::Overlay(_)) {
                // the viewer's keys win over the main view's while it is open
                a.overrides = a.keys.iter().cloned().collect();
                a.footer = None;
            }
            r.action(gem(a))?;
        }
        Ok(())
    }

    fn overlay_body(&self, overlay: &str) -> Option<Body> {
        (overlay == OV_VIEWER).then(|| Body::Doc(Box::new(self.vm())))
    }

    fn overlay_fullscreen(&self, overlay: &str) -> bool {
        overlay == OV_VIEWER
    }

    fn viewport(&mut self, cols: u16, rows: u16) {
        if (cols, rows) != (self.cols, self.rows) {
            self.cols = cols;
            self.rows = rows;
            *self.cache.borrow_mut() = None;
            self.fit_list();
            let max = self.max_scroll();
            self.scroll = self.scroll.min(max);
        }
    }

    fn show_page(&mut self, page: &str) -> Option<LensOutcome> {
        let out = self.open();
        self.want = Some(page.to_string());
        if self.load == Load::Ready
            && let Some(k) = self.want.take()
        {
            // a page that is not there leaves the viewer on the list
            self.goto(&k, false);
        }
        Some(out)
    }

    fn tick(&mut self, _elapsed_ms: u64) {
        if self.load == Load::Loading
            && let Some(r) = self.backend.poll()
        {
            self.finish_load(r);
        }
    }

    fn wants_text(&self, overlay: &str) -> bool {
        overlay == OV_VIEWER && self.typing.is_some()
    }

    fn text_key(&mut self, overlay: &str, key: KeyPress) -> Option<LensOutcome> {
        if overlay != OV_VIEWER || self.typing.is_none() {
            return None;
        }
        let ok = Some(LensOutcome::None);
        match (key.key, key.mods) {
            (Key::Esc, _) => {
                if let Some((before, _)) = self.typing.take() {
                    self.query = before;
                }
                self.refresh(None);
                ok
            }
            (Key::Enter, _) => {
                if let Some((_, input)) = self.typing.take() {
                    self.query = input.trim().to_string();
                }
                self.refresh(None);
                self.list_focus = true;
                if self.visible.is_empty() {
                    return Some(LensOutcome::Message(format!(
                        "no page matches \"{}\"",
                        self.query
                    )));
                }
                ok
            }
            (Key::Backspace, m) if m.is_empty() => {
                if let Some((_, input)) = &mut self.typing {
                    input.pop();
                }
                self.refresh(None);
                ok
            }
            (Key::Char('u'), m) if m == Mods::CTRL => {
                if let Some((_, input)) = &mut self.typing {
                    input.clear();
                }
                self.refresh(None);
                ok
            }
            (Key::Down, _) => {
                self.step(1);
                ok
            }
            (Key::Up, _) => {
                self.step(-1);
                ok
            }
            (Key::Char('n'), m) if m == Mods::CTRL => {
                self.step(1);
                ok
            }
            (Key::Char('p'), m) if m == Mods::CTRL => {
                self.step(-1);
                ok
            }
            (Key::Char(c), m) if m.is_empty() => {
                if let Some((_, input)) = &mut self.typing {
                    input.push(c);
                }
                self.refresh(None);
                ok
            }
            // tab and the like must not reach the viewer's own keys
            (Key::Tab | Key::BackTab, _) => ok,
            _ => None,
        }
    }

    fn paste(&mut self, overlay: Option<&str>, text: &str) -> Option<LensOutcome> {
        if overlay != Some(OV_VIEWER) {
            return None;
        }
        let (_, input) = self.typing.as_mut()?;
        input.push_str(&clean_text(text).replace('\n', " "));
        self.refresh(None);
        Some(LensOutcome::None)
    }

    fn link_targets(&mut self, overlay: &str) -> Vec<String> {
        if overlay != OV_VIEWER || self.load != Load::Ready || self.typing.is_some() {
            return Vec::new();
        }
        self.ensure_render();
        let text = self.dims().text;
        let cache = self.cache.borrow();
        let Some((_, _, r)) = cache.as_ref() else {
            return Vec::new();
        };
        let (from, to) = (self.scroll, self.scroll + text);
        let mut ids: Vec<(usize, usize, usize)> = r
            .links
            .iter()
            .enumerate()
            .filter(|(_, l)| l.line >= from && l.line < to)
            .map(|(i, l)| (l.line, l.col, i))
            .collect();
        ids.sort();
        ids.into_iter().map(|(_, _, i)| i.to_string()).collect()
    }

    fn link_labels(&mut self, overlay: &str, labels: &[(String, String)], typed: &str) {
        if overlay != OV_VIEWER {
            return;
        }
        self.labels = labels
            .iter()
            .filter_map(|(id, label)| Some((id.parse().ok()?, label.clone())))
            .collect();
        self.typed = typed.to_string();
    }

    fn follow_link(&mut self, overlay: &str, id: &str) -> LensOutcome {
        if overlay != OV_VIEWER {
            return LensOutcome::None;
        }
        match id.parse() {
            Ok(i) => self.follow(i),
            Err(_) => LensOutcome::None,
        }
    }

    fn run(&mut self, action: &ActionId) -> LensOutcome {
        let text = self.dims().text as isize;
        match action.as_str() {
            "gem.open" => return self.open(),
            "gem.down" if self.list_focus => self.step(1),
            "gem.down" => self.scroll_by(1),
            "gem.up" if self.list_focus => self.step(-1),
            "gem.up" => self.scroll_by(-1),
            "gem.half.down" => self.scroll_by((text / 2).max(1)),
            "gem.half.up" => self.scroll_by(-(text / 2).max(1)),
            "gem.page.down" => self.scroll_by((text - 1).max(1)),
            "gem.page.up" => self.scroll_by(-(text - 1).max(1)),
            "gem.top" if self.list_focus => self.select(0),
            "gem.top" => self.scroll = 0,
            "gem.bottom" if self.list_focus => self.select(usize::MAX),
            "gem.bottom" => self.scroll = self.max_scroll(),
            "gem.next" => self.step(1),
            "gem.prev" => self.step(-1),
            "gem.read" => self.list_focus = false,
            "gem.list" => self.list_focus = true,
            "gem.pane" => self.list_focus = !self.list_focus,
            "gem.search" => {
                if self.load == Load::Ready {
                    self.typing = Some((self.query.clone(), self.query.clone()));
                }
            }
            "gem.search.clear" => {
                self.query.clear();
                self.refresh(None);
            }
            "gem.star" => return self.toggle_star(),
            "gem.favourites" => {
                self.only_favs = !self.only_favs;
                self.refresh(None);
            }
            "gem.back" => return self.back(),
            "gem.retry" => self.start_load(),
            "gem.close" => return LensOutcome::CloseOverlay,
            // the letters only mean something on the combined key pages
            a if a.starts_with("gem.group.") && !self.on_key_page() => {}
            a if a.starts_with("gem.group.") => {
                let heading =
                    groups::group(&a["gem.group.".len()..]).map(|g| groups::anchor(g.label));
                if let Some(h) = heading {
                    return self.jump_to(&h);
                }
            }
            _ => {}
        }
        LensOutcome::None
    }

    fn overlay_closed(&mut self, _overlay: &str) {
        self.typing = None;
        self.labels.clear();
        self.typed.clear();
    }
}
