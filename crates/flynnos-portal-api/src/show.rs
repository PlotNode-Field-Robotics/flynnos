//! "Show me" (Portal stage 7, FT-283): which Portal pages Claude may put on
//! Flynn's open tab. Pure: no I/O, no clock.
//!
//! The rule (S-should-6, "Show me limits"): look-only, existing pages, never an
//! approval page or a page that acts on a tap. This is an **allowlist**: a path
//! is shown only when it is one of the exact shapes below, and anything else
//! (unknown, odd, encoded, too long) is refused. Nothing is normalised first:
//! a path that would need cleaning up is refused as it stands.
//!
//! Allowed:
//!
//! * the screens in [`SCREENS`] with no query (`/`, `/search`, `/assets`,
//!   `/github`, `/views`);
//! * `/views?...` with only the keys in [`VIEWS_KEYS`] and filter names
//!   (`[a-z][a-z0-9_]{0,31}`), each value length-capped and
//!   character-checked;
//! * `/i/<ID>` with a strict id (`[A-Z]{1,3}-[0-9]{1,12}`).
//!
//! Refused always: the router's paths in [`REFUSED`] (sign-in, enrol,
//! security, capture, the More menu, the extension authorize page, the index, review, the Notes placeholder, the Codex landing, Settings, Profile, Notifications, Devices and the not-yet-decided guides, work, loops and decisions screens), anything under [`REFUSED_PREFIXES`]
//! (`/approve`, `/approval`: the physical-OK page of stage 11 will live there
//! and the refusal holds before the page exists), a `sheet=` key, a fragment,
//! another origin or a scheme, `..` or any dot segment, `//`, a backslash, a
//! `%` (no encoded form is decoded or allowed), control characters, spaces,
//! anything not printable ASCII, and anything over [`MAX_PATH_BYTES`].
//!
//! **Lock-step:** the browser checks the same list again before it moves a tab
//! (`web/src/lib/followAllowed.ts`, `followAllowed`). A test reads that file
//! and the screen files (`web/src/screens/*.json`, each says `show`): a
//! screen that is neither allowed here nor listed in [`REFUSED`] fails CI, and
//! so does a difference between the lists. The shared case table
//! (`show_cases.json`, beside this file) runs against both.

/// The longest path a show may carry, in bytes.
pub const MAX_PATH_BYTES: usize = 200;
/// The longest label shown, in characters (longer is cut).
pub const MAX_LABEL_CHARS: usize = 80;
/// The longest query value, in bytes.
pub const MAX_VALUE_BYTES: usize = 64;
/// The most query parameters on `/views`.
pub const MAX_PARAMS: usize = 8;

/// The screens a show may open, as exact paths. Keep in lock-step with
/// `FOLLOW_SCREENS` in `web/src/lib/followAllowed.ts` and with the screen files
/// that say `"show": "allowed"` (a test compares them).
pub const SCREENS: &[&str] = &["/", "/search", "/assets", "/github", "/views"];

/// The router's paths a show never opens, and why. Keep in lock-step with the
/// screen files that say `"show": "refused"` (a test compares them; the
/// browser's allowlist needs no copy). Only a new screen that is refused adds
/// a line here: build.rs and `include!` are forbidden by the one-writer scan.
pub const REFUSED: &[(&str, &str)] = &[
    ("/signin", "sign-in: a passkey prompt acts on a tap"),
    ("/enrol", "enrol: adds a passkey"),
    (
        "/security",
        "passkeys, sessions, agent tokens and sign-out act on a tap",
    ),
    ("/capture", "a write box: a tap files what is in it"),
    (
        "/more",
        "a menu with nothing to look at, one tap from Security",
    ),
    (
        "/ext/authorize",
        "the extension's authorize page: a tap hands out a scoped token",
    ),
    (
        "/index",
        "the all-screens page: a tap sets this device's start page",
    ),
    ("/review", "confirming, rejecting and undoing act on a tap"),
    ("/changes", "undo acts on a tap"),
    (
        "/categories",
        "adding, renaming and hiding categories act on a tap",
    ),
    (
        "/help",
        "not allowed yet: a look-only follow of it has not been decided",
    ),
    (
        "/work",
        "not allowed yet: a look-only follow of it has not been decided",
    ),
    ("/kora", "snoozing a notice acts on a tap"),
    (
        "/loops",
        "not allowed yet: a look-only follow of it has not been decided",
    ),
    (
        "/decisions",
        "not allowed yet: a look-only follow of it has not been decided",
    ),
    (
        "/notes",
        "a placeholder until stage 4: nothing on it to show",
    ),
    (
        "/codex",
        "not allowed yet: a look-only follow of it has not been decided",
    ),
    (
        "/settings",
        "a menu with nothing to look at, one tap from Security",
    ),
    ("/profile", "theme and side-menu choices act on a tap"),
    (
        "/notifications",
        "an approval row opens the Face ID page on a tap",
    ),
    (
        "/devices",
        "addresses, logins and the commands run on Flynn's own machines",
    ),
    (
        "/guides",
        "not allowed yet: a look-only follow of it has not been decided",
    ),
    (
        "/now",
        "not allowed yet: a look-only follow of it has not been decided",
    ),
];

