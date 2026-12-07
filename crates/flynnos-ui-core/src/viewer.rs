//! The shared viewer/editor's UI side (F-024, phase 1; docs/design/viewer.md).
//!
//! One floating window, like ⌘T's terminal, that any lens can open over a
//! stored file: tickets open their attachments in it now; the Knowledge
//! Store will open its items in it next. It talks to GRID through
//! [`ViewSource`] (MCP `get @view/...`, `resources/read flynn://view/...`,
//! `upload` + plan op `revise`), so it has no write path of its own.
//!
//! - **PDF and images:** the page as a picture. PORTAL's renderer has no
//!   image quads yet, so pictures are drawn as half-block cells (`▀`, two
//!   pixels per cell, true colour): coarse but real. `t` switches a PDF to
//!   its text. Pages come from GRID at the width the window needs.
//! - **Text, Markdown, HTML:** the text, Markdown styled; HTML arrives as
//!   sanitised Markdown and is never shown live.
//! - **Keys (vim style):** `j`/`k` scroll, `J`/`K` next/previous page,
//!   `ctrl-d`/`ctrl-u` half a window, `g g`/`G` top/bottom, `+`/`-`/`0`
//!   zoom, `/` search (a PDF's text, every page), `n`/`N` next/previous hit,
//!   `H`/`L` previous/next file, `esc` closes.
//! - **Editing (text and Markdown):** `e` edits, `i`/`a`/`o` insert, `x`
//!   deletes a character, `d d` a line, `ctrl-s` saves a new version (tagged
//!   with the hash the edit started from; refused if the file changed),
//!   `p` shows or hides the live preview, `esc` leaves insert mode, then the
//!   editor (twice when there are unsaved changes).

use crate::keys::{Key, KeyPress};
use crate::lens::LensOutcome;
use crate::theme::Role;
use crate::view::{CellPicture, Line, Span, ViewerVm, terminal_grid};

/// What the viewer makes of a file (from GRID's `format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewFormat {
    Pdf,
    Image,
    Text,
    Markdown,
    Html,
    Other,
}

impl ViewFormat {
    pub fn parse(s: &str) -> ViewFormat {
        match s {
            "pdf" => ViewFormat::Pdf,
            "image" => ViewFormat::Image,
            "text" => ViewFormat::Text,
            "markdown" => ViewFormat::Markdown,
            "html" => ViewFormat::Html,
            _ => ViewFormat::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ViewFormat::Pdf => "PDF",
            ViewFormat::Image => "IMAGE",
            ViewFormat::Text => "TEXT",
            ViewFormat::Markdown => "MARKDOWN",
            ViewFormat::Html => "HTML (sanitised)",
            ViewFormat::Other => "FILE",
        }
    }

    fn paged(self) -> bool {
        matches!(self, ViewFormat::Pdf | ViewFormat::Image)
    }
}

/// A file as GRID describes it (`get @view/sha256:<hex>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewDoc {
    pub format: ViewFormat,
    pub media: String,
    pub size: u64,
    pub pages: u32,
    /// Text, Markdown and HTML (as Markdown): the text.
    pub text: Option<String>,
    /// The text is exactly the file, so it may be edited and saved.
    pub editable: bool,
    /// Why pages are not rendered on this box, when they are not.
    pub note: Option<String>,
}

/// A page as RGB pixels (3 bytes each, row by row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Picture {
    fn px(&self, x: u32, y: u32) -> [u8; 3] {
        if x >= self.width || y >= self.height {
            return [0, 0, 0];
        }
        let i = ((y * self.width + x) * 3) as usize;
        match self.rgb.get(i..i + 3) {
            Some(p) => [p[0], p[1], p[2]],
            None => [0, 0, 0],
        }
    }
}

/// Where the viewer gets files and saves edits. Every method is one MCP
/// read or write in PORTAL; the fake backend serves made-up files.
pub trait ViewSource {
    /// What the file is (`get @view/sha256:<hex>`). `blob` is `blob:sha256:<hex>`.
    fn view_open(&mut self, _blob: &str) -> Result<ViewDoc, String> {
        Err("the viewer is not available here".into())
    }
    /// Page `page` (from 1), `width` pixels wide.
    fn view_page(&mut self, _blob: &str, _page: u32, _width: u32) -> Result<Picture, String> {
        Err("pages are not available here".into())
    }
    /// The text of every page (one entry for a file without pages).
    fn view_texts(&mut self, _blob: &str) -> Result<Vec<String>, String> {
        Err("the text is not available here".into())
    }
    /// Save `text` as a new version of the attachment `lk`, which held
    /// `from`: `upload`, then plan/apply `revise`. Returns the new blob and
    /// the new attachment link.
    fn view_save(
        &mut self,
        _lk: &str,
        _from: &str,
        _filename: &str,
        _text: &str,
        _key: &str,
    ) -> Result<(String, String), String> {
        Err("saving is not available here".into())
    }
}

