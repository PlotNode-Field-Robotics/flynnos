//! The scrubber: removes secrets and private details from a log line before
//! anything leaves a device (design v2 section 3, step 2).
//!
//! What it removes, in this order:
//!
//! 1. terminal escape sequences and other control characters (tab and
//!    newline are kept); then **encoded runs**: a run of non-space text
//!    that holds percent-encoding (`%2F`), JSON `\uXXXX` escapes, Unicode
//!    look-alike letters (Cyrillic `а` for `a`), full-width letters or
//!    zero-width characters is decoded and folded to ASCII, scrubbed on its
//!    own, and replaced by that scrubbed form when a rule other than the
//!    address rules fired on it (a folded token read as an e-mail address
//!    counts). A line with look-alikes is first folded whole, since a
//!    secret may span spaces (`-----BEGIN PRIVАTE KEY-----`). Text with
//!    nothing to hide stays as it was. Decoding nests at
//!    most [`MAX_DEPTH`] levels (a percent-encoded base64 token, say);
//! 2. private key blocks (`-----BEGIN ... PRIVATE KEY-----` to its end, or
//!    to the end of the text when the block is cut off). The scrubber
//!    remembers an open block across calls, so a caller that scrubs **line
//!    by line** gets the BEGIN line, every body line and the END line
//!    redacted (see [`Scrubber`]). Inside an open block only key body lines
//!    are redacted (one token of base64, the header lines of an encrypted
//!    key, a blank line, also behind text like what stood in front of the
//!    marker); other lines of that writer are scrubbed as usual and then
//!    lose every base64 run that is not a word or a number, and
//!    [`MAX_PEM_GAP`] of them in a row end the block (FT-1561). A caller
//!    with several writers names each one ([`Scrubber::scrub_stream`]), so
//!    that one writer's open block or split secret is not another's; only a
//!    bare key body line is hidden for every writer while any block is open,
//!    unless it reads as one ordinary word;
//! 3. credentials in URLs (`scheme://user:pass@`, `scheme://:pass@`; the
//!    password may hold `/`, but `host:8443/path@x` is a port and path),
//!    `user:pass@host.domain` with no scheme (pip, cargo and scp style), and
//!    a credential-like token straight after `scheme://` in the host or
//!    user part (`redis://<base64>`, `https://<token>@host`); a plain host
//!    name and the URL path are kept. In front of an `@`, every segment but
//!    the last is part of the credential, a plain one too
//!    (`<base64>/2dvdwp/<base64>@host`, FT-1350). A user part holding a
//!    character an e-mail address does not (`~ ! = ,`) goes whole
//!    (FT-1445), and so does one with a password's symbol in it
//!    (`Summer2024!pass@host.example`);
//! 4. JSON Web Tokens, GitHub tokens, AWS access key ids, Slack tokens and
//!    `sk-` style API keys, also when glued to a short option
//!    (`mysql -pAKIA...`) or after `_`; base64 characters glued straight
//!    on after one (`<jwt>/K6qq...`) go with it;
//! 5. `Authorization:` header values (`Bearer`, `Basic`, `Token`, or no
//!    scheme at all), and any other `Bearer` / `Basic` value, also as
//!    `bearer=x` or `basic: x`;
//! 6. secret key/value pairs: `password=`, `"accessToken": "..."`,
//!    `DBPASSWORD=`, `--token x` and similar (the key stays, the value goes,
//!    quoted values whole). Key names are matched case-insensitively on
//!    their parts, so camelCase, snake_case, kebab-case and run-together
//!    names all count. JSON inside a string (`{\"password\":\"x\"}`, any
//!    number of backslashes) counts too. A password glued to `-p`
//!    (`mysql -pVALUE`) goes after a password-taking command (`mysql`,
//!    `mysqldump`, `sshpass` and kin), or anywhere when it looks like a
//!    password rather than a compiler flag or a port (`-pthread`, `-p2222`
//!    stay). In prose (`with password Xy7...`, `API key: ...`), the word after `password`,
//!    `secret`, `token` or `api key` goes when it has three or more letters
//!    and a digit, or looks random (after `password` from 6 characters, after
//!    the others from 8). A few words may sit between the cue and the colon
//!    (`secret found in: X`, `password for api key: X`); then a random-looking
//!    token goes, and after any cue but `token` so does a value of 4 or more
//!    characters that has a digit and a letter or a symbol (`Xy7kQ2p`,
//!    `p@ss!`) and is not a number, a number with a unit (`3600s`), a version
//!    (`v2.1.0`), a path or a plain word (FT-1338). `curl --user name:pass`,
//!    `-u name:pass` and `--proxy-user name:pass` lose the password when it
//!    reads as one (a digit with a letter, a symbol, both cases, a random
//!    token; not `1000:1000` or `www-data:www-data`, FT-1351). After a
//!    container command `-u` is a user and a group, so mixed case alone is
//!    no password there, except for a registry login or a `curl` or `wget`
//!    that command runs (FT-1389). In such a login (`docker login`, `curl`,
//!    `wget`) whatever follows `user:` goes, however short, also glued
//!    (`-uname:pass`). The login goes on over lines continued with `\`,
//!    also one call at a time. A value a rule
//!    in this group or in 5 removed, of 12 or more characters, goes from the
//!    rest of the line too: `"secret":"X"` and then `"header":"X"`, or
//!    `WebSocket X ... session token X` (FT-1340, FT-1352);
//!    After everything else has run, a last pass removes more, never less: a
//!    password-type key (`password`, `secret`, `pass`, `pw`, `psk`,
//!    `passcode` and names ending in them) loses a bare value up to the next
//!    white space, so `,;&}` inside it leave no tail; a quoted key (JSON), a
//!    URL query and a `;name=value` pair keep the next field (FT-1568). A
//!    `Cookie:` or `Set-Cookie:` value goes whole. A key that is exactly
//!    `pass` keeps a counter or a status word (`pass=12`, `first pass: ok`)
//!    (FT-1560);
//! 7. e-mail addresses (and, after rule 11, any front of a local part left
//!    over: no part of a long one shows; a random-looking run holding what
//!    no address has (`$`, `!`, `=`, ...) goes whole, a key name in front
//!    (`to=`) stays, FT-1445);
//! 8. user names in home paths (`/home/<user>`, `/Users/<user>`);
//! 9. IPv6 (including an embedded IPv4 such as `::ffff:192.0.2.1`) and IPv4
//!    addresses (also with leading zeros, `010.000.002.001`), each replaced
//!    by a placeholder that is stable for the life of the [`Scrubber`]
//!    (`<ip4:1>`, `<ip6:2>`), so "the same address again" is still visible;
//!    loopback and unspecified addresses are kept. Code such as
//!    `std::fmt::Display` is not an address and is left alone;
//! 10. MAC addresses;
//! 11. long high-entropy strings: hex of 32+ characters, and hex or
//!     base64 / base64url tokens of 20+ characters with enough entropy
//!     (see [`looks_secret`]; from 40 characters, 4.6 bits per character and
//!     a class change at 30% of them are enough even when a word-like run or
//!     two make the token read as an identifier, FT-1340, FT-1351), and
//!     base64 or hex that decodes to text in
//!     which any secret rule fires, or that is a `user:password` pair (HTTP
//!     Basic; the password with a letter and a digit, or both cases, or 8 or
//!     more letters of one case with 6 or more different, FT-1338) (an AWS key id, an `sk-` key, a private
//!     key block or `password=` in base64 or hex; base64 of upper-case
//!     letters and digits has too little entropy on its own). UUIDs, paths
//!     and ordinary identifiers are kept. A hash labelled with its
//!     algorithm (`sha256:...`, `SHA256:` for an SSH fingerprint) is kept
//!     only when it has that algorithm's digest length in hex or base64
//!     and does not decode to text: `sha256:` in front of 48 hex
//!     characters, or of hex-encoded text, is not a digest. A token with
//!     slashes is a path only when plain names hold at least half of it;
//!     in a path, a secret segment takes the random-looking segments
//!     around it along.
//!     **Ids meant to be seen are kept (FT-1169)**, by their label: a git
//!     commit id (40 hex digits) after `commit`, `commit hash`, `sha`,
//!     `revision` or `HEAD is now at`; a request, trace or span id (16 or 32
//!     hex digits) after `request_id`, `trace id`, `span-id` and the like,
//!     and a W3C `traceparent`; a UUID without dashes after `id`, `item_id`,
//!     `uuid`, `item` and the like (not `session_id`, `client_id` or any
//!     name that says secret, token, key or auth); and a WireGuard **public**
//!     key (44 characters) after `peer` or `public key`. The same digits
//!     with no label, after a header-style name (`X-Request-ID:`), or after
//!     `private key`, are still cut. Hex that decodes to text is cut anyway.
//!
//! **Lines split in the middle of a secret.** When a line ends inside the
//! value of a secret key (`password=<secret>` or `Authorization: Bearer
//! <secret>` at the very end), or in such a key with no value yet
//! (`password=`), the start of the next line is taken as the rest of it:
//! after a key with no value, the next line's first word goes whatever it
//! is; after a redacted value, it goes when it looks like token text (a
//! letter and a digit, a symbol or mixed case, not identifier-like and
//! not a date), so an ordinary next log line keeps its first word. A line
//! that just ends in a redacted token does not carry over by itself.
//!
//! A **bare token** split over lines is followed too, over at most
//! 3 lines and 256 bytes: when a line ends in what
//! reads as the start of a secret (an AWS key id prefix of 8 or more
//! characters, or 12 to 63 random-looking characters), or in a token that
//! was removed, that end is masked (it fails closed) and kept, and the
//! start of the next line goes when the two joined are a secret (an AWS key
//! id, a token [`looks_secret`] takes whole) and it reads as token text.
//! The join goes on over lines that are one token. Hex of 12 to 31
//! characters ending a line (a trace id, a short hash) is not taken as half
//! of a secret, nor is a plain word.
//!
//! **A line cut at the input cap** in the middle of a token loses that
//! partial token (5 bytes or more of it): a secret at the cap fails closed.
//!
//! **AWS keys.** An access key id (`AKIA`, `ASIA` and the other id
//! prefixes, then 16 or more letters and digits) goes anywhere, also in
//! front of or behind other letters (`AKIAAKIA...`, `AKIA` + hex); a bare
//! 40-character base64 run goes (a secret access key) on a line with the
//! word `aws`, a secret access key name or an id, and for the two lines
//! after it.
//!
//! **What is not promised.** A correct-length labelled digest
//! (`sha256:` and 64 hex) is kept even when it is really a secret: it
//! cannot be told apart from an image digest, and redacting every digest
//! would wipe out the most common identifier in container logs. Likewise a
//! UUID, and hex made only of digits.
//!
//! It is safe on hostile input: the input is capped at
//! [`ScrubConfig::max_bytes`] before anything else, invalid UTF-8 is
//! decoded lossily, and every pattern runs on the regex crate, which never
//! backtracks (linear time in the input).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{SendError, Sender, channel, sync_channel};

use regex::{Captures, Regex};

/// Scrubber settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrubConfig {
    /// Input longer than this is cut, and the output says how much was cut.
    pub max_bytes: usize,
    /// Most distinct addresses given a numbered placeholder per run; after
    /// that every new address becomes `<ip4:many>` / `<ip6:many>`.
    pub max_addresses: usize,
}

impl Default for ScrubConfig {
    fn default() -> Self {
        ScrubConfig {
            max_bytes: 16 * 1024,
            max_addresses: 4096,
        }
    }
}

/// Most lines the scrubber stays inside an unterminated private key block
/// when scrubbing line by line. An 8192-bit RSA key in PEM is about 100
/// lines; past this the block is taken as lost and normal scrubbing
/// resumes (the body lines still go through every other rule).
pub const MAX_PEM_LINES: u32 = 512;

/// Lines in a row that are not shaped like key body after which an
/// unterminated private key block is taken as over.
pub const MAX_PEM_GAP: u8 = 8;

/// Most writers whose state is kept at once ([`Scrubber::scrub_stream`]).
/// Only a writer with something open (a key block, a split secret) takes a
/// slot.
pub const MAX_STREAMS: usize = 64;

/// Lines of all writers after which the state of a writer that has said
/// nothing is dropped.
const SLOT_LINES: u64 = 4096;

/// Lines of all writers for which bare key body lines stay hidden after a
/// writer with an open key block had to be forgotten.
const LOST_LINES: u32 = 4096;

/// Most bytes of a writer's name that are kept.
const MAX_STREAM_NAME: usize = 256;

/// How deep decoding nests: a run is decoded (percent, base64, hex, JSON
/// escapes, look-alikes) and the result scrubbed, which may decode again,
/// up to this many levels.
pub const MAX_DEPTH: u8 = 3;

/// Redaction kinds that mean a secret was removed (the rest are privacy
/// rules: addresses, e-mail, home paths, escapes).
pub const SECRET_KINDS: &[&str] = &[
    "private_key",
    "url_credentials",
    "jwt",
    "github",
    "aws",
    "slack",
    "api_key",
    "auth_header",
    "key_value",
    "high_entropy",
    "split",
];

/// Most bytes of a token end carried from one line to the next, to see a
/// secret that was split over lines.
const TAIL_MAX: usize = 128;
/// Most bytes of a token (the carried end plus the start of the next line)
/// judged as one.
const JOIN_MAX: usize = 256;
/// Most lines a split token is followed over (the line it starts on and
/// the two after it).
const JOIN_LINES: u8 = 3;
/// A token cut by the input cap is masked from this many bytes: a shorter
/// piece is too short to be a secret by itself.
const CUT_MIN: usize = 5;

/// Prefixes of AWS access key ids (`AKIA` long-term, `ASIA` temporary and
/// the other documented kinds).
const AWS_PREFIXES: &str = "AKIA|ASIA|ABIA|ACCA|AGPA|AIDA|AIPA|ANPA|ANVA|AROA";

/// What the scrubber removed from one line, by kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redactions {
    /// Count per kind (`private_key`, `url_credentials`, `jwt`, `github`,
    /// `aws`, `slack`, `api_key`, `auth_header`, `key_value`, `email`,
    /// `home_path`, `ipv4`, `ipv6`, `mac`, `high_entropy`, `split`,
    /// `escape`).
    pub counts: BTreeMap<&'static str, u32>,
}

impl Redactions {
    fn add(&mut self, kind: &'static str, n: u32) {
        if n > 0 {
            *self.counts.entry(kind).or_insert(0) += n;
        }
    }

    /// Total number of things removed.
    pub fn total(&self) -> u32 {
        self.counts.values().sum()
    }

    /// Did a secret rule (not only a privacy rule) remove something?
    pub fn any_secret(&self) -> bool {
        SECRET_KINDS
            .iter()
            .any(|k| self.counts.get(k).is_some_and(|n| *n > 0))
    }

    /// Did a rule other than escapes and address placeholders fire? Used
    /// for decoded text: an e-mail rule eating a folded token
    /// (`tok@host` read as an address) still means the decoded form had
    /// something to hide.
    fn hides_something(&self) -> bool {
        self.counts
            .iter()
            .any(|(k, n)| *n > 0 && !matches!(*k, "escape" | "ipv4" | "ipv6" | "mac"))
    }

    fn merge(&mut self, other: &Redactions) {
        for (k, n) in &other.counts {
            self.add(k, *n);
        }
    }
}

/// One scrubbed line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scrubbed {
    /// The clean text.
    pub text: String,
    /// How many input bytes were cut off the end (0 when none).
    pub truncated_bytes: usize,
    /// What was removed.
    pub redactions: Redactions,
}

struct Patterns {
    ansi: Regex,
    private_key: Regex,
    private_key_open: Regex,
    private_key_end: Regex,
    url_creds: Regex,
    url_user_pass: Regex,
    userinfo: Regex,
    basic_pair: Regex,
    url_run: Regex,
    jwt: Regex,
    github: Regex,
    aws_any: Regex,
    aws_ctx: Regex,
    aws_secret: Regex,
    slack: Regex,
    sk: Regex,
    authorization: Regex,
    auth_header: Regex,
    key_value: Regex,
    led_value: Regex,
    cookie: Regex,
    flag_value: Regex,
    login_flag: Regex,
    prose: Regex,
    run: Regex,
    carry_head: Regex,
    dangling: Regex,
    short_password: Regex,
    password_command: Regex,
    space_password_command: Regex,
    nested_tail: Regex,
    nested_bare: Regex,
    bare_userinfo: Regex,
    placeholder: Regex,
    email: Regex,
    email_front: Regex,
    email_long: Regex,
    address_run: Regex,
    key_prefix: Regex,
    odd_userinfo: Regex,
    home: Regex,
    ipv6_candidate: Regex,
    ipv4: Regex,
    mac: Regex,
    long_token: Regex,
    uuid: Regex,
}

/// The patterns, to search with. Only a seated thread may call this (see
/// [`seated`]): a search leaves caches behind for its thread.
fn patterns() -> &'static Patterns {
    thread_local!(static COUNTED: Cell<bool> = const { Cell::new(false) });
    if !COUNTED.replace(true) {
        CACHE_SETS.fetch_add(1, Ordering::Relaxed);
    }
    compiled()
}

/// Threads that have searched with the patterns.
static CACHE_SETS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// May this thread search with the patterns itself?
    static SEATED: Cell<bool> = const { Cell::new(false) };
}

/// How many sets of pattern caches this process has made. For tests.
#[doc(hidden)]
pub fn cache_sets() -> usize {
    CACHE_SETS.load(Ordering::Relaxed)
}

/// Let this thread scrub by itself, without handing its texts over. For the
/// one thread of a program that scrubs all the time (the Tentacle's
/// pipeline): it then costs what it did. Ask before anything scrubs: every
/// other thread then shares one scrubbing thread, so the process still holds
/// two sets of caches. Only the first thread to ask gets it.
pub fn claim_scrub_thread() {
    if !CLAIMED.swap(true, Ordering::Relaxed) {
        SEATED.set(true);
    }
}

static CLAIMED: AtomicBool = AtomicBool::new(false);

type Job = Box<dyn FnOnce() + Send>;

/// Texts up to this many bytes are short work, with a thread of its own, so
/// that they never wait behind long ones.
const SHORT_TEXT: usize = 1024;

/// A scrubbing thread and its queue, started on first use.
struct Lane {
    name: &'static str,
    jobs: OnceLock<Option<Sender<Job>>>,
}

static LONG: Lane = Lane {
    name: "scrub",
    jobs: OnceLock::new(),
};
static SHORT: Lane = Lane {
    name: "scrub-short",
    jobs: OnceLock::new(),
};

impl Lane {
    /// The queue, or `None` if the thread could not be started.
    fn jobs(&self) -> Option<&Sender<Job>> {
        self.jobs
            .get_or_init(|| {
                let (jobs, queue) = channel::<Job>();
                std::thread::Builder::new()
                    .name(self.name.into())
                    .stack_size(8 << 20)
                    .spawn(move || {
                        SEATED.set(true);
                        for job in queue {
                            job();
                        }
                    })
                    .ok()
                    .map(|_| jobs)
            })
            .as_ref()
    }
}

thread_local! {
    /// Times this thread has handed work over.
    static TRIPS: Cell<usize> = const { Cell::new(0) };
}

/// How many times this thread has handed work to a scrubbing thread. For
/// tests.
#[doc(hidden)]
pub fn trips() -> usize {
    TRIPS.get()
}

/// Run many short scrubs (names) as one piece of short work: one wait in the
/// queue for all of them. Keep `f` small (a few milliseconds).
pub fn on_short_seat<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    seated(0, f)
}

/// Run `f` as long work. For tests.
#[doc(hidden)]
pub fn on_long_seat<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    seated(usize::MAX, f)
}

/// Run `f`, which searches with the patterns, on a seated thread: this one
/// if it is, else a scrubbing thread, the short or the long one by the `len`
/// of the text. The `regex` crate keeps the caches of a search per thread
/// (about 85 MB for one set of these patterns), so letting every thread
/// search would cost a server hundreds of MB. A panic in `f` goes on in the
/// caller, and the scrubbing thread lives on.
fn seated<T: Send + 'static>(len: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    if SEATED.get() {
        return f();
    }
    let lane = if len <= SHORT_TEXT && !CLAIMED.load(Ordering::Relaxed) {
        &SHORT
    } else {
        &LONG
    };
    // no thread to hand over to: scrubbing here beats not scrubbing
    let Some(jobs) = lane.jobs() else {
        return f();
    };
    TRIPS.set(TRIPS.get() + 1);
    let (answer, result) = sync_channel(1);
    let job: Job = Box::new(move || {
        let _ = answer.send(catch_unwind(AssertUnwindSafe(f)));
    });
    if let Err(SendError(job)) = jobs.send(job) {
        job();
    }
    match result.recv() {
        Ok(Ok(out)) => out,
        Ok(Err(panic)) => resume_unwind(panic),
        // never happens; no text goes on unscrubbed if it did
        Err(_) => panic!("the scrubbing thread gave no answer"),
    }
}

