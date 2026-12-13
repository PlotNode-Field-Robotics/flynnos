//! `flynnos gem`: the GEM manual read in a terminal, like old man pages (FT-710).
//!
//! One source: the pages built into this program (`flynnos-gem-pages`, read
//! through `flynnos_mcp::gem_pages` like the Portal and the agents do), and the
//! same search (`flynnos_mcp::gem_search`). It needs no network, no service and
//! no `flynnos.toml`, so it works when a manual is needed most.
//!
//! * `gem`                      the front page
//! * `gem NAME [PART]`          a page, opened at a part of it
//! * `gem find WORDS`           search every page
//! * `gem list [SECTION]`       the pages of a section
//!
//! The short name `gem` is the same program started under that name
//! ([`invoked_as_gem`]).

use crate::gem_notes::{self, Fetch, NoNotes, Note, NotesSource, PageNotes};
use crate::gem_render::{
    self as render, Anchor, INDENT, Line, SECTIONS, Style, clean, inline, section_of_kind, wrap,
};
use flynnos_mcp::gem_pages::{self, Page};
use flynnos_mcp::gem_search;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// How wide a page is, at most.
pub const MAX_WIDTH: usize = 80;
/// How narrow, at least (below this a terminal is not asked to do more).
pub const MIN_WIDTH: usize = 24;

/// The usage text.
pub fn usage(prog: &str) -> String {
    let rows = [
        ("", "the front page"),
        (" NAME [PART]", "read a page, opened at a part of it"),
        (" find WORDS", "search every page"),
        (" list [SECTION]", "list the pages of one section"),
    ];
    let w = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
    let mut out = format!("{prog}: read the FlynnOS manual (GEM) in the terminal\n\n");
    for (cmd, what) in rows {
        out.push_str(&format!("  {prog}{cmd:<w$}   {what}\n"));
    }
    out.push_str(&format!(
        "\nThe sections are {}.\n",
        SECTIONS.iter().map(|s| s.0).collect::<Vec<_>>().join(", ")
    ));
    out.push_str(
        "On ARCADE the short name gem does the same as flynnos gem.\n\
The pages are the ones built into this program. They work without the network,\n\
the service or flynnos.toml. On a terminal the page is shown with less (q\n\
quits, / searches); piped or saved it is plain text.\n",
    );
    out
}

/// Whether the program was started under the name `gem` (a link to `flynnos`).
pub fn invoked_as_gem(argv0: Option<&std::ffi::OsStr>) -> bool {
    argv0
        .map(Path::new)
        .and_then(Path::file_name)
        .is_some_and(|n| n == "gem")
}

// ------------------------------------------------------------- the terminal

/// What the terminal allows.
#[derive(Debug, Clone)]
pub struct Term {
    /// Columns to draw in: at most [`MAX_WIDTH`].
    pub width: usize,
    /// Colour is on (a terminal, no `NO_COLOR`, not `TERM=dumb`).
    pub colour: bool,
    /// A pager may be started (a terminal, not `TERM=dumb`).
    pub pager: bool,
    /// How the command is typed: `gem` or `flynnos gem`.
    pub prog: String,
}

impl Term {
    /// Plain text of one width: what a pipe gets.
    pub fn plain(width: usize, prog: &str) -> Term {
        Term {
            width: width.clamp(MIN_WIDTH, MAX_WIDTH),
            colour: false,
            pager: false,
            prog: prog.to_string(),
        }
    }

    /// This process: its standard output, its environment.
    pub fn detect() -> Term {
        let tty = std::io::stdout().is_terminal();
        let argv0 = std::env::args_os().next();
        let prog = if invoked_as_gem(argv0.as_deref()) {
            "gem"
        } else {
            "flynnos gem"
        };
        let size = if tty { tty_width() } else { None };
        Term::from_env(&|k| std::env::var(k).ok(), tty, size, prog)
    }

    /// The rules, with the environment passed in so they can be tested.
    pub fn from_env(
        get: &dyn Fn(&str) -> Option<String>,
        stdout_is_tty: bool,
        tty_width: Option<usize>,
        prog: &str,
    ) -> Term {
        let dumb = get("TERM").is_none_or(|t| t.is_empty() || t == "dumb");
        let columns = get("COLUMNS")
            .and_then(|c| c.trim().parse::<usize>().ok())
            .filter(|c| *c > 0);
        let width = if stdout_is_tty {
            tty_width.or(columns)
        } else {
            columns
        }
        .unwrap_or(MAX_WIDTH);
        Term {
            width: width.clamp(MIN_WIDTH, MAX_WIDTH),
            colour: stdout_is_tty && !dumb && get("NO_COLOR").is_none_or(|v| v.is_empty()),
            pager: stdout_is_tty && !dumb,
            prog: prog.to_string(),
        }
    }
}

/// The columns of the terminal, asked from `stty` (no unsafe code here, so no
/// ioctl). `stty` is run by its fixed path with the terminal as its input.
fn tty_width() -> Option<usize> {
    let tty = std::fs::File::open("/dev/tty").ok()?;
    for exe in ["/bin/stty", "/usr/bin/stty"] {
        if !Path::new(exe).is_file() {
            continue;
        }
        let out = std::process::Command::new(exe)
            .arg("size")
            .stdin(tty.try_clone().ok()?)
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        // "rows columns"
        if let Some(cols) = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()) {
            return Some(cols).filter(|c: &usize| *c > 0);
        }
    }
    None
}

// -------------------------------------------------------------- the document

/// Something to show: lines, and the line to open a pager at.
#[derive(Debug)]
pub struct Doc {
    pub lines: Vec<Line>,
    /// The line to start reading at (from 0).
    pub start: usize,
    /// What the pager's last line calls it.
    pub name: String,
    /// One short line for the reader when a name or part matched only loosely
    /// (said on stderr, so the text itself is unchanged).
    pub note: Option<String>,
}

const RESET: &str = "\x1b[0m";