/// One file the viewer can step to (a ticket's attachments).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub blob: String,
    pub filename: String,
    pub lk: String,
}

/// The editor (text and Markdown, phase 1): a small modal vim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    pub lines: Vec<String>,
    pub row: usize,
    /// In characters.
    pub col: usize,
    pub insert: bool,
    pub dirty: bool,
    top: usize,
    /// The text ended with a newline.
    trailing_nl: bool,
    /// `esc` once more discards the unsaved changes.
    discard_armed: bool,
}

impl Editor {
    fn new(text: &str) -> Editor {
        let trailing_nl = text.ends_with('\n');
        let body = text.strip_suffix('\n').unwrap_or(text);
        Editor {
            lines: body.split('\n').map(str::to_owned).collect(),
            row: 0,
            col: 0,
            insert: false,
            dirty: false,
            top: 0,
            trailing_nl,
            discard_armed: false,
        }
    }

    pub fn text(&self) -> String {
        let mut t = self.lines.join("\n");
        if self.trailing_nl {
            t.push('\n');
        }
        t
    }

    fn len(&self, r: usize) -> usize {
        self.lines.get(r).map_or(0, |l| l.chars().count())
    }

    fn byte(&self, r: usize, c: usize) -> usize {
        let l = &self.lines[r];
        l.char_indices().nth(c).map_or(l.len(), |(i, _)| i)
    }

    fn clamp(&mut self) {
        self.row = self.row.min(self.lines.len().saturating_sub(1));
        let max = if self.insert {
            self.len(self.row)
        } else {
            self.len(self.row).saturating_sub(1)
        };
        self.col = self.col.min(max);
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.discard_armed = false;
    }

    fn type_char(&mut self, c: char) {
        let b = self.byte(self.row, self.col);
        self.lines[self.row].insert(b, c);
        self.col += 1;
        self.changed();
    }

    fn newline(&mut self) {
        let b = self.byte(self.row, self.col);
        let rest = self.lines[self.row].split_off(b);
        self.lines.insert(self.row + 1, rest);
        self.row += 1;
        self.col = 0;
        self.changed();
    }

    fn backspace(&mut self) {
        if self.col > 0 {
            let b = self.byte(self.row, self.col - 1);
            self.lines[self.row].remove(b);
            self.col -= 1;
            self.changed();
        } else if self.row > 0 {
            let line = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.len(self.row);
            self.lines[self.row].push_str(&line);
            self.changed();
        }
    }

    fn delete_char(&mut self) {
        if self.col < self.len(self.row) {
            let b = self.byte(self.row, self.col);
            self.lines[self.row].remove(b);
            self.changed();
            self.clamp();
        }
    }

    fn delete_line(&mut self) {
        if self.lines.len() == 1 {
            self.lines[0].clear();
        } else {
            self.lines.remove(self.row);
        }
        self.col = 0;
        self.changed();
        self.clamp();
    }
}

/// The viewer window's state.
#[derive(Clone, Debug)]
pub struct Viewer {
    pub items: Vec<Item>,
    pub at: usize,
    pub doc: Option<ViewDoc>,
    err: Option<String>,
    pub page: u32,
    /// Percent of the window's width: 100 fits the width.
    pub zoom: u32,
    scroll: usize,
    pan: usize,
    /// A PDF shown as its text instead of its pictures.
    pub text_mode: bool,
    pic: Option<(u32, u32, Picture)>,
    /// The (page, width) whose picture failed, and why (not asked again).
    pic_err: Option<(u32, u32, String)>,
    texts: Option<Vec<String>>,
    pub search: String,
    pub searching: bool,
    hits: Vec<(u32, usize)>,
    hit: usize,
    pub edit: Option<Editor>,
    /// The editor's live preview is shown.
    pub preview: bool,
    screen: (u16, u16),
    status: Option<(String, Role)>,
}

/// Zoom steps, in percent of the window's width.
pub const ZOOMS: [u32; 6] = [50, 75, 100, 150, 200, 300];

impl Viewer {
    /// A viewer over `items`, showing `at`. Call [`Viewer::load`] next.
    pub fn new(items: Vec<Item>, at: usize) -> Viewer {
        Viewer {
            at: at.min(items.len().saturating_sub(1)),
            items,
            doc: None,
            err: None,
            page: 1,
            zoom: 100,
            scroll: 0,
            pan: 0,
            text_mode: false,
            pic: None,
            pic_err: None,
            texts: None,
            search: String::new(),
            searching: false,
            hits: Vec::new(),
            hit: 0,
            edit: None,
            preview: true,
            screen: (0, 0),
            status: None,
        }
    }

