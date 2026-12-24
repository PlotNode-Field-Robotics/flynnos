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
use crate::scrub::Scrubber;
use crate::wire::MAX_ID;

const SUFFIXES: &[&str] = &[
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

/// `s` with the ids a machine made replaced by a word, to be judged without
/// them. `hex` says the name is of a kind that carries hex ids.
fn without_ids(s: &str, hex: bool) -> String {
    let b = s.as_bytes();
    let mut plain = String::new();
    let (mut i, mut from) = (0, 0);
    while i < b.len() {
        if uuid_at(b, i) {
            plain.push_str(&s[from..i]);
            plain.push_str("id");
            i += 36;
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

/// One half of a name with what is private in it removed, or `None`.
fn clean_part(part: &str, path: bool, hex: bool) -> Option<String> {
    let decoded = unescape(part);
    let pieces: Vec<String> = if path || part.contains("\\x") {
        // `-` stands for `/`; a real one is escaped
        part.split('-').map(unescape).collect()
    } else if part.starts_with("k8s_") {
        without_ids(&decoded, hex)
            .split('_')
            .map(str::to_string)
            .collect()
    } else {
        vec![decoded.clone()]
    };
    let private = pieces.iter().any(|p| {
        let p = without_ids(p, hex);
        scrubbed(&p) != p
    });
    if !private {
        return None;
    }
    let whole = scrubbed(&decoded);
    Some(if whole == decoded {
        let parts: Vec<String> = pieces.iter().map(|p| scrubbed(p)).collect();
        parts.join("-")
    } else {
        whole
    })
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
    let suffix = SUFFIXES
        .iter()
        .find(|s| name.ends_with(**s))
        .copied()
        .unwrap_or("");
    let stem = &name[..name.len() - suffix.len()];
    if cleaned(stem) {
        return None;
    }
    let path = PATH_SUFFIXES.contains(&suffix);
    let hex = path || ID_PREFIXES.iter().any(|p| stem.starts_with(p));
    let clean = match stem.split_once('@') {
        Some((template, instance)) if !suffix.is_empty() => {
            let (t, i) = (
                clean_part(template, path, hex),
                clean_part(instance, path, hex),
            );
            if t.is_none() && i.is_none() {
                return None;
            }
            format!(
                "{}@{}",
                t.as_deref().unwrap_or(template),
                i.as_deref().unwrap_or(instance)
            )
        }
        _ => clean_part(stem, path, hex)?,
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
