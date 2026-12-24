//! Unit and container names, scrubbed (FT-1378). A name is an identity:
//! incidents, fingerprints, the expected list and playbook targets go by it.
//! So an ordinary name comes back exactly as it was, and a name the scrubber
//! changes gets a tag made from the whole original, so that two units never
//! become one.
//!
//! `getty@tty1.service` is a template and an instance, not an e-mail
//! address: the suffix is put aside and the two halves are scrubbed apart.
//! The ids systemd makes for containers and transient units stay.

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

/// In front of the hex id of a container or a transient unit.
const ID_PREFIXES: &[&str] = &[
    "docker-",
    "libpod-",
    "libpod-conmon-",
    "crio-",
    "cri-containerd-",
    "run-r",
];

/// Characters of the tag.
pub const TAG_LEN: usize = 8;

fn scrubbed(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    Scrubber::new().clean(s)
}

fn hex_id(stem: &str) -> bool {
    ID_PREFIXES.iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|id| id.len() >= 12 && id.bytes().all(|b| b.is_ascii_hexdigit()))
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
    if hex_id(stem) || cleaned(stem) {
        return None;
    }
    let clean = match stem.split_once('@') {
        Some((template, instance)) if !suffix.is_empty() => {
            format!("{}@{}", scrubbed(template), scrubbed(instance))
        }
        _ => scrubbed(stem),
    };
    if clean == stem {
        return None;
    }
    let tag = tag(name);
    let mut end = clean
        .len()
        .min(MAX_ID.saturating_sub(tag.len() + 1 + suffix.len()));
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    Some(format!("{}~{tag}{suffix}", &clean[..end]))
}