    fn item(&self) -> Option<&Item> {
        self.items.get(self.at)
    }

    /// Open the current file (`get @view/...`).
    pub fn load(&mut self, src: &mut dyn ViewSource) {
        self.doc = None;
        self.err = None;
        self.page = 1;
        self.scroll = 0;
        self.pan = 0;
        self.pic = None;
        self.pic_err = None;
        self.texts = None;
        self.hits.clear();
        self.edit = None;
        self.text_mode = false;
        let Some(it) = self.item().cloned() else {
            self.err = Some("nothing to show".into());
            return;
        };
        match src.view_open(&it.blob) {
            Ok(d) => {
                // nothing to draw as a picture here: show the text
                self.text_mode = d.format == ViewFormat::Pdf && d.note.is_some();
                self.doc = Some(d);
            }
            Err(e) => self.err = Some(e),
        }
    }

    /// The window's content area: (columns, rows).
    fn area(&self) -> (u16, u16) {
        let (c, r) = terminal_grid(self.screen.0.max(40), self.screen.1.max(8));
        (c.max(8), r.saturating_sub(2).max(1))
    }

    /// The picture width (pixels = cells) the window wants now.
    fn want_width(&self) -> u32 {
        let (c, _) = self.area();
        (u32::from(c) * self.zoom / 100).max(8)
    }

    fn shows_picture(&self) -> bool {
        self.doc
            .as_ref()
            .is_some_and(|d| d.format.paged() && !self.text_mode && self.edit.is_none())
    }

    /// The screen size changed, or something else did: fetch the picture
    /// the window needs now, if it has not got it (one try per page and
    /// width).
    pub fn sync(&mut self, src: &mut dyn ViewSource, cols: u16, rows: u16) {
        self.screen = (cols, rows);
        if !self.shows_picture() {
            return;
        }
        let Some(blob) = self.item().map(|i| i.blob.clone()) else {
            return;
        };
        let want = (self.page, self.want_width());
        if self.pic.as_ref().is_some_and(|p| (p.0, p.1) == want)
            || self.pic_err.as_ref().is_some_and(|e| (e.0, e.1) == want)
        {
            return;
        }
        match src.view_page(&blob, want.0, want.1) {
            Ok(p) => {
                self.pic = Some((want.0, want.1, p));
                self.pic_err = None;
            }
            Err(e) => self.pic_err = Some((want.0, want.1, e)),
        }
    }

    fn say(&mut self, m: impl Into<String>, role: Role) -> LensOutcome {
        self.status = Some((m.into(), role));
        LensOutcome::None
    }

    fn pages(&self) -> u32 {
        self.doc.as_ref().map_or(1, |d| d.pages.max(1))
    }

    /// The text rows of what is shown, laid out for `width`.
    fn text_rows(&self, width: usize) -> Vec<Line> {
        let Some(d) = &self.doc else {
            return Vec::new();
        };
        let (src, md) = match d.format {
            ViewFormat::Pdf => (
                self.texts
                    .as_ref()
                    .and_then(|t| t.get(self.page as usize - 1).cloned())
                    .or_else(|| (self.page == 1).then(|| d.text.clone()).flatten())
                    .unwrap_or_default(),
                false,
            ),
            ViewFormat::Markdown | ViewFormat::Html => (d.text.clone().unwrap_or_default(), true),
            _ => (d.text.clone().unwrap_or_default(), false),
        };
        layout(&src, md, width, &self.search)
    }

    fn content_rows(&self) -> usize {
        let (c, _) = self.area();
        if let Some(e) = &self.edit {
            return e.lines.len();
        }
        if self.shows_picture() {
            return self.pic.as_ref().map_or(0, |(_, _, p)| {
                let scale = p.width as f32 / self.want_width() as f32;
                ((p.height as f32 / scale.max(0.01)) / 2.0).ceil() as usize
            });
        }
        self.text_rows(usize::from(c)).len()
    }

    fn max_scroll(&self) -> usize {
        let (_, r) = self.area();
        self.content_rows().saturating_sub(usize::from(r))
    }

    /// Scroll by `n` rows (negative: up).
    pub fn scroll_by(&mut self, n: isize) {
        self.scroll = self.scroll.saturating_add_signed(n).min(self.max_scroll());
    }

    fn half(&self) -> isize {
        (self.area().1 / 2).max(1) as isize
    }