fn compiled() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        // These patterns are fixed and tested; a failure to compile is a
        // programming error caught by every test run.
        let r = |s: &str| Regex::new(s).expect("scrubber pattern compiles");
        // A value after a secret key: a double-quoted string (escapes
        // allowed), a single-quoted string, a bare word, or an opening
        // quote that is never closed. Bare values are capped at
        // `BARE_VALUE_CAP` bytes so a rejected pair is cheap to rescan; a
        // secret value that hits the cap is redacted to its real end in
        // code (`value_end`).
        // A value escaped inside a JSON string (`\"x\"`, any number of
        // backslashes) comes first, so its backslash is not taken as a
        // bare value.
        let value = r#"(\\+["'](?:[^\\"'\n]|\\+[^"'\\\n]){0,1024}(?:\\+["'])?|"(?:[^"\\\n]|\\.){0,1024}"|'[^'\n]{0,1024}'|[^\s"'&,;}]{1,256}|["'][^\s"']{1,256}|["'][ \t]+)"#;
        // In front of a known token shape: a word boundary, or a short
        // option the token is glued to (`mysql -pAKIA...`), or `_`
        // (`AWS_KEY_AKIA...`), or a literal `\n`, `\r` or `\t` escape
        // (a JSON string with a newline in it). Group 1 is kept, group 2
        // is the token.
        let glued = |shape: &str| {
            r(&format!(r"((?:^|[^A-Za-z0-9]|\\[nrt])(?:-[A-Za-z])?)({shape})"))
        };
        Patterns {
            // CSI, OSC (ended by BEL or ST) and two-byte escapes.
            ansi: r(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)?|\x1b[@-_]?"),
            private_key: r(
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
            ),
            private_key_open: r(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*"),
            private_key_end: r(r"-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----"),
            // The user part may be empty (`redis://:pass@host`).
            // The password may hold `/` (base64); a port and path
            // (`host:8443/x@y`) is told apart in code (`port_path`). It may
            // be long (a base64 key, FT-1236); one past the cap is cut by
            // the host-less rule below.
            url_creds: r(r#"(?i)\b([a-z][a-z0-9+.\-]{0,15}://)[^/\s:@]{0,256}:([^\s@"]{1,1024})@"#),
            // `scheme://user:X` with no `@host` after it (a DSN cut short,
            // a host-less connection string); judged in code (a port is
            // not a password).
            url_user_pass: r(
                r#"(?i)\b([a-z][a-z0-9+.\-]{0,15}://)([^/\s:@\[\]"'<>]{0,256}):([^\s@"'<>/:$\{][^\s@"'<>]{0,255})"#,
            ),
            // `user:password@host.domain` with no scheme (pip, cargo, scp
            // style); group 1 is kept, group 3 is the password. The password
            // never starts with `/` (`https://user@host` is a URL, not
            // user `https`) and never holds `<` (an earlier placeholder).
            userinfo: r(
                r#"(^|[\s"'(\[{,;=])([A-Za-z0-9._\-]{1,64}):([^\s@:"'/<][^\s@:"'<]{5,1023})@[A-Za-z0-9][A-Za-z0-9\-]{0,62}(?:\.[A-Za-z0-9\-]{1,63})+"#,
            ),
            // `user:password`, the text inside an HTTP Basic credential.
            basic_pair: r(r"\A[A-Za-z0-9._@+\-]{1,64}:[^\s:]{6,256}\z"),
            // What follows `scheme://` up to the first character that is
            // not base64 (a host stops at `.` or `:`); judged in code
            // (`scrub_url_run`).
            url_run: r(r"(?i)\b([a-z][a-z0-9+.\-]{0,15}://)([A-Za-z0-9+/_\-]{1,1024}={0,2})(@?)"),
            // A JWT and a Slack token are cut wherever they start, also with
            // letters or digits glued on in front (`xxoxp-...`, FT-1426,
            // FT-1433, FT-1434): the shapes are too specific to be part of a
            // word. The kept lead is empty.
            jwt: r(r"()(eyJ[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]{4,}\.[A-Za-z0-9_\-]{4,})"),
            github: glued(r"(?:gh[pousr]_[A-Za-z0-9_]{10,255}|github_pat_[A-Za-z0-9_]{10,255})"),
            // An access key id anywhere, with no word boundary in front or
            // behind (`AKIAAKIA...`, `AKIA<40 hex>`): a prefix and 16 or
            // more letters and digits; the end is extended in code.
            aws_any: r(&format!(r"(?:{AWS_PREFIXES})[A-Za-z0-9]{{10,256}}")),
            // What makes a bare 40-character run an AWS secret key: the
            // word `aws`, a secret access key name, or an access key id.
            aws_ctx: r(&format!(
                r"(?i:(?:^|[^a-z])aws|secret[ _\-]?access[ _\-]?key)|(?:{AWS_PREFIXES})[A-Za-z0-9]{{16}}"
            )),
            // An AWS secret access key: exactly 40 base64 characters.
            aws_secret: r(r"[A-Za-z0-9/+]{40}"),
            slack: r(r"()(xox[abposr]-[A-Za-z0-9\-]{10,})"),
            sk: glued(r"(?:sk-|glpat-|[sr]k_(?:live|test)_)[A-Za-z0-9_\-]{10,}"),
            // `Authorization: <scheme> <value>` or `Authorization: <value>`.
            authorization: r(
                r#"(?i)\b((?:proxy-)?authorization["']?[ \t]*[:=][ \t]*["']?)(?:(bearer|basic|token|digest|negotiate|apikey)([ \t]+))?([^\s"',;]*=["'][^\s"']{1,256}["']?|[^\s"',;]+)"#,
            ),
            // `Bearer x`, `basic x`, and the key forms `bearer=x`, `basic: x`,
            // `bearer="x"`, `"bearer": "x"`: the separator and an opening quote
            // stay, the value goes up to white space, a quote, a backslash or a
            // delimiter, whatever characters it holds (FT-1337). White space
            // after the word may be a line break (`Bearer\n<token>`); with a
            // `:` or `=` it never crosses a line (`bearer:\nDocumentation`).
            auth_header: r(
                r#"(?i)\b(bearer|basic)(\s+|(?:\\*["'])?[ \t]*[:=][ \t]*(?:\\*["'])?)[^\s"'\\<>,;&]{8,}"#,
            ),
            // Any `name = value` / `name: value`; the name is judged in code
            // (`secret_name`), so camelCase and run-together names count.
            // No `\b` in front: a name may start with `_` or a digit
            // (`_auth=`, `2fa_token=`), and a name longer than the limit
            // is still judged on its last 128 characters.
            key_value: r(&format!(
                r#"(?i)([a-z0-9_][a-z0-9_.\-]{{0,127}})(\\*["']?[ \t]*[:=][ \t]*){value}"#
            )),
            // A value that opens with a delimiter (`password=;x`), which
            // `value` above cannot start at.
            led_value: r(
                r#"(?i)([a-z0-9_][a-z0-9_.\-]{0,127})(\\*["']?[ \t]*[:=][ \t]*)([,;&}][^\s"']{1,256})"#,
            ),
            // `Cookie:` and `Set-Cookie:`, up to the value.
            cookie: r(
                r#"(?i)(?:^|[^a-z0-9_.\-])(?:set-)?cookie(\\*["']?[ \t]*:[ \t]*)"#,
            ),
            // `--password x`, `-token x`: a flag, spaces, then a value that
            // is not itself a flag.
            flag_value: r(r#"(?i)(?:^|[\s(\[{,;])(--?)([a-z0-9_][a-z0-9_.\-]{0,127})([ \t]+)("(?:[^"\\\n]|\\.){0,1024}"|'[^'\n]{0,1024}'|[^\s"'\-][^\s"']*|["'][^\s"']{1,256})"#),
            // `-u name:`, `-uname:`, `--user=name:`: up to the password.
            login_flag: r(
                r#"(^|[\s(\[{,;"'`=|])(-[A-Za-z0-9#]{0,12}[uU]|--user|--proxy-user)((?:\\*["'])?[ \t]*,[ \t]*|[ \t]*=[ \t]*|[ \t]*)((?:\\*["'])?)(?:"[^"\n]{0,128}"|'[^'\n]{0,128}'|(?:[^\s:"'=\-/,][^\s:"',]{0,127})?):"#,
            ),
            // What follows a secret key's bare value when that value is
            // itself a key (`secret=api_key="x"`: the value `api_key=` ends
            // at the quote): an optional separator and a quoted value, the
            // quoted forms of `value` above.
            nested_tail: r(
                r#"\A([ \t]*[:=])?[ \t]*(?:\\+["'](?:[^\\"'\n]|\\+[^"'\\\n]){0,1024}(?:\\+["'])?|"(?:[^"\\\n]|\\.){0,1024}"|'[^'\n]{0,1024}'|["'][^\s"']{1,256})"#,
            ),
            // The bare value after a nested secret key and white space
            // (`credentials: access_key: X`).
            nested_bare: r(r#"\A[ \t]+[^\s"'&,;}]{1,256}"#),
            // `<userinfo>@host.domain` with no scheme, the user part
            // including `/` (a base64 credential): judged in code like the
            // user part of a URL (`scrub_url_run`).
            bare_userinfo: r(
                r#"(^|[\s"'(\[{,;=])([A-Za-z0-9+/_\-.%]{8,512}={0,2})@([A-Za-z0-9][A-Za-z0-9\-]{0,62}(?:\.[A-Za-z0-9\-]{1,63})+)"#,
            ),
            // `with password VALUE` in prose (judged in code, `prose_value`).
            prose: r(
                r#"(?i)\b(password|passwd|passphrase|secret|token|api[ _\-]?key)((?:[ \t]+[a-z]{1,12}){0,3}[ \t]*[:=][ \t]*|[ \t]+)["']?([^\s"'<>,;]{4,256})"#,
            ),
            // A run of non-space text, for decoding (rule 1).
            run: r(r"\S+"),
            // The start of a line that may continue a secret cut at the end
            // of the line before.
            carry_head: r(r#"\A([ \t]*)([^\s"'&,;}<>]{1,1024})"#),
            // A secret key, header or scheme with no value yet at the end of
            // a line (the key is judged in code).
            dangling: r(
                r#"(?i)(?:([a-z0-9_][a-z0-9_.\-]{0,127})\\*["']?[ \t]*[:=][ \t]*\\*["']?|\b(?:proxy-)?authorization\\*["']?[ \t]*[:=][ \t]*\\*["']?(?:(?:bearer|basic|token)[ \t]*)?|\b(?:bearer|basic)[ \t]*)\z"#,
            ),
            // `mysql -pVALUE`: a password glued to `-p` (judged in code,
            // `password_like`).
            short_password: r(
                r#"(?:^|[\s(\[{,;])-p("(?:[^"\\\n]|\\.){0,1024}"|'[^'\n]{0,1024}'|[^\s"'\-][^\s"']{0,255})"#,
            ),
            // Commands whose `-p` takes a password glued to it.
            password_command: r(
                r"(?i)(?:^|[^A-Za-z0-9_\-])(?:mysql|mariadb|mysqldump|mysqladmin|mysqlimport|mysqlcheck|mysqlshow|mysqlpump|mariadb-dump|mariadb-admin|sshpass)(?:\.exe)?(?:[^A-Za-z0-9_\-]|$)",
            ),
            // Commands whose `-p VALUE` (a space between) is a password:
            // `sshpass -p x`, `docker login -u u -p x`. Not `mysql -p db`,
            // where the word after a spaced `-p` is the database.
            space_password_command: r(
                r"(?i)(?:^|[^A-Za-z0-9_\-])(?:sshpass|(?:docker|podman|buildah)[ \t]+login)(?:[^A-Za-z0-9_\-]|$)",
            ),
            // Our own placeholders, so a second pass leaves them alone.
            placeholder: r(
                r"\A<(?:secret|private-key|cred|jwt|github-token|aws-key|slack-token|api-key|email|user|mac|ip[46]:(?:\d+|many))>\z",
            ),
            email: r(r"\b[A-Za-z0-9._%+\-]{1,64}@[A-Za-z0-9\-]{1,63}(?:\.[A-Za-z0-9\-]{1,63})*\.[A-Za-z]{2,24}\b"),
            // What the e-mail and token rules leave of a local part
            // (FT-1445): text in front of an `<email>`, and what still stands
            // in front of `@host.domain`, around a token that was cut.
            email_front: r(r"(?:[A-Za-z0-9._%+\-]|<secret>)*[A-Za-z0-9._%+\-]<email>"),
            email_long: r(
                r"((?:[A-Za-z0-9._%+\-]|<secret>)+)(@[A-Za-z0-9\-]{1,63}(?:\.[A-Za-z0-9\-]{1,63})*\.[A-Za-z]{2,24}\b)",
            ),
            // Everything written against `@host.domain`, whatever it holds.
            address_run: r(
                r#"((?:<secret>|[^\s"'`<>@:/\\])+)(@[A-Za-z0-9\-]{1,63}(?:\.[A-Za-z0-9\-]{1,63})*\.[A-Za-z]{2,24}\b)"#,
            ),
            // `to=`, `--from=`: a name in front of a value.
            key_prefix: r(r"\A-{0,2}[A-Za-z_][A-Za-z0-9_.\-]{0,63}="),
            // `scheme://<userinfo>@host.domain`, whatever the user part
            // holds; judged in code (only what the e-mail rule cannot take
            // whole).
            odd_userinfo: r(
                r#"(?i)\b([a-z][a-z0-9+.\-]{0,15}://)([^\s/?#@:"'<>\\]{1,1024})@([A-Za-z0-9][A-Za-z0-9\-]{0,62}(?:\.[A-Za-z0-9\-]{1,63})+)"#,
            ),
            home: r(r"(/home/|/Users/|/var/home/|[A-Za-z]:\\Users\\)([^/\\\s:]+)"),
            // Groups of up to four hex digits joined by colons, optionally
            // ending in a dotted quad (`::ffff:192.0.2.1`) and a zone.
            ipv6_candidate: r(
                r"(?:[0-9A-Fa-f]{0,4}:){2,7}(?:\d{1,3}(?:\.\d{1,3}){3}|[0-9A-Fa-f]{1,4})?(?:%[A-Za-z0-9_.\-]{1,16})?",
            ),
            ipv4: r(r"\b(?:\d{1,3}\.){3}\d{1,3}\b"),
            mac: r(r"\b[0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5}\b"),
            // `=` only as base64 padding at the end, so `KEY=value` splits.
            long_token: r(r"[A-Za-z0-9+/_\-]{20,}={0,2}"),
            uuid: r(
                r"\A[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}\z",
            ),
        }
    })
}

/// The scrubber. Keep one per run (per Tentacle process) so address
/// placeholders stay stable; [`Scrubber::scrub`] is deterministic for a
/// given sequence of inputs.
///
/// **It is stateful across calls.** Besides the address placeholders it
/// remembers when a private key block was opened (`-----BEGIN ... PRIVATE
/// KEY-----`) but not closed. Every following call is then redacted whole
/// (`<private-key>`) up to and including the `-----END ...-----` line, so a
/// caller that scrubs a log line by line never leaks the body of a key.
/// The state ends at the END marker, or after [`MAX_PEM_LINES`] calls as a
/// guard against a block that never ends, and only lines shaped like key
/// body are redacted meanwhile. Name each log stream
/// ([`Scrubber::scrub_stream`]) or use one `Scrubber` for each, so a key
/// opened in one stream cannot swallow lines of another.
#[derive(Debug, Clone, Default)]
pub struct Scrubber {
    config: ScrubConfig,
    v4: BTreeMap<String, usize>,
    v6: BTreeMap<String, usize>,
    /// The unterminated private key block, `None` when outside one.
    pem: Option<Pem>,
    /// The last line ended inside a secret; the next line's start is
    /// its rest (see the module docs).
    carry: Option<Carry>,
    /// Token ends carried between lines (see [`Join`]).
    join: Join,
    /// The last line was continued (`\`) after a login command: the next
    /// one belongs to it (FT-1869).
    login: Option<Carried>,
    /// The state of named writers, and when each was last heard.
    streams: BTreeMap<String, (u64, Stream)>,
    /// Lines of named writers seen.
    tick: u64,
    /// Lines left for which a forgotten writer's key may still arrive.
    lost: u32,
    /// Another writer's key block is open (or was forgotten): a bare key
    /// body line is hidden, whoever says it.
    elsewhere: bool,
}

/// An unterminated private key block.
#[derive(Debug, Clone, Default)]
struct Pem {
    /// What stood in front of the marker on its line.
    front: Front,
    /// Lines since it opened.
    lines: u32,
    /// Lines in a row that were not shaped like key body.
    gap: u8,
}

/// What a writer put in front of its BEGIN marker: a log that wraps every
/// line of a key puts much the same in front of the body lines.
#[derive(Debug, Clone, Default)]
struct Front {
    /// Whole words.
    words: usize,
    /// Those words without their digits (times and counters change).
    shape: String,
    /// Text glued to the marker (`key=`), cut to [`MAX_FRONT`] bytes or
    /// dropped when longer.
    glued: String,
}

/// Most bytes kept of the text in front of a marker.
const MAX_FRONT: usize = 128;

/// Longest run of letters taken for a word rather than key body.
const MAX_WORD: usize = 15;

/// What may stand around a body token: quotes and list punctuation.
const AROUND: [char; 7] = ['"', '\'', '`', ',', '|', '\\', '}'];

/// The words of a line without their digits.
fn shape<'a>(words: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for c in words.flat_map(|w| w.chars().chain([' '])) {
        if out.len() >= MAX_FRONT {
            break;
        }
        if !c.is_ascii_digit() {
            out.push(c);
        }
    }
    out
}

impl Front {
    /// The front of the first marker in `s`.
    fn of(s: &str, marker: usize) -> Front {
        let before = &s[..marker];
        let before = before.rsplit('\n').next().unwrap_or(before);
        let before = before.rsplit("\\n").next().unwrap_or(before);
        let cut = before
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let (words, glued) = before.split_at(cut);
        Front {
            words: words.split_whitespace().count(),
            shape: shape(words.split_whitespace()),
            glued: if glued.len() <= MAX_FRONT {
                glued.to_string()
            } else {
                String::new()
            },
        }
    }

    /// Is this a key body line, or a header or blank line of one, behind the
    /// same front: as many words as the marker had?
    fn covers(&self, part: &str) -> bool {
        let total = part.split_whitespace().count();
        let Some(last) = part.split_whitespace().next_back() else {
            return false;
        };
        let mut rest = part.split_whitespace().skip(self.words);
        if rest.next().is_some_and(|w| {
            let w = w.strip_prefix(self.glued.as_str()).unwrap_or(w);
            let w = w.trim_start_matches(AROUND);
            w.starts_with("Proc-Type:") || w.starts_with("DEK-Info:")
        }) {
            return true;
        }
        // A blank line of the body: the front and nothing after it.
        // Glued text may be closed after it (`{"log":""}`).
        let bare = if self.glued.is_empty() {
            total == self.words
        } else {
            total == self.words + 1
                && last
                    .strip_prefix(self.glued.as_str())
                    .is_some_and(|rest| rest.trim_matches(AROUND).is_empty())
        };
        if bare && shape(part.split_whitespace().take(self.words)) == self.shape {
            return true;
        }
        let token = last.strip_prefix(self.glued.as_str()).unwrap_or(last);
        let token = token.trim_matches(AROUND);
        base64_token(token) && total == self.words + 1
    }
}

/// What is carried from one line of a writer to its next.
#[derive(Debug, Clone, Default)]
struct Stream {
    pem: Option<Pem>,
    carry: Option<Carry>,
    join: Join,
    login: Option<Carried>,
}

impl Stream {
    /// Is there anything worth remembering?
    fn open(&self) -> bool {
        self.pem.is_some()
            || self.carry.is_some()
            || !self.join.tail.is_empty()
            || self.join.aws > 0
            || self.login.is_some()
    }
}

/// The name of a writer, cut to [`MAX_STREAM_NAME`] bytes.
fn stream_name(name: &str) -> &str {
    let mut end = name.len().min(MAX_STREAM_NAME);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// One token of base64.
fn base64_token(t: &str) -> bool {
    // `=XXXX` is the checksum line of an armor block.
    let core = match t.strip_prefix('=') {
        Some(sum) if sum.len() == 4 => sum,
        _ => t.trim_end_matches('='),
    };
    !core.is_empty()
        && core
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

/// Is every part of a line (literal `\n` joins them) a line of a private
/// key's body: one token of base64, a header of an encrypted key, a blank
/// line, or what `front` covers?
fn key_body_line(line: &str, front: Option<&Front>) -> bool {
    line.replace("\\r", "\\n")
        .split("\\n")
        .flat_map(str::lines)
        .all(|part| {
            let t = part.trim().trim_matches(AROUND).trim();
            t.is_empty()
                || t.starts_with("Proc-Type:")
                || t.starts_with("DEK-Info:")
                || base64_token(t)
                || front.is_some_and(|f| f.covers(part))
        })
}

/// The runs of base64 characters in a line, each with its `=` padding.
/// Literal escapes (`\n`, `\r`, `\t`, `\uXXXX`) stand between runs; an
/// escaped `/` is part of one.
fn base64_runs(s: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let b = s.as_bytes();
    let in_run = |c: u8| c.is_ascii_alphanumeric() || c == b'+' || c == b'/';
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < b.len() {
            if b[i] == b'\\' {
                let mut j = i;
                while j < b.len() && b[j] == b'\\' {
                    j += 1;
                }
                let code = b.get(j + 1..j + 5);
                i = match b.get(j) {
                    Some(b'n' | b'r' | b't') => j + 1,
                    Some(b'u') if code.is_some_and(|c| c.iter().all(u8::is_ascii_hexdigit)) => {
                        j + 5
                    }
                    _ => j,
                };
                continue;
            }
            if !in_run(b[i]) {
                i += 1;
                continue;
            }
            let start = i;
            while i < b.len() {
                if in_run(b[i]) {
                    i += 1;
                } else if b[i..].starts_with(b"\\/") {
                    i += 2;
                } else {
                    break;
                }
            }
            while i < b.len() && b[i] == b'=' {
                i += 1;
            }
            return Some((start, i));
        }
        None
    })
}

/// Could a run be key text? Four characters or more that are neither a
/// word (one case, or a first capital) nor a decimal number.
fn key_token(t: &str) -> bool {
    let core = t.trim_end_matches('=').as_bytes();
    let padded = t.len() - core.len();
    if t.len() < 4 || core.is_empty() || (padded == 0 && core.iter().all(u8::is_ascii_digit)) {
        return false;
    }
    let word = core.len() <= MAX_WORD
        && padded < 2
        && core.iter().all(u8::is_ascii_alphabetic)
        && (core.iter().all(u8::is_ascii_uppercase)
            || core[1..].iter().all(u8::is_ascii_lowercase));
    !word
}

/// In a writer's own open key block, on a line that is not taken whole:
/// redact every run that could be key text, whatever stands around it.
fn cut_key_tokens(s: &str, n: &mut u32) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = 0;
    for (start, end) in base64_runs(s) {
        if key_token(&s[start..end]) {
            out.push_str(&s[done..start]);
            out.push_str("<private-key>");
            done = end;
            *n += 1;
        }
    }
    out.push_str(&s[done..]);
    out
}

/// Is a line one ordinary word (`restarted`, `Done`)? Base64 of that length
/// nearly always mixes cases or has digits.
fn plain_word(line: &str) -> bool {
    let t = line.trim().trim_matches(AROUND).trim().as_bytes();
    (1..=MAX_WORD).contains(&t.len())
        && t[0].is_ascii_alphabetic()
        && t[1..].iter().all(u8::is_ascii_lowercase)
}

/// What the scrubber remembers of the lines before, to catch a bare token
/// split over adjacent lines (window: 3 lines,
/// 256 bytes).
#[derive(Debug, Clone, Default)]
struct Join {
    /// The end of the last lines (the end of the first, then each line
    /// that was one token), kept only while the last line ended in a token
    /// that was removed or cut; empty otherwise.
    tail: String,
    /// Lines in `tail`.
    lines: u8,
    /// Lines left in which a bare 40-character run counts as an AWS secret
    /// key (after the word `aws`, a secret access key name or a key id).
    aws: u8,
}

/// How the last line ended (see [`Scrubber`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carry {
    /// In a secret key with no value yet: the next line's first word is
    /// the value.
    Value,
    /// In a redacted value: the next line's first word goes when it looks
    /// like token text.
    Tail,
    /// The same two, for what only the last pass hides: it is applied after
    /// every other rule has read the next line.
    LateValue,
    LateTail,
}

/// What a scan callback decides about one match.
enum Scan {
    /// Replace the whole match with this text.
    Replace(String),
    /// Replace from the match start up to this byte offset (at or past the
    /// match end) with this text.
    ReplaceTo(String, usize),
    /// Keep the text and search again from this byte offset (always past
    /// the match start).
    Resume(usize),
}

/// Run `re` over `s` from left to right, letting `f` replace a match or
/// skip ahead. Unlike `Regex::replace_all`, a rejected match does not hide
/// a real one that starts inside it. Every resume moves forward, and every
/// pattern scanned this way has a bounded match length (key names up to
/// 128 bytes, values up to 1024, addresses and tokens short or judged
/// whole), so the work is at most the input length times that bound.
fn scan<F>(re: &Regex, s: &str, mut f: F) -> String
where
    F: FnMut(&Captures) -> Scan,
{
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut pos = 0;
    while pos <= s.len() {
        let Some(c) = re.captures_at(s, pos) else {
            break;
        };
        let Some(m) = c.get(0) else {
            break;
        };
        match f(&c) {
            Scan::Replace(with) => {
                out.push_str(&s[copied..m.start()]);
                out.push_str(&with);
                copied = m.end();
                pos = if m.end() > m.start() {
                    m.end()
                } else {
                    next_char(s, m.end())
                };
            }
            Scan::ReplaceTo(with, end) => {
                let mut end = end.clamp(m.end(), s.len());
                while !s.is_char_boundary(end) {
                    end += 1;
                }
                out.push_str(&s[copied..m.start()]);
                out.push_str(&with);
                copied = end;
                pos = if end > m.start() {
                    end
                } else {
                    next_char(s, end)
                };
            }
            Scan::Resume(at) => {
                pos = if at > m.start() {
                    let mut p = at.min(s.len());
                    while !s.is_char_boundary(p) {
                        p += 1;
                    }
                    p
                } else {
                    next_char(s, m.start())
                };
            }
        }
    }
    out.push_str(&s[copied.min(s.len())..]);
    out
}

