//! Unit and container names, scrubbed (FT-1378). A name is an identity:
//! incidents, fingerprints, the expected list and playbook targets go by it.
//! So an ordinary name comes back exactly as it was, and a name the scrubber
//! changes gets a tag made from the whole original, so that two units never
//! become one.
//!
//! What is judged is not the name as written:
//!
//! * `getty@tty1.service` is a template and an instance, not an e-mail
//!   address: the suffix is put aside and the two halves are judged apart;
//! * systemd escapes are decoded (`bob\x40host` is `bob@host`), a mount or
//!   device path segment by segment;
//! * ids a machine made are set aside: UUIDs, a 64-digit hex name, and the
//!   hex runs in mount, device, swap, container, transient and add-on names.
//!
use crate::scrub::{SECRET_KINDS, Scrubber};
use crate::wire::MAX_ID;

/// The unit suffixes.
pub const SUFFIXES: &[&str] = &[
    ".service",
    ".socket",
    ".timer",
    ".mount",
    ".automount",
    ".swap",
    ".path",
    ".slice",
    ".scope",
    ".target",
    ".device",
];

/// In front of names that carry a machine's hex id.
const ID_PREFIXES: &[&str] = &[
    "docker-",
    "libpod-",
    "crio-",
    "cri-containerd-",
    "run-",
    "app_",
    "addon_",
];

/// Suffixes of units named after a path or a piece of hardware.
const PATH_SUFFIXES: &[&str] = &[".mount", ".automount", ".swap", ".device"];

/// The shortest hex run taken for an id in such a name.
const HEX_ID_MIN: usize = 8;

/// Most pieces a name is judged in: more is no real name.
const MAX_PIECES: usize = 48;

/// Templates whose instance is an escaped path or a volume of one.
const PATH_TEMPLATES: &[&str] = &[
    "blockdev",
    "systemd-backlight",
    "systemd-cryptsetup",
    "systemd-fsck",
    "systemd-growfs",
    "systemd-hibernate-resume",
    "systemd-makefs",
    "systemd-mkswap",
    "systemd-pcrfs",
    "systemd-quotacheck",
    "systemd-validatefs",
];

/// Other templates made for a disk: a `/dev` path as their instance is one.
const DISK_TEMPLATES: &[&str] = &[
    "e2scrub",
    "hdparm",
    "lvm2-pvscan",
    "mdadm-grow-continue",
    "mdmon",
];

/// Display connectors, as in `card1-HDMI-A-1`.
const CONNECTORS: &[&str] = &[
    "HDMI-A",
    "HDMI-B",
    "DVI-I",
    "DVI-D",
    "DVI-A",
    "DP",
    "eDP",
    "VGA",
    "LVDS",
    "DSI",
    "DPI",
    "Virtual",
    "Writeback",
    "Composite",
    "SVIDEO",
    "TV",
    "DIN",
    "SPI",
    "USB",
];

/// Characters of the tag.
pub const TAG_LEN: usize = 8;

fn scrubbed(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    Scrubber::new().clean(s)
}

/// systemd's `\x2d` escapes of printable characters, decoded.
fn unescape(s: &str) -> String {
    let mut parts = s.split("\\x");
    let mut out = parts.next().unwrap_or("").to_string();
    for part in parts {
        let byte = part
            .get(..2)
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .filter(|b| b.is_ascii_graphic() || *b == b' ');
        match byte {
            Some(b) => {
                out.push(char::from(b));
                out.push_str(&part[2..]);
            }
            None => {
                out.push_str("\\x");
                out.push_str(part);
            }
        }
    }
    out
}

fn uuid_at(b: &[u8], i: usize) -> bool {
    let edge = |j: Option<usize>| {
        j.and_then(|j| b.get(j))
            .is_none_or(|c| !c.is_ascii_alphanumeric())
    };
    // Kubernetes slices write `pod<uuid>`, with `_` in the UUID.
    let front = edge(i.checked_sub(1)) || b.get(..i).is_some_and(|h| h.ends_with(b"pod"));
    b.get(i..i + 36).is_some_and(|u| {
        u.iter().enumerate().all(|(k, c)| {
            if matches!(k, 8 | 13 | 18 | 23) {
                matches!(c, b'-' | b'_')
            } else {
                c.is_ascii_hexdigit()
            }
        })
    }) && front
        && edge(Some(i + 36))
}