    /// One of the viewer's actions, by its short name (`down`, `page.next`,
    /// ...). `src` is where files come from and edits go.
    pub fn run(&mut self, name: &str, src: &mut dyn ViewSource) -> LensOutcome {
        self.status = None;
        if self.edit.is_some() {
            return self.run_edit(name, src);
        }
        match name {
            "close" | "quit" => {
                if self.searching {
                    self.searching = false;
                    return LensOutcome::None;
                }
                return LensOutcome::CloseOverlay;
            }
            "down" => self.scroll_by(3),
            "up" => self.scroll_by(-3),
            "half.down" => self.scroll_by(self.half()),
            "half.up" => self.scroll_by(-self.half()),
            "top" => self.scroll = 0,
            "bottom" => self.scroll = self.max_scroll(),
            "left" => self.pan = self.pan.saturating_sub(8),
            "right" => self.pan += 8,
            "page.next" => return self.go_page(self.page + 1),
            "page.prev" => return self.go_page(self.page.saturating_sub(1)),
            "zoom.in" => return self.zoom_step(1),
            "zoom.out" => return self.zoom_step(-1),
            "zoom.fit" => {
                self.zoom = 100;
                self.pan = 0;
            }
            "text" => return self.toggle_text(src),
            "search" => {
                self.searching = true;
                self.search.clear();
            }
            "hit.next" => return self.step_hit(1),
            "hit.prev" => return self.step_hit(-1),
            "file.next" => return self.step_file(1, src),
            "file.prev" => return self.step_file(-1, src),
            "edit" => return self.start_edit(),
            _ => {}
        }
        LensOutcome::None
    }

    fn go_page(&mut self, p: u32) -> LensOutcome {
        let pages = self.pages();
        if p == 0 || p > pages {
            return self.say(
                if p == 0 { "first page" } else { "last page" },
                Role::TextDim,
            );
        }
        self.page = p;
        self.scroll = 0;
        LensOutcome::None
    }

    fn zoom_step(&mut self, d: i32) -> LensOutcome {
        if !self.shows_picture() {
            return self.say("zoom works on pictures (PDF pages, images)", Role::TextDim);
        }
        let i = ZOOMS.iter().position(|z| *z >= self.zoom).unwrap_or(2) as i32;
        let n = (i + d).clamp(0, ZOOMS.len() as i32 - 1) as usize;
        self.zoom = ZOOMS[n];
        self.scroll = 0;
        if self.zoom <= 100 {
            self.pan = 0;
        }
        self.say(format!("zoom {}%", self.zoom), Role::TextDim)
    }

    fn ensure_texts(&mut self, src: &mut dyn ViewSource) -> Result<(), String> {
        if self.texts.is_some() {
            return Ok(());
        }
        let Some(d) = &self.doc else {
            return Err("nothing open".into());
        };
        if d.format != ViewFormat::Pdf {
            self.texts = Some(vec![d.text.clone().unwrap_or_default()]);
            return Ok(());
        }
        let blob = self.item().map(|i| i.blob.clone()).unwrap_or_default();
        self.texts = Some(src.view_texts(&blob)?);
        Ok(())
    }

    fn toggle_text(&mut self, src: &mut dyn ViewSource) -> LensOutcome {
        if self.doc.as_ref().map(|d| d.format) != Some(ViewFormat::Pdf) {
            return self.say("only a PDF has a picture and a text view", Role::TextDim);
        }
        if !self.text_mode
            && let Err(e) = self.ensure_texts(src)
        {
            return self.say(format!("no text: {e}"), Role::Danger);
        }
        self.text_mode = !self.text_mode;
        self.scroll = 0;
        LensOutcome::None
    }

    /// Commit the typed search: find every hit (every page of a PDF).
    fn commit_search(&mut self, src: &mut dyn ViewSource) -> LensOutcome {
        self.searching = false;
        self.hits.clear();
        self.hit = 0;
        let q = self.search.to_lowercase();
        if q.is_empty() {
            return LensOutcome::None;
        }
        if let Err(e) = self.ensure_texts(src) {
            return self.say(format!("cannot search: {e}"), Role::Danger);
        }
        let md = matches!(
            self.doc.as_ref().map(|d| d.format),
            Some(ViewFormat::Markdown | ViewFormat::Html)
        );
        let width = usize::from(self.area().0);
        for (i, t) in self.texts.iter().flatten().enumerate() {
            for (n, row) in layout(t, md, width, "").iter().enumerate() {
                let s: String = row.iter().map(|s| s.text.as_str()).collect();
                if s.to_lowercase().contains(&q) {
                    self.hits.push((i as u32 + 1, n));
                }
            }
        }
        if self.hits.is_empty() {
            return self.say(
                format!("no match for \u{201c}{}\u{201d}", self.search),
                Role::Warn,
            );
        }
        // a PDF's hits are shown in its text
        if self.doc.as_ref().map(|d| d.format) == Some(ViewFormat::Pdf) {
            self.text_mode = true;
        }
        self.show_hit()
    }