/// The byte offset of the character after the one at `i`.
fn next_char(s: &str, i: usize) -> usize {
    let mut j = i + 1;
    while j < s.len() && !s.is_char_boundary(j) {
        j += 1;
    }
    j
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

impl Scrubber {
    /// A scrubber with default settings.
    pub fn new() -> Scrubber {
        Scrubber::with_config(ScrubConfig::default())
    }

    /// A scrubber with these settings.
    pub fn with_config(config: ScrubConfig) -> Scrubber {
        // Compile the patterns now, not on the first line.
        let _ = compiled();
        Scrubber {
            config,
            v4: BTreeMap::new(),
            v6: BTreeMap::new(),
            pem: None,
            carry: None,
            join: Join::default(),
            login: None,
            streams: BTreeMap::new(),
            tick: 0,
            lost: 0,
            elsewhere: false,
        }
    }

    /// Scrub the next line of the writer `name` (a unit, a container). Its
    /// open key block and split secrets are its own; address numbers are
    /// shared by all writers. While any writer's key block is open, a bare
    /// key body line is hidden for every writer (a key's lines may not all
    /// carry one name). One ordinary word (`restarted`, `Done`) stays; other
    /// one-token lines (`OK`, `Restart2`) are hidden with the key, so a
    /// little useful text can be lost. At most [`MAX_STREAMS`] writers with something open
    /// are remembered; past that the one heard longest ago is forgotten, one
    /// with no key block open first, and if it had one, bare key body lines
    /// stay hidden for a while. A writer silent for long is dropped.
    pub fn scrub_stream(&mut self, name: &str, input: &str) -> Scrubbed {
        let name = stream_name(name);
        self.tick += 1;
        let tick = self.tick;
        self.streams
            .retain(|_, (heard, _)| tick - *heard <= SLOT_LINES);
        self.lost = self.lost.saturating_sub(1);
        let mut state = self
            .streams
            .remove(name)
            .map_or_else(Stream::default, |(_, state)| state);
        self.elsewhere = self.lost > 0 || self.streams.values().any(|(_, s)| s.pem.is_some());
        self.swap_stream(&mut state);
        let out = self.scrub(input);
        self.swap_stream(&mut state);
        self.elsewhere = false;
        if state.open() {
            if self.streams.len() >= MAX_STREAMS {
                self.forget_one();
            }
            self.streams.insert(name.to_string(), (tick, state));
        }
        out
    }

    /// Scrub a value that belongs to a line of the writer `name` but is not
    /// one of its lines (a structured field): it neither continues nor
    /// changes what the writer has open.
    pub fn scrub_field(&mut self, name: &str, input: &str) -> Scrubbed {
        let mut state = Stream::default();
        if let Some((_, s)) = self.streams.get(stream_name(name)) {
            state.join.aws = s.join.aws;
        }
        self.swap_stream(&mut state);
        let out = self.scrub(input);
        self.swap_stream(&mut state);
        out
    }

    fn swap_stream(&mut self, state: &mut Stream) {
        std::mem::swap(&mut self.pem, &mut state.pem);
        std::mem::swap(&mut self.carry, &mut state.carry);
        std::mem::swap(&mut self.join, &mut state.join);
        std::mem::swap(&mut self.login, &mut state.login);
    }

    fn forget_one(&mut self) {
        let oldest = self
            .streams
            .iter()
            .min_by_key(|(_, (tick, s))| (s.pem.is_some(), *tick))
            .map(|(name, _)| name.clone());
        if let Some(name) = oldest
            && let Some((_, state)) = self.streams.remove(&name)
            && state.pem.is_some()
        {
            self.lost = LOST_LINES;
        }
    }

    /// Is the scrubber inside an unterminated private key block (so the
    /// next line will be redacted whole until the END marker)?
    pub fn in_private_key(&self) -> bool {
        self.pem.is_some()
    }

    /// Is any writer's private key block open, or was one forgotten a short
    /// while ago? A caller that only asks the scrubber about key lines uses
    /// this to know when to ask.
    pub fn any_private_key_open(&self) -> bool {
        self.pem.is_some() || self.lost > 0 || self.streams.values().any(|(_, s)| s.pem.is_some())
    }

    /// Scrub raw bytes (they may be invalid UTF-8, huge, or full of escapes).
    pub fn scrub_bytes(&mut self, input: &[u8]) -> Scrubbed {
        if SEATED.get() {
            return self.scrub_here(input, input.len());
        }
        // the scrubber and the text go over (no more of it than is read), and
        // the scrubber comes back whatever happens
        let total = input.len();
        let read = total.min(self.config.max_bytes.saturating_add(1));
        let input = input[..read].to_vec();
        let mut scrubber = std::mem::take(self);
        let (scrubber, out) = seated(read, move || {
            let out = catch_unwind(AssertUnwindSafe(|| scrubber.scrub_here(&input, total)));
            (scrubber, out)
        });
        *self = scrubber;
        out.unwrap_or_else(|panic| resume_unwind(panic))
    }

    /// `input` is the front of a text of `total` bytes: all of it, or one
    /// byte more than the cap.
    fn scrub_here(&mut self, input: &[u8], total: usize) -> Scrubbed {
        let cap = self.config.max_bytes.min(input.len());
        let truncated_bytes = total - cap;
        let mut text = String::from_utf8_lossy(&input[..cap]).into_owned();
        // The cap fell inside a run of non-blank bytes: the end of the text
        // is half a token, whatever it was. It is masked, so a secret at
        // the cap fails closed.
        if truncated_bytes > 0
            && cap > 0
            && !input[cap - 1].is_ascii_whitespace()
            && !input[cap].is_ascii_whitespace()
        {
            let run = tail_run(&text, usize::MAX).len();
            if run >= CUT_MIN {
                text.truncate(text.len() - run);
                text.push_str("<secret>");
            }
        }
        self.scrub_inner(text, truncated_bytes, 0)
    }

    /// Scrub a string.
    pub fn scrub(&mut self, input: &str) -> Scrubbed {
        self.scrub_bytes(input.as_bytes())
    }

    /// Scrub and return just the text.
    pub fn clean(&mut self, input: &str) -> String {
        self.scrub(input).text
    }

    /// Scrub one line. `depth` counts decoding levels: 0 for a caller's
    /// line, more for decoded text scrubbed on its own (rules 1 and 11).
    fn scrub_inner(&mut self, text: String, truncated_bytes: usize, depth: u8) -> Scrubbed {
        let p = patterns();
        let mut red = Redactions::default();

        // 1. escapes and control characters.
        let mut n = 0u32;
        let mut s = p
            .ansi
            .replace_all(&text, |_: &Captures| {
                n += 1;
                ""
            })
            .into_owned();
        red.add("escape", n);
        if s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            s = s
                .chars()
                .map(|c| {
                    if c.is_control() && c != '\n' && c != '\t' {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
        }

        // Judged before a carried secret changes the line.
        // In the writer's own block the front of its marker counts too. A
        // line of another writer must be a bare token that is no plain word.
        let body_shaped = match &self.pem {
            Some(pem) => key_body_line(&s, Some(&pem.front)),
            None => {
                self.elsewhere
                    && depth == 0
                    && !s.trim().is_empty()
                    && !plain_word(&s)
                    && key_body_line(&s, None)
            }
        };

        // A line of the writer's own block that is not taken whole loses its
        // possible key text token by token, at the end. A long token is key
        // body, so such a line does not count towards the end of the block.
        let mut own_rest = depth == 0 && self.pem.is_some() && !body_shaped;
        let long_token = own_rest && base64_runs(&s).any(|(start, end)| end - start >= 40);

        // The rest of a secret cut at the end of the line before.
        let mut late_carry = None;
        match self.carry.take() {
            Some(c @ (Carry::LateValue | Carry::LateTail)) => late_carry = Some(c),
            Some(Carry::Value) => {
                if let Some(c) = p.carry_head.captures(&s)
                    && let (Some(lead), Some(head)) = (c.get(1), c.get(2))
                {
                    s = format!("{}<secret>{}", lead.as_str(), &s[head.end()..]);
                    red.add("split", 1);
                }
            }
            Some(Carry::Tail) => {
                let head = token_head(&s);
                if token_tail(head) {
                    s = format!("<secret>{}", &s[head.len()..]);
                    red.add("split", 1);
                }
            }
            None => {}
        }

        // A bare token split over lines: when the last line ended in what
        // looks like the start of a secret (see rule 12), the start of this
        // line is its rest if the two joined are a secret (an AWS key id, a
        // long random token). The join goes on over a line that is one token.
        let tail = if depth == 0 {
            tail_run(&s, TAIL_MAX).to_string()
        } else {
            String::new()
        };
        let mut chain = None;
        if depth == 0 {
            let head = token_head(&s);
            let head = &head[..head.len().min(JOIN_MAX)];
            // The whole line is one token.
            let whole = !s.is_empty() && token_head(&s).len() == s.len();
            if !head.is_empty()
                && !self.join.tail.is_empty()
                && joined_secret(&self.join.tail, head)
            {
                s = format!("<secret>{}", &s[head.len()..]);
                red.add("split", 1);
                if whole
                    && self.join.lines < JOIN_LINES
                    && self.join.tail.len() + tail.len() <= JOIN_MAX
                {
                    chain = Some((format!("{}{tail}", self.join.tail), self.join.lines + 1));
                }
            }
        }

        // Encoded runs: decode and fold each run that holds an encoding,
        // scrub the result on its own, and keep it (scrubbed) only when a
        // secret rule fired. Address placeholders are shared with this
        // scrubber so they stay stable.
        let mut fold_opened_pem = None;
        if depth < MAX_DEPTH && needs_decode(&s) {
            let mut inner = Scrubber {
                config: self.config.clone(),
                v4: std::mem::take(&mut self.v4),
                v6: std::mem::take(&mut self.v6),
                pem: None,
                carry: None,
                join: Join::default(),
                login: None,
                streams: BTreeMap::new(),
                tick: 0,
                lost: 0,
                elsewhere: false,
            };
            // The whole line folded first: a look-alike secret may span
            // spaces (`-----BEGIN PRIVАTE KEY-----`).
            let mut folded_hid = false;
            if !s.is_ascii() {
                let folded: String = s.chars().filter_map(fold_char).collect();
                if folded != s {
                    let out = inner.scrub_inner(folded, 0, depth + 1);
                    if out.redactions.hides_something() {
                        folded_hid = true;
                        red.merge(&out.redactions);
                        fold_opened_pem = inner.pem.take();
                        s = out.text;
                    }
                    inner.pem = None;
                }
            }
            // A long word of Latin letters mixed with Cyrillic or Greek
            // look-alikes and digits that the fold above did not find a
            // secret in (the judges read it as an identifier or too little
            // entropy) is a secret dressed up to pass them; a word in one
            // script is text and stays (FT-1231).
            if !folded_hid && !s.is_ascii() {
                let mut mixed = 0u32;
                if let Some(cut) = cut_mixed_script(&s, &mut mixed) {
                    s = cut;
                    red.add("high_entropy", mixed);
                }
            }
            let src = s;
            s = scan(&p.run, &src, |c| {
                let Some(m) = c.get(0) else {
                    return Scan::Resume(0);
                };
                let Some(dec) = decode_run(m.as_str()) else {
                    return Scan::Resume(m.end());
                };
                inner.pem = None;
                let out = inner.scrub_inner(dec, 0, depth + 1);
                if out.redactions.hides_something() {
                    red.merge(&out.redactions);
                    Scan::Replace(out.text.replace(['\n', '\r'], " "))
                } else {
                    Scan::Resume(m.end())
                }
            });
            self.v4 = inner.v4;
            self.v6 = inner.v6;
        }

        // 2. private key blocks: the rest of one opened on an earlier call,
        // then closed blocks, then one cut off (which stays open).
        if let Some(mut pem) = self.pem.take() {
            match p.private_key_end.find(&s) {
                Some(end) => {
                    s = format!("<private-key>{}", &s[end.end()..]);
                    own_rest = false;
                    red.add("private_key", 1);
                }
                None => {
                    pem.lines = pem.lines.saturating_add(1);
                    if body_shaped {
                        s = "<private-key>".to_string();
                        pem.gap = 0;
                        red.add("private_key", 1);
                    } else if long_token {
                        pem.gap = 0;
                    } else {
                        pem.gap = pem.gap.saturating_add(1);
                    }
                    self.pem = (pem.lines < MAX_PEM_LINES && pem.gap < MAX_PEM_GAP).then_some(pem);
                }
            }
        } else if body_shaped {
            s = "<private-key>".to_string();
            red.add("private_key", 1);
        }
        s = replace_count(&p.private_key, &s, "<private-key>", "private_key", &mut red);
        if let Some(open) = p.private_key_open.find(&s) {
            let front = Front::of(&s, open.start());
            s = replace_count(
                &p.private_key_open,
                &s,
                "<private-key>",
                "private_key",
                &mut red,
            );
            self.pem = Some(Pem {
                front,
                ..Pem::default()
            });
        }
        if fold_opened_pem.is_some() {
            self.pem = fold_opened_pem;
        }

        // Values removed by a secret rule on this line, so the same text
        // standing anywhere else on the line goes too (FT-1340, FT-1352).
        let mut seen: Vec<String> = Vec::new();
        let mut extra: Vec<String> = Vec::new();
        let mut gaps: Vec<String> = Vec::new();

        // The value of a secret flag first, before a rule that takes the
        // flag's name for a value (`Basic --auth-token x`) hides it
        // (FT-1232). The same cut runs again with the key/value rules.
        let mut n_flags = 0u32;
        // A line that continues a login command of the line before.
        if depth == 0 {
            let before = self.login.take();
            if before.is_some() {
                s = cut_logins(p, &s, before, &mut n_flags, &mut seen);
            }
            if truncated_bytes == 0 && continued(&s) {
                self.login = login_changes(&s, before).1;
            }
        }
        s = cut_flags(p, &s, &mut n_flags, &mut seen);
        red.add("key_value", n_flags);

        // 3. URL credentials (keep the scheme), then `user:pass@host` with
        // no scheme.
        let mut n = 0u32;
        s = scan(&p.url_creds, &s, |c| {
            let (Some(m), Some(scheme), Some(pass)) = (c.get(0), c.get(1), c.get(2)) else {
                return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
            };
            if port_path(pass.as_str()) {
                return Scan::Resume(m.start() + 1);
            }
            n += 1;
            Scan::Replace(format!("{}<cred>@", scheme.as_str()))
        });
        // `scheme://user:X` with no `@host`: X goes unless it is a port.
        s = scan(&p.url_user_pass, &s, |c| {
            let (Some(m), Some(scheme), Some(pass)) = (c.get(0), c.get(1), c.get(3)) else {
                return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
            };
            let pass = pass.as_str();
            if is_placeholder(pass) || port_like(&percent_decode(pass)) {
                return Scan::Resume(m.start() + 1);
            }
            n += 1;
            // A password past the pattern's cap goes to its real end (the
            // next space, quote or `@`), not only its first 256 bytes
            // (FT-1236).
            let more = s[m.end()..]
                .find(|c: char| c.is_whitespace() || "@\"'<>".contains(c))
                .unwrap_or(s.len() - m.end());
            Scan::ReplaceTo(format!("{}<cred>", scheme.as_str()), m.end() + more)
        });
        s = scan(&p.userinfo, &s, |c| {
            let (Some(m), Some(lead), Some(user), Some(pass)) =
                (c.get(0), c.get(1), c.get(2), c.get(3))
            else {
                return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
            };
            let v = pass.as_str();
            if is_placeholder(v) || port_path(v) || v.bytes().all(|b| b.is_ascii_digit()) {
                return Scan::Resume(user.start().max(m.start() + 1));
            }
            n += 1;
            // `pw:value@host/more` is a password key and its value, not a
            // user: all of it goes, what follows the host too (FT-1869).
            if password_name(user.as_str()) {
                let end = s[m.end()..]
                    .find(|c: char| c.is_whitespace() || "\"'".contains(c))
                    .map_or(s.len(), |i| m.end() + i);
                let head = format!("{}{}:<secret>", lead.as_str(), user.as_str());
                return Scan::ReplaceTo(head, end);
            }
            // Keep the host: `pass.end() + 1` is just past the `@`.
            let host = s.get(pass.end() + 1..m.end()).unwrap_or("");
            Scan::Replace(format!("{}<cred>@{host}", lead.as_str()))
        });
        // A user part with a character the e-mail rule does not know
        // (`~`, `!`, `=`, `,`): that rule would take its end and leave the
        // front, and a token rule its front and leave the end (FT-1445).
        s = scan(&p.odd_userinfo, &s, |c| {
            let (Some(m), Some(scheme), Some(user), Some(host)) =
                (c.get(0), c.get(1), c.get(2), c.get(3))
            else {
                return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
            };
            let email_takes_it = user
                .as_str()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._%+-".contains(&b));
            if email_takes_it {
                return Scan::Resume(m.start() + 1);
            }
            n += 1;
            Scan::Replace(format!("{}<secret>@{}", scheme.as_str(), host.as_str()))
        });
        // A credential-like token straight after `scheme://`, in the
        // host or user part (`redis://<base64>`, `https://<token>@host`).
        s = scan(&p.url_run, &s, |c| {
            let (Some(m), Some(scheme), Some(run), Some(at)) =
                (c.get(0), c.get(1), c.get(2), c.get(3))
            else {
                return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
            };
            // The e-mail rule needs a dot in the host; with none (`@cache:6379`)
            // it does not take the last segment, so that goes here (FT-1350).
            let host = s[m.end()..]
                .split(|c: char| c == ':' || c == '/' || c.is_whitespace())
                .next()
                .unwrap_or("");
            let dotless = !at.as_str().is_empty() && !host.contains('.');
            match scrub_url_run(
                run.as_str(),
                !at.as_str().is_empty(),
                dotless,
                &mut n,
                depth,
            ) {
                Some(clean) => Scan::Replace(format!("{}{clean}{}", scheme.as_str(), at.as_str())),
                None => Scan::Resume(m.end()),
            }
        });
        // A base64 credential with a `/` in it in front of a host, no
        // scheme (`<base64>@host.example`): the e-mail rule would take only
        // the part after the `/` and leave the rest. Judged like the user
        // part of a URL (FT-1231).
        s = scan(&p.bare_userinfo, &s, |c| {
            let (Some(m), Some(lead), Some(user), Some(host)) =
                (c.get(0), c.get(1), c.get(2), c.get(3))
            else {
                return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
            };
            if !user.as_str().contains('/') {
                return Scan::Resume(m.start() + 1);
            }
            match scrub_url_run(user.as_str(), true, false, &mut n, depth) {
                Some(clean) => Scan::Replace(format!("{}{clean}@{}", lead.as_str(), host.as_str())),
                None => Scan::Resume(m.start() + 1),
            }
        });
        red.add("url_credentials", n);

        // 4. known token shapes, also glued to a short option.
        s = replace_glued(&p.jwt, &s, "<jwt>", "jwt", &mut red);
        s = replace_glued(&p.github, &s, "<github-token>", "github", &mut red);
        let aws_here = p.aws_ctx.is_match(&s);
        let aws_ctx = aws_here || self.join.aws > 0;
        if depth == 0 {
            self.join.aws = if aws_here {
                JOIN_LINES
            } else {
                self.join.aws.saturating_sub(1)
            };
        }
        let mut n = 0u32;
        // The run of token characters around the last prefix found, judged
        // once: (start, end, reads as a secret).
        let mut run: (usize, usize, bool) = (0, 0, false);
        s = scan(&p.aws_any, &s, |c| {
            let Some(m) = c.get(0) else {
                return Scan::Resume(0);
            };
            let rest = s[m.end()..]
                .bytes()
                .take_while(u8::is_ascii_alphanumeric)
                .count();
            // An id is 20 capitals and digits; anything longer or with small
            // letters needs a digit, so a long word that starts with `AIDA`
            // or `ASIA` stays.
            let id = &s[m.start()..m.end() + rest];
            let exact = id.len() == 20 && id.bytes().all(|b| !b.is_ascii_lowercase());
            // A prefix doubled (`AKIAAKIA` and 16 capitals) is an id with a
            // prefix typed twice, as an echoed error shows it (FT-1236).
            let doubled = id.len() >= 24
                && id.bytes().all(|b| !b.is_ascii_lowercase())
                && AWS_PREFIXES.split('|').any(|q| id[4..].starts_with(q));
            // A prefix in the middle of a long random token (base64 of 32 or
            // more characters with `ANPA` in it) is not an id: cutting there
            // would leave the front of the token behind (FT-1351). The token
            // goes whole by the rules below. A whole id (20 capitals and
            // digits) is always cut as an id, also after a glued word, and so
            // is any prefix that starts after a `/` or `=`; only this one
            // match is skipped, a later id in the same run is judged on its
            // own.
            if m.start() >= run.1 {
                run = token_run(&s, m.start(), depth);
            }
            let prev = m.start().checked_sub(1).map(|i| s.as_bytes()[i]);
            if run.2
                && !exact
                && !doubled
                && m.start() - run.0 >= 8
                && prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'+')
            {
                return Scan::Resume(m.start() + 1);
            }
            if !exact && !doubled && !id.bytes().any(|b| b.is_ascii_digit()) {
                return Scan::Resume(m.end());
            }
            n += 1;
            // Something longer than an id is a token that starts with a
            // prefix (`AKIA` and base64): all of it goes.
            let end = if exact {
                m.end() + rest
            } else {
                m.end()
                    + s[m.end()..]
                        .bytes()
                        .take_while(|b| b.is_ascii_alphanumeric() || b"+/_-=".contains(b))
                        .count()
            };
            Scan::ReplaceTo("<aws-key>".to_string(), end)
        });
        if aws_ctx {
            // A bare 40-character run near an id or the word `aws`.
            s = scan(&p.aws_secret, &s, |c| {
                let Some(m) = c.get(0) else {
                    return Scan::Resume(0);
                };
                let b = s.as_bytes();
                let edge = |x: Option<&u8>| {
                    x.is_some_and(|x| x.is_ascii_alphanumeric() || b"_-+/".contains(x))
                };
                let tok = m.as_str();
                let letter = tok.bytes().any(|b| b.is_ascii_alphabetic());
                let other = tok
                    .bytes()
                    .any(|b| b.is_ascii_digit() || b == b'/' || b == b'+');
                let before = m.start().checked_sub(1).and_then(|i| b.get(i));
                if edge(before) || edge(b.get(m.end())) || !(letter && other) {
                    return Scan::Resume(m.start() + 1);
                }
                n += 1;
                Scan::Replace("<secret>".to_string())
            });
        }
        red.add("aws", n);
        s = replace_glued(&p.slack, &s, "<slack-token>", "slack", &mut red);
        s = replace_glued(&p.sk, &s, "<api-key>", "api_key", &mut red);

        // 5. Authorization values: the header (any scheme), then any other
        // Bearer or Basic value.
        let mut n = 0u32;
        s = p
            .authorization
            .replace_all(&s, |c: &Captures| {
                let value = &c[4];
                if is_placeholder(value) {
                    return c[0].to_string();
                }
                n += 1;
                remember(&mut seen, value);
                let scheme = c.get(2).map_or("", |m| m.as_str());
                let gap = c.get(3).map_or("", |m| m.as_str());
                format!("{}{scheme}{gap}<secret>", &c[1])
            })
            .into_owned();
        let mut n2 = 0u32;
        s = p
            .auth_header
            .replace_all(&s, |c: &Captures| {
                n2 += 1;
                remember(&mut seen, &c[0][c[1].len() + c[2].len()..]);
                format!("{}{}<secret>", &c[1], &c[2])
            })
            .into_owned();
        red.add("auth_header", n + n2);

        // 6. secret key = value pairs (keep the key), then `--flag value`.
        let mut n = 0u32;
        s = cut_keys(p, &s, &mut n, &mut seen, &mut extra, &mut gaps);
        s = cut_flags(p, &s, &mut n, &mut seen);
        // `mysql -pVALUE`: the value goes after a password-taking command,
        // or anywhere when it looks like a password rather than a compiler
        // flag (`-pthread`) or a port (`-p2222`, `-p8080:80`).
        let src = s;
        // Where the first password-taking command starts (found once, so
        // many `-p` flags on one line stay linear).
        let command_at = p.password_command.find(&src).map(|m| m.start());
        s = scan(&p.short_password, &src, |c| {
            let (Some(m), Some(val)) = (c.get(0), c.get(1)) else {
                return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
            };
            let v = val.as_str();
            let command = command_at.is_some_and(|at| at < m.start());
            if is_placeholder(unquote(v)) || !(command || password_like(unquote(v))) {
                return Scan::Resume(m.start() + 1);
            }
            n += 1;
            remember(&mut seen, unquote(v));
            Scan::ReplaceTo(
                format!("{}{}", &src[m.start()..val.start()], redact_value(v)),
                value_end(&src, val.end(), v),
            )
        });
        // `with password VALUE` in prose.
        s = scan(&p.prose, &s, |c| {
            let (Some(m), Some(cue), Some(gap), Some(val)) =
                (c.get(0), c.get(1), c.get(2), c.get(3))
            else {
                return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
            };
            // Words between the cue and the separator (`secret found in: X`)
            // ask more of the value: it must read as a random token.
            let worded = gap.as_str().bytes().any(|b| b.is_ascii_alphabetic());
            let word = cue.as_str().to_ascii_lowercase();
            let secret = if worded {
                token_like(val.as_str()) || cue_value(val.as_str(), word.starts_with("pass"))
            } else {
                // A value of 4 to 7 characters is read only after
                // `password` (`with password hunter2`).
                val.len() >= if word.starts_with("pass") { 6 } else { 8 }
                    && prose_value(cue.as_str(), val.as_str())
            };
            if !secret {
                // Words between the cue and the colon may hold another cue
                // (`password for api key: X`): look again from the end of
                // this cue word, not from the end of the gap.
                return Scan::Resume(if worded { cue.end() } else { gap.end() });
            }
            n += 1;
            // A value longer than the pattern's cap goes whole.
            let rest = s[val.end()..]
                .find(|c: char| c.is_whitespace() || "\"'<>,;".contains(c))
                .unwrap_or(s.len() - val.end());
            remember(&mut seen, val.as_str());
            if rest > 0 {
                remember(&mut seen, &s[val.start()..val.end() + rest]);
            }
            Scan::ReplaceTo(
                format!("{}<secret>", &c[0][..val.start() - m.start()]),
                val.end() + rest,
            )
        });
        red.add("key_value", n);
        // The same value again elsewhere on the line.
        let again = forget_seen(&mut s, &mut seen);
        red.add("key_value", again);

        // A token with characters no address has, in front of `@host` with no
        // `scheme://`: judged as one, before the e-mail rule takes its end.
        let mut n = 0u32;
        s = p
            .address_run
            .replace_all(&s, |c: &Captures| {
                let (run, host) = (&c[1], &c[2]);
                // `pw=x!y@host.de/more` is the last pass's: cut here, the
                // key would go and the rest of the value would stay.
                if password_key_at(&s[..c.get(1).map_or(0, |m| m.start())], run) {
                    // What stands in front of a key inside the run is not
                    // that key's value: judged here (FT-1869).
                    let front = &run[..key_front(run)];
                    if front.split([';', '&', ',', '=']).any(secret_piece) {
                        n += 1;
                        let sep = front.chars().next_back().unwrap_or(';');
                        return format!("<secret>{sep}{}{host}", &run[front.len()..]);
                    }
                    return c[0].to_string();
                }
                let name = p.key_prefix.find(run).map_or("", |m| m.as_str());
                // A random run in front of `=` is no key name.
                let name = if name.split(['_', '.', '-', '=']).any(random_run) {
                    ""
                } else {
                    name
                };
                let value = &run[name.len()..];
                let plain = value.replace("<secret>", "");
                let odd = plain
                    .bytes()
                    .any(|b| !b.is_ascii_alphanumeric() && !b"._%+-".contains(&b));
                let core: String = plain.chars().filter(char::is_ascii_alphanumeric).collect();
                let secret =
                    random_run(&core) || value.contains("<secret>") || password_symbol(&plain);
                if !odd || !secret {
                    return c[0].to_string();
                }
                n += 1;
                format!("{name}<secret>{host}")
            })
            .into_owned();
        red.add("high_entropy", n);

        // 7. e-mail addresses.
        s = replace_count(&p.email, &s, "<email>", "email", &mut red);

        // 8. home paths.
        let mut n = 0u32;
        s = p
            .home
            .replace_all(&s, |c: &Captures| {
                if &c[2] == "<user>" || &c[2] == "Shared" {
                    return c[0].to_string();
                }
                n += 1;
                format!("{}<user>", &c[1])
            })
            .into_owned();
        red.add("home_path", n);

        // 9. addresses, IPv6 first (it may hold a dotted IPv4).
        let mut n6 = 0u32;
        let max = self.config.max_addresses;
        let v6 = &mut self.v6;
        let src = s;
        s = scan(&p.ipv6_candidate, &src, |c| {
            let Some(m) = c.get(0) else {
                return Scan::Resume(0);
            };
            let mut text = m.as_str();
            // A single trailing colon is punctuation (`fe80::1: up`), not
            // part of the address.
            if text.ends_with(':') && !text.ends_with("::") {
                text = &text[..text.len() - 1];
            }
            let end = m.start() + text.len();
            let before = src[..m.start()].chars().next_back();
            let after = src[end..].chars().next();
            if is_word(before) || is_word(after) {
                return Scan::Resume(m.start() + 1);
            }
            let bare = text.split('%').next().unwrap_or(text);
            if !plausible_ipv6(bare) {
                return Scan::Resume(m.start() + 1);
            }
            match bare.parse::<Ipv6Addr>() {
                Ok(a) if !a.is_loopback() && !a.is_unspecified() => {
                    n6 += 1;
                    let ph = placeholder("ip6", &a.to_string(), v6, max);
                    // Keep the trimmed colon.
                    Scan::Replace(format!("{ph}{}", &m.as_str()[text.len()..]))
                }
                _ => Scan::Resume(m.start() + 1),
            }
        });
        red.add("ipv6", n6);
        let mut n4 = 0u32;
        let v4 = &mut self.v4;
        s = p
            .ipv4
            .replace_all(&s, |c: &Captures| {
                let m = &c[0];
                match parse_ipv4(m) {
                    Some(a) if !a.is_loopback() && !a.is_unspecified() => {
                        n4 += 1;
                        placeholder("ip4", &a.to_string(), v4, max)
                    }
                    _ => m.to_string(),
                }
            })
            .into_owned();
        red.add("ipv4", n4);

        // 10. MAC addresses.
        s = replace_count(&p.mac, &s, "<mac>", "mac", &mut red);

        // 11. long high-entropy strings.
        let mut n = 0u32;
        let src = s;
        s = scan(&p.long_token, &src, |c| {
            let Some(m) = c.get(0) else {
                return Scan::Resume(0);
            };
            let tok = m.as_str();
            if let Some(bytes) = labelled_hash(&src[..m.start()])
                && digest_sized(tok, bytes)
                && decoded_text(tok).is_none()
            {
                return Scan::Resume(m.end());
            }
            if visible_id(&src[..m.start()], tok) && !hides_secret(tok, depth) {
                return Scan::Resume(m.end());
            }
            // The id at the end of a path (`/org/repo/commit/<id>`): the
            // token starts at the first `/`, so its label is the segment
            // in front of it.
            if let Some(i) = tok.rfind('/') {
                let (head, seg) = tok.split_at(i + 1);
                let mut head_cut = 0;
                if visible_id(&format!("{}{head}", &src[..m.start()]), seg)
                    && !hides_secret(seg, depth)
                    && scrub_token(head.trim_end_matches('/'), &mut head_cut, depth)
                        == head.trim_end_matches('/')
                    && head_cut == 0
                {
                    return Scan::Resume(m.end());
                }
            }
            let out = scrub_token(tok, &mut n, depth);
            if out != tok {
                return Scan::Replace(out);
            }
            // A token glued to a literal `\n`, `\r` or `\t` escape starts
            // with that letter (`\n<hex>` is `n<hex>` to the pattern):
            // judge it again without the letter.
            if tok.len() > 20
                && src[..m.start()].ends_with('\\')
                && matches!(tok.as_bytes()[0], b'n' | b'r' | b't')
            {
                let rest = &tok[1..];
                let out = scrub_token(rest, &mut n, depth);
                if out != rest {
                    return Scan::Replace(format!("{}{out}", &tok[..1]));
                }
            }
            Scan::Resume(m.end())
        });
        red.add("high_entropy", n);

        // 11b. what is left of a local part in front of `@host.domain`, after
        // every rule that may take it has run: no front of it shows.
        let (mut fronts, mut long) = (0u32, 0u32);
        s = p
            .email_front
            .replace_all(&s, |c: &Captures| {
                fronts += u32::from(c[0].len() - "<email>".len() >= 20);
                "<email>"
            })
            .into_owned();
        s = p
            .email_long
            .replace_all(&s, |c: &Captures| {
                // A short local part with nothing cut in it was judged by
                // the e-mail rule; a placeholder alone shows nothing.
                let local = &c[1];
                let cut = local.contains("<secret>");
                let shown = !local.replace("<secret>", "").is_empty();
                if !shown || (!cut && local.len() <= 64) {
                    return c[0].to_string();
                }
                long += 1;
                format!("<secret>{}", &c[2])
            })
            .into_owned();
        red.add("high_entropy", fronts + long);

        // Half a token at the end of a caller's line: the rest may follow on
        // the next line, so an end that reads as the start of a secret goes
        // (an AWS key id cut short, a random run of 8 to 19 characters).
        if depth == 0 && truncated_bytes == 0 {
            let run = tail_run(&s, TAIL_MAX).len();
            let at = s.len() - run;
            if run > 0
                && partial_secret(&s[at..])
                && labelled_hash(&s[..at]).is_none()
                && !visible_id(&s[..at], &s[at..])
            {
                s.truncate(at);
                s.push_str("<secret>");
                red.add("split", 1);
            }
        }
        // The line ended in a removed token: its rest may start the next one.
        if depth == 0 && truncated_bytes == 0 && chain.is_none() && !tail.is_empty() {
            let gone = ["<secret>", "<aws-key>", "<jwt>", "<github-token>"]
                .iter()
                .chain(&["<slack-token>", "<api-key>"])
                .any(|p| s.ends_with(p));
            if gone {
                chain = Some((tail.clone(), 1));
            }
        }
        if depth == 0 {
            (self.join.tail, self.join.lines) = chain.unwrap_or_default();
        }

        // Does the line end inside a secret? Only for a caller's line, and
        // not when the input was cut (the rest of it is gone, not on the
        // next line).
        self.carry = if depth == 0 && truncated_bytes == 0 {
            ends_in_secret(&s)
        } else {
            None
        };

        // 12. what the rules above leave of passwords and cookies. They
        // have all run, and so has what they carry to the next line, so this
        // only ever removes more.
        if depth == 0 {
            let mut n = 0u32;
            s = cut_carried(s, late_carry, &mut n);
            s = cut_rest(p, s, extra, &mut n, true, &mut gaps);
            red.add("key_value", n);
            if self.carry.is_none() && truncated_bytes == 0 {
                self.carry = ends_in_password(&s);
            }
        }

        // What stood behind a name that may have been a secret, then what
        // still touches a cut value in front of an `@`. Both only hide more.
        let mut n = 0u32;
        s = cut_noted(s, &gaps, &mut n);
        s = cut_touching(s, &mut n);
        red.add("key_value", n);

        // 13. possible key text left on a line of the writer's own block.
        if own_rest {
            let mut n = 0u32;
            s = cut_key_tokens(&s, &mut n);
            red.add("private_key", n);
        }

        if truncated_bytes > 0 {
            s.push_str(&format!(" [truncated {truncated_bytes} bytes]"));
        }
        Scrubbed {
            text: s,
            truncated_bytes,
            redactions: red,
        }
    }
}

fn replace_count(
    re: &Regex,
    s: &str,
    with: &str,
    kind: &'static str,
    red: &mut Redactions,
) -> String {
    let mut n = 0u32;
    let out = re
        .replace_all(s, |_: &Captures| {
            n += 1;
            with.to_string()
        })
        .into_owned();
    red.add(kind, n);
    out
}

/// Replace the token (group 2) of a glued pattern, keeping what is in
/// front of it (group 1). Base64 characters glued straight on after the
/// token (`<jwt>/K6qq...`) are taken as part of it.
fn replace_glued(
    re: &Regex,
    s: &str,
    with: &str,
    kind: &'static str,
    red: &mut Redactions,
) -> String {
    let mut n = 0u32;
    let out = scan(re, s, |c| {
        let (Some(m), Some(lead)) = (c.get(0), c.get(1)) else {
            return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
        };
        n += 1;
        let tail = s[m.end()..]
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || "+/=_-".contains(ch)))
            .unwrap_or(s.len() - m.end());
        Scan::ReplaceTo(format!("{}{with}", lead.as_str()), m.end() + tail)
    });
    red.add(kind, n);
    out
}

/// The cut values a rule may leave beside what it hid.
const HIDDEN: [&str; 3] = ["<secret>", "<email>", "<cred>"];