/// The length of a display connector's id (`card1-eDP-1`) at `i`, if one
/// starts there.
fn connector_at(b: &[u8], i: usize) -> Option<usize> {
    let digits = |from: usize| {
        b.get(from..)
            .map_or(0, |r| r.iter().take_while(|c| c.is_ascii_digit()).count())
    };
    if !b.get(i..)?.starts_with(b"card")
        || i.checked_sub(1)
            .and_then(|j| b.get(j))
            .is_some_and(u8::is_ascii_alphanumeric)
    {
        return None;
    }
    let mut at = i + 4;
    let n = digits(at);
    at += n;
    if n == 0 || b.get(at) != Some(&b'-') {
        return None;
    }
    at += 1;
    let kind = CONNECTORS.iter().find(|k| {
        b.get(at..)
            .is_some_and(|r| r.starts_with(k.as_bytes()) && r.get(k.len()) == Some(&b'-'))
    })?;
    at += kind.len() + 1;
    let n = digits(at);
    at += n;
    (n > 0 && b.get(at).is_none_or(|c| !c.is_ascii_alphanumeric())).then_some(at - i)
}

/// `s` with the ids a machine made replaced by a word, to be judged without
/// them. `hex` says the name is of a kind that carries hex ids.
fn without_ids(s: &str, hex: bool) -> String {
    let b = s.as_bytes();
    let mut plain = String::new();
    let (mut i, mut from) = (0, 0);
    while i < b.len() {
        let id = if uuid_at(b, i) {
            Some(36)
        } else {
            connector_at(b, i)
        };
        if let Some(len) = id {
            plain.push_str(&s[from..i]);
            plain.push_str("id");
            i += len;
            from = i;
        } else {
            i += 1;
        }
    }
    plain.push_str(&s[from..]);
    let mut out = String::new();
    let mut run = String::new();
    for c in plain.chars().map(Some).chain([None]) {
        if let Some(c) = c.filter(char::is_ascii_alphanumeric) {
            run.push(c);
            continue;
        }
        // `run-r<hex>` and `run-u<digits>`
        let id = run.strip_prefix(['r', 'u']).unwrap_or(&run);
        let is_id = id.bytes().all(|b| b.is_ascii_hexdigit())
            && ((hex && id.len() >= HEX_ID_MIN) || id.len() == 64);
        out.push_str(if is_id { "id" } else { &run });
        run.clear();
        out.extend(c);
    }
    out
}

/// Does the text hold a secret known by its shape (a key, a token), whatever
/// else the scrubber makes of it?
fn holds_key(s: &str) -> bool {
    Scrubber::new()
        .scrub(s)
        .redactions
        .counts
        .keys()
        .any(|k| SECRET_KINDS.contains(k) && !matches!(*k, "high_entropy" | "split"))
}

/// Does the text hold anything the scrubber knows by its shape (a key, an
/// address), not only by looking random?
fn holds_shape(s: &str) -> bool {
    Scrubber::new()
        .scrub(s)
        .redactions
        .counts
        .keys()
        .any(|k| !matches!(*k, "high_entropy" | "split" | "escape"))
}

/// What one half of a name is split at, if it is judged in pieces.
fn split_at(part: &str, path: bool) -> Option<char> {
    if path || part.contains("\\x") {
        Some('-')
    } else if part.starts_with("k8s_") {
        Some('_')
    } else {
        None
    }
}

/// Is the name too long, or a half of it in too many pieces, to be a name?
/// Such a one is never judged.
fn no_name(name: &str) -> bool {
    if name.len() > MAX_ID {
        return true;
    }
    let suffix = suffix_of(name);
    let stem = &name[..name.len() - suffix.len()];
    let path = PATH_SUFFIXES.contains(&suffix);
    let many =
        |part: &str| split_at(part, path).is_some_and(|c| part.matches(c).count() >= MAX_PIECES);
    match stem.split_once('@') {
        Some((template, instance)) if !suffix.is_empty() => many(template) || many(instance),
        _ => many(stem),
    }
}

/// What the judge makes of one half of a name.
enum Part {
    Ordinary,
    Private(String),
}