fn paint(style: Style) -> &'static str {
    match style {
        Style::Plain => "",
        Style::Head | Style::Sub | Style::Label => "\x1b[1m",
        Style::Code => "\x1b[36m",
        Style::Bar => "\x1b[2m",
        Style::Art => "\x1b[36m",
        Style::Letters => "\x1b[1;35m",
    }
}

impl Doc {
    /// The text. With `colour` the styles are drawn with escape codes, and
    /// nothing else changes.
    pub fn text(&self, colour: bool) -> String {
        let mut out = String::new();
        for l in &self.lines {
            for (style, t) in &l.spans {
                let code = paint(*style);
                if colour && !code.is_empty() && !t.trim().is_empty() {
                    out.push_str(code);
                    out.push_str(t);
                    out.push_str(RESET);
                } else {
                    out.push_str(t);
                }
            }
            out.push('\n');
        }
        out
    }
}

/// Why a command did not show anything.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    /// 1: asked for something that is not there. 2: the command line is wrong.
    pub code: u8,
    pub msg: String,
}

fn fail<T>(code: u8, msg: impl Into<String>) -> Result<T, Failure> {
    Err(Failure {
        code,
        msg: msg.into(),
    })
}

/// A fingerprint of the manual in this build: the first eight hex digits of the
/// SHA-256 of every page's name and text.
pub fn manual_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        let mut all = Vec::new();
        for p in gem_pages::all() {
            all.extend_from_slice(p.kind.as_bytes());
            all.push(0);
            all.extend_from_slice(p.slug.as_bytes());
            all.push(0);
            all.extend_from_slice(p.body.as_bytes());
            all.push(0);
        }
        disc_sha256::sha256(&all)[..4]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    })
}

fn version_line() -> String {
    format!("version {} ({})", env!("CARGO_PKG_VERSION"), manual_id())
}

/// A slim line: `left`, `mid` centred, `right`. What does not fit is left out
/// (the middle first), never cut mid-line unless the name alone is too wide.
fn bar(left: &str, mid: &str, right: &str, width: usize) -> Line {
    let (l, m, r) = (
        left.chars().count(),
        mid.chars().count(),
        right.chars().count(),
    );
    let text = if l + m + r + 4 <= width {
        let gap = width - l - m - r;
        let a = gap / 2;
        format!("{left}{}{mid}{}{right}", " ".repeat(a), " ".repeat(gap - a))
    } else if l + r + 2 <= width {
        format!("{left}{}{right}", " ".repeat(width - l - r))
    } else if l <= width {
        left.to_string()
    } else {
        let mut s: String = left.chars().take(width.saturating_sub(1)).collect();
        s.push('…');
        s
    };
    Line::new(Style::Bar, text)
}

fn trim_blank(lines: &mut Vec<Line>) {
    while lines.last().is_some_and(|l| l.text().trim().is_empty()) {
        lines.pop();
    }
    while lines.first().is_some_and(|l| l.text().trim().is_empty()) {
        lines.remove(0);
    }
}

/// The line when the service was there and did not answer in time.
const NOTES_DOWN: &str = "Your notes could not be read (FlynnOS did not answer)";

/// One piece of Flynn's text, wrapped under the manual's indent. Every word
/// goes through [`clean`] first.
fn notes_text(text: &str, pad: &str, width: usize, out: &mut Vec<Line>) {
    for para in clean(text).split('\n') {
        for l in wrap(para, pad, pad, width) {
            out.push(Line::new(Style::Plain, l));
        }
    }
}

fn quoted(words: &str) -> String {
    let w: String = clean(words)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut short: String = w.chars().take(120).collect();
    if w.chars().count() > 120 {
        short.push('…');
    }
    format!("\"{short}\"")
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// The end of a page: his notes (the approved form: `On "words":` and then
/// the note), highlights without a note listed briefly, or one quiet line when
/// the service did not answer. Nothing when there is nothing to say.
fn notes_lines(got: Fetch<PageNotes>, width: usize) -> Vec<Line> {
    let pad = " ".repeat(INDENT);
    let n = match got {
        Fetch::Got(n) => n,
        Fetch::Quiet => return Vec::new(),
        Fetch::Down => return vec![Line::new(Style::Plain, NOTES_DOWN)],
    };
    if n.notes.is_empty() && !n.favourite && n.left_out == 0 {
        return Vec::new();
    }
    let mut lines = vec![Line::new(Style::Head, "YOUR NOTES")];
    let mut first = true;
    let mut gap = |lines: &mut Vec<Line>| {
        if !std::mem::take(&mut first) {
            lines.push(Line::blank());
        }
    };
    if n.favourite {
        gap(&mut lines);
        notes_text(
            "You marked this page as a favourite.",
            &pad,
            width,
            &mut lines,
        );
    }
    let (with_note, plain): (Vec<&Note>, Vec<&Note>) =
        n.notes.iter().partition(|m| !m.note.trim().is_empty());
    for m in with_note {
        gap(&mut lines);
        let missing = if m.place.trim().is_empty() {
            String::new()
        } else {
            format!(" ({})", clean(&m.place))
        };
        let head = if m.words.trim().is_empty() {
            "On the whole page:".to_string()
        } else {
            format!("On {}{missing}:", quoted(&m.words))
        };
        notes_text(&head, &pad, width, &mut lines);
        notes_text(&m.note, &pad, width, &mut lines);
    }
    if !plain.is_empty() {
        gap(&mut lines);
        for m in plain {
            let missing = if m.place.trim().is_empty() {
                String::new()
            } else {
                format!(" ({})", clean(&m.place))
            };
            let how = capital(&clean(&m.how));
            notes_text(
                &format!("{how}: {}{missing}", quoted(&m.words)),
                &pad,
                width,
                &mut lines,
            );
        }
    }
    if n.left_out > 0 {
        gap(&mut lines);
        notes_text(
            &format!("{} more not shown here (too many to list).", n.left_out),
            &pad,
            width,
            &mut lines,
        );
    }
    lines
}

// ---------------------------------------------------------------- the pages

fn top_level() -> impl Iterator<Item = &'static Page> {
    gem_pages::all().iter().filter(|p| p.part_of.is_none())
}

fn section_name(kind: &str) -> &'static str {
    section_of_kind(kind).unwrap_or("manual")
}