    fn show_hit(&mut self) -> LensOutcome {
        let Some(&(page, row)) = self.hits.get(self.hit) else {
            return LensOutcome::None;
        };
        self.page = page;
        self.scroll = row.saturating_sub(2).min(self.max_scroll());
        let n = self.hits.len();
        self.say(
            format!("match {} of {n} · page {page} · n / N", self.hit + 1),
            Role::Accent,
        )
    }

    fn step_hit(&mut self, d: isize) -> LensOutcome {
        if self.hits.is_empty() {
            return self.say("no search yet: / to search", Role::TextDim);
        }
        let n = self.hits.len() as isize;
        self.hit = ((self.hit as isize + d).rem_euclid(n)) as usize;
        self.show_hit()
    }

    fn step_file(&mut self, d: isize, src: &mut dyn ViewSource) -> LensOutcome {
        let n = self.items.len();
        if n < 2 {
            return self.say("this is the only file", Role::TextDim);
        }
        self.at = ((self.at as isize + d).rem_euclid(n as isize)) as usize;
        self.load(src);
        LensOutcome::None
    }

    fn start_edit(&mut self) -> LensOutcome {
        let Some(d) = &self.doc else {
            return LensOutcome::None;
        };
        if !matches!(d.format, ViewFormat::Text | ViewFormat::Markdown) {
            return self.say(
                "phase 1 edits text and Markdown; PDF marks and Office edits come later",
                Role::TextDim,
            );
        }
        if !d.editable {
            return self.say(
                "not editable here: hidden characters, or over 1 MiB",
                Role::Warn,
            );
        }
        if self.item().is_none_or(|i| i.lk.is_empty()) {
            return self.say("only an attached file can be saved", Role::Warn);
        }
        self.edit = Some(Editor::new(d.text.as_deref().unwrap_or("")));
        self.say("editing · i insert · ctrl-s save · esc leave", Role::Accent)
    }

    fn run_edit(&mut self, name: &str, src: &mut dyn ViewSource) -> LensOutcome {
        let rows = usize::from(self.area().1);
        let Some(e) = self.edit.as_mut() else {
            return LensOutcome::None;
        };
        match name {
            "close" => {
                if e.insert {
                    e.insert = false;
                    e.clamp();
                } else if e.dirty && !e.discard_armed {
                    e.discard_armed = true;
                    return self.say(
                        "unsaved changes: ctrl-s saves, esc again discards them",
                        Role::Warn,
                    );
                } else {
                    let dropped = e.dirty;
                    self.edit = None;
                    if dropped {
                        return self.say("edit discarded", Role::Warn);
                    }
                }
                return LensOutcome::None;
            }
            "quit" => {}
            "down" => e.row += 1,
            "up" => e.row = e.row.saturating_sub(1),
            "left" => e.col = e.col.saturating_sub(1),
            "right" => e.col += 1,
            "half.down" => e.row += rows / 2,
            "half.up" => e.row = e.row.saturating_sub(rows / 2),
            "top" => e.row = 0,
            "bottom" => e.row = e.lines.len().saturating_sub(1),
            "insert" => e.insert = true,
            "append" => {
                e.insert = true;
                e.col += 1;
            }
            "open.below" => {
                e.lines.insert(e.row + 1, String::new());
                e.row += 1;
                e.col = 0;
                e.insert = true;
                e.changed();
            }
            "delete.char" => e.delete_char(),
            "delete.line" => e.delete_line(),
            "preview" => self.preview = !self.preview,
            "save" => return self.save(src),
            _ => {
                return self.say("editing: esc leaves the editor first", Role::TextDim);
            }
        }
        if let Some(e) = self.edit.as_mut() {
            e.clamp();
            if e.row < e.top {
                e.top = e.row;
            } else if e.row >= e.top + rows {
                e.top = e.row + 1 - rows;
            }
        }
        LensOutcome::None
    }

    fn save(&mut self, src: &mut dyn ViewSource) -> LensOutcome {
        let (Some(e), Some(it)) = (self.edit.as_ref(), self.item().cloned()) else {
            return LensOutcome::None;
        };
        if !e.dirty {
            return self.say("nothing changed", Role::TextDim);
        }
        let text = e.text();
        let key = format!(
            "k-vsave-{}-{:016x}",
            it.blob
                .trim_start_matches("blob:sha256:")
                .chars()
                .take(12)
                .collect::<String>(),
            fnv(text.as_bytes())
        );
        match src.view_save(&it.lk, &it.blob, &it.filename, &text, &key) {
            Ok((blob, lk)) => {
                if let Some(i) = self.items.get_mut(self.at) {
                    i.blob = blob;
                    i.lk = lk;
                }
                let preview = self.preview;
                self.load(src);
                self.preview = preview;
                self.say(
                    "saved as a new version · the old one stays in the ticket's history",
                    Role::Accent,
                )
            }
            Err(m) => {
                if let Some(e) = self.edit.as_mut() {
                    e.discard_armed = false;
                }
                self.say(format!("not saved: {m}"), Role::Danger)
            }
        }
    }

