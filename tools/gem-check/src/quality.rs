//! Is a page worth reading? (FT-704)
//!
//! These rules hold for every page or section whose text is new or changed.
//! Old text is left alone until someone touches it. A program cannot tell a
//! good page from a poor one, so each rule is something it can be sure of:
//! a required part is there, a name is real, the text is not a copy. The
//! judging is done by a second AI (`gem-check review`, README).

use crate::layout;
use crate::pages::{Found, Page, TODO_MARK, Tree};
use crate::surface::Item;
use std::collections::{BTreeMap, BTreeSet};

/// Real, but in none of the lists the code gives us, so they have no page and
/// a page may still name them. Each leaves this list when it joins its own
/// (FT-704: Flynn says yes to new entries).
const UNLISTED_OPS: &[&str] = &["comment", "confirm_words", "device", "mark_seen", "undo"];
const UNLISTED_COMMANDS: &[&str] = &[
    "flynnos-copy import",
    "flynnos-copy copy",
    "flynnos-copy verify",
    "flynnos-copy check-config",
];

/// Words that stand for text nobody wrote.
const FILLER: &[&str] = &[
    "tbd",
    "coming soon",
    "lorem ipsum",
    "to be written",
    "no description",
    "todo:",
    "fixme",
];

/// The `##` headings a page of this kind must have. Every page also needs an
/// opening paragraph.
pub fn parts(kind: &str) -> &'static [&'static str] {
    match kind {
        "web-screen" => &["What you can do", "Example", "See also"],
        "item-kind" => &["Fields", "Example", "See also"],
        "mcp-tool" | "plan-op" => &[
            "What it needs",
            "What comes back",
            "When it fails",
            "Example",
            "See also",
        ],
        "registry" => &["What comes back", "Example", "See also"],
        "settings" => &["Example", "See also"],
        "command" | "guide" => &["See also"],
        _ => &[],
    }
}

/// The line the code itself can write about a thing: how a command is typed,
/// what a setting may be, a screen's address. `--stamp` puts it in.
pub fn fact(it: &Item) -> Option<String> {
    let one = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    match it.kind {
        "config-key" => Some(format!("Value: {}", one(it.spec.split_once(": ")?.1))),
        "web-screen" => {
            let at = it.spec.split_once("path=")?.1.split(' ').next()?;
            Some(format!("Address: `{at}`"))
        }
        "mcp-tool" => Some(
            if it.spec.lines().last()?.contains("read_only=true") {
                "Writes: nothing, it only reads"
            } else {
                "Writes: yes"
            }
            .into(),
        ),
        "cli" => match flag(&it.id) {
            Some(f) => {
                let rest = it.spec.split_once(f)?.1.trim().replace(" | ", ": ");
                let gap = if rest.starts_with(':') { "" } else { " " };
                Some(format!("Use: `{f}`{gap}{}", one(&rest)))
            }
            None => Some(format!("Use: `{}`", one(&it.summary))),
        },
        _ => None,
    }
}

/// The option an id like `flynnosd --user` is about.
fn flag(id: &str) -> Option<&str> {
    id.split_once(' ')
        .map(|(_, f)| f)
        .filter(|f| f.starts_with("--"))
}

fn is_fact(line: &str) -> bool {
    ["Value: ", "Use: ", "Address: ", "Writes: "]
        .iter()
        .any(|p| line.starts_with(p))
}

fn is_heading(line: &str) -> bool {
    let n = line.bytes().take_while(|b| *b == b'#').count();
    (1..=6).contains(&n) && line.as_bytes().get(n) == Some(&b' ')
}

/// Which line holds the fact, when it is there: the first text under the
/// heading the text starts with.
fn fact_line(body: &str) -> Option<usize> {
    let mut lines = body
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty() && !l.starts_with("<!-- gem:"));
    lines.next().filter(|(_, l)| is_heading(l))?;
    lines.next().filter(|(_, l)| is_fact(l)).map(|(i, _)| i)
}