fn norm(s: &str) -> String {
    s.trim().to_lowercase().replace(' ', "_")
}

fn compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The pages and sections a name can mean, best kind of match first.
pub fn lookup(name: &str) -> Vec<&'static Page> {
    let all = gem_pages::all();
    // the agents' address of a page (`@gem/kind/slug`) is a name too
    let name = name.strip_prefix("@gem/").unwrap_or(name);
    let pick =
        |f: &dyn Fn(&Page) -> bool| -> Vec<&'static Page> { all.iter().filter(|p| f(p)).collect() };
    let n = norm(name);
    if n.is_empty() {
        return Vec::new();
    }
    // the name Portal and agents use: `kind/slug`
    if let Some((kind, rest)) = n.split_once('/') {
        let hit = pick(&|p| p.kind == kind && (norm(&p.slug) == rest || norm(&p.id) == rest));
        if !hit.is_empty() {
            return hit;
        }
    }
    let n_at = n.trim_start_matches('@');
    let c = compact(name);
    let by_name = |p: &Page| {
        norm(&p.slug) == n || norm(&p.id) == n || norm(p.id.trim_start_matches('@')) == n_at
    };
    let by_letters = |p: &Page| !c.is_empty() && (compact(&p.slug) == c || compact(&p.id) == c);
    let by_end = |p: &Page| norm(&p.slug).ends_with(&format!(".{n}"));
    [pick(&by_name), pick(&by_letters), pick(&by_end)]
        .into_iter()
        .find(|hit| !hit.is_empty())
        .map(one_per_page)
        .unwrap_or_default()
}

/// Whether `name` is the page's own name (or `kind/name`), not a looser match.
fn named_exactly(p: &Page, name: &str) -> bool {
    let name = name.strip_prefix("@gem/").unwrap_or(name);
    let n = norm(name);
    let own = |x: &str| norm(x) == n;
    own(&p.slug)
        || own(&p.id)
        || norm(p.id.trim_start_matches('@')) == n.trim_start_matches('@')
        || own(&format!("{}/{}", p.kind, p.slug))
        || own(&format!("{}/{}", p.kind, p.id))
}

/// A page and a section of that same page are one answer: the page. Sections
/// of one page are one answer too, when they are all that was found.
fn one_per_page(hit: Vec<&'static Page>) -> Vec<&'static Page> {
    let mut out: Vec<&'static Page> = Vec::new();
    for p in &hit {
        let home = home_of(p);
        let page_named = hit.iter().any(|x| std::ptr::eq(*x, home));
        let chosen = if page_named { home } else { p };
        if !out.iter().any(|o| std::ptr::eq(*o, chosen)) {
            out.push(chosen);
        }
    }
    out
}

/// The front matter's summary, without the quotes some pages put round it.
fn summary_of(p: &Page) -> String {
    let s = clean(&p.summary);
    let s = s.trim();
    for q in ['"', '\''] {
        if let Some(inner) = s.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return inner.to_string();
        }
    }
    s.to_string()
}

/// The name to type for a page: its own name when that finds only it.
fn typed_name(p: &Page) -> String {
    let only = |n: &str| {
        let l = lookup(n);
        l.len() == 1 && l[0].kind == p.kind && l[0].slug == p.slug
    };
    if only(&p.id) {
        p.id.clone()
    } else {
        format!("{}/{}", p.kind, p.slug)
    }
}

/// The page a thing belongs to: itself, or the page it is a section of.
fn home_of(p: &'static Page) -> &'static Page {
    match &p.part_of {
        None => p,
        Some(h) => gem_pages::all()
            .iter()
            .find(|x| x.part_of.is_none() && format!("{}/{}", x.kind, x.slug) == *h)
            .unwrap_or(p),
    }
}

fn norm_title(s: &str) -> String {
    s.to_lowercase()
        .replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Which heading `part` means: the anchors that match, from the best kind of
/// match (the whole title, the end of it, its start, any part of it).
fn parts_matching<'a>(anchors: &'a [Anchor], part: &str) -> Vec<&'a Anchor> {
    let want = norm_title(part);
    if want.is_empty() {
        return Vec::new();
    }
    let kinds: [&dyn Fn(&str) -> bool; 4] = [
        &|t| t == want,
        &|t| t.ends_with(&format!(" {want}")),
        &|t| t.starts_with(&want),
        &|t| t.contains(&want),
    ];
    for k in kinds {
        let hit: Vec<&Anchor> = anchors
            .iter()
            .filter(|a| k(&norm_title(&a.title)))
            .collect();
        if !hit.is_empty() {
            return hit;
        }
    }
    Vec::new()
}

/// A page, drawn.
struct Drawn {
    lines: Vec<Line>,
    anchors: Vec<Anchor>,
}

/// `tail` is the end of the page: his notes, when there are any.
fn draw_page(p: &Page, width: usize, tail: Vec<Line>) -> Drawn {
    let body = render::render(&p.body, width, &p.kind);
    let mut lines = vec![
        bar(
            &label_upper(p),
            "GEM · FlynnOS Manual",
            &label_upper(p),
            width,
        ),
        Line::blank(),
        Line::new(Style::Head, "NAME"),
    ];
    let title = body.title.clone().unwrap_or_else(|| p.id.clone());
    let summary = inline(&summary_of(p), &p.kind);
    let name = if summary.is_empty() {
        title
    } else {
        let end = if summary.ends_with(|c: char| c.is_alphanumeric() || c == ')' || c == '`') {
            "."
        } else {
            ""
        };
        format!("{title}: {summary}{end}")
    };
    let pad = " ".repeat(INDENT);
    for l in wrap(&name, &pad, &pad, width) {
        lines.push(Line::new(Style::Plain, l));
    }
    let (intro, rest) = body.lines.split_at(body.intro.min(body.lines.len()));
    let mut intro: Vec<Line> = intro.to_vec();
    trim_blank(&mut intro);
    if !intro.is_empty() {
        lines.push(Line::blank());
        lines.push(Line::new(Style::Head, "DESCRIPTION"));
        lines.extend(intro);
    }
    let rest_at = lines.len() + usize::from(!rest.is_empty());
    if !rest.is_empty() {
        lines.push(Line::blank());
    }
    lines.extend(rest.iter().cloned());
    let anchors = body
        .anchors
        .iter()
        .map(|a| Anchor {
            out_line: rest_at + a.out_line.saturating_sub(body.intro),
            ..a.clone()
        })
        .collect();
    let mut tail = tail;
    if !tail.is_empty() {
        lines.push(Line::blank());
        lines.append(&mut tail);
    }
    lines.push(Line::blank());
    lines.push(bar(
        &label_upper(p),
        &version_line(),
        &label_upper(p),
        width,
    ));
    Drawn { lines, anchors }
}

