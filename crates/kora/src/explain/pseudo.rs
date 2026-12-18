//! Pseudonymisation: the step that runs on ARCADE before any incident text
//! leaves the house (FT-1144, Flynn 2026-12-15).
//!
//! Device names, hostnames, IP addresses, MAC addresses, serials, user
//! names, accounts, URLs and paths under `/home` and `/Users` become
//! stable placeholders (`DEVICE_1`, `IP_2`, ...). The same original always
//! gets the same placeholder within one [`Pseudonymiser`], so the model can
//! still see that two lines are about the same machine. The map lives only
//! in memory on ARCADE; [`Pseudonymiser::restore`] puts the originals back
//! into the returned text, and nowhere else.
//!
//! The order is: the kora-core scrubber (secrets), the known names (device
//! ids and names, hostnames, users the caller lists), then pattern rules for
//! what nobody listed. [`Pseudonymiser::leak`] then looks at the result with
//! the same detectors and the known names once more; a sender must not send
//! text it reports a leak in (fail closed).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;

/// What a placeholder stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Device,
    Host,
    Ip,
    Mac,
    User,
    Path,
    Url,
    Account,
    Id,
    Serial,
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::Device,
        Kind::Host,
        Kind::Ip,
        Kind::Mac,
        Kind::User,
        Kind::Path,
        Kind::Url,
        Kind::Account,
        Kind::Id,
        Kind::Serial,
    ];

    pub fn prefix(self) -> &'static str {
        match self {
            Kind::Device => "DEVICE",
            Kind::Host => "HOST",
            Kind::Ip => "IP",
            Kind::Mac => "MAC",
            Kind::User => "USER",
            Kind::Path => "PATH",
            Kind::Url => "URL",
            Kind::Account => "ACCOUNT",
            Kind::Id => "ID",
            Kind::Serial => "SERIAL",
        }
    }
}

/// One thing the caller knows is private: a device (its name and its id),
/// a hostname, a user. All `names` of one entry share one placeholder; the
/// first is what [`Pseudonymiser::restore`] writes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub kind: Kind,
    pub names: Vec<String>,
}

impl Known {
    pub fn new(kind: Kind, names: &[&str]) -> Known {
        Known {
            kind,
            names: names.iter().map(|s| (*s).to_string()).collect(),
        }
    }
}

/// Names shorter than this are not matched as known names (too likely to
/// be a piece of an ordinary word).
const MIN_NAME: usize = 2;

struct Pats {
    url: Regex,
    path: Regex,
    account: Regex,
    uuid: Regex,
    mac: Regex,
    ipv4: Regex,
    ipv6: Regex,
    host: Regex,
    scrub_tok: Regex,
    serial_ctx: Regex,
    user_ctx: Regex,
    ssh_user: Regex,
    token: Regex,
    placeholder: Regex,
    placeholder_in: Regex,
}

