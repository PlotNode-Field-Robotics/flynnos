//! GEM pages over `get` (U-3, #78): `get {"ids":["@gem"]}` lists the pages
//! and `get {"ids":["@gem/<kind>/<slug>"]}` reads one. The pages are the
//! files of `docs/gem`, embedded when this binary was built (the `flynnos-gem-pages` crate), so
//! they are the ones written for exactly this code. Read-only, offline, no
//! store access. (The lists `gem-check` reads are in `gem.rs`.)

use std::sync::LazyLock;

use flynnos_gem_pages::{PAGES, section};
use serde_json::{Value, json};

/// The registry id of the page list.
pub const INDEX: &str = "@gem";
/// The prefix of one page's id: `@gem/<kind>/<slug>`.
pub const PAGE_PREFIX: &str = "@gem/";

/// A page past this size is cut (a page is a few KB; this is a guard).
const MAX_BODY: usize = 64 * 1024;

/// One thing's help: a page of its own, or a section of a bigger page.
#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub kind: String,
    pub slug: String,
    pub id: String,
    pub summary: String,
    pub spec_hash: String,
    /// The text under the front matter, or the section's own text.
    pub body: String,
    /// Still the generated placeholder (nobody has written it yet).
    pub stub: bool,
    /// `kind/slug` of the page this is a section of.
    pub part_of: Option<String>,
    /// The sections inside this page, in order: `kind/slug` and heading.
    pub sections: Vec<(String, String)>,
}

const STUB: &str = "TODO: write";

/// A page file: the page itself first, then each of its sections. A file
/// without front matter has its slug as id and no summary.
pub fn parse(kind: &str, slug: &str, text: &str) -> Vec<Page> {
    let (mut id, mut summary, mut hash) = (slug.to_string(), String::new(), String::new());
    // the same page with Windows line endings, as `gem-check` reads it
    let text = &text.replace("\r\n", "\n");
    let mut body = text.as_str();
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---")
    {
        for line in rest[..end].lines() {
            if let Some((k, v)) = line.split_once(':') {
                let v = v.trim().to_string();
                match k.trim() {
                    "id" => id = v,
                    "summary" => summary = v,
                    "spec_hash" => hash = v,
                    _ => {}
                }
            }
        }
        body = rest[end + 4..].trim_start_matches('\n');
    }
    let split = section::split(body);
    let home = format!("{kind}/{slug}");
    let sections = split
        .sections
        .iter()
        .map(|s| {
            (
                format!("{}/{}", s.kind, section::slug(&s.id)),
                s.title.clone(),
            )
        })
        .collect();
    let parts = split.sections.into_iter().map(|s| Page {
        slug: section::slug(&s.id),
        summary: first_paragraph(&s.body),
        stub: s.body.contains(STUB),
        kind: s.kind,
        id: s.id,
        spec_hash: s.hash,
        body: s.body,
        part_of: Some(home.clone()),
        sections: Vec::new(),
    });
    let mut out = vec![Page {
        kind: kind.into(),
        slug: slug.into(),
        id,
        summary,
        spec_hash: hash,
        stub: split.own.contains(STUB),
        body: split.shown,
        part_of: None,
        sections,
    }];
    out.extend(parts);
    out
}

/// The lines `gem-check` writes from the code, straight under a heading. They
/// give the syntax or the default, not what the thing does.
const CODE_LINES: [&str; 4] = ["Use:", "Value:", "Address:", "Writes:"];

/// A section has no front matter: its summary is its first paragraph, on one
/// line. A section that opens with a code line takes the first sentence of
/// the prose after it instead.
fn first_paragraph(body: &str) -> String {
    let mut lines = body.lines().skip(1).map(str::trim_end).peekable();
    let mut paragraphs = std::iter::from_fn(|| {
        while lines.next_if(|l| l.is_empty()).is_some() {}
        lines.peek()?;
        let p: Vec<&str> = std::iter::from_fn(|| lines.next_if(|l| !l.is_empty())).collect();
        Some(p.join(" "))
    });
    let is_code_line = |p: &str| CODE_LINES.iter().any(|c| p.starts_with(c));
    let first = paragraphs.next().unwrap_or_default();
    if !is_code_line(&first) {
        return first;
    }
    match paragraphs.find(|p| !is_code_line(p)) {
        // a table, a code block or an unwritten part says nothing
        Some(p) if !p.starts_with('|') && !p.starts_with("```") && !p.starts_with(STUB) => {
            let (mut sentence, rest) = split_sentence(&p);
            // an option's text opens by naming its command: go one further
            if sentence.starts_with("Belongs to ") && !rest.is_empty() {
                sentence = split_sentence(rest).0;
            }
            sentence.to_string()
        }
        _ => first,
    }
}