/// The name in the slim lines: `BUG(records)`.
fn label_upper(p: &Page) -> String {
    format!("{}({})", clean(&p.id).to_uppercase(), section_name(&p.kind))
}

/// A page, opened at a part when one is named. `thing` is what was asked for:
/// a page, or a section of a page.
fn show(thing: &'static Page, part: Option<&Anchor>, width: usize, src: &dyn NotesSource) -> Doc {
    let home = home_of(thing);
    // asked once, after the page is found, never for a list or a wrong name
    let drawn = draw_page(home, width, notes_lines(src.page(home), width));
    let mut start = 0;
    if let Some(a) = part {
        start = drawn
            .anchors
            .iter()
            .find(|x| x.src_line == a.src_line)
            .map_or(0, |x| x.out_line);
    } else if thing.part_of.is_some() {
        // a section asked for by its own name: open the page at it
        if let Some(at) = home.body.find(&thing.body) {
            let src_line = home.body[..at].matches('\n').count();
            start = drawn
                .anchors
                .iter()
                .find(|x| x.src_line == src_line)
                .map_or(0, |x| x.out_line);
        }
    }
    Doc {
        lines: drawn.lines,
        start,
        name: home.id.clone(),
        note: None,
    }
}

// ----------------------------------------------------------------- front page

const ART: &[&str] = &[
    "       _________        ",
    "      /\\  / \\  /\\        ██████╗ ███████╗███╗   ███╗",
    "     /__\\/___\\/__\\      ██╔════╝ ██╔════╝████╗ ████║",
    "     \\  \\     /  /      ██║  ███╗█████╗  ██╔████╔██║",
    "      \\  \\   /  /       ██║   ██║██╔══╝  ██║╚██╔╝██║",
    "       \\  \\ /  /        ╚██████╔╝███████╗██║ ╚═╝ ██║",
    "        \\  V  /          ╚═════╝ ╚══════╝╚═╝     ╚═╝",
    "         \\ | /          ",
    "          \\|/           G U I D E · E X A M P L E S · M A N U A L",
];
/// Where the diamond ends and the letters begin.
const ART_SPLIT: usize = 24;

fn front_page(t: &Term, src: &dyn NotesSource) -> Doc {
    let mut lines = vec![Line::blank()];
    let art_width = ART.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    if t.width >= art_width {
        for l in ART {
            let left: String = l.chars().take(ART_SPLIT).collect();
            let right: String = l.chars().skip(ART_SPLIT).collect();
            lines.push(Line {
                spans: vec![(Style::Art, left), (Style::Letters, right)],
            });
        }
    } else {
        // too narrow for the letters: the diamond, and the words under it
        for l in &ART[..ART.len() - 1] {
            let left: String = l.chars().take(ART_SPLIT).collect();
            lines.push(Line::new(Style::Art, left.trim_end()));
        }
        lines.push(Line::new(Style::Letters, "          \\|/"));
        lines.push(Line::blank());
        lines.push(Line::new(Style::Letters, "  G E M"));
        for l in wrap("Guide · Examples · Manual", "  ", "  ", t.width) {
            lines.push(Line::new(Style::Letters, l));
        }
    }
    lines.push(Line::blank());
    lines.push(Line::new(
        Style::Bar,
        format!("  {}", "━".repeat(t.width.saturating_sub(4).min(76))),
    ));
    lines.push(Line::blank());
    let name_w = SECTIONS.iter().map(|s| s.0.len()).max().unwrap_or(0);
    let counts: Vec<usize> = SECTIONS
        .iter()
        .map(|(_, _, kinds)| {
            top_level()
                .filter(|p| kinds.contains(&p.kind.as_str()))
                .count()
        })
        .collect();
    let count_w = counts
        .iter()
        .map(|c| c.to_string().len())
        .max()
        .unwrap_or(1);
    for ((name, what, _), n) in SECTIONS.iter().zip(&counts) {
        let head = format!(
            "  {name:<name_w$}  {n:>count_w$} {}   ",
            if *n == 1 { "page " } else { "pages" }
        );
        let hang = " ".repeat(head.chars().count());
        for l in wrap(what, &head, &hang, t.width) {
            lines.push(Line::new(Style::Plain, l));
        }
    }
    lines.push(Line::blank());
    match src.favourites() {
        Fetch::Got(list) if !list.is_empty() => {
            let names: Vec<String> = list
                .iter()
                .map(|p| clean(&p.id).replace('_', " "))
                .collect();
            let head = "  Favourites  ";
            let hang = " ".repeat(head.chars().count());
            for l in wrap(&names.join(" · "), head, &hang, t.width) {
                lines.push(Line::new(Style::Plain, l));
            }
            lines.push(Line::blank());
        }
        Fetch::Down => {
            lines.push(Line::new(Style::Plain, format!("  {NOTES_DOWN}")));
            lines.push(Line::blank());
        }
        _ => {}
    }
    let ex = [
        ("bug", "read a page"),
        ("bug fixing", "jump to one part of it"),
        ("find passkey", "search every page"),
        ("list terminal", "list one section"),
    ];
    let w = ex.iter().map(|e| e.0.len()).max().unwrap_or(0);
    let prog = &t.prog;
    for (cmd, what) in ex {
        let head = format!("  {prog} {cmd:<w$}   ");
        let hang = " ".repeat(head.chars().count());
        for l in wrap(what, &head, &hang, t.width) {
            lines.push(Line::new(Style::Plain, l));
        }
    }
    Doc {
        lines,
        start: 0,
        name: "gem".into(),
        note: None,
    }
}