static PATS: LazyLock<Pats> = LazyLock::new(|| {
    let prefixes = Kind::ALL.map(Kind::prefix).join("|");
    let re = |s: &str| Regex::new(s).expect("a valid pattern");
    Pats {
        url: re(r#"(?i)\b[a-z][a-z0-9+.-]*://[^\s"'<>)\]]+"#),
        path: re(r#"/(?:home|Users)/[^\s"'<>:;,)\]]+"#),
        account: re(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+"),
        uuid: re(
            r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
        ),
        mac: re(r"\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b"),
        ipv4: re(r"\b(?:\d{1,3}\.){3}\d{1,3}\b"),
        ipv6: re(r"(?i)(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}"),
        host: re(
            r"(?i)\b(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:local|lan|home|internal|localdomain|arpa|com|net|org|io|dev|me|co|app|cloud|tv|xyz|uk|de|us|info|biz)\b",
        ),
        scrub_tok: re(r"<(?:ip4|ip6):[a-z0-9]+>|<mac>|<email>|<user>|<[a-z0-9-]+>"),
        serial_ctx: re(
            r"(?i)\b(serial(?:[ _-]?(?:number|no))?|s/n|sn|wwn|uuid|hwaddr|imei)\b(\s*[:=]\s*|\s+)([A-Za-z0-9._-]{4,})",
        ),
        user_ctx: re(
            r"(?i)\b(user(?:name)?|uid|login|logname)(\s*[:=]\s*|\s+)([A-Za-z_][A-Za-z0-9._-]{1,31})",
        ),
        ssh_user: re(
            r"(?i)\b(accepted|failed)(\s+\S+\s+for\s+(?:invalid\s+user\s+)?)([A-Za-z_][A-Za-z0-9._-]{0,31})",
        ),
        token: re(r"\b[A-Za-z0-9][A-Za-z0-9_-]{7,}\b"),
        placeholder: re(&format!(r"^(?:{prefixes})_[0-9]+$")),
        placeholder_in: re(&format!(r"\b(?:{prefixes})_[0-9]+\b")),
    }
});

/// Words after `user` that are not a person's name.
const NOT_A_USER: &[&str] = &[
    "root",
    "nobody",
    "unknown",
    "daemon",
    "systemd",
    "session",
    "manager",
    "service",
    "services",
    "id",
    "name",
    "instance",
    "slice",
    "data",
    "mode",
    "space",
    "logs",
    "log",
    "account",
    "accounts",
    "database",
    "interface",
    "defined",
    "unit",
    "level",
    "none",
    "null",
];

/// Device-ish names that look like serials but are not.
fn plain_device_name(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    [
        "nvme", "sd", "hd", "vd", "xvd", "mmcblk", "loop", "dm", "md", "sr",
    ]
    .iter()
    .any(|p| {
        l.strip_prefix(p)
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
    })
}

fn counts(t: &str) -> (usize, usize) {
    let l = t.bytes().filter(u8::is_ascii_alphabetic).count();
    let d = t.bytes().filter(u8::is_ascii_digit).count();
    (l, d)
}

/// Does a token look like a serial or id: long, with letters and digits,
/// and not a placeholder, a date or a plain block device?
fn serial_like(t: &str) -> bool {
    if PATS.placeholder.is_match(t) || plain_device_name(t) {
        return false;
    }
    let (l, d) = counts(t);
    if l < 2 || d < 3 {
        return false;
    }
    // `usb-0000`: a word, a dash and digits
    let mut parts = t.split('-');
    if let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next())
        && a.bytes().all(|c| c.is_ascii_alphabetic())
        && b.bytes().all(|c| c.is_ascii_digit())
    {
        return false;
    }
    true
}

fn valid_ipv4(s: &str) -> bool {
    s.split('.')
        .all(|p| p.parse::<u16>().is_ok_and(|n| n <= 255))
}

fn valid_ipv6(s: &str) -> bool {
    let colons = s.matches(':').count();
    (s.contains("::") || colons == 7)
        && s.split(':').all(|g| g.len() <= 4)
        && s.bytes().any(|b| b.is_ascii_hexdigit())
}

fn alnum_at(text: &str, i: usize, before: bool) -> bool {
    let c = if before {
        text[..i].chars().next_back()
    } else {
        text[i..].chars().next()
    };
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// Replace every match of `re` for which `pick` gives a kind and a
/// canonical original.
fn replace_with(
    re: &Regex,
    text: &str,
    mut f: impl FnMut(&str, &str, usize, usize) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for m in re.find_iter(text) {
        if let Some(r) = f(text, m.as_str(), m.start(), m.end()) {
            out.push_str(&text[last..m.start()]);
            out.push_str(&r);
            last = m.end();
        }
    }
    out.push_str(&text[last..]);
    out
}

/// The map from originals to placeholders for one request.
#[derive(Default)]
pub struct Pseudonymiser {
    /// The kora-core scrubber, kept so its `<ip4:1>` numbering is one
    /// sequence over the whole request.
    scrubber: kora_core::Scrubber,
    /// `(kind, canonical original)` to the placeholder.
    forward: BTreeMap<(Kind, String), String>,
    /// Placeholder to the text written back.
    back: BTreeMap<String, String>,
    next: BTreeMap<Kind, u32>,
    /// Every known name, lower case, longest first, with its placeholder.
    names: Vec<(String, String)>,
}

/// A name as people and logs write it: `media box`, `media-box`, `media_box`,
/// `media.box` and `mediabox` are all the same device. Lower case.
fn name_variants(name: &str) -> Vec<String> {
    let l = name.to_ascii_lowercase();
    let words: Vec<&str> = l
        .split([' ', '-', '_', '.'])
        .filter(|w| !w.is_empty())
        .collect();
    let mut v = vec![l.clone()];
    if words.len() > 1 {
        for sep in ["", " ", "-", "_", "."] {
            v.push(words.join(sep));
        }
    }
    v.retain(|n| n.len() >= MIN_NAME);
    v.sort();
    v.dedup();
    v
}

/// May a known name at `at..end` be taken as the name? A name of three
/// characters or more counts wherever it stands, glued to anything
/// (`zelda_backup`, `bench2`, `DV-97_x`): leaking a real name is worse than
/// masking part of a longer word. A two-character name needs a non-letter
/// on each side, so it does not hide inside ordinary words.
fn name_hit(text: &str, at: usize, end: usize) -> bool {
    if end - at >= 3 {
        return true;
    }
    let letter = |c: Option<char>| c.is_some_and(|c| c.is_alphabetic());
    !letter(text[..at].chars().next_back()) && !letter(text[end..].chars().next())
}

/// Debug shows how many placeholders there are, never what they stand for.
impl std::fmt::Debug for Pseudonymiser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pseudonymiser({} placeholders)", self.back.len())
    }
}

impl Pseudonymiser {
    pub fn new(known: &[Known]) -> Pseudonymiser {
        let mut p = Pseudonymiser::default();
        for k in known {
            let names: Vec<&String> = k
                .names
                .iter()
                .filter(|n| n.trim().len() >= MIN_NAME)
                .collect();
            let Some(first) = names.first() else { continue };
            let ph = p.placeholder(k.kind, &first.to_ascii_lowercase(), Some(first.as_str()));
            for n in &names {
                for l in name_variants(n.trim()) {
                    p.forward.insert((k.kind, l.clone()), ph.clone());
                    p.names.push((l, ph.clone()));
                }
            }
        }
        p.names
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        p.names.dedup_by(|a, b| a.0 == b.0);
        p
    }

    fn placeholder(&mut self, kind: Kind, canon: &str, show: Option<&str>) -> String {
        if let Some(ph) = self.forward.get(&(kind, canon.to_string())) {
            return ph.clone();
        }
        let n = self.next.entry(kind).or_insert(0);
        *n += 1;
        let ph = format!("{}_{}", kind.prefix(), n);
        self.forward.insert((kind, canon.to_string()), ph.clone());
        self.back
            .insert(ph.clone(), show.unwrap_or(canon).to_string());
        ph
    }

    /// Is this a placeholder this map handed out?
    pub fn knows(&self, placeholder: &str) -> bool {
        self.back.contains_key(placeholder)
    }

    /// How many placeholders were handed out.
    pub fn len(&self) -> usize {
        self.back.len()
    }

    pub fn is_empty(&self) -> bool {
        self.back.is_empty()
    }

    fn make(&mut self, kind: Kind, original: &str) -> String {
        let canon = match kind {
            Kind::Path | Kind::Url | Kind::Serial | Kind::Id => original.to_string(),
            _ => original.to_ascii_lowercase(),
        };
        self.placeholder(kind, &canon, Some(original))
    }

    /// Pseudonymise one block of text. The kora-core scrubber runs first
    /// (text from a device was scrubbed there too; this is the second
    /// look), then its stand-ins (`<ip4:1>`, `<email>`) become placeholders
    /// of ours and the rest of the rules run.
    pub fn apply(&mut self, input: &str) -> String {
        let mut out = Vec::new();
        for line in input.split('\n') {
            let scrubbed = self.scrubber.clean(line);
            out.push(self.apply_line(&scrubbed));
        }
        out.join("\n")
    }

    /// The scrubber's `<ip4:1>`, `<mac>`, `<email>`, `<user>` become our
    /// placeholders; any other `<kind>` stand-in becomes `REDACTED`.
    fn scrubber_tokens(&mut self, s: &str) -> String {
        replace_with(&PATS.scrub_tok, s, |_, m, _, _| {
            let kind = if m.starts_with("<ip") {
                Kind::Ip
            } else if m == "<mac>" {
                Kind::Mac
            } else if m == "<email>" {
                Kind::Account
            } else if m == "<user>" {
                Kind::User
            } else {
                return Some("REDACTED".to_string());
            };
            Some(self.make_exact(kind, m))
        })
    }

    fn make_exact(&mut self, kind: Kind, original: &str) -> String {
        self.placeholder(kind, original, Some(original))
    }

    fn apply_line(&mut self, line: &str) -> String {
        let line = self.scrubber_tokens(line);
        let mut s = self.known_names(&line);
        let p = &*PATS;
        // longest and most specific shapes first
        s = replace_with(&p.url, &s, |_, m, _, _| Some(self.make(Kind::Url, m)));
        s = replace_with(&p.path, &s, |_, m, _, _| Some(self.make(Kind::Path, m)));
        s = replace_with(&p.account, &s, |t, m, st, en| {
            if alnum_at(t, st, true) || alnum_at(t, en, false) || PATS.placeholder.is_match(m) {
                return None;
            }
            Some(self.make(Kind::Account, m))
        });
        s = replace_with(&p.uuid, &s, |_, m, _, _| Some(self.make(Kind::Id, m)));
        s = replace_with(&p.mac, &s, |_, m, _, _| Some(self.make(Kind::Mac, m)));
        s = replace_with(&p.ipv4, &s, |_, m, _, _| {
            valid_ipv4(m).then(|| self.make(Kind::Ip, m))
        });
        s = replace_with(&p.ipv6, &s, |t, m, st, en| {
            (valid_ipv6(m) && !alnum_at(t, st, true) && !alnum_at(t, en, false))
                .then(|| self.make(Kind::Ip, m))
        });
        s = replace_with(&p.host, &s, |_, m, _, _| Some(self.make(Kind::Host, m)));
        s = self.context_values(&s);
        replace_with(&p.token, &s, |_, m, _, _| {
            serial_like(m).then(|| self.make(Kind::Serial, m))
        })
    }

    /// `serial: X`, `user X`, `Accepted publickey for X`.
    fn context_values(&mut self, s: &str) -> String {
        let p = &*PATS;
        let mut out = s.to_string();
        let mut fix = |re: &Regex, kind: Kind, vi: usize, stop: bool, this: &mut Self| {
            let t = out.clone();
            let mut res = String::with_capacity(t.len());
            let mut last = 0;
            for c in re.captures_iter(&t) {
                let Some(v) = c.get(vi) else { continue };
                let val = v.as_str();
                let low = val.to_ascii_lowercase();
                if PATS.placeholder.is_match(val)
                    || (stop && NOT_A_USER.contains(&low.as_str()))
                    || (!stop && val.len() < 4)
                {
                    continue;
                }
                res.push_str(&t[last..v.start()]);
                res.push_str(&this.make(kind, val));
                last = v.end();
            }
            res.push_str(&t[last..]);
            out = res;
        };
        fix(&p.serial_ctx, Kind::Serial, 3, false, self);
        fix(&p.user_ctx, Kind::User, 3, true, self);
        fix(&p.ssh_user, Kind::User, 3, true, self);
        out
    }

    /// The known names, wherever they stand as whole words, in any case.
    fn known_names(&mut self, s: &str) -> String {
        if self.names.is_empty() {
            return s.to_string();
        }
        let lower = s.to_ascii_lowercase();
        let mut out = String::with_capacity(s.len());
        let mut i = 0;
        'scan: while i < s.len() {
            if s.is_char_boundary(i) {
                for (name, ph) in &self.names {
                    if lower[i..].starts_with(name.as_str()) {
                        let end = i + name.len();
                        if s.is_char_boundary(end) && name_hit(s, i, end) {
                            out.push_str(ph);
                            i = end;
                            continue 'scan;
                        }
                    }
                }
            }
            let ch = s[i..].chars().next().expect("inside the string");
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    /// Why this text must not be sent, if it still shows something private:
    /// an IP, a MAC, a URL, an account, a home path, a hostname, a UUID, a
    /// serial-looking token, or a known name. `None` when it is clean.
    pub fn leak(&self, text: &str) -> Option<&'static str> {
        let p = &*PATS;
        if p.url.is_match(text) {
            return Some("a URL");
        }
        if p.path.is_match(text) {
            return Some("a home path");
        }
        if p.account.is_match(text) {
            return Some("an account");
        }
        if p.uuid.is_match(text) {
            return Some("a UUID");
        }
        if p.mac.is_match(text) {
            return Some("a MAC address");
        }
        if p.ipv4.find_iter(text).any(|m| valid_ipv4(m.as_str())) {
            return Some("an IP address");
        }
        if p.ipv6
            .find_iter(text)
            .any(|m| valid_ipv6(m.as_str()) && !alnum_at(text, m.start(), true))
        {
            return Some("an IPv6 address");
        }
        if p.host.is_match(text) {
            return Some("a hostname");
        }
        if p.token.find_iter(text).any(|m| serial_like(m.as_str())) {
            return Some("a serial-like token");
        }
        // our own placeholders are not names, even if a name is a piece of one
        let bare = p.placeholder_in.replace_all(text, " ");
        let text = bare.as_ref();
        let lower = text.to_ascii_lowercase();
        for (name, _) in &self.names {
            let mut from = 0;
            while let Some(i) = lower[from..].find(name.as_str()) {
                let at = from + i;
                let end = at + name.len();
                if name_hit(text, at, end) {
                    return Some("a known name");
                }
                from = at + 1;
                while !lower.is_char_boundary(from) {
                    from += 1;
                }
            }
        }
        None
    }

    /// Put the originals back into text the model returned. The count is
    /// of placeholders that this map never handed out (left as they are).
    pub fn restore(&self, text: &str) -> (String, usize) {
        let mut unknown = 0;
        let mut cur = text.to_string();
        // an original (a URL, a path) may itself hold a placeholder
        for round in 0..3 {
            let mut unk = 0;
            let next = replace_with(&PATS.placeholder_in, &cur, |_, m, _, _| {
                match self.back.get(m) {
                    Some(orig) => Some(orig.clone()),
                    None => {
                        unk += 1;
                        None
                    }
                }
            });
            if round == 0 {
                unknown = unk;
            }
            if next == cur {
                break;
            }
            cur = next;
        }
        (cur, unknown)
    }

    /// Every placeholder in `text`, in order.
    pub fn placeholders_in(text: &str) -> Vec<String> {
        PATS.placeholder_in
            .find_iter(text)
            .map(|m| m.as_str().to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic data only: documentation addresses (RFC 5737, 3849),
    // made-up names, a made-up serial and MAC.
    fn known() -> Vec<Known> {
        vec![
            Known::new(Kind::Device, &["Quartz Den", "DV-97"]),
            Known::new(Kind::Device, &["greenhouse-pi", "DV-98"]),
            Known::new(Kind::User, &["zelda"]),
        ]
    }

    const SAMPLE: &str = "greenhouse-pi kernel: usb 1-1: WD drive serial: WX71A9B2C3D4 on 192.0.2.44 \
        mac 02:00:5e:10:00:01 via fe80::5eff:fe10:1 and 2001:db8::7; user zelda opened /home/zelda/media/x.log \
        and /Users/Zelda/Library; contact ops@quartz.example.com ; host nas-9.lan ; \
        Accepted publickey for mallory from 198.51.100.7; \
        uuid 123e4567-e89b-12d3-a456-426614174000 at https://files.example.org/a?b=1 for QUARTZ DEN (DV-97)";

    #[test]
    fn nothing_private_is_left() {
        let mut p = Pseudonymiser::new(&known());
        let out = p.apply(SAMPLE);
        for bad in [
            "greenhouse",
            "Quartz",
            "quartz",
            "DV-97",
            "DV-98",
            "192.0.2.44",
            "02:00:5e:10:00:01",
            "fe80",
            "2001:db8",
            "zelda",
            "Zelda",
            "/home",
            "/Users",
            "example.com",
            "example.org",
            "nas-9",
            "mallory",
            "198.51.100.7",
            "WX71A9B2C3D4",
            "123e4567",
        ] {
            assert!(!out.contains(bad), "{bad} still in: {out}");
        }
        assert_eq!(p.leak(&out), None, "{out}");
        // what is useful stays
        assert!(out.contains("kernel: usb 1-1"), "{out}");
        assert!(
            out.contains("DEVICE_1") && out.contains("DEVICE_2"),
            "{out}"
        );
        assert!(out.contains("IP_"), "{out}");
    }

    #[test]
    fn placeholders_are_stable_and_restore_only_what_was_handed_out() {
        let mut p = Pseudonymiser::new(&known());
        let a = p.apply("quartz den saw 192.0.2.9 then 192.0.2.9 and 192.0.2.10");
        assert_eq!(a, "DEVICE_1 saw IP_1 then IP_1 and IP_2");
        // the device scrubbed the address already: what comes back is its stand-in
        let (back, unknown) = p.restore("Check DEVICE_1 and IP_2, not DEVICE_9.");
        assert_eq!(back, "Check Quartz Den and <ip4:2>, not DEVICE_9.");
        assert_eq!(unknown, 1);
        // DEVICE_1 is not replaced inside DEVICE_10
        let (b, _) = p.restore("DEVICE_10");
        assert_eq!(b, "DEVICE_10");
    }

    #[test]
    fn the_pattern_rules_stand_alone() {
        // the scrubber is skipped here, so each rule is seen on its own
        let mut p = Pseudonymiser::new(&[]);
        let out = p.apply_line(
            "ip 192.0.2.44:22 mac 02:00:5e:10:00:01 v6 2001:db8::7 ops@quartz.example.com \
             nas-9.lan /home/zelda/x https://files.example.org/a serial: WX71A9B2C3D4 \
             Failed password for invalid user mallory",
        );
        for bad in [
            "192.0.2.44",
            "02:00:5e",
            "2001:db8",
            "ops@",
            "nas-9",
            "zelda",
            "example.org",
            "WX71A9B2C3D4",
            "mallory",
        ] {
            assert!(!out.contains(bad), "{bad} in {out}");
        }
        assert!(out.contains("IP_1:22"), "{out}");
        assert_eq!(p.leak(&out), None, "{out}");
    }

    #[test]
    fn leak_check_catches_what_was_not_replaced() {
        let p = Pseudonymiser::new(&known());
        assert!(p.leak("hello 203.0.113.5").is_some());
        assert!(p.leak("the greenhouse-pi is down").is_some());
        assert!(
            p.leak("12:30:45 disk sda1 ata1.00 usb-0000 2026-12-17T18")
                .is_none()
        );
        assert!(p.leak("DEVICE_1 lost IP_2 at SERIAL_3").is_none());
    }

    #[test]
    fn names_glued_to_underscores_and_digits_are_masked_and_caught() {
        let mut p = Pseudonymiser::new(&[
            Known::new(Kind::Device, &["media box", "DV-97"]),
            Known::new(Kind::Device, &["bench", "DV-4"]),
            Known::new(Kind::User, &["zelda"]),
        ]);
        let out = p.apply(
            "zelda_backup bench_ssd media_box_2 DV-97_x mediabox Media-Box bench2 /mnt/zelda1",
        );
        for bad in ["zelda", "bench", "media", "DV-97", "Box"] {
            assert!(!out.contains(bad), "{bad} in {out}");
        }
        assert_eq!(p.leak(&out), None, "{out}");
        // what the leak check sees even if a rule missed it
        for raw in [
            "zelda_backup",
            "bench_ssd",
            "media_box_2",
            "DV-97_x",
            "xbench9",
            "the Media-Box",
        ] {
            assert_eq!(p.leak(raw), Some("a known name"), "{raw}");
        }
        // placeholders are never taken for a name
        let q = Pseudonymiser::new(&[Known::new(Kind::User, &["vice"])]);
        assert_eq!(q.leak("DEVICE_1 and USER_2"), None);
    }

    #[test]
    fn a_two_letter_name_does_not_hide_inside_words() {
        let mut p = Pseudonymiser::new(&[Known::new(Kind::Device, &["pi"])]);
        assert_eq!(p.apply("pipeline pi_2 api"), "pipeline DEVICE_1_2 api");
    }

    #[test]
    fn times_dates_versions_and_units_survive() {
        let mut p = Pseudonymiser::new(&[]);
        let s = "2026-12-17T18:26:01 jellyfin.service failed, kernel 6.1.0, nvme0n1p1 ext4 sda1 12:30:45";
        assert_eq!(p.apply(s), s);
    }

    #[test]
    fn the_scrubber_runs_first() {
        let mut p = Pseudonymiser::new(&[]);
        let out = p.apply("login with password=SynthSecretValue123 ok");
        assert!(!out.contains("SynthSecretValue123"), "{out}");
    }
}