/// The text without its fact line. A new fact is the program's work, so it
/// does not count as an updated text.
pub fn without_fact(body: &str) -> String {
    let Some(at) = fact_line(body) else {
        return body.to_string();
    };
    // `with_fact` puts an empty line before it: that goes too
    let gap = at
        .checked_sub(1)
        .filter(|i| body.lines().nth(*i).is_some_and(|l| l.trim().is_empty()));
    body.split_inclusive('\n')
        .enumerate()
        .filter(|(i, _)| *i != at && Some(*i) != gap)
        .map(|(_, l)| l)
        .collect()
}

/// `body` (a page's text, or a section's with its marker) with the fact line
/// put in or brought up to date.
pub fn with_fact(body: &str, it: &Item) -> String {
    let Some(fact) = fact(it) else {
        return body.to_string();
    };
    let first = body
        .lines()
        .find(|l| !l.trim().is_empty() && !l.starts_with("<!-- gem:"));
    if !first.is_some_and(is_heading) {
        return body.to_string();
    }
    if let Some(at) = fact_line(body) {
        return body
            .split_inclusive('\n')
            .enumerate()
            .map(|(i, l)| {
                if i == at {
                    format!("{fact}{}", if l.ends_with('\n') { "\n" } else { "" })
                } else {
                    l.to_string()
                }
            })
            .collect();
    }
    let mut out = String::new();
    let mut wait = true;
    let mut lines = body.split_inclusive('\n').peekable();
    while let Some(l) = lines.next() {
        out.push_str(l);
        let marker_next = lines.peek().is_some_and(|n| n.starts_with("<!-- gem:"));
        if wait && (is_heading(l) || l.starts_with("<!-- gem:")) && !marker_next {
            if !l.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&format!("\n{fact}\n"));
            wait = false;
        }
    }
    out
}

/// Lower-case words; everything else is a gap.
fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Does `text` say nothing beyond the thing's own name?
fn only_the_name(text: &str, it: &Item) -> bool {
    const EMPTY: &str = "a an the this that is of for to in it and or s get set \
        item kind status type link op plan apply registry flag option command config \
        configuration key setting value default tool screen page flynnos flynnosd \
        tickets assets codex projects records plugin";
    let known: BTreeSet<String> = words(&it.id)
        .into_iter()
        .chain(words(EMPTY))
        .flat_map(|w| [format!("{w}s"), w])
        .collect();
    words(text).iter().all(|w| known.contains(w))
}

/// The code of a text: fenced blocks, and the pieces between single
/// backticks.
struct Code {
    blocks: Vec<String>,
    spans: Vec<String>,
}

fn code(body: &str) -> Code {
    let mut c = Code {
        blocks: Vec::new(),
        spans: Vec::new(),
    };
    let mut open: Option<(String, String)> = None;
    for l in body.lines() {
        let t = l.trim_start();
        let ticks: String = t.chars().take_while(|c| *c == '`').collect();
        match &mut open {
            Some((f, text)) => {
                if ticks.len() >= f.len() && t.trim_end().len() == ticks.len() {
                    c.blocks.push(std::mem::take(text));
                    open = None;
                } else {
                    text.push_str(l);
                    text.push('\n');
                }
            }
            None if ticks.len() >= 3 => open = Some((ticks, String::new())),
            None => c
                .spans
                .extend(l.split('`').skip(1).step_by(2).map(str::to_owned)),
        }
    }
    c.blocks.extend(open.map(|(_, t)| t));
    c
}

/// Everything a page may name, from the code's own lists.
pub struct Names<'a> {
    paths: BTreeSet<String>,
    ops: BTreeSet<&'a str>,
    kinds: BTreeSet<&'a str>,
    settings: BTreeSet<String>,
    /// program -> its commands' words, and everything written about it
    programs: BTreeMap<&'a str, Vec<&'a Item>>,
}