/// `host:ab/<secret>@host2`, `key=<secret>Qm7x==@web01`: a rule cut part of
/// an unbroken value in front of an `@` and left the rest. When a value that
/// starts after `:` or `=` and runs to an `@` (or an `<email>`) holds a cut
/// and other text that is no path, all of it goes (FT-1944).
fn cut_touching(s: String, n: &mut u32) -> String {
    let mut out = String::new();
    let mut copied = 0;
    for (at, found) in s.match_indices(['@', '<']) {
        let email = found == "<" && s[at..].starts_with("<email>");
        if !(found == "@" || email) || at < copied {
            continue;
        }
        // Back over the value: cuts, base64 characters, and `=` as padding
        // at its end only. No further than `MAX_NAME * 8` bytes.
        let b = s.as_bytes();
        let mut start = at;
        let (mut cut, mut back) = (false, Vec::new());
        while start > copied && at - start < 8 * MAX_NAME {
            if let Some(h) = HIDDEN.iter().find(|h| s[..start].ends_with(**h)) {
                start -= h.len();
                cut = true;
                continue;
            }
            let c = b[start - 1];
            let padding = c == b'=' && b[start..at].iter().all(|x| *x == b'=');
            if !(c.is_ascii_alphanumeric() || b"+/_-".contains(&c) || padding) {
                break;
            }
            start -= 1;
            back.push(c);
        }
        let rest: String = back.iter().rev().map(|c| char::from(*c)).collect();
        let opens = start > 0 && matches!(b[start - 1], b':' | b'=');
        let has = |f: fn(&u8) -> bool| rest.bytes().any(|c| f(&c));
        let touched = if cut {
            rest.len() >= 4 && has(u8::is_ascii_uppercase) | has(u8::is_ascii_digit)
        } else {
            // With no cut beside it, only what reads as a piece of a token:
            // not `https://web01/<email>` or `to=backup2/<email>`.
            email
                && !rest.starts_with("//")
                && rest.len() >= 8
                && has(u8::is_ascii_uppercase)
                && has(u8::is_ascii_lowercase)
                && has(u8::is_ascii_digit)
        };
        if !(opens && touched) || path_like(&rest) {
            continue;
        }
        // The `//` of `scheme://` stays.
        if s[..start].ends_with(':') && s[start..at].starts_with("//") {
            start += 2;
        }
        out.push_str(&s[copied..start]);
        out.push_str("<secret>");
        copied = at;
        *n += 1;
    }
    if copied == 0 {
        return s;
    }
    out.push_str(&s[copied..]);
    out
}

/// Is what follows `host:` a port (`8443`, `8443/api`, `8080).`, `5432?x`)
/// rather than a password? Leading digits, then nothing or a character that
/// ends a URL part.
fn port_like(v: &str) -> bool {
    let digits = v.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0
        && v[digits..]
            .chars()
            .next()
            .is_none_or(|c| "/?#),.;".contains(c))
        && !(v[digits..].starts_with('/') && looks_secret(&v[digits + 1..]))
}

/// The run of token characters (letters, digits, `+ / _ - =`) around `at`,
/// as its start, its end and whether it is 32 or more characters that read
/// as a secret. Found once per run, so a line of nothing but `AKIA` is not
/// scanned again at every match.
fn token_run(s: &str, at: usize, depth: u8) -> (usize, usize, bool) {
    let b = s.as_bytes();
    let tok = |c: u8| c.is_ascii_alphanumeric() || b"+/_-=".contains(&c);
    let mut start = at;
    while start > 0 && tok(b[start - 1]) {
        start -= 1;
    }
    let mut end = at;
    while end < b.len() && tok(b[end]) {
        end += 1;
    }
    let run = &s[start..end];
    let secret = run.len() >= 32 && (looks_secret(run) || hides_secret(run, depth));
    (start, end, secret)
}

/// Is what follows `host:` a port and a path (`8443/api`) rather than a
/// password? Digits up to the first `/`.
fn port_path(v: &str) -> bool {
    match v.split_once('/') {
        // Digits, a slash and then random text is a base64 password that
        // starts with a digit, not a port and a path (FT-1406).
        Some((port, rest)) => {
            !port.is_empty()
                && port.bytes().all(|b| b.is_ascii_digit())
                && !(looks_secret(rest) || looks_secret(v))
        }
        None => false,
    }
}

fn placeholder(kind: &str, addr: &str, map: &mut BTreeMap<String, usize>, max: usize) -> String {
    if let Some(i) = map.get(addr) {
        return format!("<{kind}:{i}>");
    }
    if map.len() >= max {
        return format!("<{kind}:many>");
    }
    let i = map.len() + 1;
    map.insert(addr.to_string(), i);
    format!("<{kind}:{i}>")
}

/// Shortest value remembered by [`remember`]: a shorter one (`admin`,
/// `true`) is as likely a word as a secret, and a word is not hidden
/// wherever it stands.
const SEEN_MIN: usize = 12;

/// Most values remembered on one line, so the second pass stays cheap.
const SEEN_MAX: usize = 64;

/// Remember a value a secret rule removed from this line (see
/// [`forget_seen`]). A placeholder, a value with white space and one shorter
/// than [`SEEN_MIN`] are not, nor is a word of lower-case letters.
fn remember(seen: &mut Vec<String>, v: &str) {
    let v = v.trim_matches(['"', '\'', '\\']);
    if v.len() >= SEEN_MIN
        && seen.len() < SEEN_MAX
        && !v.contains(char::is_whitespace)
        && !v.contains(['<', '>'])
        // A plain word (`authentication`) is no secret to hide elsewhere on
        // the line, even when a rule cut it where it stood.
        && !v.bytes().all(|b| b.is_ascii_lowercase() || b"-_.".contains(&b))
    {
        seen.push(v.to_string());
    }
}

/// Replace every other copy of a removed value on the line (`"secret":"X"`
/// and then `"header":"X"`, or `WebSocket X ... session token X`): a value a
/// rule has judged a secret is a secret wherever it stands. Longest values
/// first. Returns how many copies went.
fn forget_seen(s: &mut String, seen: &mut Vec<String>) -> u32 {
    seen.sort_by_key(|v| std::cmp::Reverse(v.len()));
    seen.dedup();
    let mut gone = 0u32;
    for v in seen.iter() {
        let n = s.matches(v.as_str()).count();
        if n > 0 {
            *s = s.replace(v.as_str(), "<secret>");
            gone += n as u32;
        }
    }
    gone
}

/// Is `s` exactly one of the scrubber's own placeholders?
fn is_placeholder(s: &str) -> bool {
    patterns().placeholder.is_match(s)
}

/// Where to look on after a `name=value` match that holds no secret. The
/// value may itself start a pair (`msg: password=...`), so look again from it
/// when it holds a separator; otherwise skip past it. A value cut at the cap
/// may end inside a secret name (`x=AAAA…Apassword=…`): back up by the
/// longest name so it is matched whole. Each resume still moves forward by at
/// least half the cap, so the scan stays linear.
fn resume_after(s: &str, start: usize, end: usize, val: regex::Match) -> usize {
    let v = val.as_str();
    // A bare value that is itself a name (`host: token = x`) starts the next
    // pair. A quoted name (`'password' = 'x'`, Python-repr style, FT-1235)
    // does too, whatever the spacing.
    let names_next = (!v.starts_with(['"', '\'', '\\']) || quoted_word(v) || open_quoted_word(v))
        && s[val.end()..]
            .trim_start_matches([' ', '\t'])
            .starts_with([':', '=']);
    if v.contains(['=', ':']) || names_next {
        val.start()
    } else if value_cut(s, val.end()) {
        let mut at = val.end().saturating_sub(MAX_NAME);
        while !s.is_char_boundary(at) {
            at += 1;
        }
        at.max(start + 1)
    } else {
        end
    }
}

/// Punctuation that may stand after a value without being part of it.
const PUNCT: [char; 12] = [',', ';', '.', ':', ')', ']', '}', '&', '|', '"', '\'', '\\'];

/// The device's whole key list on top of [`cut_password_values`]: the value of
/// every key it takes for a secret (`auth`, `credentials`, `session_id`,
/// `accessToken`, ...), for a server log line (FT-1806).
pub fn cut_secret_values(line: &str) -> String {
    let line = line.to_string();
    seated(line.len(), move || cut_secret_values_here(&line))
}

fn cut_secret_values_here(line: &str) -> String {
    let p = patterns();
    let (mut seen, mut extra, mut gaps, mut n) = (Vec::new(), Vec::new(), Vec::new(), 0);
    let s = cut_flags(p, line, &mut n, &mut seen);
    let s = cut_keys(p, &s, &mut n, &mut seen, &mut extra, &mut gaps);
    let s = cut_password_values_here(&s);
    cut_noted(s, &gaps, &mut n)
}

/// The password, secret flag and cookie rules alone, over one line, for a
/// redactor on the server that has rules of its own for everything else
/// (FT-1806): short password names (`db_pass`, `pw`, `psk`, `passcode`), a
/// password up to the next white space whatever punctuation it holds, secret
/// flags and whole `Cookie:` values. What it removes becomes `<secret>`; a
/// `<secret>` already there takes along what is glued to it. No address,
/// e-mail or random-token rule runs.
pub fn cut_password_values(line: &str) -> String {
    let line = line.to_string();
    seated(line.len(), move || cut_password_values_here(&line))
}

fn cut_password_values_here(line: &str) -> String {
    let p = patterns();
    let (mut seen, mut gaps, mut n) = (Vec::new(), Vec::new(), 0);
    let s = cut_flags(p, line, &mut n, &mut seen);
    let s = cut_rest(p, s, seen, &mut n, false, &mut gaps);
    cut_noted(s, &gaps, &mut n)
}

/// The last pass: what the other rules leave of a password or a cookie. An
/// encoded run that holds one when decoded goes whole. `judged` says the
/// key/value rules have run on the line.
fn cut_rest(
    p: &Patterns,
    s: String,
    mut seen: Vec<String>,
    n: &mut u32,
    judged: bool,
    gaps: &mut Vec<String>,
) -> String {
    let mut s = cut_plain(p, s, &mut seen, n, judged, gaps);
    if needs_decode(&s) {
        s = scan(&p.run, &s, |c| {
            let Some(m) = c.get(0) else {
                return Scan::Resume(0);
            };
            let mut found = 0u32;
            if let Some(decoded) = decode_run(m.as_str()) {
                cut_plain(
                    p,
                    decoded,
                    &mut Vec::new(),
                    &mut found,
                    judged,
                    &mut Vec::new(),
                );
            }
            if found == 0 {
                return Scan::Resume(m.end());
            }
            *n += 1;
            Scan::Replace("<secret>".to_string())
        });
    }
    *n += forget_seen(&mut s, &mut seen);
    s
}

fn cut_plain(
    p: &Patterns,
    s: String,
    seen: &mut Vec<String>,
    n: &mut u32,
    judged: bool,
    gaps: &mut Vec<String>,
) -> String {
    let s = cut_pairs(p, &s, n, seen, judged, gaps);
    let s = cut_led(p, &s, n, seen);
    let s = cut_short_flags(p, &s, n, seen);
    cut_cookies(p, &s, n)
}

/// The start of a line that continues what the last pass hid on the line
/// before.
fn cut_carried(s: String, carry: Option<Carry>, n: &mut u32) -> String {
    let cut = match carry {
        Some(Carry::LateValue) => patterns().carry_head.captures(&s).and_then(|c| {
            let (lead, head) = (c.get(1)?, c.get(2)?);
            Some(format!("{}<secret>{}", lead.as_str(), &s[head.end()..]))
        }),
        Some(Carry::LateTail) => {
            let head = token_head(&s);
            token_tail(head).then(|| format!("<secret>{}", &s[head.len()..]))
        }
        _ => None,
    };
    match cut {
        Some(cut) => {
            *n += 1;
            cut
        }
        None => s,
    }
}

/// Does a line, after the last pass, end inside a password: in its redacted
/// value, or in a short password name with no value yet?
fn ends_in_password(s: &str) -> Option<Carry> {
    let short = |s: &str| {
        patterns()
            .dangling
            .captures(s)
            .and_then(|c| c.get(1))
            .is_some_and(|k| short_name(k.as_str()))
    };
    match s.strip_suffix("<secret>") {
        Some(rest) => (dangling_key(rest) || short(rest)).then_some(Carry::LateTail),
        None => short(s).then_some(Carry::LateValue),
    }
}

/// Remember a removed password in every form a copy of it may take: bare,
/// with what came glued to it, and that without the punctuation.
fn remember_forms(seen: &mut Vec<String>, bare: &str, whole: &str) {
    remember(seen, bare);
    let end = whole.trim_end_matches(PUNCT);
    for form in [whole, end, end.trim_start_matches(PUNCT)] {
        if form.len() >= SEEN_MIN
            && !seen.iter().any(|v| v == form)
            && seen.len() < SEEN_MAX
            && !is_placeholder(form)
            && !form.contains(char::is_whitespace)
            && !form
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b"-_.".contains(&b))
        {
            seen.push(form.to_string());
        }
    }
}

/// Password-type `name=value` pairs: a bare value goes up to white space,
/// with whatever an earlier rule left glued to its placeholder.
fn cut_pairs(
    p: &Patterns,
    s: &str,
    n: &mut u32,
    seen: &mut Vec<String>,
    judged: bool,
    gaps: &mut Vec<String>,
) -> String {
    let mut walk = Walk::default();
    scan(&p.key_value, s, |c| {
        let (Some(m), Some(key), Some(sep), Some(val)) = (c.get(0), c.get(1), c.get(2), c.get(3))
        else {
            return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
        };
        let v = val.as_str();
        // For a name the rules above know, they have judged the value; only
        // what is glued to its placeholder is left to take.
        let done_before = judged && secret_name(key.as_str()) && !v.starts_with('<');
        if !password_name(key.as_str()) || done_before {
            return Scan::Resume(resume_after(s, m.start(), m.end(), val));
        }
        // `pw: password = x`: the value is the next pair's name (FT-1943).
        if let Some(next) = names_next_pair(s, val.start(), val.end(), names_secret_value)
            && nested_end(s, v, val.end()).is_none()
        {
            let value = &s[next.value..];
            // The next pair's own key takes its value, or it is cut.
            if next.listed {
                let name = unquote(v).trim_end_matches([':', '=', '\\']);
                if password_name(name) || value.starts_with("<secret>") {
                    return Scan::Resume(val.start());
                }
                // `secret: "api_key": x`: no rule of this pass takes the
                // value of that name, so it goes here.
                let gap = &s[next.gap_start..next.value];
                let end = noted_end(s, next.value, gap);
                if end > next.value && !value.starts_with('<') {
                    *n += 1;
                    let kept = &s[m.start()..next.value];
                    return Scan::ReplaceTo(format!("{kept}<secret>"), end);
                }
                return Scan::Resume(val.start());
            }
            next.note(s, gaps);
        }
        let bare = quote_lead(v).is_none() && !v.starts_with(['"', '\'']);
        let end = if bare {
            walk.password_end(s, key.start(), sep.as_str(), val.start())
                .map_or(val.end(), |end| end.max(val.end()))
        } else {
            val.end()
        };
        let whole = &s[val.start()..end];
        let done = if bare {
            is_placeholder(whole.trim_end_matches(PUNCT))
        } else {
            is_placeholder(unquote(v))
        };
        if done || plain_pass(&s[..key.start()], key.as_str(), whole) {
            return Scan::Resume(if bare {
                end
            } else {
                resume_after(s, m.start(), m.end(), val)
            });
        }
        *n += 1;
        remember_forms(seen, unquote(v), whole);
        let head = format!("{}{}", key.as_str(), sep.as_str());
        if let Some(to) = unclosed_quote_end(s, v, val.end()) {
            return Scan::ReplaceTo(format!("{head}{}", redact_value(v)), to);
        }
        if let Some(to) = nested_end(s, v, val.end()) {
            return Scan::ReplaceTo(format!("{head}<secret>"), to.max(end));
        }
        let to = value_end(s, val.end(), v).max(end);
        Scan::ReplaceTo(format!("{head}{}", redact_value(v)), to)
    })
}

/// A password-type value that opens with `,`, `;`, `&` or `}`.
fn cut_led(p: &Patterns, s: &str, n: &mut u32, seen: &mut Vec<String>) -> String {
    let mut walk = Walk::default();
    scan(&p.led_value, s, |c| {
        let (Some(m), Some(key), Some(sep), Some(val)) = (c.get(0), c.get(1), c.get(2), c.get(3))
        else {
            return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
        };
        // `?password=&user=x` is an empty value in a query.
        let next_field = val.as_str().starts_with('&') && s[..key.start()].ends_with(['?', '&']);
        if next_field || !password_name(key.as_str()) {
            return Scan::Resume(val.start().max(m.start() + 1));
        }
        let Some(end) = walk.password_end(s, key.start(), sep.as_str(), val.start()) else {
            return Scan::Resume(val.start());
        };
        let whole = &s[val.start()..end];
        *n += 1;
        remember_forms(seen, whole.trim_matches(PUNCT), whole);
        Scan::ReplaceTo(format!("{}{}<secret>", key.as_str(), sep.as_str()), end)
    })
}

/// `--pass x`, `--psk x`: the flags of the short password names.
fn cut_short_flags(p: &Patterns, s: &str, n: &mut u32, seen: &mut Vec<String>) -> String {
    scan(&p.flag_value, s, |c| {
        let (Some(m), Some(dash), Some(name), Some(gap), Some(val)) =
            (c.get(0), c.get(1), c.get(2), c.get(3), c.get(4))
        else {
            return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
        };
        let v = val.as_str();
        if !short_name(name.as_str())
            || is_placeholder(unquote(v))
            || plain_pass(&s[..name.start()], name.as_str(), v)
        {
            return Scan::Resume(dash.start().max(m.start() + 1));
        }
        *n += 1;
        remember_forms(seen, unquote(v), v);
        Scan::ReplaceTo(
            format!(
                "{}{}{}{}{}",
                &s[m.start()..dash.start()],
                dash.as_str(),
                name.as_str(),
                gap.as_str(),
                redact_value(v)
            ),
            val.end(),
        )
    })
}

/// The whole value of a `Cookie:` or `Set-Cookie:` header: every pair and
/// attribute, to the end of the line or of the quoted string the header is
/// in. A quoted value was taken whole by the key/value rule.
fn cut_cookies(p: &Patterns, s: &str, n: &mut u32) -> String {
    let mut walk = Walk::default();
    scan(&p.cookie, s, |c| {
        let (Some(m), Some(sep)) = (c.get(0), c.get(1)) else {
            return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
        };
        let at = m.end();
        let rest = &s[at..];
        let head = &s[m.start()..at];
        // A list of cookies, as a header map prints it; its `[` may have
        // been taken for the value already.
        let listed = rest
            .strip_prefix("<secret>")
            .is_some_and(|r| r.trim_start_matches([' ', '\t']).starts_with(['\'', '"']));
        if listed || rest.starts_with('[') {
            let stop = rest.find([']', '\n', '\r']).unwrap_or(rest.len());
            work::add(stop);
            if !rest[..stop].contains('=') {
                return Scan::Resume(at + stop);
            }
            *n += 1;
            let open = if listed { "" } else { "[" };
            return Scan::ReplaceTo(format!("{head}{open}<secret>"), at + stop);
        }
        let json = sep
            .as_str()
            .trim_start_matches('\\')
            .starts_with(['"', '\'']);
        if json || rest.starts_with(['"', '\'', '\\']) {
            return Scan::Resume(at);
        }
        let open = walk.open_at(s, sep.start());
        let end = line_end(s, open, at, |_, _| false);
        work::add(end - at);
        // A cookie is `name=value`; `cookie: not found` is prose. No header
        // inside this stretch can hold one either.
        if !s[at..end].contains('=') {
            return Scan::Resume(end.max(at));
        }
        *n += 1;
        Scan::ReplaceTo(format!("{head}<secret>"), end)
    })
}

/// Walks a line from left to right for where values end, so that many
/// matches on one line cost no more than the line.
#[derive(Default)]
struct Walk {
    /// Bytes whose quotes have been counted.
    counted: usize,
    double: bool,
    single: bool,
    /// The last stretch found: its start, its end and what it was judged by.
    run: Option<(usize, usize, bool, (bool, bool))>,
}

impl Walk {
    /// Is a double or a single quote open at `at`? Asked with rising `at`.
    fn open_at(&mut self, s: &str, at: usize) -> (bool, bool) {
        if at < self.counted {
            (self.counted, self.double, self.single) = (0, false, false);
        }
        for b in &s.as_bytes()[self.counted..at] {
            work::add(1);
            self.double ^= *b == b'"';
            self.single ^= *b == b'\'';
        }
        self.counted = at;
        (self.double, self.single)
    }

    /// Where a password's bare value starting at `at` ends: at white space,
    /// or at a `;` with a `name=value` pair after it. `None` after a quoted
    /// key (`"password":123,`), where the next JSON field stays. In a URL
    /// query it ends at `&` or `#`, and inside a quoted string at the quote
    /// that closes the string.
    fn password_end(&mut self, s: &str, key_start: usize, sep: &str, at: usize) -> Option<usize> {
        if sep.trim_start_matches('\\').starts_with(['"', '\'']) && sep.contains(':') {
            return None;
        }
        let query = s[..key_start].ends_with(['?', '&']);
        let open = self.open_at(s, key_start);
        if let Some((from, end, q, o)) = self.run
            && from <= at
            && at < end
            && (q, o) == (query, open)
        {
            return Some(end);
        }
        let end = line_end(s, open, at, |c, after| {
            c.is_whitespace() || (query && "&#\"'".contains(c)) || (c == ';' && pair_follows(after))
        });
        self.run = Some((at, end, query, open));
        Some(end)
    }
}

/// Does `name=value` follow (`;Database=app`, `;User Id=sa`)?
fn pair_follows(after: &str) -> bool {
    let head = &after.as_bytes()[..after.len().min(48)];
    if !head.first().is_some_and(u8::is_ascii_alphabetic) {
        return false;
    }
    let name = head
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || b"_.- ".contains(b))
        .count();
    head.get(name) == Some(&b'=')
        && head
            .get(name + 1)
            .is_some_and(|b| !b.is_ascii_whitespace() && !b"=;".contains(b))
}

/// The first place at or after `at` where `stop` holds (given the character
/// and what follows it), a line ends, or a quoted string open before the
/// value closes.
fn line_end(
    s: &str,
    (double, single): (bool, bool),
    at: usize,
    stop: impl Fn(char, &str) -> bool,
) -> usize {
    let boundary = |c: char| c.is_whitespace() || ",}]):;|&>".contains(c);
    let rest = &s[at..];
    let mut slashes = None;
    for (i, c) in rest.char_indices() {
        work::add(1);
        let after = &rest[i + c.len_utf8()..];
        if c == '\n' || c == '\r' || stop(c, after) {
            return at + i;
        }
        if ((c == '"' && double) || (c == '\'' && single))
            && after.chars().next().is_none_or(boundary)
        {
            return at + slashes.unwrap_or(i);
        }
        slashes = (c == '\\').then(|| slashes.unwrap_or(i));
    }
    s.len()
}

/// Is the value of a key named just `pass` a counter or a status word
/// (`pass=12,fail=0`, `first pass: ok`, `--- PASS: TestName`)? Only the bare
/// name: `db_pass=12` is a password.
fn plain_pass(before: &str, name: &str, val: &str) -> bool {
    if !name.eq_ignore_ascii_case("pass") {
        return false;
    }
    if name == "PASS" && before.ends_with("--- ") {
        return true;
    }
    let v = unquote(val);
    if v.len() > 64 {
        return false;
    }
    let plain = |v: &str| {
        let v = v.trim_end_matches(['.', ':', ')', ']', '}', '%']);
        let count = |n: &str| (1..=6).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit());
        let (a, b) = v.split_once('/').unwrap_or((v, "0"));
        (count(a) && count(b))
            || [
                "ok",
                "okay",
                "done",
                "true",
                "false",
                "yes",
                "no",
                "none",
                "null",
                "fail",
                "failed",
                "passed",
                "skipped",
                "success",
                "error",
                "running",
                "complete",
                "completed",
            ]
            .iter()
            .any(|w| v.eq_ignore_ascii_case(w))
    };
    let mut pieces = v.split([',', ';']);
    pieces.next().is_some_and(plain)
        && pieces.all(|piece| {
            piece.is_empty()
                || piece
                    .split_once('=')
                    .is_some_and(|(k, v)| !password_name(k) && plain(v))
        })
}

/// Does a password key take `run`: one inside it, followed by `=`, or one at
/// the end of `before`, followed by `=` or `:`?
fn password_key_at(before: &str, run: &str) -> bool {
    let key = |t: &str| {
        let name = t
            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || "_.-".contains(c)))
            .next();
        password_name(name.unwrap_or(""))
    };
    let quoting = [' ', '\t', '"', '\'', '\\'];
    before
        .trim_end_matches(quoting)
        .strip_suffix([':', '='])
        .is_some_and(|t| key(t.trim_end_matches(quoting)))
        || run.match_indices('=').any(|(i, _)| key(&run[..i]))
}

/// Where the first password key inside `run` starts, when something stands
/// in front of it: just past the separator before its name, else 0.
fn key_front(run: &str) -> usize {
    let mut start = 0;
    for (i, c) in run.char_indices() {
        if c == '=' && password_name(&run[start..i]) {
            return start;
        }
        if !(c.is_ascii_alphanumeric() || "_.-".contains(c)) {
            start = i + c.len_utf8();
        }
    }
    0
}

/// Does `value` hold a symbol a password has and ordinary text in front of an
/// address does not: one of `!$*^#~` followed by a letter or digit, or at the
/// end (`Summer2024!pass`, `hunter2!`; not `x!=bob`)? (FT-1869)
fn password_symbol(value: &str) -> bool {
    let b = value.as_bytes();
    b.iter()
        .enumerate()
        .any(|(i, c)| b"!$*^#~".contains(c) && b.get(i + 1).is_none_or(u8::is_ascii_alphanumeric))
}

/// Is one piece in front of a password key a secret by itself?
fn secret_piece(piece: &str) -> bool {
    let core: String = piece.chars().filter(char::is_ascii_alphanumeric).collect();
    random_run(&core) || password_symbol(piece)
}

/// Is the last part of a name a short password name?
fn short_name(name: &str) -> bool {
    name_parts(name)
        .last()
        .is_some_and(|last| SHORT_PASSWORDS.contains(&last.as_str()) || last.ends_with("passcode"))
}

/// Does the key name say its value is a password or a shared secret, which
/// may hold any punctuation?
fn password_name(name: &str) -> bool {
    const WORDS: &[&str] = &["password", "passwd", "passphrase", "secret", "secretkey"];
    if short_name(name) {
        return true;
    }
    let parts = name_parts(name);
    let Some(last) = parts.last() else {
        return false;
    };
    WORDS.iter().any(|w| last.ends_with(w))
        || (last == "key" && parts.len() >= 2 && parts[parts.len() - 2] == "secret")
}

/// Short password names, matched only as a whole name part (`db_pass`, not
/// `bypass` or `compass`), and the usual run-together ones. Judged in the
/// last pass, so the words after such a key are still read by every other
/// rule.
const SHORT_PASSWORDS: &[&str] = &[
    "pwd",
    "pass",
    "pw",
    "psk",
    "dbpass",
    "dbpw",
    "rootpass",
    "userpass",
    "adminpass",
    "smtppass",
    "wifipass",
    "wifipsk",
];

/// Is the key in front of `val` the user of `-u "name:"`, with `val` opening
/// at the quote that closes it?
fn closes_login_user(before: &str, val: &str) -> bool {
    let Some(q) = before
        .chars()
        .next_back()
        .filter(|c| matches!(c, '"' | '\''))
    else {
        return false;
    };
    let mut rest = val.chars();
    if rest.next() != Some(q) || !rest.next().is_none_or(|c| c.is_whitespace() || c == ',') {
        return false;
    }
    let flag = before.trim_end_matches([' ', '\t', '=', ',', '"', '\'']);
    flag.ends_with("-u") || flag.ends_with("--user")
}