// ------------------------------------------------------------------- list

/// Names and what they are, in two columns when they fit, else a name above
/// its words.
fn two_columns(rows: &[(String, String)], width: usize, lines: &mut Vec<Line>) {
    let pad = " ".repeat(INDENT);
    let name_w = rows
        .iter()
        .map(|r| r.0.chars().count())
        .max()
        .unwrap_or(0)
        .min(30);
    let aligned = width.saturating_sub(INDENT + name_w + 2) >= 24;
    for (name, what) in rows {
        let name = clean(name);
        if aligned {
            let first = format!("{pad}{name:<name_w$}  ");
            let hang = " ".repeat(first.chars().count());
            let wrapped = wrap(what, &first, &hang, width);
            for l in wrapped {
                lines.push(Line::new(Style::Plain, l.trim_end().to_string()));
            }
        } else {
            lines.push(Line::new(Style::Sub, format!("{pad}{name}")));
            let hang = " ".repeat(INDENT + 4);
            for l in wrap(what, &hang, &hang, width) {
                lines.push(Line::new(Style::Plain, l));
            }
        }
    }
}

fn list_section(name: &str, what: &str, kinds: &[&str], width: usize, lines: &mut Vec<Line>) {
    lines.push(Line::new(Style::Head, name.to_uppercase()));
    let pad = " ".repeat(INDENT);
    let pages: Vec<&Page> = top_level()
        .filter(|p| kinds.contains(&p.kind.as_str()))
        .collect();
    let count = pages.len();
    for l in wrap(
        &format!(
            "{what}: {count} {}",
            if count == 1 { "page" } else { "pages" }
        ),
        &pad,
        &pad,
        width,
    ) {
        lines.push(Line::new(Style::Plain, l));
    }
    for kind in kinds {
        let rows: Vec<(String, String)> = pages
            .iter()
            .filter(|p| p.kind == *kind)
            .map(|p| (typed_name(p), inline(&summary_of(p), &p.kind)))
            .collect();
        if rows.is_empty() {
            continue;
        }
        lines.push(Line::blank());
        lines.push(Line::new(Style::Sub, format!("   {kind}")));
        two_columns(&rows, width, lines);
    }
}

fn list(args: &[String], t: &Term) -> Result<Doc, Failure> {
    let mut lines = vec![
        bar(
            "GEM-LIST(manual)",
            "GEM · FlynnOS Manual",
            "GEM-LIST(manual)",
            t.width,
        ),
        Line::blank(),
    ];
    let which: Vec<&(&str, &str, &[&str])> = match args {
        [] => SECTIONS.iter().collect(),
        [s] => match SECTIONS.iter().find(|x| x.0 == s.to_lowercase()) {
            Some(x) => vec![x],
            None => {
                return fail(
                    1,
                    format!(
                        "no section called \"{s}\". The sections are: {}",
                        SECTIONS.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")
                    ),
                );
            }
        },
        _ => return fail(2, format!("usage: {} list [SECTION]", t.prog)),
    };
    for (i, (name, what, kinds)) in which.iter().enumerate() {
        if i > 0 {
            lines.push(Line::blank());
        }
        list_section(name, what, kinds, t.width, &mut lines);
    }
    lines.push(Line::blank());
    let pad = " ".repeat(INDENT);
    for l in wrap(
        &format!("Read one with: {} NAME", t.prog),
        &pad,
        &pad,
        t.width,
    ) {
        lines.push(Line::new(Style::Plain, l));
    }
    lines.push(Line::blank());
    lines.push(bar(
        "GEM-LIST(manual)",
        &version_line(),
        "GEM-LIST(manual)",
        t.width,
    ));
    Ok(Doc {
        lines,
        start: 0,
        name: "list".into(),
        note: None,
    })
}

// ------------------------------------------------------------------- find

/// The heading a found line sits under, from the page's own text.
fn heading_of_line(body: &str, found: &str) -> Option<String> {
    let needle = found.trim_matches('…').trim();
    if needle.is_empty() {
        return None;
    }
    let (mut cur, mut code) = (None, None::<char>);
    for l in body.lines() {
        let t = l.trim_start();
        if let Some(c) = t.chars().next().filter(|c| matches!(c, '`' | '~'))
            && t.chars().take_while(|x| *x == c).count() >= 3
        {
            code = match code {
                Some(o) if o == c => None,
                None => Some(c),
                other => other,
            };
            continue;
        }
        if code.is_none()
            && let Some((_, title)) = render::heading(l)
        {
            cur = Some(inline(title, ""));
            continue;
        }
        if gem_search::plain(l).contains(needle) {
            return cur;
        }
    }
    None
}