/// One half of a name, judged piece by piece and, where it is escaped, as a
/// whole. `of_path` says it is the escaped path a template unit is for.
fn clean_part(part: &str, path: bool, hex: bool, of_path: bool) -> Part {
    let decoded = unescape(part);
    let split = split_at(part, path || of_path);
    let pieces: Vec<String> = match split {
        // `-` stands for `/`; a real one is escaped
        Some('-') => part.split('-').map(unescape).collect(),
        Some(c) => without_ids(&decoded, hex)
            .split(c)
            .map(str::to_string)
            .collect(),
        None => vec![decoded.clone()],
    };
    let mut private = pieces.iter().any(|p| {
        let p = without_ids(p, hex);
        if of_path {
            // a disk's label or id looks random: only known shapes count
            holds_shape(&p)
        } else {
            scrubbed(&p) != p
        }
    });
    // A token written with literal dashes falls apart into pieces. In a
    // mount or device name those dashes are slashes, and a long path is no
    // secret by its look alone.
    if !private && (of_path || part.contains("\\x")) {
        let whole = without_ids(&decoded, hex);
        private = if path || of_path {
            holds_key(&whole)
        } else {
            scrubbed(&whole) != whole
        };
    }
    if !private {
        return Part::Ordinary;
    }
    let whole = scrubbed(&decoded);
    Part::Private(if whole == decoded {
        let parts: Vec<String> = pieces.iter().map(|p| scrubbed(p)).collect();
        parts.join("-")
    } else {
        whole
    })
}

/// The unit suffix of a name, or nothing.
fn suffix_of(name: &str) -> &'static str {
    SUFFIXES
        .iter()
        .find(|s| name.ends_with(**s))
        .copied()
        .unwrap_or("")
}

/// The stand-in for a name that is not judged at all (too long or in too many
/// pieces to be one): nothing of it but its tag and suffix.
pub fn hidden_name(name: &str, tag: impl FnOnce(&str) -> String) -> String {
    format!("<name>~{}{}", tag(name), suffix_of(name))
}

/// What judging `name` costs, in runs of the scrubber, at most.
pub fn name_cost(name: &str) -> usize {
    if no_name(name) {
        return 1;
    }
    let dashes = name.bytes().filter(|b| matches!(b, b'-' | b'_')).count();
    4 + dashes.min(MAX_PIECES)
}

/// Was this name cleaned before (by the device)? Then it stays as it is.
fn cleaned(stem: &str) -> bool {
    stem.rsplit_once('~').is_some_and(|(head, tag)| {
        tag.len() == TAG_LEN
            && tag.bytes().all(|b| b.is_ascii_hexdigit())
            && head.contains('<')
            && scrubbed(head) == head
    })
}

/// `name` with what is private in it removed, or `None` for a name that
/// stays as it is. `tag` makes [`TAG_LEN`] hex digits from the original
/// name; give it a secret key, or a short secret in the name could be
/// guessed from the tag.
pub fn clean_name(name: &str, tag: impl FnOnce(&str) -> String) -> Option<String> {
    if no_name(name) {
        return Some(hidden_name(name, tag));
    }
    let suffix = suffix_of(name);
    let stem = &name[..name.len() - suffix.len()];
    if cleaned(stem) {
        return None;
    }
    let path = PATH_SUFFIXES.contains(&suffix);
    let hex = path || ID_PREFIXES.iter().any(|p| stem.starts_with(p));
    let clean = match stem.split_once('@') {
        Some((template, instance)) if !suffix.is_empty() => {
            let of_path = PATH_TEMPLATES.contains(&template)
                || (DISK_TEMPLATES.contains(&template)
                    && (instance.starts_with("dev-disk-") || instance.starts_with("dev-mapper-")));
            match (
                clean_part(template, path, hex, false),
                clean_part(instance, path, hex || of_path, of_path),
            ) {
                (Part::Ordinary, Part::Ordinary) => return None,
                (t, i) => {
                    let text = |p: Part, was: &str| match p {
                        Part::Private(clean) => clean,
                        Part::Ordinary => was.to_string(),
                    };
                    format!("{}@{}", text(t, template), text(i, instance))
                }
            }
        }
        _ => match clean_part(stem, path, hex, false) {
            Part::Ordinary => return None,
            Part::Private(clean) => clean,
        },
    };
    let tag = tag(name);
    let mut end = clean
        .len()
        .min(MAX_ID.saturating_sub(tag.len() + 1 + suffix.len()));
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    Some(format!("{}~{tag}{suffix}", &clean[..end]))
}