/// The first sentence of `text` and what follows it. A sentence ends at `.`,
/// `!` or `?` before a space and a capital or a code span.
fn split_sentence(text: &str) -> (&str, &str) {
    for (i, mark) in text.match_indices(['.', '!', '?']) {
        let (head, tail) = text.split_at(i + mark.len());
        let Some(next) = tail.strip_prefix(' ') else {
            continue;
        };
        if next.starts_with(|c: char| c.is_uppercase() || c == '`')
            && !head.ends_with("e.g.")
            && !head.ends_with("i.e.")
        {
            return (head, next);
        }
    }
    (text, "")
}

/// Every page and section, sorted by kind then slug. Built once: the files
/// are part of this binary.
static ALL: LazyLock<Vec<Page>> = LazyLock::new(|| {
    let mut v: Vec<Page> = PAGES.iter().flat_map(|(k, s, t)| parse(k, s, t)).collect();
    v.sort_by(|a, b| (&a.kind, &a.slug).cmp(&(&b.kind, &b.slug)));
    v
});

/// Every page and section (the terminal reader uses this too).
pub fn all() -> &'static [Page] {
    &ALL
}

/// `get @gem`: every page's and section's kind, slug, id and summary, and the
/// counts. A section says which page it is `part_of`.
pub fn index() -> Value {
    let mut kinds: std::collections::BTreeMap<&str, u64> = Default::default();
    let (mut stubs, mut sections) = (0u64, 0u64);
    let list: Vec<Value> = ALL
        .iter()
        .map(|p| {
            *kinds.entry(&p.kind).or_default() += 1;
            stubs += u64::from(p.stub);
            let mut row = json!({"kind": p.kind, "slug": p.slug, "id": p.id, "summary": p.summary, "stub": p.stub});
            if let Some(home) = &p.part_of {
                sections += 1;
                row["part_of"] = json!(home);
            }
            row
        })
        .collect();
    json!({
        "count": list.len(),
        "sections": sections,
        "stubs": stubs,
        "kinds": kinds,
        "pages": list,
        "next": "get @gem/<kind>/<slug> reads one page or section (up to 50 per call)",
    })
}

/// Rows in one `@gem/<kind>` listing before it says where the next begins.
const KIND_PAGE: usize = 100;
/// Rows in one `@gem/search/<words>` answer.
const SEARCH_ROWS: usize = 20;

/// One row of a listing or a search: where to read it and what it is.
fn row(p: &Page) -> Value {
    let mut r = json!({"id": format!("{PAGE_PREFIX}{}/{}", p.kind, p.slug), "slug": p.slug, "summary": p.summary});
    if let Some(home) = &p.part_of {
        r["part_of"] = json!(home);
    }
    r
}

/// `get @gem/<kind>` (FT-976): the pages and sections of one kind, from the
/// start; `@gem/<kind>@<n>` goes on from row n. `None` when no page has that
/// kind.
pub fn kind_list(id: &str) -> Option<Value> {
    let rest = id.strip_prefix(PAGE_PREFIX)?;
    let (kind, from) = match rest.split_once('@') {
        Some((k, n)) => (k, n.parse::<usize>().ok()?),
        None => (rest, 0),
    };
    if kind.is_empty() || kind.contains('/') {
        return None;
    }
    let rows: Vec<&Page> = ALL.iter().filter(|p| p.kind == kind).collect();
    if rows.is_empty() {
        return None;
    }
    let total = rows.len();
    let shown: Vec<Value> = rows
        .iter()
        .skip(from)
        .take(KIND_PAGE)
        .map(|p| row(p))
        .collect();
    let end = from + shown.len();
    let mut v = json!({"kind": kind, "count": total, "from": from, "pages": shown});
    if end < total {
        v["next"] = json!(format!("{PAGE_PREFIX}{kind}@{end}"));
    }
    Some(v)
}

/// `get @gem/search/<words>` (FT-976): the pages and sections whose slug,
/// summary or text hold every word (case ignored); a slug or summary hit
/// comes before a text hit. The words are split on spaces and `+`.
pub fn search(id: &str) -> Option<Value> {
    let words = id.strip_prefix("@gem/search/")?;
    let words: Vec<String> = words
        .split(|c: char| c == '+' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        return None;
    }
    let mut hits: Vec<(bool, &Page)> = ALL
        .iter()
        .filter_map(|p| {
            let head = format!("{} {}", p.slug, p.summary).to_lowercase();
            let body = p.body.to_lowercase();
            words
                .iter()
                .all(|w| head.contains(w) || body.contains(w))
                .then(|| (words.iter().all(|w| head.contains(w)), p))
        })
        .collect();
    hits.sort_by_key(|(in_head, _)| !*in_head);
    let total = hits.len();
    let rows: Vec<Value> = hits.iter().take(SEARCH_ROWS).map(|(_, p)| row(p)).collect();
    let mut v = json!({"words": words, "count": total, "pages": rows});
    if total > SEARCH_ROWS {
        v["more"] = json!("add a word to narrow it; only the first 20 are listed");
    }
    Some(v)
}