fn find(words: &[String], t: &Term) -> Result<Doc, Failure> {
    if words.is_empty() {
        return fail(2, format!("usage: {} find WORDS", t.prog));
    }
    let query = clean(&words.join(" "));
    let res = gem_search::search(&query);
    let hits = res["pages"].as_array().cloned().unwrap_or_default();
    if hits.is_empty() {
        return fail(
            1,
            format!(
                "nothing found for \"{query}\". Try fewer or shorter words, or see {} list",
                t.prog
            ),
        );
    }
    let pad = " ".repeat(INDENT);
    let mut lines = vec![
        bar(
            "GEM-FIND(manual)",
            "GEM · FlynnOS Manual",
            "GEM-FIND(manual)",
            t.width,
        ),
        Line::blank(),
        Line::new(Style::Head, "FOUND"),
    ];
    let n = hits.len();
    for l in wrap(
        &format!(
            "{n} {} for \"{query}\", the best first. Read one with: {} NAME [PART]",
            if n == 1 { "result" } else { "results" },
            t.prog
        ),
        &pad,
        &pad,
        t.width,
    ) {
        lines.push(Line::new(Style::Plain, l));
    }
    for h in &hits {
        let (kind, slug) = (
            h["kind"].as_str().unwrap_or(""),
            h["slug"].as_str().unwrap_or(""),
        );
        let Some(p) = gem_pages::all()
            .iter()
            .find(|p| p.kind == kind && p.slug == slug)
        else {
            continue;
        };
        let home = home_of(p);
        let line = h["line"].as_str().map(clean);
        let mut title = line.as_deref().and_then(|l| heading_of_line(&home.body, l));
        if p.part_of.is_some() {
            // a section found by its name
            title = home
                .sections
                .iter()
                .find(|(id, _)| *id == format!("{}/{}", p.kind, p.slug))
                .map(|(_, t)| inline(t, &p.kind));
        }
        let mut head = format!("{}({})", typed_name(home), section_name(&home.kind));
        if let Some(t) = title.filter(|t| !t.is_empty()) {
            head = format!("{head} > {t}");
        }
        lines.push(Line::blank());
        for l in wrap(&clean(&head), "", &pad, t.width) {
            lines.push(Line::new(Style::Sub, l));
        }
        let text = line.unwrap_or_else(|| inline(&summary_of(home), &home.kind));
        for l in wrap(&text, &pad, &pad, t.width) {
            lines.push(Line::new(Style::Plain, l));
        }
    }
    lines.push(Line::blank());
    lines.push(bar(
        "GEM-FIND(manual)",
        &version_line(),
        "GEM-FIND(manual)",
        t.width,
    ));
    Ok(Doc {
        lines,
        start: 0,
        name: format!("find {query}"),
        note: None,
    })
}