    /// Whether typed keys go to the viewer (search line, insert mode).
    pub fn wants_text(&self) -> bool {
        self.searching || self.edit.as_ref().is_some_and(|e| e.insert)
    }

    /// A typed key. `None`: not taken (the keymap gets it).
    pub fn text_key(&mut self, key: KeyPress, src: &mut dyn ViewSource) -> Option<LensOutcome> {
        if !key.mods.is_empty() {
            return None;
        }
        if self.searching {
            match key.key {
                Key::Char(c) => self.search.push(c),
                Key::Backspace => {
                    self.search.pop();
                }
                Key::Enter => return Some(self.commit_search(src)),
                _ => return None,
            }
            return Some(LensOutcome::None);
        }
        let e = self.edit.as_mut().filter(|e| e.insert)?;
        match key.key {
            Key::Char(c) => e.type_char(c),
            Key::Enter => e.newline(),
            Key::Backspace => e.backspace(),
            Key::Tab => {
                for _ in 0..4 {
                    e.type_char(' ');
                }
            }
            Key::Left => e.col = e.col.saturating_sub(1),
            Key::Right => e.col += 1,
            Key::Up => e.row = e.row.saturating_sub(1),
            Key::Down => e.row += 1,
            _ => return None,
        }
        e.clamp();
        let rows = usize::from(self.area().1);
        if let Some(e) = self.edit.as_mut() {
            if e.row < e.top {
                e.top = e.row;
            } else if e.row >= e.top + rows {
                e.top = e.row + 1 - rows;
            }
        }
        Some(LensOutcome::None)
    }

    /// What the window shows now.
    pub fn vm(&self) -> ViewerVm {
        let (cols, rows) = self.area();
        let (w, h) = (usize::from(cols), usize::from(rows));
        let it = self.item();
        let name = it.map_or("", |i| i.filename.as_str());
        let mut vm = ViewerVm {
            title: format!("VIEWER · {name}"),
            top: Vec::new(),
            right: String::new(),
            lines: Vec::new(),
            side: None,
            picture: None,
            cursor: None,
            status: self.status.as_ref().map(|(m, r)| Span::new(m.clone(), *r)),
            footer: String::new(),
        };
        if self.items.len() > 1 {
            vm.title = format!("VIEWER · {name} · {}/{}", self.at + 1, self.items.len());
        }
        let Some(d) = &self.doc else {
            vm.lines = vec![vec![Span::new(
                self.err.clone().unwrap_or_else(|| "opening…".into()),
                Role::Danger,
            )]];
            vm.footer = "H / L another file · esc close".into();
            return vm;
        };
        vm.top = if self.searching {
            vec![
                Span::new("search › ", Role::Accent),
                Span::new(self.search.clone(), Role::Text),
                Span::new("▏", Role::Accent),
            ]
        } else if !self.search.is_empty() && !self.hits.is_empty() {
            vec![
                Span::new("search › ", Role::TextDim),
                Span::new(self.search.clone(), Role::Text),
                Span::new(format!("   {} matches", self.hits.len()), Role::TextMuted),
            ]
        } else {
            vec![
                Span::bold(d.format.label(), Role::Accent),
                Span::new(
                    format!("  {} · {}", d.media, size_text(d.size)),
                    Role::TextMuted,
                ),
            ]
        };
        let mut right = Vec::new();
        if d.format.paged() {
            right.push(format!("page {}/{}", self.page, self.pages()));
            if self.shows_picture() {
                right.push(format!("{}%", self.zoom));
            } else if d.format == ViewFormat::Pdf {
                right.push("text".into());
            }
        }
        if let Some(e) = &self.edit {
            right.push(
                if e.insert {
                    "-- INSERT --"
                } else {
                    "-- EDIT --"
                }
                .into(),
            );
            if e.dirty {
                right.push("modified".into());
            }
        }
        vm.right = right.join(" · ");

        if let Some(e) = &self.edit {
            let split = d.format == ViewFormat::Markdown && self.preview && w >= 60;
            let ew = if split { w / 2 - 1 } else { w };
            vm.lines = e
                .lines
                .iter()
                .skip(e.top)
                .take(h)
                .map(|l| vec![Span::new(clip_chars(l, ew), Role::Text)])
                .collect();
            let cx = e.col.min(ew.saturating_sub(1));
            vm.cursor = Some((cx as u16, (e.row - e.top) as u16));
            if split {
                vm.side = Some(
                    layout(&e.text(), true, w - ew - 2, "")
                        .into_iter()
                        .take(h)
                        .collect(),
                );
            }
            vm.footer = if e.insert {
                "type · enter new line · esc normal mode".into()
            } else {
                "h j k l move · i a o insert · x d d delete · p preview · ctrl-s save · esc leave"
                    .into()
            };
            return vm;
        }

        if self.shows_picture() {
            match (&self.pic, &self.pic_err) {
                (Some((p, wd, pic)), _) if *p == self.page && *wd == self.want_width() => {
                    vm.picture = Some(cells(
                        pic,
                        self.want_width(),
                        self.scroll,
                        self.pan,
                        cols,
                        rows,
                    ));
                }
                (_, Some((_, _, m))) => {
                    vm.lines = vec![
                        vec![Span::new("this page cannot be drawn here", Role::Warn)],
                        vec![Span::new(m.clone(), Role::TextDim)],
                        vec![],
                        vec![Span::new(
                            if d.format == ViewFormat::Pdf {
                                "t shows the page's text instead"
                            } else {
                                ""
                            },
                            Role::TextDim,
                        )],
                    ];
                }
                _ => vm.lines = vec![vec![Span::new("rendering…", Role::TextDim)]],
            }
            vm.footer = format!(
                "j k scroll · J K page · + - 0 zoom{} · / search · {}esc close",
                if d.format == ViewFormat::Pdf {
                    " · t text"
                } else {
                    ""
                },
                if self.items.len() > 1 {
                    "H L file · "
                } else {
                    ""
                }
            );
            return vm;
        }

        let rows_all = self.text_rows(w);
        if let Some(note) = d.note.as_ref().filter(|_| d.format == ViewFormat::Pdf) {
            vm.status
                .get_or_insert_with(|| Span::new(format!("text only: {note}"), Role::Warn));
        }
        if rows_all.is_empty() {
            vm.lines = vec![vec![Span::new(
                match d.format {
                    ViewFormat::Other => "nothing to show for this kind of file (yet)",
                    _ => "(empty)",
                },
                Role::TextDim,
            )]];
        } else {
            let s = self.scroll.min(rows_all.len().saturating_sub(1));
            vm.lines = rows_all.into_iter().skip(s).take(h).collect();
        }
        let mut keys = vec!["j k scroll"];
        if d.format.paged() {
            keys.push("J K page");
        }
        if d.format == ViewFormat::Pdf {
            keys.push("t picture");
        }
        keys.push("/ search");
        if d.editable && matches!(d.format, ViewFormat::Text | ViewFormat::Markdown) {
            keys.push("e edit");
        }
        if self.items.len() > 1 {
            keys.push("H L file");
        }
        keys.push("esc close");
        vm.footer = keys.join(" · ");
        vm
    }
}