impl<'a> Names<'a> {
    pub fn new(items: &'a [Item]) -> Names<'a> {
        let of = |k: &'static str| items.iter().filter(move |i| i.kind == k);
        let mut programs: BTreeMap<&str, Vec<&Item>> = BTreeMap::new();
        for i in of("cli") {
            let p = i.id.split(' ').next().unwrap_or(&i.id);
            programs.entry(p).or_default().push(i);
        }
        Names {
            paths: items
                .iter()
                .chain(&layout::hosts())
                .map(Item::path)
                .collect(),
            ops: of("plan-op")
                .map(|i| i.id.as_str())
                .chain(UNLISTED_OPS.iter().copied())
                .collect(),
            kinds: of("item-kind").map(|i| i.id.as_str()).collect(),
            settings: of("config-key").map(|i| i.id.replace("[]", "")).collect(),
            programs,
        }
    }

    /// A command line as typed: does that command exist, with those options?
    fn command_line(&self, line: &str) -> Option<String> {
        let line = line.trim().trim_start_matches("$ ");
        let line = line.strip_prefix("sudo ").unwrap_or(line);
        // a comment, a pipe or a second command is not part of it
        let end = [" #", "|", ";", "&&", " >", " <"]
            .iter()
            .filter_map(|s| line.find(s))
            .min()
            .unwrap_or(line.len());
        let mut parts = line[..end].split_whitespace();
        let program = parts.next()?;
        let about = self.programs.get(program)?;
        let rest: Vec<&str> = parts.collect();
        let names: Vec<&str> = about
            .iter()
            .filter_map(|i| i.id.split_once(' ').map(|(_, r)| r))
            .filter(|r| !r.starts_with("--"))
            .chain(
                UNLISTED_COMMANDS
                    .iter()
                    .filter_map(|c| c.strip_prefix(program)?.strip_prefix(' ')),
            )
            .collect();
        let typed = rest
            .iter()
            .take_while(|w| !w.starts_with('-'))
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        let word = |w: &str| w.starts_with(|c: char| c.is_ascii_lowercase());
        let known = names.iter().any(|n| {
            typed == *n
                || typed.starts_with(&format!("{n} "))
                || n.starts_with(&format!("{typed} "))
        });
        if !names.is_empty() && word(&typed) && !known {
            return Some(format!("`{program} {typed}` is not a command"));
        }
        for f in rest.iter().filter(|w| w.starts_with("--") && w.len() > 2) {
            let f = f.split('=').next().unwrap_or(f);
            if f == "--help" || f == "--version" {
                continue;
            }
            let real = about.iter().any(|i| {
                flag(&i.id) == Some(f)
                    || i.spec
                        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
                        .any(|w| w == f)
            });
            if !real {
                return Some(format!("{program} has no option `{f}`"));
            }
        }
        None
    }

    /// A `file.toml` example: is every setting in it real?
    fn toml(&self, file: &str, text: &str) -> Vec<String> {
        let mut section = String::new();
        let mut out = Vec::new();
        for l in text.lines().map(str::trim) {
            if let Some(s) = l.strip_prefix('[') {
                let s = s.trim_start_matches('[');
                section = s[..s.find(']').unwrap_or(s.len())].trim().to_string();
            } else if let Some((k, _)) = l.split_once('=').filter(|_| !l.starts_with('#')) {
                let k = k.trim();
                if k.is_empty() || k.contains(['"', '{', ' ', ',']) {
                    continue;
                }
                let key = [file, section.as_str(), k]
                    .iter()
                    .filter(|p| !p.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(".");
                // some lists stop at a whole section: what is inside is free
                let real = self
                    .settings
                    .iter()
                    .any(|s| *s == key || key.starts_with(&format!("{s}.")));
                if !real {
                    out.push(format!("there is no setting `{key}`"));
                }
            }
        }
        out
    }

    /// Everything the text names that does not exist.
    pub fn unreal(&self, kind: &str, id: &str, body: &str) -> Vec<String> {
        let c = code(body);
        let mut out = Vec::new();
        for b in &c.blocks {
            // a line that ends in a backslash goes on in the next one
            let b = b.replace("\\\n", " ");
            out.extend(b.lines().filter_map(|l| self.command_line(l)));
        }
        out.extend(
            c.spans
                .iter()
                .filter(|s| s.contains(' '))
                .filter_map(|s| self.command_line(s)),
        );
        for text in c.blocks.iter().chain(&c.spans) {
            for op in quoted_after(text, "op") {
                if !self.ops.contains(op) {
                    out.push(format!("there is no change called `{op}`"));
                }
            }
            for l in text.lines() {
                if quoted_after(l, "op").contains(&"create") {
                    for k in quoted_after(l, "kind") {
                        if !self.kinds.contains(k) {
                            out.push(format!("there is no kind of record called `{k}`"));
                        }
                    }
                }
            }
        }
        if kind == "settings" {
            let file = id.split('.').next().unwrap_or(id);
            for b in &c.blocks {
                out.extend(self.toml(file, b));
            }
        }
        for to in links(body) {
            // `address "title"` is one link, and `#part` is inside the page
            let to = to.split_whitespace().next().unwrap_or(to);
            let rel = to.split('#').next().unwrap_or(to);
            if rel.contains("://") {
                continue;
            }
            if let Some(rel) = rel.strip_prefix("../") {
                let path = format!("{}/{rel}", crate::DIR);
                if !self.paths.contains(&path) {
                    out.push(format!("the link to `{to}` leads nowhere"));
                }
            } else if rel.ends_with(".md") {
                out.push(format!(
                    "write the link `{to}` as `../folder/name.md`, so it works everywhere"
                ));
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

/// Every `x` in `"name": "x"`.
fn quoted_after<'t>(text: &'t str, name: &str) -> Vec<&'t str> {
    text.split(&format!("\"{name}\""))
        .skip(1)
        .filter_map(|r| {
            let r = r.trim_start().strip_prefix(':')?.trim_start();
            r.strip_prefix('"')?.split('"').next()
        })
        .collect()
}

/// The addresses of Markdown links outside code.
fn links(body: &str) -> Vec<&str> {
    let mut fenced = false;
    let mut out = Vec::new();
    for l in body.lines() {
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            out.extend(
                l.split("](")
                    .skip(1)
                    .filter_map(|r| r.split_once(')').map(|(a, _)| a)),
            );
        }
    }
    out
}

/// The name a reader would type or look for, which an example must use.
fn real_name(it: &Item) -> Option<String> {
    match it.kind {
        "cli" => Some(flag(&it.id).unwrap_or(&it.id).to_string()),
        "config-key" => it.id.rsplit('.').next().map(str::to_owned),
        "plan-op" | "mcp-tool" | "item-kind" => Some(it.id.clone()),
        "registry" => Some(it.id.split('/').next().unwrap_or(&it.id).to_string()),
        _ => None,
    }
}

/// `name` as a whole word in `text` (`--all` is not in `--allow`).
fn has_word(text: &str, name: &str) -> bool {
    let inside = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    text.match_indices(name)
        .any(|(i, _)| !text[..i].ends_with(inside) && !text[i + name.len()..].starts_with(inside))
}

/// What is wrong with the text of `it`, in plain words. `whole` is the text of
/// the file it is in, sections and all.
pub fn problems(it: &Item, found: &Found, page: &Page, whole: &str, names: &Names) -> Vec<String> {
    let mut out = Vec::new();
    let body = without_fact(&page.body);
    if body.contains(TODO_MARK) {
        out.push(format!(
            "still a stub ({TODO_MARK}). New or changed things ship with a written page"
        ));
        return out;
    }
    let empty = body.lines().all(|l| l.trim().is_empty() || is_heading(l));
    if found.section && empty {
        return out; // said once already, with the section itself
    }
    if body.lines().any(|l| l.trim_start().starts_with("~~~")) {
        out.push("start and end a code block with ```, not ~~~".into());
    }
    let low = body.to_lowercase();
    for f in FILLER {
        if low.contains(f) {
            out.push(format!("\"{f}\" is not help. Write the text"));
        }
    }
    if let Some(f) = fact(it)
        && page.body.lines().all(|l| l != f)
    {
        out.push(format!(
            "the line `{f}` is missing or old. `--stamp {}` puts it in",
            it.key()
        ));
    }
    let opening: String = body
        .lines()
        .skip_while(|l| l.trim().is_empty())
        .skip(1)
        .skip_while(|l| l.trim().is_empty())
        .take_while(|l| !l.trim().is_empty() && !is_heading(l))
        .collect::<Vec<_>>()
        .join(" ");
    if opening.is_empty() || ["```", "|", "- "].iter().any(|p| opening.starts_with(p)) {
        out.push(
            "the first thing under the heading must be a plain sentence saying what it is".into(),
        );
    } else if only_the_name(&opening, it) {
        out.push(format!(
            "the opening \"{opening}\" only repeats the name. Say what it is or does"
        ));
    }
    if !found.section && layout::home(it).is_none() {
        if only_the_name(&page.summary, it) {
            out.push(format!(
                "the summary \"{}\" only repeats the name. Say what it is or does",
                page.summary
            ));
        }
        for part in parts(it.kind) {
            match under(&body, part) {
                None => out.push(format!("the part `## {part}` is missing")),
                Some(t) if t.trim().is_empty() && !has_sections(whole, part) => {
                    out.push(format!("nothing is written under `## {part}`"));
                }
                Some(t) if *part == "See also" && links(&t).is_empty() => {
                    out.push(
                        "`## See also` needs a link, like `[task](../item-kind/task.md)`".into(),
                    );
                }
                Some(_) => {}
            }
        }
        if it.kind == "web-screen" && !has_word(&low, "offline") {
            out.push("say what happens when the device is offline".into());
        }
        for n in &it.mentions {
            if !has_word(&body, n) {
                out.push(format!("`{n}` is not explained anywhere on the page"));
            }
        }
    }
    if it.kind == "cli"
        && flag(&it.id).is_none()
        && !body.lines().any(|l| l.starts_with("Changes: "))
    {
        out.push(
            "say what the command changes, on a line of its own: `Changes: nothing, it only looks` or `Changes: ...`"
                .into(),
        );
    }
    if it.kind == "settings" && !has_word(&whole.to_lowercase(), "restart") {
        out.push("say whether a change needs a restart".into());
    }
    if let Some(name) = real_name(it) {
        let c = code(if found.section { whole } else { &body });
        // a command's own fact line is not an example of it
        if !c.blocks.iter().any(|b| has_word(b, &name)) {
            out.push(format!("no example uses `{name}`. Show it in a code block"));
        }
    }
    out.extend(names.unreal(it.kind, &it.id, &body));
    out
}

/// The text under `## part`, to the next heading of that level.
fn under(body: &str, part: &str) -> Option<String> {
    let mut found: Option<Vec<&str>> = None;
    let mut fenced = false;
    for l in body.lines() {
        // a `## ` in a code block is not a heading
        if l.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if !fenced && (l.starts_with("## ") || l.starts_with("# ")) {
            if found.is_some() {
                break;
            }
            if l.strip_prefix("## ")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case(part))
            {
                found = Some(Vec::new());
            }
        } else if let Some(v) = &mut found {
            v.push(l);
        }
    }
    found.map(|v| v.join("\n"))
}

/// The part is written as sections (a page's own text leaves them out).
fn has_sections(whole: &str, part: &str) -> bool {
    under(whole, part).is_some_and(|t| t.contains("<!-- gem:"))
}

/// Long enough texts, to find one that is nearly another thing's, word for
/// word. Each thing's own name is taken out first.
pub struct Copies(BTreeMap<String, BTreeSet<Vec<String>>>);

impl Copies {
    pub fn new(tree: &Tree, items: &[Item]) -> Copies {
        Copies(
            items
                .iter()
                .filter_map(|i| Some((i.key(), pieces(&tree.page(i)?.body, &i.id)?)))
                .collect(),
        )
    }

    /// The thing whose text is nearly the same as that of `it`.
    pub fn of(&self, it: &Item) -> Option<&str> {
        let mine = self.0.get(&it.key())?;
        self.0
            .iter()
            .filter(|(k, _)| **k != it.key())
            .find(|(_, other)| {
                let both = mine.intersection(other).count();
                both * 5 >= mine.union(other).count() * 4
            })
            .map(|(k, _)| k.as_str())
    }
}

/// Every run of four words, when there are 30 or more words to compare.
fn pieces(body: &str, id: &str) -> Option<BTreeSet<Vec<String>>> {
    let name: BTreeSet<String> = words(id).into_iter().collect();
    let w: Vec<String> = words(&without_fact(body))
        .into_iter()
        .filter(|w| !name.contains(w))
        .collect();
    (w.len() >= 30).then(|| w.windows(4).map(<[String]>::to_vec).collect())
}

/// What to fill in for a new thing: the required parts, with the code's own
/// line. Every open spot says `TODO: write`, so it cannot pass as it is.
pub fn outline(it: &Item) -> String {
    let section = layout::home(it).is_some();
    let title = match it.kind {
        "status" => it.id.split_once('.').map_or(it.id.as_str(), |(_, s)| s),
        "config-key" => it.id.split_once('.').map_or(it.id.as_str(), |(_, s)| s),
        _ => &it.id,
    };
    let mut s = format!("# {title}\n");
    if section {
        s = format!(
            "### {title}\n{}\n",
            flynnos_gem_pages::section::marker(it.kind, &it.id, &it.spec_hash(), None)
        );
    }
    let mut s = with_fact(&s, it);
    s += &format!("\n{TODO_MARK}: what it is or does, in one or two plain sentences.\n");
    let example = real_name(it).map(|n| format!("```\n{TODO_MARK}: an example with {n}\n```\n"));
    if section {
        if let Some(e) = example {
            s += &format!("\n{e}");
        }
        return s;
    }
    for part in parts(it.kind) {
        s += &format!("\n## {part}\n\n");
        match (*part, &example) {
            ("Example", Some(e)) => s += e,
            ("See also", _) => {
                s += &format!("{TODO_MARK}: links, like [task](../item-kind/task.md)\n")
            }
            ("Fields" | "What it needs", _) if !it.mentions.is_empty() => {
                for n in &it.mentions {
                    s += &format!("- `{n}`: {TODO_MARK}\n");
                }
            }
            _ => s += &format!("{TODO_MARK}\n"),
        }
    }
    s
}

/// What the second AI gets: how to judge, what the code says, and the page.
pub fn packet(file: &str, text: &str, tree: &Tree, items: &[Item]) -> String {
    let mut s = format!(
        "You did not write this page. Judge it for a reader who does not know FlynnOS.\n\n\
         1. Read only the PAGE below. Answer, from the page alone:\n\
         \x20  a. What is this, and when would you use it?\n\
         \x20  b. How exactly do you use it? Give one real example.\n\
         \x20  c. What can go wrong, and what do you do then?\n\
         \x20  d. For each section: what does it mean, in your own words?\n\
         2. Then read WHAT THE CODE SAYS and the code itself. Is every sentence of the page true?\n\
         3. Is there filler: a sentence that says nothing, or only repeats a name?\n\
         4. If a marker or the front matter says the text needed no change, do you agree?\n\n\
         Send the page back when an answer is missing or wrong, a sentence is not true, or there is\n\
         filler. Only when all is well: `gem-check --checked {file} --by <your model name>`.\n\n\
         ===== WHAT THE CODE SAYS =====\n"
    );
    for it in items.iter().chain(&layout::hosts()) {
        if tree.found.get(&it.path()).is_some_and(|f| f.file == file) {
            s += &format!("\n[{}]\n{}\n", it.key(), it.spec);
        }
    }
    s + &format!("\n===== PAGE ({file}) =====\n{text}")
}