/// The key (`kind/slug`) of the page that holds `kind/slug`: the page itself,
/// or the page a section is part of. A name that is no page at all is its own
/// home, so a mark on a page that is gone can still be told apart. Marks sit
/// on the home page, so an old name or a section leads to the same marks.
pub fn home_key(kind: &str, slug: &str) -> String {
    match ALL.iter().find(|p| p.kind == kind && p.slug == slug) {
        Some(p) => p
            .part_of
            .clone()
            .unwrap_or_else(|| format!("{}/{}", p.kind, p.slug)),
        None => format!("{kind}/{slug}"),
    }
}

/// The home page of `@gem/<kind>/<slug>` (the page itself, or the page a
/// section is part of), with its key. `None` when there is no such page.
pub fn home_of_id(id: &str) -> Option<(String, &'static Page)> {
    let (kind, slug) = id.strip_prefix(PAGE_PREFIX)?.split_once('/')?;
    ALL.iter().find(|p| p.kind == kind && p.slug == slug)?;
    let key = home_key(kind, slug);
    let (hk, hs) = key.split_once('/')?;
    let home = ALL
        .iter()
        .find(|p| p.part_of.is_none() && p.kind == hk && p.slug == hs)?;
    Some((key, home))
}

/// `get @gem/<kind>/<slug>`: one page with all its sections, or only the one
/// section asked for. `None` when there is none.
pub fn page(id: &str) -> Option<Value> {
    let rest = id.strip_prefix(PAGE_PREFIX)?;
    let (kind, slug) = rest.split_once('/')?;
    let p = ALL.iter().find(|p| p.kind == kind && p.slug == slug)?;
    let mut body = p.body.as_str();
    let mut cut = false;
    if body.len() > MAX_BODY {
        let mut i = MAX_BODY;
        while !body.is_char_boundary(i) {
            i -= 1;
        }
        body = &body[..i];
        cut = true;
    }
    let mut v = json!({
        "kind": p.kind, "slug": p.slug, "id": p.id, "summary": p.summary,
        "spec_hash": p.spec_hash, "stub": p.stub, "body": body, "truncated": cut,
    });
    if let Some(home) = &p.part_of {
        v["part_of"] = json!(home);
    }
    if !p.sections.is_empty() {
        v["sections"] = p
            .sections
            .iter()
            .map(|(page, title)| json!({"page": page, "title": title}))
            .collect();
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_lists_and_search_finds() {
        let l = kind_list("@gem/mcp-tool").unwrap();
        assert!(l["count"].as_u64().unwrap() > 1, "{l}");
        assert!(
            l["pages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == "@gem/mcp-tool/get")
        );
        assert!(kind_list("@gem/nokind").is_none());
        assert!(kind_list("@gem/mcp-tool/get").is_none());
        let past = kind_list("@gem/mcp-tool@99999").unwrap();
        assert_eq!(past["pages"], json!([]));
        let s = search("@gem/search/get+items").unwrap();
        assert!(s["count"].as_u64().unwrap() >= 1, "{s}");
        assert!(search("@gem/search/").is_none());
        assert_eq!(search("@gem/search/zzqxnotaword").unwrap()["count"], 0);
    }

    #[test]
    fn parses_front_matter_and_body() {
        let t = "---\nid: get\nkind: mcp-tool\nsummary: Get items\nspec_hash: abc\n---\n\n# get\n\nText.\n";
        let all = parse("mcp-tool", "get", t);
        assert_eq!(all.len(), 1);
        let p = &all[0];
        assert_eq!((p.id.as_str(), p.summary.as_str()), ("get", "Get items"));
        assert_eq!(p.spec_hash, "abc");
        assert_eq!(p.body, "# get\n\nText.\n");
        assert!(!p.stub);
        let bare = parse("k", "s", "no front matter\nTODO: write").remove(0);
        assert_eq!(bare.id, "s");
        assert_eq!(parse("mcp-tool", "get", &t.replace('\n', "\r\n")), all);
        assert!(bare.stub);
        assert_eq!(bare.body, "no front matter\nTODO: write");
    }

    #[test]
    fn a_section_is_read_alone_and_its_page_whole() {
        let t = "---\nid: bug\nkind: item-kind\nsummary: A bug\nspec_hash: abc\n---\n\n# bug\n\n## Statuses\n\n### new\n<!-- gem: status/bug.new | d1 -->\n\nJust in, and\nnot checked.\n\n### fixed\n<!-- gem: status/bug.fixed | d2 -->\n\nTODO: write\n";
        let all = parse("item-kind", "bug", t);
        assert_eq!(all.len(), 3);
        assert!(all[0].body.contains("Just in") && !all[0].body.contains("<!--"));
        assert!(!all[0].stub, "an unfinished section does not mark its page");
        assert_eq!(
            all[0].sections,
            [
                ("status/bug.new".to_string(), "new".to_string()),
                ("status/bug.fixed".to_string(), "fixed".to_string())
            ]
        );
        let new = &all[1];
        assert_eq!(
            (new.kind.as_str(), new.slug.as_str()),
            ("status", "bug.new")
        );
        assert_eq!(new.part_of.as_deref(), Some("item-kind/bug"));
        assert_eq!(new.summary, "Just in, and not checked.");
        assert_eq!(new.spec_hash, "d1");
        assert_eq!(new.body, "### new\n\nJust in, and\nnot checked.\n\n");
        assert!(all[2].stub);
    }

    #[test]
    fn a_section_summary_says_more_than_its_code_line() {
        let of = |text: &str| first_paragraph(&format!("### x\n\n{text}\n"));
        assert_eq!(
            of("Use: `demo run`\n\nRuns the demo, e.g. `a.b`, once\nand stops. Then more."),
            "Runs the demo, e.g. `a.b`, once and stops."
        );
        assert_eq!(
            of("Value: a number, 3 if not set\n\n\nHow many tries. More."),
            "How many tries."
        );
        assert_eq!(
            of("Use: `--demo`\n\nBelongs to `demo run`. Skips the question."),
            "Skips the question."
        );
        // with no prose after it, the code line is all there is
        assert_eq!(of("Use: `demo`"), "Use: `demo`");
        assert_eq!(of("Use: `demo`\n\n```\ndemo\n```"), "Use: `demo`");
        assert_eq!(of("Use: `demo`\n\nTODO: write"), "Use: `demo`");
        // every embedded section that has prose shows it
        for p in all().iter().filter(|p| p.part_of.is_some()) {
            assert!(
                !CODE_LINES.iter().any(|c| p.summary.starts_with(c)),
                "{}/{}: {}",
                p.kind,
                p.slug,
                p.summary
            );
        }
    }

    #[test]
    fn the_embedded_bug_page_holds_its_statuses() {
        let bug = page("@gem/item-kind/bug").unwrap();
        assert!(bug["sections"].as_array().unwrap().len() >= 7);
        let one = page("@gem/status/bug.fixing").unwrap();
        assert_eq!(one["part_of"], "item-kind/bug");
        let body = one["body"].as_str().unwrap();
        assert!(body.starts_with("### fixing") && !body.contains("### new"));
        assert!(bug["body"].as_str().unwrap().contains(body));
    }

    #[test]
    fn the_embedded_pages_are_listed_and_readable() {
        let ix = index();
        let n = ix["count"].as_u64().unwrap();
        assert!(n > 100, "the repository's pages are embedded: {n}");
        assert_eq!(ix["pages"].as_array().unwrap().len() as u64, n);
        // a page read matches its index row
        let row = ix["pages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["kind"] == "mcp-tool" && r["slug"] == "get")
            .expect("the get tool has a page");
        let p = page("@gem/mcp-tool/get").unwrap();
        assert_eq!(p["id"], row["id"]);
        assert!(p["body"].as_str().unwrap().contains("# get"));
        assert_eq!(p["truncated"], false);
        assert!(!p["body"].as_str().unwrap().starts_with("---"));
    }

    #[test]
    fn a_section_and_an_old_name_have_their_pages_home() {
        assert_eq!(home_key("status", "bug.fixing"), "item-kind/bug");
        assert_eq!(home_key("item-kind", "bug"), "item-kind/bug");
        assert_eq!(home_key("item-kind", "no-such"), "item-kind/no-such");
        let (key, home) = home_of_id("@gem/status/bug.fixing").unwrap();
        assert_eq!((key.as_str(), home.slug.as_str()), ("item-kind/bug", "bug"));
        assert!(home_of_id("@gem/status/no-such").is_none());
        assert!(home_of_id("@system").is_none());
    }

    #[test]
    fn unknown_or_malformed_ids_are_none() {
        for id in [
            "@gem/mcp-tool/no-such",
            "@gem/nokind/get",
            "@gem/mcp-tool",
            "@gem/",
            "@gem/../../etc/passwd",
            "@gem/mcp-tool/get/extra",
            "@device/x",
        ] {
            assert!(page(id).is_none(), "{id}");
        }
    }
}
