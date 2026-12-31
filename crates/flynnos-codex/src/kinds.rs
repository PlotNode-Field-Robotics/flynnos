//! The article kind and its fields (F-034, F-041, F-043).
//!
//! One kind, `article` (`CDX-n`). Every stored file belongs to an article (it
//! is an `attachment` link from the article to the blob), and what a file or a
//! source says is a **claim** on the article, marked source-says, flynn-saw,
//! tested or disputed, with the model, hardware revision and firmware it
//! applies to. Every text version is kept (the item's own history), and the
//! last [`KEEP_VERSIONS`] versions of each large file.

use flynnos_items::schema::{FieldSpec, FieldType, KindSpec};

pub const ARTICLE: &str = "article";
pub const PREFIX: &str = "CDX";

/// What sort of article it is (the editor's kind menu).
pub const TYPES: &[&str] = &[
    "manual",
    "job",
    "how-to",
    "reference",
    "note",
    "file",
    "words",
];
/// Who stands behind the words of a `words` article (Stage 3 §1.4): typed
/// under owner proof, written by an agent and confirmed under owner proof,
/// or an agent's record not yet confirmed.
pub const WORD_LABELS: &[&str] = &["owner", "owner_confirmed", "relayed"];
/// How sure a claim is, and where it comes from.
pub const MARKS: &[&str] = &["source-says", "flynn-saw", "tested", "disputed"];

/// Versions kept of each large file (F-041 #1).
pub const KEEP_VERSIONS: usize = 5;
/// A file this big (bytes) or bigger is "large": only its last
/// [`KEEP_VERSIONS`] versions are kept. Smaller files keep every version.
pub const LARGE_FILE: u64 = 1 << 20;
/// Longest body, notes and extracted file text (characters).
pub const MAX_BODY: usize = 64 * 1024;
pub const MAX_NOTES: usize = 16 * 1024;
pub const MAX_EXTRACT: usize = 32 * 1024;

fn text(max: usize) -> FieldType {
    FieldType::Text { max }
}

/// What a claim, or the article as a whole, applies to.
pub fn applies() -> FieldType {
    FieldType::Object {
        fields: vec![
            FieldSpec::new("model", text(80), false, "the model, EG4 6000XP"),
            FieldSpec::new("hw_rev", text(40), false, "the hardware revision, B"),
            FieldSpec::new(
                "firmware",
                text(40),
                false,
                "a firmware or a range, 3.2-3.4",
            ),
        ],
    }
}

fn claim() -> FieldType {
    FieldType::Object {
        fields: vec![
            FieldSpec::new(
                "id",
                text(8),
                false,
                "the claim's stable id, c1, c2, ...; set by the server, kept when sent back",
            ),
            FieldSpec::new("text", text(1000), true, "what is claimed"),
            FieldSpec::new(
                "mark",
                FieldType::Enum(MARKS.iter().map(|m| (*m).to_owned()).collect()),
                true,
                "source-says, flynn-saw, tested or disputed",
            ),
            FieldSpec::new(
                "applies",
                applies(),
                false,
                "model, hardware revision, firmware",
            ),
            FieldSpec::new(
                "source",
                text(300),
                false,
                "where it comes from: a page, a ticket, an article (manual p. 42, FT-88)",
            ),
            FieldSpec::new("at", FieldType::When, false, "when it was seen or tested"),
        ],
    }
}

fn extract() -> FieldType {
    FieldType::Object {
        fields: vec![
            FieldSpec::new("blob", text(80), true, "blob:sha256:<hex> of the file"),
            FieldSpec::new("text", text(MAX_EXTRACT), true, "the text pulled out of it"),
        ],
    }
}

fn article() -> KindSpec {
    KindSpec {
        name: ARTICLE.into(),
        prefix: PREFIX.into(),
        parent_kinds: Vec::new(),
        fields: vec![
            FieldSpec::new("title", text(160), true, "what it is called"),
            FieldSpec::new(
                "type",
                FieldType::Enum(TYPES.iter().map(|m| (*m).to_owned()).collect()),
                false,
                "manual, job, how-to, reference, note, file or words (the owner's verbatim words, in parts); default note",
            ),
            FieldSpec::new(
                "area",
                text(81),
                false,
                "where it files in the index: area or area.sub (solar.eg4)",
            ),
            FieldSpec::new("why", text(400), false, "why it is stored"),
            FieldSpec::new(
                "body",
                FieldType::Markdown { max: MAX_BODY },
                false,
                "the article, Markdown",
            ),
            FieldSpec::new(
                "notes",
                FieldType::Markdown { max: MAX_NOTES },
                false,
                "side notes",
            ),
            FieldSpec::new(
                "tags",
                FieldType::SlugList { max_items: 20 },
                false,
                "tags; get @codex/tags",
            ),
            FieldSpec::new(
                "need",
                FieldType::TextList {
                    max_items: 30,
                    max_len: 200,
                },
                false,
                "what you will need (a cable, a laptop, a file)",
            ),
            FieldSpec::new(
                "applies",
                applies(),
                false,
                "what the whole article applies to",
            ),
            FieldSpec::new(
                "claims",
                FieldType::List {
                    item: Box::new(claim()),
                    max_items: 100,
                },
                false,
                "what is claimed, each marked and with what it applies to",
            ),
            FieldSpec::new(
                "cover",
                text(200),
                false,
                "the attached picture shown as the cover, by file name; without it, the first attached",
            ),
            FieldSpec::new(
                "pinned",
                FieldType::Bool,
                false,
                "agents read pinned articles first (brief); Flynn's preferences",
            ),
            FieldSpec::new("favorite", FieldType::Bool, false, "starred by Flynn"),
            FieldSpec::new(
                "reviewed",
                FieldType::Int {
                    min: 1,
                    max: u32::MAX as i64,
                },
                false,
                "the version Flynn last read (I've read it); only Flynn sets it, with review_article",
            ),
            FieldSpec::new(
                "label",
                FieldType::Enum(WORD_LABELS.iter().map(|m| (*m).to_owned()).collect()),
                false,
                "words only: owner, owner_confirmed or relayed (default relayed)",
            ),
            FieldSpec::new(
                "file",
                text(120),
                false,
                "words only: the file name in the repo, unique among words articles",
            ),
            FieldSpec::new(
                "said_on",
                FieldType::When,
                false,
                "words only: the day the words were said",
            ),
            FieldSpec::new(
                "import_key",
                text(200),
                false,
                "where an import found it: repo:path#anchor",
            ),
            FieldSpec::new(
                "import_hash",
                text(64),
                false,
                "sha256 of the imported bytes",
            ),
            FieldSpec::new(
                "import_len",
                FieldType::Int {
                    min: 0,
                    max: 100_000_000,
                },
                false,
                "words only: how many bytes the stored parts hold",
            ),
            FieldSpec::new(
                "extracted",
                FieldType::List {
                    item: Box::new(extract()),
                    max_items: 20,
                },
                false,
                "text pulled out of the files, so search can find it; set by ingest",
            ),
        ],
    }
}

/// Every kind as the item store sees it.
pub fn kind_specs() -> Vec<KindSpec> {
    vec![article()]
}

/// Whether `s` is an area: `area` or `area.sub`, slugs.
pub fn valid_area(s: &str) -> bool {
    let mut n = 0;
    s.split('.').all(|p| {
        n += 1;
        n <= 3 && is_slug(p)
    })
}

pub fn is_slug(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 40
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// `blob:sha256:` and 64 lower-case hex digits.
pub fn valid_blob(s: &str) -> bool {
    s.strip_prefix("blob:sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