/// The device's key/value rule: the value of a key whose name says it is a
/// secret goes, the key stays.
fn cut_keys(
    p: &Patterns,
    s: &str,
    n: &mut u32,
    seen: &mut Vec<String>,
    extra: &mut Vec<String>,
    gaps: &mut Vec<String>,
) -> String {
    scan(&p.key_value, s, |c| {
        let (Some(m), Some(key), Some(sep), Some(val)) = (c.get(0), c.get(1), c.get(2), c.get(3))
        else {
            return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
        };
        // `credentials: --password x`: the value of the key is a flag
        // that takes a secret, and the flag rule below cuts what it
        // takes; cutting the flag here would leave the secret behind.
        // The flag rule needs a space in front of the flag and a closed
        // quote, so two shapes are cut here: `credentials:--password x`
        // (glued) and `credentials: --password "x` (an opening quote
        // never closed), to the end of the value or of the token
        // (FT-1230).
        if let Some(vs) = flag_takes_secret(s, val.as_str(), val.end()) {
            let glued = !sep.as_str().ends_with([' ', '\t']);
            if let Some((text, end)) = cut_flag_value(s, vs, glued)
                && !is_placeholder(unquote(&s[vs..end]))
            {
                *n += 1;
                return Scan::ReplaceTo(
                    format!(
                        "{}{}{}{}{text}",
                        key.as_str(),
                        sep.as_str(),
                        val.as_str(),
                        &s[val.end()..vs]
                    ),
                    end,
                );
            }
            return Scan::Resume(val.start());
        }
        // `-u "apikey:" -H x`: the quote after the colon closes the
        // login's user, and what follows is no value of it.
        if sep.as_str() == ":" && closes_login_user(&s[..key.start()], val.as_str()) {
            return Scan::Resume(val.start() + 1);
        }
        // `--token-value=x`: a long flag is judged like a flag.
        let flag_key = s[..key.start()].ends_with("--");
        let secret = secret_name(key.as_str())
            || (flag_key && flag_secret(key.as_str()))
            || env_key_value(key.as_str(), val.as_str());
        if !secret || is_placeholder(unquote(val.as_str())) {
            return Scan::Resume(resume_after(s, m.start(), m.end(), val));
        }
        // `invalid token: "user_token": "x"`: the value is the name of the
        // pair that follows, so what that pair holds is the secret, not
        // its name (FT-1943). Where the pair goes whole with the name
        // (`secret=api_key = "x"`), it still does. Only a name made of
        // listed words stays readable: `"open-secret": x` may as well be a
        // password and its error.
        if let Some(next) = names_next_pair(s, val.start(), val.end(), names_secret_value)
            && nested_end(s, val.as_str(), val.end()).is_none()
        {
            if next.listed {
                return Scan::Resume(val.start());
            }
            // Not a listed name: cut as before, and the value behind it too.
            next.note(s, gaps);
        }
        *n += 1;
        // `token='abc = x`: a quote that is never closed takes the rest
        // of the line. What follows is part of the secret, never the
        // name of the next pair (FT-1292).
        remember(seen, unquote(val.as_str()));
        // A bare value longer than the pattern's cap is remembered whole
        // too: a copy elsewhere on the line must not lose only its front.
        let whole = whole_value(s, val.start(), val.end());
        if whole.len() > val.len() {
            remember(seen, unquote(whole));
        }
        // For the last pass: a copy without the punctuation that came
        // with it.
        let bare = unquote(val.as_str());
        let trimmed = bare.trim_end_matches(PUNCT);
        if trimmed.len() < bare.len() {
            remember(extra, trimmed);
        }
        if let Some(end) = unclosed_quote_end(s, val.as_str(), val.end()) {
            return Scan::ReplaceTo(
                format!(
                    "{}{}{}",
                    key.as_str(),
                    sep.as_str(),
                    redact_value(val.as_str())
                ),
                end,
            );
        }
        // `secret=api_key="x"`: the value is itself a key and the quote
        // ends the pattern's value; the quoted value goes with it
        // (FT-1231).
        if let Some(end) = nested_end(s, val.as_str(), val.end()) {
            return Scan::ReplaceTo(format!("{}{}<secret>", key.as_str(), sep.as_str()), end);
        }
        Scan::ReplaceTo(
            format!(
                "{}{}{}",
                key.as_str(),
                sep.as_str(),
                redact_value(val.as_str())
            ),
            value_end(s, val.end(), val.as_str()),
        )
    })
}

/// `--password x`, `--auth-token x`: the value of a secret flag goes, the
/// flag stays. Run twice: once in front of the other rules (a rule that
/// takes the flag name for a value, like `Basic --auth-token`, would
/// otherwise leave the real value behind, FT-1232) and once in its place
/// among the key/value rules. A value already cut is left alone.
fn cut_flags(p: &Patterns, s: &str, n: &mut u32, seen: &mut Vec<String>) -> String {
    let s = &cut_logins(p, s, None, n, seen);
    let spaced_at = p.space_password_command.find(s).map(|m| m.start());
    // Where the command part in front of a match starts, and how far that
    // has been looked for: matches only move on, so the line is read once.
    let (mut part, mut read) = (0, 0);
    // what [`container_command`] said of the part, once that cannot change
    let mut command_of_part: Option<(usize, bool)> = None;
    scan(&p.flag_value, s, |c| {
        let (Some(m), Some(dash), Some(name), Some(gap), Some(val)) =
            (c.get(0), c.get(1), c.get(2), c.get(3), c.get(4))
        else {
            return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
        };
        // `curl --user name:password`: the part after the colon goes.
        if let Some(i) = s
            .get(read..m.start())
            .and_then(|new| new.rfind(['|', '&', ';', '(', '\n']))
        {
            part = read + i + 1;
        }
        read = read.max(m.start());
        let box_cmd = match command_of_part {
            Some((of, is)) if of == part => is,
            _ => {
                let (is, settled) = container_command(&s[part..m.start()]);
                command_of_part = settled.then_some((part, is));
                is
            }
        };
        if let Some(user) = user_pair(dash.as_str(), name.as_str(), val.as_str(), box_cmd) {
            *n += 1;
            remember(seen, &user.1);
            return Scan::ReplaceTo(
                format!(
                    "{}{}{}{}{}",
                    &s[m.start()..dash.start()],
                    dash.as_str(),
                    name.as_str(),
                    gap.as_str(),
                    user.0
                ),
                val.end(),
            );
        }
        // `-p x` is a password only after a command that says so.
        let short = dash.as_str() == "-"
            && name.as_str() == "p"
            && spaced_at.is_some_and(|at| at < m.start());
        if !(short || flag_secret(name.as_str())) || is_placeholder(unquote(val.as_str())) {
            return Scan::Resume(dash.start().max(m.start() + 1));
        }
        *n += 1;
        remember(seen, unquote(val.as_str()));
        let end = value_end(s, val.end(), val.as_str());
        let head = format!(
            "{}{}{}{}",
            &s[m.start()..dash.start()],
            dash.as_str(),
            name.as_str(),
            gap.as_str()
        );
        // `--token Bearer X`, `--auth Basic X`: the value is the scheme and
        // the credential is the word after it; both go, or the early cut
        // would leave X to a rule that no longer sees its scheme.
        // The scheme word may be quoted on its own (`--token "Bearer" X`,
        // FT-1234).
        if auth_scheme(unquote(val.as_str()))
            && let Some(cred_end) = scheme_credential_end(s, end)
        {
            return Scan::ReplaceTo(format!("{head}<secret>"), cred_end);
        }
        Scan::ReplaceTo(format!("{head}{}", redact_value(val.as_str())), end)
    })
}

/// Is the command the flag belongs to a container or user command
/// (`docker run -u app:grp`, `sudo -u app:grp`)? The command is the first
/// word of the part after the last `|`, `&`, `;` or `(` (a path or a
/// leading `sudo` does not matter), not any earlier word on the line. Not a
/// registry login (`docker login`) and not a command that runs `curl` or
/// `wget` (`kubectl exec x -- curl`): there `-u` names a login (FT-1389).
/// Also: is that the answer however much longer the part gets?
fn container_command(part: &str) -> (bool, bool) {
    work::add(part.len());
    let mut words = part.split_whitespace();
    let mut first = words.next().unwrap_or("");
    // may more text behind `part` still change the words read?
    let mut settled = part.trim_start().contains(char::is_whitespace);
    if first == "sudo" {
        let after = part.trim_start()["sudo".len()..].trim_start();
        match words.next() {
            Some(next) if !next.starts_with('-') => {
                first = next;
                settled = after.contains(char::is_whitespace);
            }
            next => settled = next.is_some(),
        }
    }
    let name = first.rsplit('/').next().unwrap_or("");
    let is = ["docker", "podman", "nerdctl", "kubectl", "sudo", "su", "ps"]
        .iter()
        .any(|k| name.eq_ignore_ascii_case(k));
    (is, settled)
}

/// Commands whose `-u` and `--user` name a user and a group, or no login at
/// all: after a separator, one of them ends the login in front of it.
const NOT_LOGIN: &[&str] = &[
    "buildah",
    "chown",
    "chroot",
    "date",
    "docker",
    "git",
    "install",
    "journalctl",
    "kubectl",
    "nerdctl",
    "podman",
    "ps",
    "rsync",
    "runuser",
    "sort",
    "su",
    "sudo",
];

/// Words that run the command after them: the command is looked for behind
/// them and `NAME=value` words, and after one of them behind flags and
/// numbers (`timeout 5`) too (FT-1869).
const WRAPPERS: &[&str] = &[
    "!", "{", "command", "do", "elif", "else", "env", "exec", "if", "ionice", "nice", "nohup",
    "setsid", "stdbuf", "then", "time", "timeout", "while",
];

/// The only commands that end a login when glued to their separator
/// (`h;docker run -u app:grp`), with [`WRAPPERS`]. Kept short: text like
/// `a=x;sort` is as likely part of an argument.
const GLUED: &[&str] = &["docker", "kubectl", "nerdctl", "podman", "sudo"];

/// Is `word`, where a command starts, one that runs a later word?
/// `wrapped` says a wrapper stands in front of it.
fn wrapper(word: &str, wrapped: bool) -> bool {
    WRAPPERS.contains(&command_name(word).as_str())
        || (wrapped && word.starts_with(['-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9']))
        || word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// What joins a command word to the text around it: quotes, a key (`cmd=`,
/// `msg="`), brackets and the commas of a JSON or argv list.
const WORD_GLUE: &[char] = &[
    '"', '\'', '`', '=', ':', ',', '[', ']', '{', '}', '(', ')', '<', '>', '$', '|', '&', ';', '\\',
];

/// A word's command name: no path, no `.exe`, in lower case.
fn command_name(word: &str) -> String {
    let w = word.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    match w.strip_suffix(".exe") {
        Some(stem) => stem.to_string(),
        None => w,
    }
}

/// Is it a container engine, whose `login` is a registry login?
fn engine_name(name: &str) -> bool {
    matches!(name, "docker" | "podman" | "nerdctl" | "buildah")
}

/// Whose login `-u` and `--user` name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Login {
    /// `docker login` and kin.
    Registry,
    Curl,
    /// Like `curl`, but `-U` is its user agent.
    Wget,
}

/// The quote that is open in a text read byte by byte, with the number of
/// backslashes it was opened behind (`\"` in JSON inside a string).
#[derive(Debug, Clone, Copy, Default)]
struct Quote(Option<(u8, usize)>);

impl Quote {
    fn feed(&mut self, c: u8, slashes: usize) {
        if c != b'"' && c != b'\'' {
            return;
        }
        match self.0 {
            None => self.0 = Some((c, slashes)),
            Some((q, deep))
                if q == c && ((c == b'\'' && deep == 0) || slashes % (2 * (deep + 1)) == deep) =>
            {
                self.0 = None;
            }
            Some(_) => {}
        }
    }
}

/// The quotes of a line as far as it has been read from its start: the
/// string that is open, and the one open inside it (the shell text of
/// `sh -c "..."` has quotes of its own).
#[derive(Debug, Default)]
struct Quotes {
    at: usize,
    slashes: usize,
    outer: Quote,
    inner: Quote,
    /// Strings opened so far: it names the one that is open.
    opened: usize,
    /// A string closed with a quote still open inside it.
    crooked: bool,
}

impl Quotes {
    fn read(&mut self, line: &str, to: usize) {
        for &c in line.as_bytes().get(self.at..to).unwrap_or_default() {
            if c == b'\\' {
                self.slashes += 1;
                continue;
            }
            let was = self.outer.0.is_some();
            self.outer.feed(c, self.slashes);
            match (was, self.outer.0.is_some()) {
                (true, true) => self.inner.feed(c, self.slashes),
                (false, true) => self.opened += 1,
                (true, false) => {
                    self.crooked |= self.inner.0.is_some();
                    self.inner = Quote::default();
                }
                (false, false) => {}
            }
            self.slashes = 0;
        }
        self.at = self.at.max(to);
    }

    /// The open string, if any.
    fn string(&self) -> Option<usize> {
        self.outer.0.map(|_| self.opened)
    }

    /// The quote character in force here.
    fn top(&self) -> Option<u8> {
        self.inner.0.or(self.outer.0).map(|(q, _)| q)
    }

    /// Do the quotes of the whole line pair up? An odd apostrophe
    /// (`can't`) or a quote cut off leaves the parse a guess.
    fn balanced(line: &str) -> bool {
        let mut q = Quotes::default();
        q.read(line, line.len());
        q.outer.0.is_none() && !q.crooked
    }

    /// Is a separator here one of the login command's shell, not text of a
    /// quoted argument of it? Either no string is open, or the one that
    /// held the command is, with no quote open inside it.
    fn outside(&self, command: Option<usize>) -> bool {
        match self.string() {
            None => true,
            open => open == command && self.inner.0.is_none(),
        }
    }
}

/// Is the separator that ends at `at` of `word` escaped (`a=x\;sort`)?
fn escaped_separator(word: &str, at: usize) -> bool {
    let head = word.get(..at).unwrap_or(word);
    let before = head.trim_end_matches([';', '|', '&']);
    (before.len() - before.trim_end_matches('\\').len()) % 2 == 1
}

/// A command glued to the separator in front of it (`h;docker`): where the
/// separator ends in `word`, and the command. Only [`GLUED`] and
/// [`WRAPPERS`].
fn glued_command(word: &str) -> Option<(usize, &str)> {
    let at = word
        .rfind([';', '|'])
        .max(word.rfind("&&").map(|i| i + 1))?
        + 1;
    let cmd = word[at..].trim_end_matches(['"', '\'', '`', ')', '\\']);
    let name = command_name(cmd);
    ((GLUED.contains(&name.as_str()) || WRAPPERS.contains(&name.as_str()))
        && !escaped_separator(word, at))
    .then_some((at, cmd))
}

/// Does the text end in a line continuation?
fn continued(s: &str) -> bool {
    s.trim_end().ends_with('\\')
}

/// A login that goes on to the next line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Carried {
    login: Login,
    /// The quotes of a line of the command did not pair up.
    unsure: bool,
    /// A quote stood on a line of the command.
    quoted: bool,
}

/// Where the login changes along a text, and what goes on after it.
type Changes = (Vec<(usize, Option<Login>)>, Option<Carried>);

/// Where `-u` and `--user` name a login, as changes along the text: from each
/// position on there is none, or whose it is. Also the login that goes on to
/// the next line, when the text ends in `\`. One walk over the words.
///
/// A login goes on to the end of the line (and over continued lines). It
/// ends only when that is certain: at a separator (`&&`, `||`, `|`, `;`,
/// `&` on its own, or at the end of a word, not escaped) that is outside every quoted
/// argument ([`Quotes::outside`]) on a line whose quotes pair up, followed
/// by a command of [`NOT_LOGIN`], which starts afresh. So does such a
/// command inside `$(...)`, up to its `)`. A separator glued in front of one
/// of [`GLUED`], the [`WRAPPERS`], `git`, `journalctl` and `wget`'s own `-U`
/// count only with no quote in front of them in the command. Anything unsure
/// keeps the login on, which hides more.
fn login_changes(s: &str, before: Option<Carried>) -> Changes {
    let mut changes = Vec::new();
    let mut start = 0;
    let mut login = before.map(|c| c.login);
    let mut unsure = before.is_some_and(|c| c.unsure);
    let mut quoted = before.is_some_and(|c| c.quoted);
    // Where a command starts: 0 no, 1 yes, 2 yes, behind a wrapper.
    let (mut engine, mut command) = (false, 0u8);
    // The string the login command stands in.
    let mut outer = Vec::new();
    let mut carried = None;
    for line in s.split_inclusive('\n') {
        let mut quotes = Quotes::default();
        unsure |= !Quotes::balanced(line);
        // a string named on an earlier line is not one of this one's
        let mut held = None;
        // With any quote in front, a stray apostrophe can make the quotes
        // pair up wrongly: only what ended a login before the rewrite does.
        let first_quote = line.find(['"', '\'', '`']);
        let quote_before = |to: usize| quoted || first_quote.is_some_and(|q| q < to);
        changes.push((start, login));
        for word in line.split_whitespace() {
            let in_line = word.as_ptr() as usize - line.as_ptr() as usize;
            let at = start + in_line;
            quotes.read(line, in_line);
            let bare = word.trim_matches(['"', '\'', '`', '\\']);
            let inner = bare.rsplit("$(").next().unwrap_or("");
            let mut substitution = inner.len() < bare.len();
            if substitution {
                // `'$(x'` is text, not a substitution.
                quotes.read(line, in_line + word.rfind("$(").unwrap_or(0));
                substitution = !unsure && quotes.top() != Some(b'\'');
            }
            if substitution {
                outer.push(login);
                command = 1;
            }
            // Is this word where a command starts?
            let starts = command > 0;
            if starts {
                let name = inner.trim_end_matches([')', ';']);
                let plain = !quote_before(in_line);
                let word_name = command_name(name);
                if NOT_LOGIN.contains(&word_name.as_str())
                    && (plain || !matches!(word_name.as_str(), "git" | "journalctl"))
                {
                    (login, engine, command) = (None, false, 0);
                    changes.push((at, login));
                } else if plain && wrapper(name, command == 2) {
                    if WRAPPERS.contains(&command_name(name).as_str()) {
                        command = 2;
                    }
                } else {
                    command = 0;
                }
            }
            let mut from = at;
            for token in word.split_inclusive(WORD_GLUE) {
                let name = command_name(token.trim_end_matches(WORD_GLUE));
                engine |= engine_name(&name);
                let found = match name.as_str() {
                    "curl" => Some(Login::Curl),
                    "wget" if login == Some(Login::Curl) && (!starts || quote_before(in_line)) => {
                        Some(Login::Curl)
                    }
                    "wget" => Some(Login::Wget),
                    "login" if engine => login.or(Some(Login::Registry)),
                    _ => None,
                };
                if found.is_some() {
                    let end = token.trim_end_matches(WORD_GLUE).len();
                    if login.is_none() || starts {
                        quotes.read(line, from - start + end);
                        held = quotes.string();
                    }
                    login = found;
                    changes.push((from + end, login));
                }
                from += token.len();
            }
            if let Some((k, cmd)) = glued_command(word)
                && !quote_before(in_line + k)
            {
                let name = command_name(cmd);
                if NOT_LOGIN.contains(&name.as_str()) {
                    (login, engine) = (None, engine_name(&name));
                    changes.push((at + k, login));
                } else {
                    command = 2;
                }
            }
            if bare.ends_with(')')
                && let Some(prior) = outer.pop()
            {
                login = prior;
                changes.push((at + word.len(), login));
            }
            let separated = matches!(word, "&" | "|")
                || word.ends_with(';')
                || word.ends_with("&&")
                || word.ends_with("||");
            if separated && !escaped_separator(word, word.len()) {
                quotes.read(line, in_line + word.len() - 1);
                if !unsure && quotes.outside(held) {
                    command = 1;
                    engine = false;
                }
            }
        }
        start += line.len();
        quoted |= first_quote.is_some();
        if continued(line) {
            carried = login.map(|login| Carried {
                login,
                unsure,
                quoted,
            });
        } else {
            carried = None;
            (login, engine, command, unsure, quoted) = (None, false, 0, false, false);
            outer.clear();
        }
    }
    (changes, carried)
}

/// Where the password of a login that starts at `at` ends. `lead` is the
/// quote the whole `user:password` opened with (`"`, `'`, `\"`), or nothing.
fn login_password_end(s: &str, at: usize, lead: &str) -> usize {
    // The rest of the text; nothing below reads past the end of the line.
    let line = &s[at..];
    let b = line.as_bytes();
    let line_end = |from: usize| {
        at + b
            .get(from..)
            .and_then(|r| r.iter().position(|c| *c == b'\n'))
            .map_or(b.len(), |i| from + i)
    };
    // May a string end in front of `i`?
    let boundary = |i: usize| {
        b.get(i)
            .is_none_or(|c| c.is_ascii_whitespace() || b",;:)]}|&<>".contains(c))
    };
    // The quote that closes one opened with `deep` backslashes, at or after
    // `from`: where its own backslashes start, and the byte after it. Quotes
    // behind more backslashes are part of the value.
    let close = |from: usize, q: u8, deep: usize| {
        let mut slashes = 0;
        for (i, &c) in b.iter().enumerate().skip(from) {
            if c == b'\n' {
                break;
            }
            if c == q
                && if deep == 0 {
                    q == b'\'' || slashes % 2 == 0
                } else {
                    slashes <= deep
                }
            {
                return Some((i - if deep == 0 { 0 } else { slashes }, i + 1));
            }
            slashes = if c == b'\\' { slashes + 1 } else { 0 };
        }
        None
    };
    let mut i = 0;
    if let Some(&q) = lead.as_bytes().last() {
        let Some((end, after)) = close(0, q, lead.len() - 1) else {
            return line_end(0);
        };
        if boundary(after) {
            return at + end;
        }
        // `"a"b`: the word goes on.
        i = after;
    }
    // A shell word: up to white space, or a quote that closes what holds the
    // pair; quoted parts and escaped characters belong to it.
    while i < b.len() {
        match b[i] {
            c if c.is_ascii_whitespace() => return at + i,
            b'\\' if matches!(b.get(i + 1), Some(b'"' | b'\'')) && boundary(i + 2) => {
                return at + i;
            }
            b'\\' => i += 2,
            q @ (b'"' | b'\'') => {
                if (i > 0 || !lead.is_empty()) && boundary(i + 1) {
                    return at + i;
                }
                let Some((_, after)) = close(i + 1, q, 0) else {
                    return line_end(i);
                };
                i = after;
            }
            _ => i += 1,
        }
    }
    at + b.len()
}

/// Is it a flag a registry login takes the pair after: a long one, or `-u`,
/// also behind other short flags (`-su`) or glued to the user (`-uname:`)?
fn registry_flag(flag: &str) -> bool {
    flag.starts_with("--")
        || flag
            .trim_start_matches('-')
            .trim_start_matches(|c| "sSkfLvi".contains(c))
            .starts_with('u')
}

/// In a login context whatever follows `user:` is the password, however
/// short or plain, also glued to the flag (`-uname:pass`, `--user=name:pass`)
/// (FT-1389).
fn cut_logins(
    p: &Patterns,
    s: &str,
    before: Option<Carried>,
    n: &mut u32,
    seen: &mut Vec<String>,
) -> String {
    if !p.login_flag.is_match(s) {
        return s.to_string();
    }
    let changes = login_changes(s, before).0;
    scan(&p.login_flag, s, |c| {
        let (Some(m), Some(flag), Some(gap), Some(lead)) = (c.get(0), c.get(2), c.get(3), c.get(4))
        else {
            return Scan::Resume(c.get(0).map_or(0, |m| m.end()));
        };
        // Combined short flags (`-sIu`, `-4u`, `-U`) are curl's; a registry
        // login has `-u` (also glued to the user) and the long flags.
        let login = changes
            .partition_point(|(from, _)| *from <= flag.start())
            .checked_sub(1)
            .and_then(|i| changes[i].1)
            .is_some_and(|login| match login {
                Login::Curl => true,
                Login::Wget => !flag.as_str().ends_with('U'),
                Login::Registry => registry_flag(flag.as_str()),
            });
        // `--username:` is another flag, not `--user` with a glued value.
        let long = flag.as_str().starts_with("--") && gap.as_str().is_empty();
        if !login || long {
            return Scan::Resume(flag.start().max(m.start() + 1));
        }
        let end = login_password_end(s, m.end(), lead.as_str());
        let pass = &s[m.end()..end];
        if pass.is_empty() || is_placeholder(unquote(pass)) {
            return Scan::Resume(m.end());
        }
        *n += 1;
        remember(seen, unquote(pass));
        Scan::ReplaceTo(format!("{}<secret>", m.as_str()), end)
    })
}

/// `--user name:password`, `-u name:password`, `--proxy-user name:password`
/// (curl and kin): the value with the password cut, and the password. `None`
/// for another flag, for a value with no colon, and for a pair that reads as
/// a user and a group (`--user 1000:1000`, `-u www-data:www-data`, `--user
/// app:Staff`): a password has a digit with a letter, a symbol or a capital
/// after a small letter, and is 6 or more characters (FT-1351).
fn user_pair(
    dash: &str,
    name: &str,
    val: &str,
    container_command: bool,
) -> Option<(String, String)> {
    let name = name.to_ascii_lowercase();
    let flag = match dash {
        "-" => name == "u",
        _ => name == "user" || name == "proxy-user",
    };
    if !flag {
        return None;
    }
    let quote = closed_quote(val).unwrap_or("");
    if quote.is_empty() && val.starts_with(['"', '\'', '\\']) {
        return None;
    }
    let inner = unquote(val);
    let (user, pass) = inner.split_once(':')?;
    // Already cut ([`cut_logins`]).
    if is_placeholder(pass) {
        return None;
    }
    // After a container command `-u name:group` is a user and a group, so a
    // group in mixed case (`app:AppGroup`) is not a password there.
    let box_cmd = dash == "-" && container_command;
    pair_password(pass, !box_cmd)
        .then(|| (format!("{quote}{user}:<secret>{quote}"), pass.to_string()))
}

/// Does the part after the colon of a `user:pass` pair read as a password?
/// One judge for `curl --user name:pass` and for the decoded pair of HTTP
/// Basic (FT-1338, FT-1351): 6 or more characters with a letter and a digit,
/// a symbol (not `-_.`), both cases (`alpha_mixed`), 8 or more letters of one
/// case with 6 or more different (`spread_letters`), or a random token.
fn pair_password(pass: &str, alpha_mixed: bool) -> bool {
    let letter = pass.bytes().any(|b| b.is_ascii_alphabetic());
    let digit = pass.bytes().any(|b| b.is_ascii_digit());
    let lower = pass.bytes().any(|b| b.is_ascii_lowercase());
    let upper = pass.bytes().any(|b| b.is_ascii_uppercase());
    let symbol = pass
        .bytes()
        .any(|b| !b.is_ascii_alphanumeric() && !b"-_.".contains(&b));
    pass.len() >= 6
        && !is_placeholder(pass)
        && ((letter && digit)
            || symbol
            || (alpha_mixed && upper && lower)
            || spread_letters(pass)
            || looks_secret(pass))
}

/// Is a value one closed quoted word (`'password'`, `"key"`, `\"key\"`)
/// that may be the name of the pair after it?
fn quoted_word(v: &str) -> bool {
    let inner = v.trim_start_matches('\\');
    let Some(q) = inner.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        return false;
    };
    let inner = &inner[1..];
    let inner = inner.trim_end_matches('\\');
    inner.len() > 1
        && inner.ends_with(q)
        && !inner[..inner.len() - 1].contains(|c: char| c.is_whitespace() || c == q)
}

/// Is a value an opening quote and one word whose quote is never closed
/// (`'password` in `note: 'password : x`)? Like a closed quoted word, it may
/// be the name of the pair after it, so the secret is not skipped with it.
fn open_quoted_word(v: &str) -> bool {
    let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
        return false;
    };
    let rest = &v[1..];
    !rest.is_empty()
        && !rest.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == q)
}

/// Is a flag's value only an authorization scheme word?
fn auth_scheme(v: &str) -> bool {
    ["bearer", "basic", "token", "digest", "negotiate"]
        .iter()
        .any(|w| v.eq_ignore_ascii_case(w))
}

/// Where the credential after a scheme word ends (`end` is just past the
/// scheme): the next word, or the next quoted string, unless it is a flag
/// or already a placeholder.
fn scheme_credential_end(s: &str, end: usize) -> Option<usize> {
    let rest = s.get(end..)?;
    let cred = rest.trim_start_matches([' ', '\t']);
    if cred.len() == rest.len() || cred.is_empty() || cred.starts_with("--") {
        return None;
    }
    let at = end + rest.len() - cred.len();
    let first = cred.chars().next()?;
    let len = if matches!(first, '"' | '\'') {
        closing_quote(cred, first).map_or_else(
            || cred.find(char::is_whitespace).unwrap_or(cred.len()),
            |i| i + 1,
        )
    } else {
        cred.find(char::is_whitespace).unwrap_or(cred.len())
    };
    (!is_placeholder(unquote(&cred[..len]))).then_some(at + len)
}