/// Path prefixes that are refused whatever follows (compared without case).
/// Keep in lock-step with `FOLLOW_REFUSED_PREFIXES` in
/// `web/src/lib/followAllowed.ts`.
pub const REFUSED_PREFIXES: &[&str] = &["/approve", "/approval"];

/// The fixed query keys `/views` reads (besides filter names). Keep in
/// lock-step with `VIEWS_KEYS` in `web/src/lib/followAllowed.ts`.
pub const VIEWS_KEYS: &[&str] = &["kind", "view", "sort", "dir", "q", "month"];

/// Which screen a checked path opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Home,
    Search,
    Assets,
    Github,
    Views,
    Item,
}

/// A path that passed [`check`]: exactly the text that was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    screen: Screen,
    path: String,
}

impl Route {
    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

/// Why a path is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    TooLong,
    /// A control character, space, backslash, `%`, or anything not
    /// printable ASCII.
    BadCharacter,
    /// A scheme, another origin, `//`, or not starting with `/`.
    NotAPath,
    /// `.` or `..` (or any segment starting with a dot).
    DotSegment,
    Fragment,
    /// A `sheet=` key: sheets are where things are done.
    Sheet,
    /// Under `/approve` or `/approval`.
    Approval,
    /// A router path listed in [`REFUSED`].
    Refused,
    /// `/i/` with an id that is not `[A-Z]{1,3}-[0-9]{1,12}`.
    BadId,
    /// A query that is not allowed on this path, or a key or value that is
    /// not allowed.
    BadQuery,
    /// Not a path this list knows.
    Unknown,
}

impl Refusal {
    /// A short code for logs and counts.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::Empty => "empty",
            Refusal::TooLong => "too_long",
            Refusal::BadCharacter => "bad_character",
            Refusal::NotAPath => "not_a_path",
            Refusal::DotSegment => "dot_segment",
            Refusal::Fragment => "fragment",
            Refusal::Sheet => "sheet",
            Refusal::Approval => "approval",
            Refusal::Refused => "refused",
            Refusal::BadId => "bad_id",
            Refusal::BadQuery => "bad_query",
            Refusal::Unknown => "unknown",
        }
    }
}