/// FNV-1a, for idempotency keys (not security).
fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| {
        (h ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn size_text(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MiB", n as f64 / 1048576.0)
    } else if n >= 1024 {
        format!("{:.1} KiB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

fn clip_chars(s: &str, w: usize) -> String {
    s.chars().take(w).collect()
}

/// A picture sampled to `target` cells wide, then cut to the window: rows
/// from `scroll`, columns from `pan`.
fn cells(p: &Picture, target: u32, scroll: usize, pan: usize, cols: u16, rows: u16) -> CellPicture {
    let scale = p.width as f32 / target.max(1) as f32;
    let full_rows = ((p.height as f32 / scale.max(0.01)) / 2.0).ceil() as usize;
    let w = (target as usize).saturating_sub(pan).min(usize::from(cols));
    let h = full_rows.saturating_sub(scroll).min(usize::from(rows));
    let mut out = Vec::with_capacity(w * h);
    for r in 0..h {
        for c in 0..w {
            let x = ((c + pan) as f32 * scale) as u32;
            let y0 = (((r + scroll) * 2) as f32 * scale) as u32;
            let y1 = (((r + scroll) * 2 + 1) as f32 * scale) as u32;
            out.push((p.px(x, y0), p.px(x, y1)));
        }
    }
    CellPicture {
        cols: w as u16,
        rows: h as u16,
        cells: out,
    }
}

/// Wrap `src` to `width` columns; with `md`, style it as Markdown. Search
/// hits of `find` are marked.
pub fn layout(src: &str, md: bool, width: usize, find: &str) -> Vec<Line> {
    let width = width.max(8);
    let mut out = Vec::new();
    let mut code = false;
    for raw in src.split('\n') {
        let raw = raw.trim_end_matches('\r');
        let (text, role, bold) = if !md {
            (raw.replace('\t', "    "), Role::Text, false)
        } else if raw.trim_start().starts_with("```") {
            code = !code;
            (String::new(), Role::Line, false)
        } else if code {
            (
                format!("  {}", raw.replace('\t', "    ")),
                Role::TextSoft,
                false,
            )
        } else if let Some(h) = heading(raw) {
            (h.to_owned(), Role::Accent, true)
        } else if let Some(b) = raw
            .trim_start()
            .strip_prefix("- ")
            .or_else(|| raw.trim_start().strip_prefix("* "))
            .or_else(|| raw.trim_start().strip_prefix("+ "))
        {
            let indent = raw.len() - raw.trim_start().len();
            (
                format!("{}• {}", " ".repeat(indent), inline(b)),
                Role::Text,
                false,
            )
        } else if let Some(q) = raw.strip_prefix("> ") {
            (format!("│ {}", inline(q)), Role::TextDim, false)
        } else if raw.trim() == "---" {
            ("─".repeat(width.min(40)), Role::Line, false)
        } else {
            (inline(raw), Role::Text, false)
        };
        if md && text.is_empty() && raw.trim_start().starts_with("```") {
            continue;
        }
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() {
            out.push(Vec::new());
            continue;
        }
        for chunk in chars.chunks(width) {
            let s: String = chunk.iter().collect();
            out.push(mark(&s, role, bold, find));
        }
    }
    while out.last().is_some_and(Vec::is_empty) {
        out.pop();
    }
    out
}

fn heading(l: &str) -> Option<&str> {
    let n = l.chars().take_while(|c| *c == '#').count();
    (1..=6)
        .contains(&n)
        .then(|| l[n..].strip_prefix(' '))
        .flatten()
}

/// Markdown's inline marks dropped (`**`, `` ` ``); a link shows its text
/// and target.
fn inline(s: &str) -> String {
    s.replace("**", "").replace('`', "")
}

/// One row as spans, with each case-blind hit of `find` marked.
fn mark(s: &str, role: Role, bold: bool, find: &str) -> Line {
    let span = |t: &str, r: Role, b: bool| Span {
        text: t.to_owned(),
        role: r,
        bold: b,
    };
    if find.is_empty() {
        return vec![span(s, role, bold)];
    }
    let lower = s.to_lowercase();
    let q = find.to_lowercase();
    // byte positions in `lower` only match `s` when lowercasing kept lengths
    if lower.len() != s.len() {
        return vec![span(s, role, bold)];
    }
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find(&q) {
        let (a, b) = (at + i, at + i + q.len());
        if !s.is_char_boundary(a) || !s.is_char_boundary(b) {
            break;
        }
        if a > at {
            out.push(span(&s[at..a], role, bold));
        }
        out.push(span(&s[a..b], Role::Warn, true));
        at = b;
    }
    if at < s.len() {
        out.push(span(&s[at..], role, bold));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_is_styled_and_wrapped() {
        let rows = layout(
            "# Pump\n\n- one\n```\ncode\n```\nlong line here",
            true,
            8,
            "",
        );
        let text: Vec<String> = rows
            .iter()
            .map(|r| r.iter().map(|s| s.text.as_str()).collect())
            .collect();
        assert_eq!(text, ["Pump", "", "• one", "  code", "long lin", "e here"]);
        assert_eq!(rows[0][0].role, Role::Accent);
    }

    #[test]
    fn hits_are_marked_case_blind() {
        let r = mark("Check the Valve", Role::Text, false, "valve");
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].text, "Valve");
        assert_eq!(r[1].role, Role::Warn);
    }

    #[test]
    fn the_editor_types_splits_joins_and_keeps_the_last_newline() {
        let mut e = Editor::new("ab\ncd\n");
        e.insert = true;
        e.col = 1;
        e.type_char('x');
        e.newline();
        assert_eq!(e.text(), "ax\nb\ncd\n");
        e.backspace();
        assert_eq!(e.text(), "axb\ncd\n");
        e.row = 1;
        e.delete_line();
        assert_eq!(e.text(), "axb\n");
        assert!(e.dirty);
    }

    #[test]
    fn a_picture_becomes_half_block_cells() {
        // 4 x 4: the top half red, the bottom half blue
        let mut rgb = Vec::new();
        for y in 0..4 {
            for _ in 0..4 {
                rgb.extend_from_slice(if y < 2 { &[255, 0, 0] } else { &[0, 0, 255] });
            }
        }
        let p = Picture {
            width: 4,
            height: 4,
            rgb,
        };
        let c = cells(&p, 4, 0, 0, 10, 10);
        assert_eq!((c.cols, c.rows), (4, 2));
        assert_eq!(c.cells[0], ([255, 0, 0], [255, 0, 0]));
        assert_eq!(c.cells[4], ([0, 0, 255], [0, 0, 255]));
        // cut to the window
        let c = cells(&p, 4, 1, 2, 10, 10);
        assert_eq!((c.cols, c.rows), (2, 1));
    }
}