/// Where a secret's value ends when it opens with a quote that is never
/// closed on its line (`token='abc def = x`): at the end of the line. `None`
/// for a closed quote, an escaped one (`\"x`) or a bare value.
fn unclosed_quote_end(s: &str, val: &str, end: usize) -> Option<usize> {
    if !val.starts_with(['"', '\'']) || closed_quote(val).is_some() {
        return None;
    }
    let rest = s.get(end..)?;
    Some(end + rest.find(['\n', '\r']).unwrap_or(rest.len()))
}

/// The value found at `start..end`, run on to the next delimiter when it
/// filled the pattern's cap.
fn whole_value(s: &str, start: usize, end: usize) -> &str {
    if end - start < 255 {
        return &s[start..end];
    }
    let extra = s[end..]
        .find(|c: char| c.is_whitespace() || "\"'&,;}".contains(c))
        .unwrap_or(s.len() - end);
    &s[start..end + extra]
}

/// Where a redacted value really ends. A bare value that filled the
/// pattern's cap runs on to the next delimiter, so a long secret is
/// redacted whole rather than cut at the cap.
fn value_end(s: &str, end: usize, val: &str) -> usize {
    if closed_quote(val).is_some() || val.len() < 256 {
        return end;
    }
    let rest = &s[end.min(s.len())..];
    let extra = rest
        .find(|c: char| c.is_whitespace() || "\"'&,;}".contains(c))
        .unwrap_or(rest.len());
    end + extra
}

/// Is `val` (a key's value, ending at `end` in `s`) a flag that takes a
/// secret (`--password`, `-token`, not `--password-file`) with a value after
/// it (`--password x`)? The offset where that value starts, if so.
fn flag_takes_secret(s: &str, val: &str, end: usize) -> Option<usize> {
    let name = val.trim_start_matches('-');
    let dashes = val.len() - name.len();
    if !(1..=2).contains(&dashes) || !flag_secret(name) {
        return None;
    }
    let rest = s.get(end..).unwrap_or("");
    let value = rest.trim_start_matches([' ', '\t']);
    (value.len() < rest.len() && value.starts_with(|c: char| !c.is_whitespace() && c != '-'))
        .then(|| end + rest.len() - value.len())
}

/// The value of a secret flag starting at `at` (see [`flag_takes_secret`])
/// when it is one the flag rule misses, as its redacted text and where it
/// ends: a quote that is never closed, cut to the end of the token, or any
/// value when the flag is `glued` to its key (`credentials:--password x`).
/// `None` leaves the value to the flag rule.
fn cut_flag_value(s: &str, at: usize, glued: bool) -> Option<(String, usize)> {
    let v = &s[at..];
    let first = v.chars().next()?;
    if matches!(first, '"' | '\'') {
        return match closing_quote(v, first) {
            // A closed quote is the flag rule's, unless the flag is glued.
            Some(i) if glued => Some((format!("{first}<secret>{first}"), at + i + 1)),
            Some(_) => None,
            None => {
                let rest = &v[1..];
                let len = rest.find(char::is_whitespace).unwrap_or(rest.len());
                Some((format!("{first}<secret>"), at + 1 + len))
            }
        };
    }
    if !glued {
        return None;
    }
    let len = v
        .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
        .unwrap_or(v.len());
    Some(("<secret>".to_string(), at + len))
}

/// The offset of the quote that closes the one `v` starts with, on the same
/// line and within the pattern's cap; `\` escapes in a double-quoted string.
fn closing_quote(v: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in v.char_indices().skip(1).take(1025) {
        if c == '\n' {
            return None;
        }
        if escaped {
            escaped = false;
        } else if c == '\\' && quote == '"' {
            escaped = true;
        } else if c == quote {
            return Some(i);
        }
    }
    None
}

/// Where the quoted value that follows a secret key's bare value ends, when
/// that value is itself a key (`secret=api_key="x"`: `val` is `api_key=`,
/// ending at `end` in `s`).
fn nested_end(s: &str, val: &str, end: usize) -> Option<usize> {
    if val.starts_with(['"', '\'', '\\']) {
        return None;
    }
    // Inside a JSON string the quote after the key is escaped, and the
    // backslash is part of the bare value (`api_key=\"x\"`).
    let core = val.trim_end_matches('\\');
    let from = end - (val.len() - core.len());
    let rest = s.get(from..)?;
    // What would be taken as the value may itself be the next pair's name
    // (`secret: token: "user_token": "x"`): then it is left to that pair.
    let taken = |to: usize| {
        let v = rest[..to].trim_start_matches([' ', '\t', ':', '=']);
        let start = from + to - v.len();
        let listed = names_next_pair(s, start, from + to, names_secret_value)
            .is_some_and(|next| next.listed);
        (!listed).then_some(from + to)
    };
    if let Some(m) = patterns().nested_tail.captures(rest) {
        // Either the value ends in a separator or one comes before the quote.
        if core.ends_with(['=', ':']) || m.get(1).is_some() {
            return taken(m.get(0)?.end());
        }
    }
    // `credentials: access_key: X`: the value is itself a secret key and
    // its own bare value follows after white space (FT-1324, FT-1325).
    let inner = core.strip_suffix([':', '='])?;
    if !secret_name(inner) {
        return None;
    }
    let m = patterns().nested_bare.find(rest)?;
    taken(m.end())
}

/// Do the key/value rules cut the value of a pair with this name? `after`
/// starts at that value (only an upper-case `..KEY` name asks it).
fn names_secret_value(name: &str, after: &str) -> bool {
    secret_name(name) || password_name(name) || {
        let value = after.trim_start_matches(['\\', '"', '\'']);
        let end = value
            .find(|c: char| c.is_whitespace() || "\"'\\,;&}".contains(c))
            .unwrap_or(value.len());
        env_key_value(name, &value[..end])
    }
}

/// The words a key's name is made of when it is safe to leave readable
/// (`user_token`, `x-api-key`, `DBPASSWORD`). Nothing a password is likely
/// to be built from besides these (`open`, `my`, `top`, `admin`, `root`).
const NAME_WORDS: &[&str] = &[
    "access",
    "accesskey",
    "api",
    "apikey",
    "auth",
    "bearer",
    "client",
    "clientsecret",
    "cookie",
    "credential",
    "credentials",
    "db",
    "dbpass",
    "dbpassword",
    "dbpw",
    "id",
    "jwt",
    "key",
    "oauth",
    "oauth2",
    "pass",
    "passphrase",
    "passwd",
    "password",
    "private",
    "privatekey",
    "psk",
    "pw",
    "pwd",
    "refresh",
    "s3",
    "secret",
    "secretkey",
    "session",
    "sessionid",
    "signing",
    "token",
    "user",
    "x",
];

/// Is every part of `name` one of [`NAME_WORDS`]?
fn listed_name(name: &str) -> bool {
    let parts = name_parts(name);
    !parts.is_empty() && parts.iter().all(|p| NAME_WORDS.contains(&p.as_str()))
}

/// What looks like a secret key's value and may be the name of the pair
/// after it.
struct NextPair {
    /// Every part of the name is a listed word, so it may stay readable.
    listed: bool,
    /// Where what stays behind a cut of the name starts: its closing quote,
    /// or the end of a bare word.
    gap_start: usize,
    /// Where the value behind the name starts (behind its opening quote).
    value: usize,
}

impl NextPair {
    /// For a name that is not listed the line is cut as it always was, the
    /// name taken for the secret; but it may be a name all the same, so the
    /// text between it and the value behind it is noted, and that value is
    /// cut when every other rule has run ([`cut_noted`]).
    fn note(&self, s: &str, gaps: &mut Vec<String>) {
        let value = &s[self.value..];
        let gap = &s[self.gap_start..self.value];
        if gaps.len() < MAX_GAPS
            && gap.len() <= MAX_GAP
            && !value.is_empty()
            && !value.starts_with(['<', '\n', '\r'])
            && !gaps.iter().any(|g| g == gap)
        {
            gaps.push(gap.to_string());
        }
    }
}

/// Most different gaps noted on a line, and the longest, so that cutting
/// stays cheap.
const MAX_GAPS: usize = 8;
const MAX_GAP: usize = 32;

/// Where the value that starts at `at` ends: inside a quote (`gap`, the text
/// in front of it, ends with one) at that quote, else at white space or a
/// quote; a line break ends both. Backslashes in front of a quote stay.
fn noted_end(s: &str, at: usize, gap: &str) -> usize {
    let quote = gap.chars().next_back().filter(|c| matches!(c, '"' | '\''));
    let rest = &s[at..];
    let end = rest
        .find(|c: char| match quote {
            Some(q) => c == q || c == '\n' || c == '\r',
            None => c.is_whitespace() || c == '"' || c == '\'',
        })
        .unwrap_or(rest.len());
    at + rest[..end].trim_end_matches('\\').len()
}

/// Cut the values noted by [`NextPair::note`]: what stands behind
/// `<secret>` and a noted gap.
fn cut_noted(mut s: String, gaps: &[String], n: &mut u32) -> String {
    for gap in gaps {
        let mark = format!("<secret>{gap}");
        let mut out = String::with_capacity(s.len());
        let (mut copied, mut from) = (0, 0);
        while let Some(i) = s[from..].find(&mark) {
            let at = from + i + mark.len();
            let end = noted_end(&s, at, gap);
            if end > at && !s[at..].starts_with('<') {
                out.push_str(&s[copied..at]);
                out.push_str("<secret>");
                copied = end;
                *n += 1;
            }
            from = at.max(end);
        }
        out.push_str(&s[copied..]);
        s = out;
    }
    s
}

/// Is `s[start..end]`, found as the value of a secret key, perhaps the name
/// of the pair after it (`token: "user_token": "x"`, `secret: password = x`)?
/// A word such as `token:` in front of a key must not take the key's name for
/// the secret and leave its value (FT-1943). It is when it is one word,
/// quoted or not, that `known` accepts, with `:` or `=` and something to take
/// after it; a quoted one also at the end of a line, so that the value may
/// follow on the next.
fn names_next_pair(
    s: &str,
    start: usize,
    end: usize,
    known: impl Fn(&str, &str) -> bool,
) -> Option<NextPair> {
    let v = &s[start..end];
    let (name, name_end, quoted) = match closed_quote(v) {
        Some(q) => (unquote(v), end - q.len(), true),
        None => {
            let name = v.trim_end_matches('\\');
            // `pass:` in front of a space and the value.
            let name = name.strip_suffix([':', '=']).unwrap_or(name);
            (name, start + name.len(), false)
        }
    };
    if name.is_empty()
        || name.len() > MAX_NAME
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return None;
    }
    // The separator as the key/value pattern reads it: `\\*["']?`, blanks,
    // `:` or `=`.
    let rest = s[if quoted { end } else { name_end }..].trim_start_matches('\\');
    let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest);
    let after = rest
        .trim_start_matches([' ', '\t'])
        .strip_prefix([':', '='])?
        .trim_start_matches([' ', '\t']);
    let something = match after.chars().next() {
        None | Some('\n' | '\r') => quoted,
        Some(c) => !",;&}:=".contains(c),
    };
    if !something || !known(name, after) {
        return None;
    }
    let value = after.trim_start_matches('\\');
    let value = value.strip_prefix(['"', '\'']).unwrap_or(after);
    Some(NextPair {
        listed: listed_name(name),
        gap_start: if quoted { name_end } else { end },
        value: s.len() - value.len(),
    })
}

/// For a redactor with key rules of its own (the server's): does the value
/// that starts at `at` turn out to be the listed name of the pair after it
/// (`secret: password = x`, `token: "user_token": "x"`)? The offset where it
/// ends (behind its closing quote), so that it can be left standing and read
/// as a key.
pub fn next_pair_name(line: &str, at: usize) -> Option<usize> {
    let rest = line.get(at..)?;
    let open = rest.len() - rest.trim_start_matches('\\').len();
    let quote = rest[open..]
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\''));
    if quote.is_none() && open > 0 {
        return None;
    }
    let lead = open + usize::from(quote.is_some());
    let name = rest[lead..]
        .find(|c: char| !(c.is_ascii_alphanumeric() || "_.-".contains(c)))
        .unwrap_or(rest.len() - lead);
    let end = at + lead + name + if quote.is_some() { lead } else { 0 };
    if !line.is_char_boundary(end.min(line.len())) || end > line.len() {
        return None;
    }
    // no `..KEY` rule here: it searches with the patterns
    let known = |name: &str, _: &str| secret_name(name) || password_name(name);
    names_next_pair(line, at, end, known)
        .is_some_and(|p| p.listed)
        .then_some(end)
}

/// Longest key name the key/value pattern matches, in bytes (its names
/// are ASCII).
const MAX_NAME: usize = 128;

/// Did a value match stop at the pattern's cap rather than at a
/// delimiter? True when the next character could still be part of it.
fn value_cut(s: &str, end: usize) -> bool {
    s.get(end..)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| !c.is_whitespace() && !"\"'&,;}".contains(c))
}

/// The opening quote of a value: `"`, `'`, or backslashes and a quote
/// (`\"`, a value escaped inside a JSON string).
fn quote_lead(v: &str) -> Option<&str> {
    let b = v.as_bytes();
    let i = b.iter().take_while(|c| **c == b'\\').count();
    matches!(b.get(i), Some(b'"' | b'\'')).then(|| &v[..=i])
}

/// The quote of a value that is closed by the same quote it opens with.
fn closed_quote(v: &str) -> Option<&str> {
    let lead = quote_lead(v)?;
    (v.len() >= 2 * lead.len() && v.ends_with(lead)).then_some(lead)
}

/// A value without its surrounding quotes.
fn unquote(v: &str) -> &str {
    match closed_quote(v) {
        Some(q) => &v[q.len()..v.len() - q.len()],
        None => v,
    }
}

/// The redacted form of a value: quotes stay, everything inside goes.
fn redact_value(v: &str) -> String {
    match (closed_quote(v), quote_lead(v)) {
        (Some(q), _) => format!("{q}<secret>{q}"),
        (None, Some(q)) => format!("{q}<secret>"),
        (None, None) => "<secret>".to_string(),
    }
}

/// Name parts that mark a secret value when they end a key name.
const SECRET_PARTS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "secret",
    "token",
    "apikey",
    "auth",
    "credential",
    "credentials",
    "cookie",
    "sessionid",
    "privatekey",
    "accesskey",
    "secretkey",
    "clientsecret",
];

/// Two last name parts that together mark a secret (`api_key`, `clientSecret`).
const SECRET_PAIRS: &[&str] = &[
    "apikey",
    "accesskey",
    "privatekey",
    "secretkey",
    "sessionid",
    "clientsecret",
];

/// Endings that mark a run-together secret name (`userpassword`,
/// `DBPASSWORD`, `accesstoken`).
const SECRET_SUFFIXES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "privatekey",
    "secretkey",
    "sessionid",
];

/// Split a key name into lower-case parts at `_`, `-`, `.` and camelCase
/// boundaries (`accessToken` -> access, token; `HTTPToken` -> http, token).
fn name_parts(name: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for chunk in name.split(['_', '-', '.']) {
        let chars: Vec<char> = chunk.chars().collect();
        let mut cur = String::new();
        for (i, &ch) in chars.iter().enumerate() {
            let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
            let next = chars.get(i + 1).copied();
            let boundary = ch.is_ascii_uppercase()
                && prev.is_some_and(|p| {
                    p.is_ascii_lowercase()
                        || p.is_ascii_digit()
                        || (p.is_ascii_uppercase() && next.is_some_and(|n| n.is_ascii_lowercase()))
                });
            if boundary && !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            cur.push(ch.to_ascii_lowercase());
        }
        if !cur.is_empty() {
            parts.push(cur);
        }
    }
    parts
}

/// Do 12 or more letters and digits read as random rather than as words?
fn random_run(run: &str) -> bool {
    run.len() >= 12 && !run.bytes().all(|b| b.is_ascii_digit()) && wordiness(run) < 0.25
}

/// Does a key name say its value is a secret? Judged on its last part (or
/// last two parts), so `token_file` and `password_hash_algo` are not, but
/// `accessToken`, `client_secret`, `x-api-key` and `DBPASSWORD` are.
fn secret_name(name: &str) -> bool {
    let parts = name_parts(name);
    let Some(last) = parts.last() else {
        return false;
    };
    if SECRET_PARTS.contains(&last.as_str()) {
        return true;
    }
    if parts.len() >= 2 {
        let pair = format!("{}{}", parts[parts.len() - 2], last);
        if SECRET_PAIRS.contains(&pair.as_str()) {
            return true;
        }
    }
    SECRET_SUFFIXES
        .iter()
        .any(|w| last.len() > w.len() && last.ends_with(w))
}

