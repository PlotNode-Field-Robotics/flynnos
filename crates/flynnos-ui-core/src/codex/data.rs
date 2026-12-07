//! What the Codex view knows about, as plain data (no layout).

/// How sure a claim is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    SourceSays,
    FlynnSaw,
    Tested,
    Disputed,
}

impl Mark {
    pub const ALL: [Mark; 4] = [
        Mark::SourceSays,
        Mark::FlynnSaw,
        Mark::Tested,
        Mark::Disputed,
    ];

    /// The word the store uses.
    pub fn word(self) -> &'static str {
        match self {
            Mark::SourceSays => "source-says",
            Mark::FlynnSaw => "flynn-saw",
            Mark::Tested => "tested",
            Mark::Disputed => "disputed",
        }
    }

    pub fn parse(s: &str) -> Option<Mark> {
        match s.trim().to_lowercase().as_str() {
            "source-says" | "source" | "says" => Some(Mark::SourceSays),
            "flynn-saw" | "saw" => Some(Mark::FlynnSaw),
            "tested" | "test" => Some(Mark::Tested),
            "disputed" | "dispute" => Some(Mark::Disputed),
            _ => None,
        }
    }

    /// The glyph the claim shows.
    pub fn glyph(self) -> &'static str {
        match self {
            Mark::SourceSays => "◆",
            Mark::FlynnSaw => "○",
            Mark::Tested => "●",
            Mark::Disputed => "▲",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mark::SourceSays => "source says",
            Mark::FlynnSaw => "Flynn saw",
            Mark::Tested => "tested",
            Mark::Disputed => "disputed",
        }
    }
}

/// One claim on an article.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub mark: Mark,
    pub text: String,
    /// `EG4 6000XP · hw rev B · fw 3.2-3.4`, empty for all.
    pub applies: String,
    pub source: String,
}

/// A row in a list: an article and a short note (`41×`, `2m · claude`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brief {
    pub id: String,
    pub title: String,
    pub note: String,
}

/// The landing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Landing {
    pub count: usize,
    pub claims: usize,
    pub files: usize,
    pub pinned: Vec<Brief>,
    pub favorites: Vec<Brief>,
    pub recent: Vec<Brief>,
    pub most_used: Vec<Brief>,
    /// Area and how many articles are in it, parents rolled up.
    pub index: Vec<(String, usize)>,
    /// Disputed claims waiting for a look: article id, title, claim text.
    pub disputed: Vec<(String, String, String)>,
    /// Uploaded files with no article yet.
    pub waiting_files: usize,
}

/// A search hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub marks: Vec<Mark>,
    pub applies: String,
    pub snippet: String,
    pub pinned: bool,
}

/// A stored file of an article.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRef {
    pub name: String,
    pub blob: String,
    pub size: u64,
    pub mime: String,
    pub versions: usize,
    pub caption: String,
}

/// A link out of an article.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRef {
    /// `AS-12`, `FT-88`, `CDX-4`, `url:...`.
    pub target: String,
    pub title: String,
}

/// An article as read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Article {
    pub id: String,
    pub version: u32,
    pub title: String,
    pub kind: String,
    pub area: String,
    pub why: String,
    pub body: String,
    pub notes: String,
    pub tags: Vec<String>,
    pub need: Vec<String>,
    pub applies: String,
    pub claims: Vec<Claim>,
    pub files: Vec<FileRef>,
    pub links: Vec<LinkRef>,
    pub favorite: bool,
    pub pinned: bool,
    /// `updated 2h ago by claude`.
    pub updated: String,
}

/// A possibly related article and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Related {
    pub id: String,
    pub title: String,
    pub why: String,
}

/// One version in the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub version: u32,
    pub when: String,
    pub by: String,
    pub what: String,
    pub reason: String,
}

/// What the editor saves: a new article (`id` is `None`) or a new version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub id: Option<String>,
    pub version: Option<u32>,
    pub title: String,
    pub kind: String,
    pub area: String,
    pub why: String,
    pub tags: Vec<String>,
    pub need: Vec<String>,
    pub applies: String,
    pub body: String,
    pub notes: String,
    pub claims: Vec<Claim>,
    /// Targets to link to (`AS-12`, `FT-88`, `CDX-4`).
    pub links: Vec<String>,
    /// Files to store with it (paths under the upload root). A file always
    /// comes with an article, so these are attached in the same call.
    pub files: Vec<String>,
}

/// A document the shared viewer shows on top of an article.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerDoc {
    pub title: String,
    pub subtitle: String,
    pub lines: Vec<String>,
}

/// Parses `a, b ,c` into trimmed non-empty words.
pub fn split_list(s: &str) -> Vec<String> {
    s.split([',', ';'])
        .map(|x| x.trim().to_owned())
        .filter(|x| !x.is_empty())
        .collect()
}

/// `tested | Rev B needs 10 s | EG4 6000XP rev B fw 3.2 | manual p. 42`, one
/// claim per line. A line that does not start with a mark is a `source-says`
/// claim of its whole text.
pub fn parse_claims(s: &str) -> Vec<Claim> {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let parts: Vec<&str> = l.split('|').map(str::trim).collect();
            match parts.first().and_then(|m| Mark::parse(m)) {
                Some(mark) if parts.len() >= 2 => Claim {
                    mark,
                    text: parts[1].to_owned(),
                    applies: parts.get(2).copied().unwrap_or("").to_owned(),
                    source: parts.get(3).copied().unwrap_or("").to_owned(),
                },
                _ => Claim {
                    mark: Mark::SourceSays,
                    text: l.to_owned(),
                    applies: String::new(),
                    source: String::new(),
                },
            }
        })
        .collect()
}

/// The text the claims editor shows for these claims.
pub fn claims_text(c: &[Claim]) -> String {
    c.iter()
        .map(|c| {
            let mut s = format!("{} | {}", c.mark.word(), c.text);
            if !c.applies.is_empty() || !c.source.is_empty() {
                s += &format!(" | {}", c.applies);
            }
            if !c.source.is_empty() {
                s += &format!(" | {}", c.source);
            }
            s
        })
        .collect::<Vec<_>>()
        .join("\n")
}