/// Check one path against the allowlist.
pub fn check(path: &str) -> Result<Route, Refusal> {
    if path.is_empty() {
        return Err(Refusal::Empty);
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(Refusal::TooLong);
    }
    // printable ASCII only: no control characters, no space, no DEL, nothing
    // non-ASCII; no backslash (some parsers read it as `/`); no `%` (nothing
    // encoded is decoded or allowed)
    if !path
        .bytes()
        .all(|b| (0x21..=0x7e).contains(&b) && b != b'\\' && b != b'%')
    {
        return Err(Refusal::BadCharacter);
    }
    if path.contains('#') {
        return Err(Refusal::Fragment);
    }
    // a path on this origin: one leading slash, never `//` (another origin)
    if !path.starts_with('/') || path.contains("//") {
        return Err(Refusal::NotAPath);
    }
    let (p, query) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path, None),
    };
    if p.contains("/.") {
        return Err(Refusal::DotSegment);
    }
    let lower = p.to_ascii_lowercase();
    if REFUSED_PREFIXES.iter().any(|pre| lower.starts_with(pre)) {
        return Err(Refusal::Approval);
    }
    if let Some(q) = query
        && q.split('&').any(|kv| {
            kv.split('=')
                .next()
                .unwrap_or("")
                .eq_ignore_ascii_case("sheet")
        })
    {
        return Err(Refusal::Sheet);
    }
    if REFUSED
        .iter()
        .any(|(r, _)| lower == *r || lower.starts_with(&format!("{r}/")))
    {
        return Err(Refusal::Refused);
    }
    let route = |screen| {
        Ok(Route {
            screen,
            path: path.to_string(),
        })
    };
    if let Some(id) = p.strip_prefix("/i/") {
        if !item_id(id) {
            return Err(Refusal::BadId);
        }
        if query.is_some() {
            return Err(Refusal::BadQuery);
        }
        return route(Screen::Item);
    }
    let screen = match p {
        "/" => Screen::Home,
        "/search" => Screen::Search,
        "/assets" => Screen::Assets,
        "/github" => Screen::Github,
        "/views" => Screen::Views,
        _ => return Err(Refusal::Unknown),
    };
    match (screen, query) {
        (_, None) => route(screen),
        (Screen::Views, Some(q)) if views_query(q) => route(screen),
        _ => Err(Refusal::BadQuery),
    }
}

/// `[A-Z]{1,3}-[0-9]{1,12}`, as the router reads an item address.
fn item_id(id: &str) -> bool {
    let Some((pre, num)) = id.split_once('-') else {
        return false;
    };
    (1..=3).contains(&pre.len())
        && pre.bytes().all(|b| b.is_ascii_uppercase())
        && (1..=12).contains(&num.len())
        && num.bytes().all(|b| b.is_ascii_digit())
}

/// A filter name: `[a-z][a-z0-9_]{0,31}`.
fn filter_name(k: &str) -> bool {
    let mut b = k.bytes();
    k.len() <= 32
        && b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// A plain value: `[A-Za-z0-9._:+-]{1,64}` (`+` is a space in a query).
fn plain_value(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= MAX_VALUE_BYTES
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'+' | b'-'))
}

/// `YYYY-MM` with a month 01 to 12.
fn month(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() == 7
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..].iter().all(u8::is_ascii_digit)
        && matches!(
            &v[5..],
            "01" | "02" | "03" | "04" | "05" | "06" | "07" | "08" | "09" | "10" | "11" | "12"
        )
}

fn views_query(q: &str) -> bool {
    let pairs: Vec<&str> = q.split('&').collect();
    if pairs.len() > MAX_PARAMS {
        return false;
    }
    let mut seen: Vec<&str> = Vec::new();
    for kv in pairs {
        let Some((k, v)) = kv.split_once('=') else {
            return false;
        };
        if seen.contains(&k) || v.contains('=') {
            return false;
        }
        seen.push(k);
        let ok = match k {
            "dir" => v == "asc" || v == "desc",
            "month" => month(v),
            _ if VIEWS_KEYS.contains(&k) || filter_name(k) => plain_value(v),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Bidirectional and invisible formatting characters, stripped from a label
/// like control characters (they can make text read differently than it is).
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}'
        | '\u{200B}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}'
        | '\u{2066}'..='\u{2069}'
        | '\u{FEFF}')
}

/// The label as it may be shown: control and invisible formatting characters
/// dropped, runs of white space made one space, trimmed, cut to
/// [`MAX_LABEL_CHARS`]. It is plain text to the page (never HTML); this only
/// keeps it short and honest to read. Keep in lock-step with `cleanLabel` in
/// `web/src/lib/followAllowed.ts`.
pub fn clean_label(label: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in label.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if c.is_control() || invisible(c) {
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    out.chars()
        .take(MAX_LABEL_CHARS)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// One show: a checked route and a cleaned label. Only [`ShowRequest::new`]
/// makes one, so whatever carries a `ShowRequest` carries an allowed path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShowRequest {
    route: Route,
    label: String,
}

impl ShowRequest {
    /// Check `path`, clean `label`.
    pub fn new(path: &str, label: &str) -> Result<ShowRequest, Refusal> {
        Ok(ShowRequest {
            route: check(path)?,
            label: clean_label(label),
        })
    }

    pub fn path(&self) -> &str {
        self.route.path()
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}