/// An upper-case environment name that ends in `KEY` (`SSL_KEY`, `SIGNING_KEY`,
/// `DEPLOYKEY`) holds a secret when its value reads as one: 16 or more
/// characters of base64 or url-safe base64, judged by the token judge
/// ([`looks_secret`]) or, for a value that only just reads as an identifier
/// (a url-safe token with a few word-like runs), by entropy alone (hex is left to
/// the token judge). `PRIMARY_KEY=id`, `SORT_KEY=name` and `KEY=value` stay:
/// short, or plain words (FT-1236).
fn env_key_value(name: &str, val: &str) -> bool {
    if !name.ends_with("KEY") || name.bytes().any(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let v = unquote(val);
    if v.len() < 16
        || !v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/_-=".contains(&b))
        || (v.contains('/') && path_like(v))
    {
        return false;
    }
    if looks_secret(v) {
        return true;
    }
    let core = v.trim_end_matches('=');
    let digit = core.bytes().any(|b| b.is_ascii_digit());
    let upper = core.bytes().any(|b| b.is_ascii_uppercase());
    let lower = core.bytes().any(|b| b.is_ascii_lowercase());
    (upper || lower)
        && (digit || (upper && lower))
        && !patterns().uuid.is_match(core)
        && !core.bytes().all(|b| b.is_ascii_hexdigit())
        && !dashed_name(core)
        && wordiness(core) < 0.45
        && entropy(core) >= ((core.len() as f64).log2() - 0.9).min(4.0)
}

/// Last parts of a flag name that say the value is not itself a secret
/// (`--auth-type basic`, `--token-file /path`, `--password-file /x`).
const FLAG_PLAIN_ENDINGS: &[&str] = &[
    "file",
    "files",
    "path",
    "paths",
    "dir",
    "directory",
    "type",
    "mode",
    "method",
    "scheme",
    "url",
    "uri",
    "host",
    "port",
    "user",
    "username",
    "name",
    "id",
    "provider",
    "stdin",
    "env",
    "command",
    "helper",
    "plugin",
    "endpoint",
    "realm",
    "ttl",
    "timeout",
    "expiry",
    "expires",
    "length",
    "algo",
    "algorithm",
    "format",
    "store",
    "backend",
    "cache",
    "enabled",
    "enable",
    "disabled",
    "disable",
    "required",
    "location",
    "source",
    "prompt",
    "list",
    "refresh",
    "flow",
    "strategy",
    "label",
    "kind",
    "version",
    "policy",
    "config",
    "profile",
    "namespace",
    "account",
    "audience",
    "scope",
    "scopes",
    "issuer",
    "role",
    "level",
];

/// Name parts that mark a flag's value as a secret wherever they stand in
/// the name (`--auth-header`, `--token-value`, `--secret-data`).
const FLAG_SECRET_WORDS: &[&str] = &[
    "token",
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "secret",
    "auth",
    "apikey",
    "credential",
    "credentials",
];

/// Does a long flag's name say its value is a secret? The key rule
/// (`secret_name`) or, for a flag, a secret word anywhere in the name
/// unless the name ends in a word that makes it a setting or a path
/// (FT-1232).
fn flag_secret(name: &str) -> bool {
    if secret_name(name) {
        return true;
    }
    let parts = name_parts(name);
    let Some(last) = parts.last() else {
        return false;
    };
    if FLAG_PLAIN_ENDINGS.contains(&last.as_str()) {
        return false;
    }
    parts
        .iter()
        .any(|p| FLAG_SECRET_WORDS.contains(&p.as_str()))
        || parts.windows(2).any(|w| {
            matches!(
                (w[0].as_str(), w[1].as_str()),
                ("api" | "private" | "access", "key")
            )
        })
}

/// Does a candidate look like an IPv6 address rather than code (`d::f`,
/// `std::fmt`)? It needs two or more groups with hex digits, and when it
/// has only one or two, one of them must hold a decimal digit (`fe80::1`
/// and `2001::` yes, `dead::beef` and `::D` no). An embedded dotted quad
/// counts as two groups.
fn plausible_ipv6(s: &str) -> bool {
    let mut groups = 0;
    let mut digit = false;
    for g in s.split(':') {
        if g.contains('.') {
            groups += 2;
            digit = true;
        } else if !g.is_empty() {
            groups += 1;
            digit |= g.bytes().any(|b| b.is_ascii_digit());
        }
    }
    // One group next to `::` (`2001::`, `fd12::`, `::2`) is an address
    // when it holds a decimal digit; `::D` and `d::f` are not.
    groups >= 3 || (groups == 2 && digit) || (groups == 1 && digit && s.contains("::"))
}

/// Parse a dotted quad, allowing leading zeros (`010.000.002.001`), which
/// `Ipv4Addr::from_str` refuses. Each part is read as decimal.
fn parse_ipv4(s: &str) -> Option<Ipv4Addr> {
    let mut o = [0u8; 4];
    let mut parts = s.split('.');
    for slot in &mut o {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(Ipv4Addr::from(o))
}

/// Does the text just before a token label it as a hash (`sha256:`,
/// `sha1=`, `SHA256:`)? Returns the digest size in bytes of that
/// algorithm. A labelled digest is an identifier, not a secret, when it
/// has that size (see [`digest_sized`]).
fn labelled_hash(before: &str) -> Option<usize> {
    let tail: String = before
        .chars()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>()
        .to_ascii_lowercase();
    let label = tail.strip_suffix([':', '='])?;
    [
        ("sha512", 64),
        ("sha384", 48),
        ("sha256", 32),
        ("sha224", 28),
        ("sha1", 20),
        ("md5", 16),
    ]
    .iter()
    .find(|(name, _)| label.ends_with(name))
    .map(|(_, bytes)| *bytes)
}

/// Is a token exactly a digest of `bytes` bytes, in hex (`2 * bytes`
/// characters) or in base64 (padding optional)? `sha256:` in front of 48
/// hex characters is not a SHA-256 digest.
fn digest_sized(tok: &str, bytes: usize) -> bool {
    let core = tok.trim_end_matches('=');
    if core.len() == tok.len() && core.bytes().all(|b| b.is_ascii_hexdigit()) {
        return core.len() == 2 * bytes;
    }
    core.len() == (bytes * 4).div_ceil(3)
}

/// Labels that name a git commit (words in front of a 40-digit hex id, with
/// `_` and `-` left out and lower case: `commit_hash`, `Commit hash`).
const GIT_LABELS: &[&str] = &[
    "commit",
    "commits",
    "commithash",
    "commitid",
    "commitsha",
    "gitcommit",
    "gitsha",
    "githash",
    "revision",
    "sha",
];

/// Labels that name a request, trace or span id. A header-style name
/// (`X-Request-ID:`) is left out: a secret put under a made-up header name
/// cannot be told from a request id, so those stay cut.
const TRACE_LABELS: &[&str] = &["requestid", "reqid", "traceid", "spanid", "correlationid"];

/// Labels that name a WireGuard peer or its public key.
const WG_LABELS: &[&str] = &[
    "peer",
    "publickey",
    "pubkey",
    "wgpublickey",
    "peerpublickey",
];

/// Words that make a bare id label (`id`, `uuid`, ...) one meant to be
/// seen: the word right before the label, or joined to it (`request_id`).
/// Nothing else keeps a dashless UUID visible (FT-1169).
const ID_QUALIFIERS: &[&str] = &[
    "request",
    "trace",
    "correlation",
    "span",
    "commit",
    "sha",
    "revision",
    "build",
    "job",
    "run",
];

/// The last two words in front of a token and the raw last word: lower
/// case with `_` and `-` taken out for a label match (`commithash` and
/// `hash` for `commit_hash=` and for `commit hash `), and as written (for
/// `item_id` or `ItemId`). A word is letters, digits, `_` and `-`; what
/// separates the token from its label (`=`, `:`, quotes, `[`, `(`, `/`,
/// blanks) is skipped, and there must be at least one such character: a
/// token glued to its label has none.
fn id_label(before: &str) -> Option<(String, String, String)> {
    let start = before.len().saturating_sub(64);
    let start = (start..=before.len())
        .find(|i| before.is_char_boundary(*i))
        .unwrap_or(before.len());
    let tail = &before[start..];
    let label = tail.trim_end_matches([' ', '\t', '=', ':', '"', '\'', '\\', '[', '(', '/']);
    if label.len() == tail.len() {
        return None;
    }
    let mut words = label
        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .filter(|w| !w.is_empty());
    let norm = |w: &str| -> String {
        w.chars()
            .filter(|c| *c != '_' && *c != '-')
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    let raw = words.next()?;
    let prev = words.next().map(norm).unwrap_or_default();
    Some((norm(raw), prev, raw.to_string()))
}

/// A W3C `traceparent` value: `00-<32 hex>-<16 hex>-01`.
fn traceparent(tok: &str) -> bool {
    let parts: Vec<&str> = tok.split('-').collect();
    parts.len() == 4
        && [2, 32, 16, 2].iter().zip(&parts).all(|(n, p)| {
            p.len() == *n && p.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Ids that are meant to be seen and are no use to anyone as a secret: a git
/// commit id after `commit`, `HEAD is now at` and the like, a request, trace
/// or span id after its name, a dashless UUID after an id label, a WireGuard
/// **public** key after `peer` or `public key`. `before` is the text in front
/// of the token. The label is part of the rule: the same hex with no label,
/// or after `session_id`, `token` or `private key`, is still cut. A token that
/// hides a secret when decoded is judged by the caller.
fn visible_id(before: &str, tok: &str) -> bool {
    let lower_hex = |t: &str| t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let any_hex = |t: &str| t.bytes().all(|b| b.is_ascii_hexdigit());
    let Some((last, prev, _raw)) = id_label(before) else {
        return false;
    };
    let both = format!("{prev}{last}");
    let is = |set: &[&str]| set.contains(&last.as_str()) || set.contains(&both.as_str());
    // A git commit id: 40 lower-case hex digits.
    if tok.len() == 40 && lower_hex(tok) {
        // `git: HEAD is now at <id> subject`.
        return is(GIT_LABELS) || (prev == "now" && last == "at");
    }
    // A request or trace id in hex (32 digits; a 16-digit span id is shorter
    // than a long token and never judged), or a W3C `traceparent`
    // (`00-<32 hex>-<16 hex>-01`).
    if tok.len() == 32 && any_hex(tok) && is(TRACE_LABELS) {
        return true;
    }
    if last == "traceparent" && traceparent(tok) {
        return true;
    }
    // A dashless UUID is kept only under a generic label (`id`, `uuid`, ...)
    // that an allow-listed word qualifies: joined to it (`build_id`,
    // `traceUuid`) or the word right before it (`request uuid`, `job id`).
    // Everything else is cut: a lead-in word (`created session with uuid`),
    // an unknown word, or no word at all.
    if tok.len() == 32 && any_hex(tok) {
        let generic = |w: &str| matches!(w, "id" | "uuid" | "guid" | "item" | "entry" | "object");
        let joined = ID_QUALIFIERS
            .iter()
            .any(|q| last.strip_prefix(q).is_some_and(generic));
        // The label is the word right after the qualifier, nothing between.
        let adjacent = generic(&last) && ID_QUALIFIERS.contains(&prev.as_str());
        return joined || adjacent;
    }
    // A WireGuard public key: 32 bytes in base64 (43 characters and one `=`,
    // the last character with its two low bits clear).
    if tok.len() == 44 && is(WG_LABELS) {
        let core = &tok.as_bytes()[..43];
        return tok.ends_with('=')
            && core
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/')
            && b"AEIMQUYcgkosw048".contains(&core[42]);
    }
    false
}

/// Scrub one long token: whole if it looks secret or is base64 or hex of
/// text with a secret in it; a path-like token is judged segment by segment, so
/// `/var/lib/<secret>` keeps its path. Once one segment is a secret, the
/// segments around it that are not plain names go too, so the short tail
/// of a base64 token cut at its `/` does not survive.
fn scrub_token(tok: &str, n: &mut u32, depth: u8) -> String {
    if hides_secret(tok, depth) {
        *n += 1;
        return "<secret>".to_string();
    }
    // A base64 or hex segment of text with a secret in it
    // (`/private/<base64 of an AWS key id>=`), also in a path.
    if tok.contains('/') && tok.split('/').any(|seg| hides_secret(seg, depth)) {
        let segs: Vec<&str> = tok
            .split('/')
            .map(|seg| {
                if hides_secret(seg, depth) {
                    *n += 1;
                    "<secret>"
                } else {
                    seg
                }
            })
            .collect();
        return segs.join("/");
    }
    if tok.contains('/') && path_like(tok) {
        let secret: Vec<bool> = tok
            .split('/')
            .map(|seg| looks_secret(seg) || cut_pieces(seg, &mut 0, depth).is_some())
            .collect();
        if !secret.contains(&true) {
            return tok.to_string();
        }
        let segs: Vec<&str> = tok
            .split('/')
            .zip(&secret)
            .map(|(seg, &bad)| {
                if bad || !plain_segment(seg) {
                    *n += 1;
                    "<secret>"
                } else {
                    seg
                }
            })
            .collect();
        return segs.join("/");
    }
    if looks_secret(tok) {
        *n += 1;
        "<secret>".to_string()
    } else if let Some(out) = cut_pieces(tok, n, depth) {
        out
    } else {
        tok.to_string()
    }
}

/// A token is cut at its `+` and `/` (base64 characters, so the token
/// pattern keeps them) and each piece is judged on its own for a hex secret
/// (only hex: a base64 piece of a longer token is left to the whole-token
/// rules, `+` and `/` being part of base64). A hex secret with a `+` glued to
/// it (`<hex>+ from`, `<hex>+secret`) is not hex as a whole, and a base64
/// judge asks more entropy than hex can reach, so as one token it was kept
/// (FT-1212). A piece is also judged by its two ends: a hex run of 32 or more
/// characters at the start or the end of a piece that has other characters
/// (`map<hex>`, `<hex>suffix`) is a secret by the same rules as a whole hex
/// token, since a word with hex glued on is letters plus hex to the
/// whole-token judge (FT-1229). The separators and the rest stay; `None` when
/// no piece is a secret.
fn cut_pieces(tok: &str, n: &mut u32, depth: u8) -> Option<String> {
    let mut out = String::with_capacity(tok.len());
    let mut changed = false;
    let mut start = 0;
    for (i, c) in tok.char_indices().chain([(tok.len(), '+')]) {
        if c != '+' && c != '/' {
            continue;
        }
        let piece = &tok[start..i];
        match cut_hex_ends(piece, depth) {
            Some(cut) => {
                *n += 1;
                changed = true;
                out.push_str(&cut);
            }
            None => out.push_str(piece),
        }
        if i < tok.len() {
            out.push(c);
        }
        start = i + 1;
    }
    changed.then_some(out)
}

/// Shortest hex run cut at the edge of a token that has other characters.
/// 32 (a 128-bit secret), not 20: a word with 20 hex characters glued on
/// (`na1b2c3d4e5a1b2c3d4e5`) is an identifier as often as a secret.
const HEX_EDGE_MIN: usize = 32;

/// A hex run of 20 or more is a secret when a whole hex token of that text
/// would be.
fn hex_secret(run: &str, depth: u8) -> bool {
    run.len() >= 20 && (looks_secret(run) || hides_secret(run, depth))
}

/// `piece` with its leading or trailing hex run replaced by `<secret>` (both
/// when both are secrets), or the whole piece when it is all hex; `None`
/// when no such run is a secret.
fn cut_hex_ends(piece: &str, depth: u8) -> Option<String> {
    let hex = |b: &u8| b.is_ascii_hexdigit();
    let b = piece.as_bytes();
    let lead = b.iter().take_while(|x| hex(x)).count();
    if lead == b.len() {
        return hex_secret(piece, depth).then(|| "<secret>".to_string());
    }
    let trail = b.iter().rev().take_while(|x| hex(x)).count();
    let cut_lead = lead >= HEX_EDGE_MIN && hex_secret(&piece[..lead], depth);
    let cut_trail = trail >= HEX_EDGE_MIN && hex_secret(&piece[piece.len() - trail..], depth);
    if !cut_lead && !cut_trail {
        return None;
    }
    let mut out = String::with_capacity(piece.len());
    if cut_lead {
        out.push_str("<secret>");
    }
    out.push_str(
        &piece[if cut_lead { lead } else { 0 }..piece.len() - if cut_trail { trail } else { 0 }],
    );
    if cut_trail {
        out.push_str("<secret>");
    }
    Some(out)
}

/// Judge what follows `scheme://` (`run`, up to the first character that
/// is not base64; `userinfo` when an `@` follows it). Its first segment is
/// the host, or the user part before `@`: a host is a plain name, so a
/// credential-like first segment (mixed case with digits, `+`, padding, or
/// a secret by [`looks_secret`]) is a secret, and so is a run that is base64
/// as a whole. Returns the scrubbed run, or `None` to leave it to the later
/// rules.
fn scrub_url_run(
    run: &str,
    userinfo: bool,
    dotless: bool,
    n: &mut u32,
    depth: u8,
) -> Option<String> {
    let (first, rest) = match run.find('/') {
        Some(i) => (&run[..i], &run[i..]),
        None => (run, ""),
    };
    // An `@` after the run: all of it is the user part, a credential, so a
    // plain name between its segments is part of it
    // (`<base64>/2dvdwp/<base64>@host`, FT-1350). The last segment is left
    // to the e-mail rule as before (`<base64>/<last>@host` reads
    // `<secret>/<email>`), so no host name that rule hid is shown. With a host
    // that has no dot the e-mail rule does not apply and the last segment
    // goes too (`dotless`, `redis://<base64>/mypass@cache:6379`).
    let before_at = userinfo;
    let userinfo = userinfo && rest.is_empty();
    // In front of an `@` and a host name with a dot the e-mail rule takes
    // a token the old judge did not read as a secret whole, host name
    // included (`<email>`); the newer random-token rule (`near_random`) does
    // not pull it out of that rule, or the host name would show. Elsewhere
    // (no `@`, or a host with no dot) nothing else would hide it.
    let near = !before_at || dotless;
    if credential_like(first, userinfo, near, depth) {
        *n += 1;
        let segs: Vec<&str> = rest.split('/').collect();
        let tail: Vec<&str> = segs
            .iter()
            .enumerate()
            .map(|(i, seg)| {
                let inner = before_at && (dotless || i + 1 < segs.len());
                if seg.is_empty() || (!inner && plain_segment(seg) && !looks_secret(seg)) {
                    seg
                } else {
                    "<secret>"
                }
            })
            .collect();
        return Some(format!("<secret>{}", tail.join("/")));
    }
    // A short first segment of a base64 token cut at its `/`.
    if !first.is_empty()
        && !rest.is_empty()
        && !path_like(run)
        && (judge(run, true, near) || hides_secret(run, depth))
    {
        *n += 1;
        return Some("<secret>".to_string());
    }
    None
}

/// Is the host or user part of a URL a credential rather than a name?
fn credential_like(seg: &str, userinfo: bool, near: bool, depth: u8) -> bool {
    if seg.len() < 8 {
        return false;
    }
    if judge(seg, true, near) || hides_secret(seg, depth) {
        return true;
    }
    // `+` and `=` padding never appear in a host name.
    if seg.contains('+') || seg.ends_with('=') {
        return true;
    }
    let core = seg.trim_end_matches('=');
    let upper = core.bytes().any(|b| b.is_ascii_uppercase());
    let lower = core.bytes().any(|b| b.is_ascii_lowercase());
    let digit = core.bytes().any(|b| b.is_ascii_digit());
    let min = if userinfo { 8 } else { 12 };
    core.len() >= min && upper && lower && digit && !identifier_like(core)
}

/// Is one segment of a path a plain name (`lib`, `x86_64`, a hex id,
/// `Library`, `ExampleApp`) rather than a piece of random text? No
/// capitals, or mostly word-like runs.
fn plain_segment(seg: &str) -> bool {
    !seg.bytes().any(|b| b.is_ascii_uppercase()) || wordiness(seg) >= 0.6
}

/// Is a token with slashes a path rather than base64? Base64 padding at
/// the end says no. Otherwise yes when it has two or more short lower-case
/// word segments (`/srv/cache/...`), or plain-name segments (see
/// [`plain_segment`]) hold at least half of its characters. Random base64
/// cut at its slashes is mostly mixed-case pieces, and the one short plain
/// piece it may have by chance (`svu`, `14`) does not make it a path.
fn path_like(tok: &str) -> bool {
    if tok.ends_with('=') {
        return false;
    }
    let (mut plain, mut all, mut words) = (0usize, 0usize, 0usize);
    for seg in tok.split('/') {
        all += seg.len();
        if plain_segment(seg) {
            plain += seg.len();
        }
        if (3..=16).contains(&seg.len())
            && seg
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_')
        {
            words += 1;
        }
    }
    words >= 2 || plain * 2 >= all
}

/// Standard or URL-safe base64 (padding optional) decoded, or `None` when
/// `tok` is not base64 of whole bytes.
fn base64_decode(tok: &str) -> Option<Vec<u8>> {
    let core = tok.trim_end_matches('=');
    if core.len() % 4 == 1 || tok.len() - core.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(core.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for b in core.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = acc * 64 + u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Does a token decode (as hex, or else as base64) to text in which a
/// secret rule fires? Base64 and hex hide a token's shape from rule 4 and
/// a key name from rule 6, and base64 of upper-case letters and digits has
/// too little entropy for rule 11. The decoded text is scrubbed on its
/// own, one level deeper.
fn hides_secret(tok: &str, depth: u8) -> bool {
    if tok.len() < 20 || depth >= MAX_DEPTH {
        return false;
    }
    decoded_text(tok).into_iter().any(|text| {
        text.starts_with("-----BEGIN ")
            || basic_credential(&text)
            || Scrubber::new()
                .scrub_inner(text, 0, depth + 1)
                .redactions
                .any_secret()
    })
}

/// Is decoded text a `user:password` pair, what HTTP Basic carries? The
/// password part needs a letter and a digit, so `host:8080` is not one; a
/// password of eight or more letters with both cases and no digit counts
/// too (FT-1330), and so does one of eight or more letters of one case with
/// six or more different (`spread_letters`, FT-1338), so `aaaaa:aaaaaaaaa`
/// is not one.
fn basic_credential(text: &str) -> bool {
    if !patterns().basic_pair.is_match(text) {
        return false;
    }
    let pass = text.split_once(':').map_or("", |(_, p)| p);
    let letter = pass.bytes().any(|b| b.is_ascii_alphabetic());
    let mixed_case = pass.len() >= 8
        && pass.bytes().any(|b| b.is_ascii_uppercase())
        && pass.bytes().any(|b| b.is_ascii_lowercase());
    (letter && (pass.bytes().any(|b| b.is_ascii_digit()) || mixed_case || spread_letters(pass)))
        || pair_password(pass, false)
}

/// Is a password of letters in one case, 8 or more of them and 6 or more
/// of them different, worth cutting (FT-1338)? A decoded pair of a name, a
/// colon and a run of that many different letters (`aaaaa:qkzxvbnrtw`) is a
/// credential far more often than a pair of words: whoever base64-encodes
/// `host:word` for a log has put a Basic credential there, and hiding a word
/// that was none costs a few characters of a log line. `aaaaaaaa`,
/// `aaaabbbb` and the like (fewer than 6 different letters) stay, as does a
/// password with a symbol or only digits.
fn spread_letters(pass: &str) -> bool {
    let b = pass.as_bytes();
    if b.len() < 8
        || !b.iter().all(u8::is_ascii_alphabetic)
        || (b.iter().any(u8::is_ascii_uppercase) && b.iter().any(u8::is_ascii_lowercase))
    {
        return false;
    }
    let mut seen = [false; 26];
    for c in b {
        seen[usize::from(c.to_ascii_lowercase() - b'a')] = true;
    }
    seen.iter().filter(|s| **s).count() >= 6
}

/// What a token decodes to when that is text (UTF-8 with no control
/// characters other than newline, carriage return and tab): as hex when
/// it is hex of whole bytes, otherwise as base64. Random bytes, which is
/// what a real digest or random key decodes to, are almost never text.
/// Every caller passes a token of 20 or more characters (10 or more bytes), so
/// no minimum length is checked here: a `< 8` check could not be reached by
/// any input, and a mutant of it could not be told from the original
/// (FT-1345).
fn decoded_text(tok: &str) -> Option<String> {
    let core = tok.trim_end_matches('=');
    let raw = if core.len() == tok.len() && core.bytes().all(|b| b.is_ascii_hexdigit()) {
        if !core.len().is_multiple_of(2) {
            return None;
        }
        core.as_bytes()
            .chunks(2)
            .map(|p| hex_pair(p[0], p[1]))
            .collect()
    } else {
        base64_decode(tok)?
    };
    let text = String::from_utf8(raw).ok()?;
    let control = text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'));
    (!control).then_some(text)
}

/// The byte two hex digits spell (the caller checked both are hex digits).
/// Plain arithmetic, not `<< 4` and `|`: the low four bits of the first
/// product are zero, so the `|` and the `^` of that form could not be told
/// apart by any input (FT-1344, FT-1348).
fn hex_pair(hi: u8, lo: u8) -> u8 {
    hex_val(hi) * 16 + hex_val(lo)
}

/// The value of one hex digit (the caller checked it is one).
fn hex_val(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Does a line hold something rule 1 decodes: percent-encoding, a JSON
/// `\u` escape, or any non-ASCII character (a look-alike letter)?
fn needs_decode(s: &str) -> bool {
    s.contains('%') || s.contains("\\u") || !s.is_ascii()
}

/// A run decoded: JSON `\uXXXX` escapes undone, percent-encoding undone,
/// then look-alike, full-width and zero-width characters folded to ASCII.
/// `None` when nothing changed.
fn decode_run(run: &str) -> Option<String> {
    let mut t = if run.contains("\\u") {
        json_unescape(run)
    } else {
        run.to_string()
    };
    if t.contains('%') {
        t = percent_decode(&t);
    }
    if !t.is_ascii() {
        t = t.chars().filter_map(fold_char).collect();
    }
    (t != run).then_some(t)
}

/// `\uXXXX` escapes undone (a lone surrogate stays as written).
fn json_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("\\u") {
        out.push_str(&rest[..i]);
        let hex = rest.get(i + 2..i + 6);
        match hex
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .and_then(char::from_u32)
        {
            Some(c) => {
                out.push(c);
                rest = &rest[i + 6..];
            }
            None => {
                out.push_str("\\u");
                rest = &rest[i + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `%XX` undone (bytes that are not UTF-8 are decoded lossily; `+` stays,
/// since it is base64 as often as a space).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
        {
            out.push(hex_pair(b[i + 1], b[i + 2]));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One character folded to ASCII: Cyrillic and Greek look-alikes to the
/// letter they look like, full-width ASCII to ASCII, zero-width characters
/// and the soft hyphen dropped. Any other character stays.
fn fold_char(c: char) -> Option<char> {
    Some(match c {
        '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}' => return None,
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(u32::from(c) - 0xFEE0).unwrap_or(c),
        // Cyrillic small.
        '\u{0430}' => 'a',
        '\u{0441}' => 'c',
        '\u{0501}' => 'd',
        '\u{0435}' => 'e',
        '\u{04BB}' => 'h',
        '\u{0456}' | '\u{03B9}' => 'i',
        '\u{0458}' => 'j',
        '\u{04CF}' => 'l',
        '\u{043E}' | '\u{03BF}' => 'o',
        '\u{0440}' => 'p',
        '\u{051B}' => 'q',
        '\u{0455}' => 's',
        '\u{03BD}' => 'v',
        '\u{051D}' => 'w',
        '\u{0445}' => 'x',
        '\u{0443}' => 'y',
        // Cyrillic and Greek capitals.
        '\u{0410}' | '\u{0391}' => 'A',
        '\u{0412}' | '\u{0392}' => 'B',
        '\u{0421}' => 'C',
        '\u{0415}' | '\u{0395}' => 'E',
        '\u{041D}' | '\u{0397}' => 'H',
        '\u{0406}' | '\u{0399}' => 'I',
        '\u{0408}' => 'J',
        '\u{041A}' | '\u{039A}' => 'K',
        '\u{041C}' | '\u{039C}' => 'M',
        '\u{039D}' => 'N',
        '\u{041E}' | '\u{039F}' => 'O',
        '\u{0420}' | '\u{03A1}' => 'P',
        '\u{0405}' => 'S',
        '\u{0422}' | '\u{03A4}' => 'T',
        '\u{0425}' | '\u{03A7}' => 'X',
        '\u{0423}' | '\u{03A5}' => 'Y',
        '\u{0396}' => 'Z',
        _ => c,
    })
}

/// Fewest characters of a word that mixes Latin letters with look-alikes
/// (see [`cut_mixed_script`]).
const MIXED_WORD_MIN: usize = 16;

/// `s` with each run of letters, digits, `-` and `_` that holds a mixed-script
/// word replaced by `<secret>`: a word (letters and digits, no separator) of
/// [`MIXED_WORD_MIN`] or more characters with a Latin letter, a look-alike
/// letter from [`fold_char`] and a digit. `None` when there is none.
fn cut_mixed_script(s: &str, n: &mut u32) -> Option<String> {
    let in_run = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let mut rest = s;
    while let Some(start) = rest.find(in_run) {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let len = tail.find(|c: char| !in_run(c)).unwrap_or(tail.len());
        let run = &tail[..len];
        if run.split(['-', '_']).any(mixed_word) {
            out.push_str("<secret>");
            *n += 1;
            changed = true;
        } else {
            out.push_str(run);
        }
        rest = &tail[len..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// Is `word` a long mix of Latin letters, look-alike letters and digits?
fn mixed_word(word: &str) -> bool {
    let (mut latin, mut alike, mut digit) = (false, false, false);
    for c in word.chars() {
        if c.is_ascii_alphabetic() {
            latin = true;
        } else if c.is_ascii_digit() {
            digit = true;
        } else if fold_char(c).is_some_and(|f| f != c && f.is_ascii_alphabetic()) {
            alike = true;
        }
    }
    latin && alike && digit && word.chars().count() >= MIXED_WORD_MIN
}

/// Is the word after `password`, `secret`, `token` or `api key` in prose
/// a secret? Three or more letters and a digit, or random-looking. After
/// `secret`, `token` or `api key` an identifier-like word
/// (`refresh2026`) stays; after `password` it goes (`hunter2024`).
fn prose_value(word: &str, v: &str) -> bool {
    if is_placeholder(v) || v.contains("://") {
        return false;
    }
    if token_like(v) {
        return true;
    }
    let letters = v.bytes().filter(u8::is_ascii_alphabetic).count();
    let digit = v.bytes().any(|b| b.is_ascii_digit());
    let password = word.to_ascii_lowercase().starts_with("pass");
    letters >= 3 && digit && (password || !identifier_like(v))
}

/// Is a value after a strong cue and a few words (`secret found in: X`,
/// `password for api key: X`) a secret whatever its length (FT-1338)? A value
/// of 4 or more characters is one when it has a symbol from `!@#$%^&*+=~|?`, or
/// a digit with a letter and no more than 10 characters (`Xy7kQ2p`, `p@ss!`), and is not a word, a path, a number with
/// or without a unit (`3600s`, `12:30:45`) or a version (`v2.1.0`). A plain
/// word (`config.yaml`, `rotated`, `none`) stays: it is as likely prose as a
/// password.
fn cue_value(v: &str, pass_cue: bool) -> bool {
    let v = v.trim_matches(['(', ')', '[', ']']);
    if v.len() < 4 || is_placeholder(v) || v.contains(['/', '\\']) || v.starts_with(['~', '.']) {
        return false;
    }
    let letter = v.bytes().any(|b| b.is_ascii_alphabetic());
    let digit = v.bytes().any(|b| b.is_ascii_digit());
    let symbol = v.bytes().any(|b| b"!@#$%^&*+=~|?".contains(&b));
    // `3600s`, `250ms`, `1.5MB`, `12days`: a number and a real unit.
    let number = v.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    let unit = number.len() < v.len()
        && [
            "s", "ms", "us", "ns", "m", "min", "mins", "h", "hr", "hrs", "d", "day", "days", "w",
            "wk", "week", "weeks", "month", "months", "y", "yr", "year", "years", "b", "kb", "mb",
            "gb", "tb", "kib", "mib", "gib", "tib", "k", "g", "hz", "khz", "mhz", "ghz", "v", "mv",
            "ma", "pct", "rpm", "sec", "secs", "seconds", "minutes", "hours",
        ]
        .iter()
        .any(|u| number.eq_ignore_ascii_case(u));
    // `v2.1.0`, `1.2.3-rc1`.
    let version = v.trim_start_matches(['v', 'V']).split('.').count() >= 2
        && v.trim_start_matches(['v', 'V'])
            .split('.')
            .all(|part| part.bytes().next().is_some_and(|b| b.is_ascii_digit()));
    // `min=8`, `retries=3`: a setting word and a number.
    let setting = v.split_once('=').is_some_and(|(k, n)| {
        [
            "min",
            "max",
            "len",
            "length",
            "retries",
            "retry",
            "timeout",
            "ttl",
            "port",
            "count",
            "limit",
            "size",
            "interval",
            "delay",
            "age",
            "expires",
            "threads",
            "workers",
            "level",
            "rounds",
            "cost",
            "iterations",
        ]
        .contains(&k)
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    });
    if unit || version || setting || algorithm_name(v) || device_name(v, pass_cue) {
        return false;
    }
    // Longer than 19, a letter-and-digit word is a name or an id as often as
    // a password (`ExampleServiceConfigurationLoader2026`): the token judge
    // decides.
    symbol || (letter && digit && v.len() <= 19)
}

/// `SHA256`, `AES-256-GCM`, `md5`, `rsa2048`: a known algorithm and size, an
/// exact list (case and `-`/`_` ignored), not a prefix with anything after
/// it (`md5Xk9QzPm4Rt7WvB` is a secret).
fn algorithm_name(v: &str) -> bool {
    let norm: String = v
        .bytes()
        .filter(|b| *b != b'-' && *b != b'_')
        .map(|b| char::from(b.to_ascii_lowercase()))
        .collect();
    [
        "sha1",
        "sha224",
        "sha256",
        "sha384",
        "sha512",
        "sha3256",
        "sha3384",
        "sha3512",
        "md4",
        "md5",
        "aes128",
        "aes192",
        "aes256",
        "aes128gcm",
        "aes256gcm",
        "aes128cbc",
        "aes256cbc",
        "rsa1024",
        "rsa2048",
        "rsa3072",
        "rsa4096",
        "ed25519",
        "ed448",
        "x25519",
        "crc16",
        "crc32",
        "crc64",
        "blake2b",
        "blake2s",
        "blake3",
        "chacha20",
        "chacha20poly1305",
        "sm3",
        "sm4",
        "hmacsha1",
        "hmacsha256",
        "hmacsha512",
        "ecdsap256",
        "ecdsap384",
        "ecdsap521",
    ]
    .contains(&norm.as_str())
}

/// `DV-13`, `web01`: a device id (2 or 3 capitals, a hyphen, 1 to 4 digits)
/// or, after a cue that is not `password`, a host name from a short list of
/// roles and a number (`web01`, `db2`, `nas1`). After `password` only the
/// device id: `admin1` and `root123` are common passwords. In doubt, cut.
fn device_name(v: &str, pass_cue: bool) -> bool {
    let letters = v.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (head, rest) = v.split_at(letters);
    if let Some(digits) = rest.strip_prefix('-') {
        return (2..=3).contains(&head.len())
            && head.bytes().all(|b| b.is_ascii_uppercase())
            && (1..=4).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit());
    }
    !pass_cue
        && (1..=3).contains(&rest.len())
        && rest.bytes().all(|b| b.is_ascii_digit())
        && [
            "web", "db", "app", "nas", "srv", "node", "host", "pi", "rpi", "nuc", "vm", "gw", "dc",
            "dns", "ntp", "proxy", "cache", "api", "worker", "router", "switch", "ap",
        ]
        .contains(&head.to_ascii_lowercase().as_str())
}

/// Does a value read as a random token even though the general judge
/// ([`looks_secret`]) takes it for an identifier by chance (a few word-like
/// runs in 35 characters)? 20 or more base64 or url-safe characters, a
/// capital, a small letter and a digit, and a class change at 35% of the
/// characters or more (`MIN_RANDOM_RUNS`, what a random token has and
/// `ExampleServiceConfigurationLoader2026`, at about 15%, has not). Used
/// only after a cue word in prose (`secret found in: X`), never alone.
fn token_like(v: &str) -> bool {
    if is_placeholder(v) || v.contains("://") {
        return false;
    }
    if looks_secret(v) {
        return true;
    }
    let core = v.trim_end_matches('=');
    core.len() >= 20
        && core
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/_-".contains(&b))
        && core.bytes().any(|b| b.is_ascii_uppercase())
        && core.bytes().any(|b| b.is_ascii_lowercase())
        && core.bytes().any(|b| b.is_ascii_digit())
        && class_runs(core) >= MIN_RANDOM_RUNS
}

/// The token characters at the end of `s` (a base64 `=` pad included),
/// at most `max` bytes. Token characters are ASCII, so the cut is always
/// on a character boundary.
fn tail_run(s: &str, max: usize) -> &str {
    let b = s.as_bytes();
    let mut i = b.len();
    while i > 0 && b[i - 1] == b'=' && b.len() - i < 2 {
        i -= 1;
    }
    while i > 0
        && b.len() - i < max
        && (b[i - 1].is_ascii_alphanumeric() || b"+/_-".contains(&b[i - 1]))
    {
        i -= 1;
    }
    &s[i..]
}

/// Does a run at the end of a line look like the start of a secret whose
/// rest is on the next line? An AWS key id prefix of 8 to 19 characters, or
/// 12 to 63 random-looking characters with three kinds of character (not
/// hex, not a path). Whole tokens of 20 or more were already judged by rule
/// 11; a shorter one is judged here as it may be half of a longer one.
fn partial_secret(run: &str) -> bool {
    let core = run.trim_end_matches('=');
    let n = core.len();
    if !(8..64).contains(&n) {
        return false;
    }
    let bytes = core.as_bytes();
    if n < 20
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && AWS_PREFIXES.split('|').any(|p| core.starts_with(p))
    {
        return true;
    }
    if n < 12 {
        return false;
    }
    let upper = bytes.iter().any(u8::is_ascii_uppercase);
    let lower = bytes.iter().any(u8::is_ascii_lowercase);
    let digit = bytes.iter().any(u8::is_ascii_digit);
    let symbol = bytes.contains(&b'+');
    // Hex ends a line as a trace id or a short hash far more often than
    // as half of a secret, so it is left to rule 11 and the join.
    if bytes.iter().all(u8::is_ascii_hexdigit) || (core.contains('/') && path_like(core)) {
        return false;
    }
    let kinds = [upper, lower, digit, symbol].iter().filter(|k| **k).count();
    kinds >= 3 && entropy(core) >= 3.3 && !identifier_like(core) && !dashed_name(core)
}

/// Is the end of the lines before (`carry`) joined to the start of this
/// one (`head`) a secret: an AWS key id that spans the break, or, when the
/// start of this line reads as token text (`token_tail`), a token
/// [`looks_secret`] takes whole or a `partial_secret` run?
fn joined_secret(carry: &str, head: &str) -> bool {
    // A path continues nothing: its parts are judged on their own.
    if head.starts_with('/') || (head.contains('/') && path_like(head)) {
        return false;
    }
    let joined = format!("{carry}{head}");
    if patterns()
        .aws_any
        .find_iter(&joined)
        .any(|m| m.start() < carry.len() && m.start() + 20 > carry.len())
    {
        return true;
    }
    if !token_tail(head) {
        return false;
    }
    // A carried end that is a secret on its own does not pull the next
    // word in, unless it is an id prefix and the rest is plain letters and
    // digits (`AKIA` + 16 characters, then more of the same token).
    let id_start = AWS_PREFIXES.split('|').any(|p| carry.starts_with(p))
        && head.bytes().all(|b| b.is_ascii_alphanumeric());
    (id_start || !judge(carry, false, false)) && (looks_secret(&joined) || partial_secret(&joined))
}

/// Does the start of a line read as the rest of a token cut at the end of
/// the line before? Token characters only, a letter, and a digit, a
/// symbol or mixed case; not identifier-like, not a date
/// (`2026-12-17T...`) and not a new `key=value` pair.
fn token_tail(h: &str) -> bool {
    let b = h.as_bytes();
    let letter = b.iter().any(u8::is_ascii_alphabetic);
    let digit = b.iter().any(u8::is_ascii_digit);
    let symbol = b.iter().any(|c| b"+/=_-".contains(c));
    let mixed =
        b.iter().skip(1).any(u8::is_ascii_uppercase) && b.iter().any(u8::is_ascii_lowercase);
    let date = b.len() >= 5 && b[..4].iter().all(u8::is_ascii_digit) && b[4] == b'-';
    // `=` only as base64 padding: `_auth=x` on the next line is a new pair.
    let pair = h.trim_end_matches('=').contains('=');
    letter && (digit || symbol || mixed) && !date && !pair && !identifier_like(h)
}

/// The token characters at the start of a line (no leading space).
fn token_head(s: &str) -> &str {
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || "+/=_-".contains(c)))
        .unwrap_or(s.len());
    &s[..end.min(1024)]
}

/// Does a scrubbed line end inside a secret: in the redacted value of a
/// secret key (`password=<secret>`, `Authorization: Bearer <secret>`), or
/// in such a key with no value yet (`password=`)? A line that merely ends
/// in a redacted token does not count: the next line is then usually
/// another log line, and its first word should stay.
fn ends_in_secret(s: &str) -> Option<Carry> {
    match s.strip_suffix("<secret>") {
        Some(rest) => dangling_key(rest).then_some(Carry::Tail),
        None => dangling_key(s).then_some(Carry::Value),
    }
}

/// Does a line end in a secret key, header or scheme and its separator?
fn dangling_key(s: &str) -> bool {
    let Some(c) = patterns().dangling.captures(s) else {
        return false;
    };
    match c.get(1) {
        Some(k) => {
            let k = k.as_str();
            secret_name(k) || k.to_ascii_lowercase().ends_with("authorization")
        }
        None => true,
    }
}

/// Does `-p<value>` hold a password rather than a compiler flag
/// (`-pthread`, `-pedantic`), a crate name (`-pkora-core`) or a port
/// (`-p2222`, `-p8080:80`)? Capitals with other letters or digits, a
/// symbol, or a secret-looking value.
fn password_like(v: &str) -> bool {
    if v.len() < 6 || v.contains([':', '/', '=', ',']) {
        return false;
    }
    let upper = v.bytes().any(|b| b.is_ascii_uppercase());
    let lower = v.bytes().any(|b| b.is_ascii_lowercase());
    let digit = v.bytes().any(|b| b.is_ascii_digit());
    let symbol = v
        .bytes()
        .any(|b| !b.is_ascii_alphanumeric() && !b"-_.".contains(&b));
    (upper && (lower || digit)) || symbol || looks_secret(v)
}

/// A name built from short lower-case dash or underscore parts
/// (`x86_64-linux-gnu-gcc-13`, `nginx-deployment-66b6c48dd5-4jq2n`): no
/// capitals, and three or more parts whose median length is at most 10.
/// Random base64url almost always has capitals.
fn dashed_name(tok: &str) -> bool {
    if tok.bytes().any(|b| b.is_ascii_uppercase()) {
        return false;
    }
    let mut lens: Vec<usize> = tok.split(['-', '_']).map(str::len).collect();
    // A part of 20 or more characters is a token, not a name part
    // (`dop_v1_<64 hex>`).
    if lens.len() < 3 || lens.iter().any(|l| *l >= 20) {
        return false;
    }
    lens.sort_unstable();
    lens[lens.len() / 2] <= 10
}

/// Shannon entropy in bits per character.
pub fn entropy(s: &str) -> f64 {
    let mut counts = [0u32; 256];
    let mut n = 0u32;
    for b in s.bytes() {
        counts[usize::from(b)] += 1;
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    let n = f64::from(n);
    counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| {
            let p = f64::from(*c) / n;
            -p * p.log2()
        })
        .sum()
}

/// The share of a token's characters that sit in word-like runs: five or
/// more letters of one case, optionally after one capital (`Handler`,
/// `deployment`, `CONFIG`; four for a capitalised word such as `Task`), at
/// least a quarter of them vowels. Identifiers score high; random tokens
/// low.
fn wordiness(tok: &str) -> f64 {
    let b = tok.as_bytes();
    let mut in_words = 0usize;
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        let mut j = i;
        if b[j].is_ascii_uppercase() && b.get(j + 1).is_some_and(u8::is_ascii_lowercase) {
            j += 1;
            while j < b.len() && b[j].is_ascii_lowercase() {
                j += 1;
            }
        } else if b[j].is_ascii_uppercase() {
            while j < b.len() && b[j].is_ascii_uppercase() {
                j += 1;
            }
        } else {
            while j < b.len() && b[j].is_ascii_lowercase() {
                j += 1;
            }
        }
        // A run counts when it is long and pronounceable: words have
        // about 40% vowels, random letters about 20%.
        let run = &b[start..j];
        let vowels = run
            .iter()
            .filter(|c| {
                matches!(
                    c.to_ascii_lowercase(),
                    b'a' | b'e' | b'i' | b'o' | b'u' | b'y'
                )
            })
            .count();
        // A capitalised word may be short (`Task`, `Data`).
        let capitalised =
            run[0].is_ascii_uppercase() && run.len() >= 2 && run[1].is_ascii_lowercase();
        let min_len = if capitalised { 4 } else { 5 };
        if run.len() >= min_len && vowels > 0 && vowels * 4 >= run.len() {
            in_words += run.len();
        }
        i = j.max(start + 1);
    }
    if b.is_empty() {
        0.0
    } else {
        in_words as f64 / b.len() as f64
    }
}

/// How often the character class (capital, small letter, digit, other)
/// changes, per character: the number of same-class runs over the length.
/// Identifiers change class at word edges (`ExampleService2026` has 5 runs
/// in 18); random base64 changes about two times in three.
fn class_runs(tok: &str) -> f64 {
    let class = |b: u8| match b {
        b'A'..=b'Z' => 0u8,
        b'a'..=b'z' => 1,
        b'0'..=b'9' => 2,
        _ => 3,
    };
    let mut runs = 0usize;
    let mut len = 0usize;
    let mut last = None;
    // Separators are left out: `v2_3_1` changes class like `v231`.
    for b in tok.bytes().filter(|b| !b"_-.".contains(b)) {
        len += 1;
        let c = class(b);
        if last != Some(c) {
            runs += 1;
            last = Some(c);
        }
    }
    if len == 0 {
        0.0
    } else {
        runs as f64 / len as f64
    }
}

/// Does a token read as an identifier (`ExampleServiceConfigurationLoader2026`,
/// `Temperature_Celsius`)? At least 30% of it in word-like runs (see
/// [`wordiness`]) **and** few class changes ([`class_runs`] at most
/// `MAX_IDENT_RUNS`). Random base64 sometimes holds a word-like run or two by
/// chance, but the rest of it changes class at almost every character.
fn identifier_like(tok: &str) -> bool {
    let w = wordiness(tok);
    w >= 0.6 || (w >= 0.3 && class_runs(tok) <= MAX_IDENT_RUNS)
}

/// Most class runs per character an identifier has (see [`identifier_like`]).
const MAX_IDENT_RUNS: f64 = 0.45;

/// A long token that scores as an identifier only by chance: 32 or more
/// characters, under 45% of them in word-like runs, near the entropy of a
/// random token and changing class at least `MIN_RANDOM_RUNS` times per
/// character. A random 34 to 40 character token has a few word-like runs and
/// about 0.4 class changes, just under the identifier limit
/// (`MAX_IDENT_RUNS`); a real identifier of that length is mostly words.
fn random_long(tok: &str, wide: bool, near: bool) -> bool {
    (tok.len() >= 32
        && wordiness(tok) < 0.45
        && entropy(tok) >= 4.4
        && class_runs(tok) >= MIN_RANDOM_RUNS)
        || (wide && near && tok.len() >= 32 && near_random(tok))
        || (wide && very_random(tok))
}

/// A random token of 32 or more characters that the check above refuses by
/// a hair (FT-1337, FT-1386, FT-1406, FT-1351, FT-1434): under 60% in
/// word-like runs, 4.3 bits per character, a class change at 33% of the
/// characters, and not a name in camel case. Words in camel case hold 4.2 bits
/// at most, and nearly all of their capitals start a lower-case word
/// ([`camel_like`]); random base64 does not.
///
/// A token of small letters and digits only (or capitals and digits), with
/// its digits spread in four or more runs, is the same kind of token with a
/// smaller alphabet: 36 symbols leave 4.0 bits and few class changes, so the
/// numbers above miss it in one of seven. A name has its digits in one run at
/// the end (`...Loader2026`), or has separators; see [`scattered_digits`].
fn near_random(tok: &str) -> bool {
    (wordiness(tok) < 0.6 && entropy(tok) >= 4.3 && class_runs(tok) >= 0.33 && !camel_like(tok))
        || scattered_digits(tok)
}

/// Four or more capitals, 78% or more of them followed by a small letter
/// (`ExampleServiceConfigurationLoader`): a name in camel case. Random base64
/// has a median of 0.41 and 99% of tokens fall under 0.78.
fn camel_like(tok: &str) -> bool {
    let b = tok.as_bytes();
    let caps = b.iter().filter(|c| c.is_ascii_uppercase()).count();
    let lowered = b
        .windows(2)
        .filter(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_lowercase())
        .count();
    caps >= 4 && lowered * 100 >= caps * 78
}

/// 32 or more small letters and digits (or capitals and digits) with a tenth
/// of them digits in four or more separate runs, at 4.0 bits per character.
fn scattered_digits(tok: &str) -> bool {
    let b = tok.as_bytes();
    let lower = b
        .iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let upper = b
        .iter()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let digits = b.iter().filter(|c| c.is_ascii_digit()).count();
    let runs = b
        .iter()
        .enumerate()
        .filter(|(i, c)| c.is_ascii_digit() && (*i == 0 || !b[i - 1].is_ascii_digit()))
        .count();
    tok.len() >= 32
        && (lower || upper)
        && digits * 10 >= tok.len()
        && runs >= 4
        && entropy(tok) >= 4.0
}

/// Shortest token [`very_random`] judges (a 256-bit key is 43 characters).
const VERY_RANDOM_MIN: usize = 40;

/// A token of 40 or more characters that is random by its numbers alone: an
/// entropy of 4.6 bits per character or more (an identifier of that length
/// has 4.4 at most, a sentence in camel case less), a class change at 30% of
/// the characters or more and under 60% in word-like runs. A random 43 to 49
/// character token reaches a word-like share of 0.47 by chance, which the
/// check above refuses at 0.45 (FT-1340, FT-1351: a 43 character token with
/// 47% and a 49 character one at 0.347 class changes leaked). From 32 to 39
/// characters [`near_random`] judges it by a lower entropy and refuses the
/// names in camel case by their capitals instead.
fn very_random(tok: &str) -> bool {
    tok.len() >= VERY_RANDOM_MIN
        && entropy(tok) >= 4.6
        && class_runs(tok) >= 0.30
        && wordiness(tok) < 0.6
}

/// Fewest class changes per character a long random token has (see
/// [`random_long`]). A random 34 to 40 character token has 0.37 or more
/// (FT-1169: a 37-character one with 0.378 and a 13-letter run read as an
/// identifier and leaked); an identifier of that length has about 0.25.
const MIN_RANDOM_RUNS: f64 = 0.35;

/// Does a long token look like a secret?
///
/// * Fewer than 20 characters, a UUID, or no digit or no letter: no.
/// * Hex (one case) of 32 or more characters: yes (API keys, session ids;
///   label a hash `sha256:` to keep it, see the module docs).
/// * Hex of 20 to 31 characters: yes when its entropy is at least 3.0.
/// * Otherwise (base64, base64url): yes when it is not identifier-like
///   (30% or more word-like runs with few changes of character class, see
///   [`identifier_like`]), it is not a name of short dashed parts, and its
///   entropy is near what a random token of that length has
///   (at least `min(4.0, log2(len) - 0.9)` bits per character).
pub fn looks_secret(tok: &str) -> bool {
    if SEATED.get() {
        return judge(tok, true, true);
    }
    let tok = tok.to_string();
    seated(tok.len(), move || judge(&tok, true, true))
}

/// [`looks_secret`], with or without [`very_random`] (`wide`) and
/// [`near_random`] (`near`; off for a URL user part the e-mail rule takes). The check that
/// a carried line end is no secret on its own (`joined_secret`) asks for the
/// narrow judge it always asked: a wider one there would keep the start of
/// the next line visible that the join used to take.
fn judge(tok: &str, wide: bool, near: bool) -> bool {
    if tok.len() < 20 || patterns().uuid.is_match(tok) {
        return false;
    }
    let core = tok.trim_end_matches('=');
    let digit = core.bytes().any(|b| b.is_ascii_digit());
    let upper = core.bytes().any(|b| b.is_ascii_uppercase());
    let lower = core.bytes().any(|b| b.is_ascii_lowercase());
    if !(upper || lower) || !(digit || (upper && lower)) {
        return false;
    }
    if digit && core.bytes().all(|b| b.is_ascii_hexdigit()) {
        let one_case = !core.bytes().any(|b| b.is_ascii_uppercase())
            || !core.bytes().any(|b| b.is_ascii_lowercase());
        if core.len() >= 32 && one_case {
            return true;
        }
        return core.len() >= 20 && entropy(core) >= 3.0;
    }
    // A long part between dashes or underscores that is a secret on its
    // own makes the whole token one (`dop_v1_<64 hex>`).
    if core.contains(['-', '_'])
        && core
            .split(['-', '_'])
            .any(|part| part.len() >= 20 && part.len() < core.len() && judge(part, wide, near))
    {
        return true;
    }
    if (identifier_like(core) && !random_long(core, wide, near)) || dashed_name(core) {
        return false;
    }
    let len = core.len() as f64;
    let need = (len.log2() - 0.9).min(4.0);
    entropy(core) >= need
}

#[cfg(test)]
mod parse_ipv4_tests {
    use super::parse_ipv4;

    /// `parse_ipv4` is only reached with parts of one to three digits (the
    /// address pattern), so its own checks are tested directly (FT-1336): a
    /// part of four digits is refused even with leading zeros that would fit
    /// a byte, and so is an empty or a non-digit part.
    #[test]
    fn a_part_over_three_digits_or_not_digits_is_refused() {
        assert_eq!(
            parse_ipv4("010.000.002.001").unwrap().to_string(),
            "10.0.2.1"
        );
        assert_eq!(parse_ipv4("0001.2.3.4"), None);
        assert_eq!(parse_ipv4("1.2.3.0004"), None);
        assert_eq!(parse_ipv4("1.2.3.4a"), None);
        assert_eq!(parse_ipv4("1..3.4"), None);
        assert_eq!(parse_ipv4("1.2.3"), None);
        assert_eq!(parse_ipv4("1.2.3.4.5"), None);
        assert_eq!(parse_ipv4("256.2.3.4"), None);
    }
}

#[cfg(test)]
mod next_char_tests {
    use super::next_char;

    /// `next_char` is only reached for an empty match, which no pattern
    /// the scrubber scans with can make, so it is tested directly: the
    /// offset after the character that starts at `i`, never inside one.
    #[test]
    fn next_char_steps_over_one_whole_character() {
        // One byte each.
        assert_eq!(next_char("abc", 0), 1);
        assert_eq!(next_char("abc", 1), 2);
        // Two, three and four bytes: the offset after the whole character.
        assert_eq!(next_char("\u{e9}x", 0), 2);
        assert_eq!(next_char("a\u{20ac}b", 1), 4);
        assert_eq!(next_char("\u{1f600}!", 0), 4);
        // At the end of the text it stops at the end.
        assert_eq!(next_char("a\u{20ac}", 1), 4);
        assert_eq!(next_char("ab", 1), 2);
        assert_eq!(next_char("ab", 2), 3);
    }
}

/// Tests aimed at the Forge's surviving mutants of private helpers
/// (FT-1342, FT-1343, FT-1344, FT-1346, FT-1347, FT-1348, FT-1349). The ones
/// that need no private function are in `tests/scrub_forge_leaks_r6.rs`.
#[cfg(test)]
mod mutant_tests {
    use super::*;

    /// FT-1343, `hides_something`: a kind with a count of 0 hides nothing
    /// (the `counts` map is public, so a caller can build one), and the
    /// address, escape and MAC kinds are privacy rules, not secrets.
    #[test]
    fn hides_something_needs_a_count_and_a_secret_kind() {
        let mut r = Redactions::default();
        assert!(!r.hides_something());
        r.counts.insert("email", 0);
        assert!(!r.hides_something());
        r.counts.insert("email", 1);
        assert!(r.hides_something());
        for kind in ["escape", "ipv4", "ipv6", "mac"] {
            let mut r = Redactions::default();
            r.counts.insert(kind, 3);
            assert!(!r.hides_something(), "{kind}");
        }
    }

    /// FT-1342, `any_secret`: a secret kind with a count of 0 is no secret.
    #[test]
    fn any_secret_needs_a_count() {
        let mut r = Redactions::default();
        r.counts.insert("aws", 0);
        assert!(!r.any_secret());
        r.counts.insert("aws", 1);
        assert!(r.any_secret());
        let mut r = Redactions::default();
        r.counts.insert("email", 5);
        assert!(!r.any_secret());
    }

    /// FT-1344, `base64_decode`: both alphabets, with and without padding.
    #[test]
    fn base64_decode_reads_both_alphabets() {
        assert_eq!(base64_decode("YWJjZGVmZ2g="), Some(b"abcdefgh".to_vec()));
        assert_eq!(base64_decode("YWJjZGVmZ2g"), Some(b"abcdefgh".to_vec()));
        assert_eq!(base64_decode("+/+/"), Some(vec![0xFB, 0xFF, 0xBF]));
        assert_eq!(base64_decode("-_-_"), Some(vec![0xFB, 0xFF, 0xBF]));
        assert_eq!(base64_decode("QUJD"), Some(b"ABC".to_vec()));
        // One character left over is not whole base64.
        assert_eq!(base64_decode("QUJDR"), None);
    }

    /// FT-1348, `percent_decode` and the shared hex pair: every digit
    /// position counts, in both cases.
    #[test]
    fn percent_decode_reads_two_hex_digits() {
        assert_eq!(percent_decode("a%41%7a%2Fz"), "aAz/z");
        assert_eq!(percent_decode("%41"), "A");
        assert_eq!(percent_decode("%7e%7E"), "~~");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%4"), "%4");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(hex_pair(b'f', b'f'), 255);
        assert_eq!(hex_pair(b'1', b'0'), 16);
        assert_eq!(hex_pair(b'0', b'1'), 1);
        assert_eq!(hex_pair(b'A', b'b'), 0xAB);
        assert_eq!(
            decoded_text("616263646566676869"),
            Some("abcdefghi".to_string())
        );
    }

    /// FT-1347, `mixed_word`: a full-width digit folds to a digit, not to a
    /// look-alike letter, so a word with Latin letters, a digit and only
    /// full-width digits is not mixed-script; a real look-alike makes it so.
    #[test]
    fn mixed_word_wants_a_look_alike_letter() {
        let digits_only = "Abcdefghij1\u{FF11}\u{FF12}\u{FF13}\u{FF14}\u{FF15}";
        assert!(digits_only.chars().count() >= MIXED_WORD_MIN);
        assert!(!mixed_word(digits_only));
        let letter = "Abcdefghij1\u{0430}bcde";
        assert!(letter.chars().count() >= MIXED_WORD_MIN);
        assert!(mixed_word(letter));
        // The same word one character short.
        assert!(!mixed_word("Abcdefghij1\u{0430}bcd"));
        // A full-width letter is a look-alike too.
        assert!(mixed_word("Abcdefghij1\u{FF41}bcde"));
    }

    /// FT-1346, `env_key_value`: 16 characters is long enough, 15 is not.
    #[test]
    fn env_key_value_starts_at_16_characters() {
        assert!(env_key_value("SIGNING_KEY", "Xk9QzPm4Rt7WvB2n"));
        assert!(!env_key_value("SIGNING_KEY", "Xk9QzPm4Rt7WvB2"));
        assert!(!env_key_value("PRIMARY_KEY", "id"));
        assert!(!env_key_value("signing_key", "Xk9QzPm4Rt7WvB2n"));
    }

    /// FT-1349, `value_end`: a value shorter than the pattern's cap ends
    /// where the pattern ended it, one of exactly 256 characters, or a quote
    /// and 256, runs on to the next delimiter.
    #[test]
    fn value_end_runs_on_only_for_a_value_at_the_cap() {
        let short = "a".repeat(255);
        let s = format!("{short}tail more");
        assert_eq!(value_end(&s, 255, &short), 255);
        let at_cap = "a".repeat(256);
        let s = format!("{at_cap}tail more");
        assert_eq!(value_end(&s, 256, &at_cap), 260);
        let quoted = format!("'{}", "a".repeat(256));
        let s = format!("{quoted}tail more");
        assert_eq!(value_end(&s, 257, &quoted), 261);
        // A short value with a delimiter next to it is not extended.
        assert_eq!(value_end("x \" next", 4, "\" "), 4);
        // A closed quote is whole as it stands.
        let closed = format!("'{}'", "a".repeat(300));
        let s = format!("{closed}tail more");
        assert_eq!(value_end(&s, closed.len(), &closed), closed.len());
    }
}

/// Operators and return values that a mutation run changed with no test
/// noticing (FT-1450, FT-1451 to FT-1454, FT-1449, FT-1660, FT-1762, FT-1810,
/// FT-1812, FT-1813). The other two need no test: FT-1346 (`env_key_value`,
/// `< 16` to `<=`) is caught by `env_key_value_starts_at_16_characters`, and
/// FT-1811 (`judge`, `part.len() < core.len()` to `<=`) changes nothing,
/// since a part of a split name is always shorter than the whole.
#[cfg(test)]
mod survivor_tests {
    use super::*;

    /// Made up, 40 characters, all different kinds.
    fn random40() -> String {
        ["Xk9QzPm4Rt7WvB2nLs8H", "fJgUe5AoCd3YqZx6MnK1"].concat()
    }

    /// FT-1944: what a cut left beside it in front of an `@` goes with it.
    #[test]
    fn cut_touching_takes_the_whole_value_in_front_of_an_at() {
        for (line, want) in [
            ("key=<secret>Qm7xLp2Zv9==@web01", "key=<secret>@web01"),
            (
                "redis://api_token=<secret>Ab3dE/fGh1<secret>@host.example",
                "redis://api_token=<secret>@host.example",
            ),
            ("alice:Ab3dE/<secret>@ldap", "alice:<secret>@ldap"),
            ("from=Jx4QP/3OF5p7/<email>", "from=<secret><email>"),
            ("https://web01/<email>", "https://web01/<email>"),
            ("https://B/<email>/", "https://B/<email>/"),
            ("to=backup2/<email>", "to=backup2/<email>"),
            (
                "redis://<secret>Ab3dE9x<secret>@host.example",
                "redis://<secret>@host.example",
            ),
            // nothing cut, a path, a host, a URL, an image: all as they were
            ("path=/srv/data/<email>", "path=/srv/data/<email>"),
            ("to:<email>", "to:<email>"),
            (
                "remote=/opt/app/<secret>@nas",
                "remote=/opt/app/<secret>@nas",
            ),
            ("ssh://<secret>@host.example", "ssh://<secret>@host.example"),
            ("unit=getty@tty1.service", "unit=getty@tty1.service"),
            ("image:App2@sha256:abc", "image:App2@sha256:abc"),
            ("host Ab3dE/<secret>@nas", "host Ab3dE/<secret>@nas"),
        ] {
            assert_eq!(cut_touching(line.to_string(), &mut 0), want, "{line}");
        }
    }

    /// FT-1450, `log2(len) - 0.9` to `+`: 16 characters at 3.5 bits each are
    /// enough; the changed rule asks for 4.
    #[test]
    fn env_key_value_asks_less_than_four_bits_of_a_short_value() {
        let value = ["Xk9QzPm4", "Rt7WXk9Q"].concat();
        assert!((entropy(&value) - 3.5).abs() < 0.001);
        assert!(env_key_value("SIGNING_KEY", &value));
    }

    /// FT-1449 (returns `None`), FT-1762 (`+=` to `*=`), FT-1810 (`-=`).
    #[test]
    fn cut_mixed_script_returns_the_cut_line_and_counts_each_word() {
        let word = "Abcdefghij1\u{0430}bcde";
        let mut n = 0;
        assert_eq!(
            cut_mixed_script(&format!("a {word} b {word}."), &mut n),
            Some("a <secret> b <secret>.".to_string())
        );
        assert_eq!(n, 2);
    }

    /// FT-1451, `digits + 1` to `digits * 1`: what follows the `/` is 19
    /// characters, too short to be a secret; with the `/` it would be 20.
    #[test]
    fn port_like_judges_the_path_without_its_slash() {
        let path = &random40()[..19];
        assert!(!looks_secret(path));
        assert!(looks_secret(&format!("/{path}")));
        assert!(port_like(&format!("8443/{path}")));
    }

    /// FT-1452, `||` to `&&`: the whole value is a secret though the part
    /// after the `/` is too short to be one.
    #[test]
    fn port_path_needs_neither_half_to_be_a_secret() {
        let rest = &random40()[..19];
        let value = format!("12/{rest}");
        assert!(!looks_secret(rest) && looks_secret(&value));
        assert!(!port_path(&value));
    }

    /// FT-1453 (`start - 1` to `start / 1`), FT-1454 and FT-1813 (returns
    /// `(0, 0, true)` or `(1, 1, true)`), FT-1660 (`&&` and `||`).
    #[test]
    fn token_run_finds_the_run_and_judges_it() {
        assert_eq!(token_run("ab cdAKIAxx yz", 5, 0), (3, 11, false));
        // Long but no secret, and a secret but short.
        let plain = "a".repeat(40);
        assert_eq!(token_run(&plain, 0, 0), (0, 40, false));
        let short = &random40()[..24];
        assert_eq!(token_run(short, 0, 0), (0, 24, false));
        assert_eq!(token_run(&random40(), 0, 0), (0, 40, true));
    }

    /// FT-1812, `||` to `&&`: a URL is not judged as a token.
    #[test]
    fn token_like_leaves_a_url_alone() {
        let url = format!("redis://{}", &random40()[..20]);
        assert!(looks_secret(&url));
        assert!(!token_like(&url));
    }
}

/// Bytes walked while looking for where values end, counted in tests.
mod work {
    #[cfg(test)]
    std::thread_local! {
        pub static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[inline]
    pub fn add(_n: usize) {
        #[cfg(test)]
        STEPS.with(|s| s.set(s.get() + _n));
    }
}

#[cfg(test)]
mod work_tests {
    use super::*;

    /// Many flags behind one long run: the run is read once, not once a flag.
    #[test]
    fn flags_behind_a_long_run_cost_work_in_step_with_the_line() {
        let blanks = " ".repeat(32 * 1024);
        let word = "x".repeat(32 * 1024);
        for front in [
            format!("|{blanks}"),
            format!("{blanks}docker "),
            format!("{word} "),
            format!("sudo {word} "),
            format!("sudo{blanks}"),
        ] {
            let line = format!("{front}{}", "-a x ".repeat(8 * 1024));
            work::STEPS.with(|s| s.set(0));
            cut_secret_values_here(&line);
            let steps = work::STEPS.with(std::cell::Cell::get);
            assert!(steps <= 8 * line.len(), "{}: {steps}", line.len());
        }
    }

    #[test]
    fn repeated_matches_cost_work_in_step_with_the_line() {
        for piece in [
            "password=ab,",
            "db_pass=ab,",
            "pass=1,",
            "?password=ab",
            "cookie:a ",
            "cookie:[a ",
            "set-cookie: ",
        ] {
            let line = piece.repeat(16 * 1024 / piece.len());
            work::STEPS.with(|s| s.set(0));
            Scrubber::new().clean(&line);
            let steps = work::STEPS.with(std::cell::Cell::get);
            assert!(steps <= 8 * line.len(), "{piece:?}: {steps}");
        }
    }
}