// ------------------------------------------------------------------- names

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur.push((prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The names closest to `name`, at most five.
pub fn closest(name: &str) -> Vec<String> {
    let q = norm(name);
    let mut scored: Vec<(usize, String)> = Vec::new();
    for p in gem_pages::all() {
        let best = [norm(&p.slug), norm(&p.id)]
            .iter()
            .map(|c| {
                if c.contains(&q) || q.contains(c.as_str()) {
                    // a name that holds the other: closer than any spelling mistake
                    c.len().abs_diff(q.len()) / 4
                } else {
                    edit_distance(&q, c) + 2
                }
            })
            .min()
            .unwrap_or(usize::MAX);
        if best <= 2 + q.len() / 3 + 2 {
            scored.push((best, typed_name(p)));
        }
    }
    scored.sort();
    scored.dedup_by(|a, b| a.1 == b.1);
    scored.into_iter().take(5).map(|s| s.1).collect()
}

fn choices(list: &[&Page]) -> String {
    let mut out = String::new();
    for p in list {
        out.push_str(&format!(
            "  {}  ({}) {}\n",
            typed_name(p),
            section_name(&p.kind),
            if p.part_of.is_some() {
                "a part of another page"
            } else {
                ""
            }
        ));
    }
    out.trim_end().to_string()
}

/// Which page, and which part, `args` mean.
fn resolve(
    args: &[String],
    width: usize,
    prog: &str,
    src: &dyn NotesSource,
) -> Result<Doc, Failure> {
    let mut ambiguous: Option<Vec<&'static Page>> = None;
    let mut bad_part: Option<(&'static Page, String, Vec<Anchor>)> = None;
    // the longest name first: `flynnosd owner show` is one name, `bug fixing`
    // is a name and a part
    // exact names first, over every way to cut the words; looser matches after
    for loose in [false, true] {
        for cut in (1..=args.len()).rev() {
            let name = args[..cut].join(" ");
            let part = args[cut..].join(" ");
            let found = lookup(&name);
            if found.is_empty() || (!loose && !found.iter().all(|p| named_exactly(p, &name))) {
                continue;
            }
            let mut ok: Vec<(&'static Page, Option<Anchor>)> = Vec::new();
            for p in found {
                if part.is_empty() {
                    ok.push((p, None));
                    continue;
                }
                let drawn = draw_page(home_of(p), width, Vec::new());
                let hits = parts_matching(&drawn.anchors, &part);
                match hits.as_slice() {
                    [one] => ok.push((p, Some((*one).clone()))),
                    [] => bad_part = bad_part.take().or(Some((p, part.clone(), drawn.anchors))),
                    many => {
                        return fail(
                            1,
                            format!(
                                "\"{part}\" is not one part of {}. It could be: {}",
                                home_of(p).id,
                                many.iter()
                                    .map(|a| a.title.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        );
                    }
                }
            }
            match ok.as_slice() {
                [] => {}
                [(p, a)] => {
                    let mut doc = show(p, a.as_ref(), width, src);
                    let mut bits = Vec::new();
                    if !named_exactly(p, &name) {
                        let h = home_of(p);
                        bits.push(format!(
                            "showing {}({}) for \"{name}\"",
                            h.id,
                            section_name(&h.kind)
                        ));
                    }
                    if let Some(a) = a
                        && norm_title(&a.title) != norm_title(&part)
                    {
                        bits.push(format!("part \"{}\" for \"{part}\"", a.title));
                    }
                    doc.note = (!bits.is_empty()).then(|| bits.join("; "));
                    return Ok(doc);
                }
                many => {
                    // the same page asked for twice (by itself and as a part of itself) is one
                    let mut homes: Vec<&'static Page> = many.iter().map(|(p, _)| *p).collect();
                    homes.sort_by_key(|p| (p.kind.clone(), p.slug.clone()));
                    ambiguous = ambiguous.take().or(Some(homes));
                }
            }
        }
    }
    if let Some(list) = ambiguous {
        return fail(
            1,
            format!(
                "\"{}\" can mean more than one page. Type one of these:\n{}",
                args.join(" "),
                choices(&list)
            ),
        );
    }
    if let Some((p, part, anchors)) = bad_part {
        let parts: Vec<&str> = anchors.iter().map(|a| a.title.as_str()).collect();
        return fail(
            1,
            format!(
                "{} has no part called \"{part}\". Its parts are: {}",
                home_of(p).id,
                parts.join(", ")
            ),
        );
    }
    let name = args.join(" ");
    let near = closest(&name);
    let hint = if near.is_empty() {
        format!("Try: {prog} find {name}")
    } else {
        format!(
            "Did you mean: {}? Or try: {prog} find {name}",
            near.join(", ")
        )
    };
    fail(1, format!("no page called \"{name}\". {hint}"))
}

/// What a command line shows.
pub fn execute(args: &[String], t: &Term) -> Result<Doc, Failure> {
    execute_with(args, t, &NoNotes)
}

/// [`execute`], with a source for Flynn's notes (the real door in `run`).
pub fn execute_with(args: &[String], t: &Term, src: &dyn NotesSource) -> Result<Doc, Failure> {
    match args {
        [] => Ok(front_page(t, src)),
        [a] if matches!(a.as_str(), "help" | "--help" | "-h") => {
            let mut lines = Vec::new();
            for l in usage(&t.prog).lines() {
                lines.push(Line::new(Style::Plain, l));
            }
            Ok(Doc {
                lines,
                start: 0,
                name: "help".into(),
                note: None,
            })
        }
        [a, ..] if a.starts_with('-') => fail(
            2,
            format!("unknown option {a}\n\n{}", usage(&t.prog).trim_end()),
        ),
        [a, rest @ ..] if a == "find" => find(rest, t),
        [a, rest @ ..] if a == "list" => list(rest, t),
        _ => resolve(args, t.width, &t.prog, src),
    }
}

// --------------------------------------------------------------- delivering

/// `less` from the PATH, by an absolute directory only (a `.` or an empty entry
/// is skipped, so a file in the current folder is never run).
fn find_less(path: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    path.split(':')
        .map(Path::new)
        .filter(|d| d.is_absolute())
        .map(|d| d.join("less"))
        .find(|f| {
            f.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// A word for less's prompt: its own special characters are escaped.
fn less_word(s: &str) -> String {
    let mut out = String::new();
    for c in clean(s).chars().filter(|c| *c != '\n') {
        if matches!(c, '?' | ':' | '.' | '%' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The arguments less is started with: fixed, never taken from the user.
pub fn less_args(doc: &Doc) -> Vec<String> {
    let mut a: Vec<String> = ["-F", "-R", "-X", "-i"].map(String::from).to_vec();
    a.push(format!(
        "-P {} ?e(END):line %lt.  q to quit, / to search ",
        less_word(&doc.name)
    ));
    if doc.start > 0 {
        a.push(format!("+{}g", doc.start + 1));
    }
    a
}

/// Whether this `less` is one we know the options of: GNU less (and the one
/// macOS ships) says `less NNN` for `--version`; a busybox or other pager that
/// would refuse the options does not, and the page is printed instead.
fn is_known_less(less: &Path) -> bool {
    std::process::Command::new(less)
        .arg("--version")
        .env("LESSSECURE", "1")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success() && version_is_less(&String::from_utf8_lossy(&o.stdout)))
}

fn version_is_less(out: &str) -> bool {
    out.starts_with("less ")
}

/// The text in a private file that is already unlinked: created new (never
/// followed through a link), mode 0600, rewound, ready to be less's input.
fn private_text(text: &str) -> std::io::Result<std::fs::File> {
    use std::io::Seek;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = std::env::temp_dir();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let mut last = None;
    for n in 0..20u32 {
        let path = dir.join(format!("gem-{}-{nanos}-{n}", std::process::id()));
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut f) => {
                let _ = std::fs::remove_file(&path);
                f.write_all(text.as_bytes())?;
                f.rewind()?;
                return Ok(f);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no private file")))
}

/// Hands the terminal to `less` by replacing this process with it (hardened: no
/// shell, no editor, no pipes, no preprocessor). Replacing, not waiting, means
/// Ctrl-C and a closed terminal reach less alone and the shell and less never
/// fight over the terminal. It only returns when less could not be started.
fn exec_less(less: &Path, text: &str, doc: &Doc) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let input = match private_text(text) {
        Ok(f) => f,
        Err(e) => return e,
    };
    std::process::Command::new(less)
        .args(less_args(doc))
        // LESSSECURE: no shell escapes, no editor, no `|`, no log files
        .env("LESSSECURE", "1")
        .env("LESSHISTFILE", "-")
        .env_remove("LESSOPEN")
        .env_remove("LESSCLOSE")
        .env_remove("LESSEDIT")
        .env_remove("LESSKEY")
        .env_remove("LESSKEYIN")
        .stdin(std::process::Stdio::from(input))
        .exec()
}

fn print_all(text: &str) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        // `gem bug | head -3`: the reader left, which is fine
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

/// Shows `doc`: in `less` on a terminal when it can, else printed.
pub fn deliver(doc: &Doc, t: &Term) -> std::io::Result<()> {
    let text = doc.text(t.colour);
    if t.pager
        && let Some(less) = std::env::var("PATH").ok().and_then(|p| find_less(&p))
        && is_known_less(&less)
    {
        // only returns when less could not be started: then the page is printed
        let _ = exec_less(&less, &text, doc);
    }
    print_all(&text)
}

/// `flynnos gem ...` and `gem ...`: returns the exit code.
pub fn run(args: &[String]) -> u8 {
    let t = Term::detect();
    // the door exists only on a machine that has it (ARCADE); nowhere else
    // anything is started
    let door = gem_notes::Door::system();
    let src: &dyn NotesSource = match &door {
        Some(d) => d,
        None => &NoNotes,
    };
    match execute_with(args, &t, src) {
        Ok(doc) => {
            if let Some(n) = &doc.note {
                eprintln!("{}: {}", t.prog, clean(n));
            }
            match deliver(&doc, &t) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("{}: {e}", t.prog);
                    1
                }
            }
        }
        Err(f) => {
            let who = if t.prog == "gem" {
                "gem"
            } else {
                "flynnos gem"
            };
            eprintln!("{who}: {}", clean(&f.msg));
            f.code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let v: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k: &str| v.iter().find(|(n, _)| n == k).map(|(_, x)| x.clone())
    }

    #[test]
    fn colour_and_pager_only_on_a_real_terminal() {
        let t = Term::from_env(&env(&[("TERM", "xterm-256color")]), true, Some(100), "gem");
        assert!(t.colour && t.pager);
        assert_eq!(t.width, 80);
        // piped or saved: plain, no pager
        let t = Term::from_env(&env(&[("TERM", "xterm")]), false, None, "gem");
        assert!(!t.colour && !t.pager);
        // NO_COLOR (when not empty) and TERM=dumb
        let t = Term::from_env(
            &env(&[("TERM", "xterm"), ("NO_COLOR", "1")]),
            true,
            Some(70),
            "gem",
        );
        assert!(!t.colour && t.pager);
        assert_eq!(t.width, 70);
        let t = Term::from_env(
            &env(&[("TERM", "xterm"), ("NO_COLOR", "")]),
            true,
            Some(70),
            "gem",
        );
        assert!(t.colour);
        let t = Term::from_env(&env(&[("TERM", "dumb")]), true, Some(70), "gem");
        assert!(!t.colour && !t.pager);
        let t = Term::from_env(&env(&[]), true, Some(70), "gem");
        assert!(!t.colour && !t.pager);
    }

    #[test]
    fn the_width_is_the_terminal_then_columns_then_80() {
        let w =
            |pairs: &[(&str, &str)], tty, size| Term::from_env(&env(pairs), tty, size, "gem").width;
        assert_eq!(w(&[("COLUMNS", "50")], false, None), 50);
        assert_eq!(w(&[("COLUMNS", "200")], false, None), 80);
        assert_eq!(w(&[("COLUMNS", "x")], false, None), 80);
        assert_eq!(w(&[("COLUMNS", "50")], true, Some(60)), 60);
        assert_eq!(w(&[("COLUMNS", "50")], true, None), 50);
        assert_eq!(w(&[], false, None), 80);
        assert_eq!(w(&[("COLUMNS", "5")], false, None), MIN_WIDTH);
    }

    #[test]
    fn the_name_gem_is_the_short_name() {
        use std::ffi::OsStr;
        assert!(invoked_as_gem(Some(OsStr::new("gem"))));
        assert!(invoked_as_gem(Some(OsStr::new("/usr/local/bin/gem"))));
        assert!(!invoked_as_gem(Some(OsStr::new("flynnos"))));
        assert!(!invoked_as_gem(Some(OsStr::new("/usr/local/bin/gems"))));
        assert!(!invoked_as_gem(None));
    }

    #[test]
    fn less_is_found_only_by_an_absolute_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gem-less-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("less");
        std::fs::write(&f, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        let d = dir.display().to_string();
        assert_eq!(find_less(&format!("/nonexistent:{d}")), Some(f.clone()));
        // a relative or empty entry is never looked in
        assert_eq!(
            find_less(&format!(".:{}", dir.file_name().unwrap().to_string_lossy())),
            None
        );
        assert_eq!(find_less(":"), None);
        // not executable: not found
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(find_less(&d), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn less_gets_fixed_arguments_and_the_line_of_a_part() {
        let doc = Doc {
            lines: Vec::new(),
            start: 41,
            name: "a.b?c:d%e\\f".into(),
            note: None,
        };
        let args = less_args(&doc);
        assert_eq!(&args[..4], ["-F", "-R", "-X", "-i"]);
        assert!(args[4].starts_with("-P "));
        assert!(args[4].contains("a\\.b\\?c\\:d\\%e\\\\f"), "{args:?}");
        assert_eq!(args.last().unwrap(), "+42g");
        let top = less_args(&Doc { start: 0, ..doc });
        assert!(top.iter().all(|a| !a.starts_with('+')));
    }

    #[test]
    fn only_a_pager_that_says_less_is_used() {
        assert!(version_is_less(
            "less 668 (PCRE2 regular expressions)\nCopyright"
        ));
        assert!(version_is_less("less 487 (POSIX regular expressions)"));
        assert!(!version_is_less("Usage: less [-E] [FILE...]"));
        assert!(!version_is_less(""));
    }

    #[test]
    fn the_text_goes_to_a_private_file_that_is_already_gone() {
        use std::io::Read;
        use std::os::unix::fs::MetadataExt;
        let mut f = private_text("page text\n").unwrap();
        let meta = f.metadata().unwrap();
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!(meta.nlink(), 0, "unlinked");
        let mut got = String::new();
        f.read_to_string(&mut got).unwrap();
        assert_eq!(got, "page text\n");
    }

    #[test]
    fn a_loose_name_is_said_and_an_exact_one_is_not() {
        let t = Term::plain(80, "gem");
        assert!(execute(&["bug".into()], &t).unwrap().note.is_none());
        assert!(execute(&["BUG".into()], &t).unwrap().note.is_none());
        assert!(
            execute(&["status/bug.fixing".into()], &t)
                .unwrap()
                .note
                .is_none()
        );
        assert!(
            execute(&["bug".into(), "fixing".into()], &t)
                .unwrap()
                .note
                .is_none()
        );
        let n = execute(&["bug".into(), "fixin".into()], &t)
            .unwrap()
            .note
            .unwrap();
        assert!(n.contains("part \"fixing\" for \"fixin\""), "{n}");
        // the letters alone find a status, and it is said which one
        let n = execute(&["bugfixing".into()], &t).unwrap().note.unwrap();
        assert!(n.contains("showing bug(records) for \"bugfixing\""), "{n}");
    }

    #[test]
    fn every_kind_of_page_is_in_a_section() {
        for p in gem_pages::all() {
            assert!(section_of_kind(&p.kind).is_some(), "{}/{}", p.kind, p.slug);
        }
    }

    #[test]
    fn colour_only_adds_escape_codes() {
        let t = Term::plain(80, "gem");
        let doc = execute(&["bug".into()], &t).unwrap();
        let (plain, coloured) = (doc.text(false), doc.text(true));
        assert!(!plain.contains('\x1b') && coloured.contains("\x1b["));
        let mut stripped = String::new();
        let mut it = coloured.chars();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                for d in it.by_ref() {
                    if d == 'm' {
                        break;
                    }
                }
            } else {
                stripped.push(c);
            }
        }
        assert_eq!(stripped, plain);
    }
}
