//! SSH key limits for the doors (FT-191): `from=` on every managed key, an
//! end date on worker keys, and the generator that prints a whole line.
//!
//! The limits come from the generated flynnosd.toml: `[ssh] allowed_from`
//! (where a key may be used from) and `[sextant.ssh_expires]` (the day a
//! worker key stops working). OpenSSH enforces both itself, through the
//! `from=` and `expiry-time=` options of an `authorized_keys` line (sshd(8),
//! AUTHORIZED_KEYS FILE FORMAT); the doctor only reports lines that lack
//! them, and `flynnos bridge keyline` prints a line that has them.
//!
//! Honest limit: this is hygiene and attribution, not containment. It makes
//! a stolen key useless away from the home networks and a forgotten worker
//! key lapse by itself; it does not stop anyone who can already edit
//! `authorized_keys` as root. The generator never edits that file.

use crate::bridge::{self, Finding, Level};
use flynnosd::sshpolicy as sp;

/// Days before an end date at which the doctor starts warning.
pub const NEAR_DAYS: i64 = 14;
/// The forced command's program and ledger file when none are given.
pub const DEFAULT_EXE: &str = "/usr/local/bin/flynnos-mcp";
pub const DEFAULT_DATA: &str = "/var/lib/flynnos/disc.seg";

/// What the doctor and the generator read from the service config.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// `[ssh] allowed_from`.
    pub allowed_from: Vec<String>,
    /// `[sextant.ssh_keys]`: agent to fingerprint.
    pub keys: Vec<(String, String)>,
    /// `[sextant.ssh_expires]`: agent to `YYYY-MM-DD`.
    pub expires: Vec<(String, String)>,
}

impl Policy {
    pub fn from_config(c: &flynnosd::config::Config) -> Policy {
        Policy {
            allowed_from: c.ssh.allowed_from.clone(),
            keys: c.sextant.keys.clone(),
            expires: c.sextant.key_expires.clone(),
        }
    }

    fn agent_of(&self, fp: &str) -> Option<&str> {
        self.keys
            .iter()
            .find(|(_, f)| f == fp)
            .map(|(a, _)| a.as_str())
    }

    fn expiry_of(&self, agent: &str) -> Option<&str> {
        self.expires
            .iter()
            .find(|(a, _)| a == agent)
            .map(|(_, d)| d.as_str())
    }
}

/// Now, as 14-digit `YYYYMMDDHHMMSS` in the system time zone (what sshd
/// compares a plain `expiry-time` with) and in UTC (for a `Z` one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clock {
    pub local: String,
    pub utc: String,
}

impl Clock {
    /// The system clock. The local time comes from `/bin/date` (this crate has
    /// no unsafe code to ask libc); if that fails, local is taken as UTC.
    pub fn system() -> Clock {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let utc = sp::stamp_of_unix(secs);
        let local = std::process::Command::new("/bin/date")
            .arg("+%Y%m%d%H%M%S")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|t| t.trim().to_string())
            .filter(|t| t.len() == 14 && t.bytes().all(|c| c.is_ascii_digit()))
            .unwrap_or_else(|| utc.clone());
        Clock { local, utc }
    }
}

/// Text from a file as it is echoed in a finding: control characters are
/// written as escapes and long text is cut, so a crafted line cannot move
/// the cursor or fake another line of output.
fn show(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().take(80) {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    if s.chars().count() > 80 {
        out.push_str("...");
    }
    out
}

fn warn(check: &'static str, detail: String) -> Finding {
    Finding {
        level: Level::Warn,
        surface: "authorized_keys".into(),
        check,
        detail,
    }
}

fn opt<'a>(opts: &'a [(String, String)], name: &str) -> Option<&'a str> {
    opts.iter()
        .rev()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Warnings for the FlynnOS-managed lines of an `authorized_keys` text: a
/// line is managed when its forced command runs `flynnos-mcp` or its key is
/// listed in `[sextant.ssh_keys]`. Warns on a line with no `from=`, on a
/// `from=` pattern outside `allowed_from`, and on a worker key past or near
/// its end date (and one whose line lacks the `expiry-time` the config
/// asks for). Never prints a key: only the line number and the agent name.
pub fn policy_findings(text: &str, p: &Policy, now: &Clock) -> Vec<Finding> {
    let mut f = Vec::new();
    let mut managed = 0;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = n + 1;
        let (opts, rest) = match bridge::key_options(line) {
            Some(o) => (bridge::split_options(o), line[o.len()..].trim_start()),
            None => (Vec::new(), line),
        };
        let fp = rest
            .split_ascii_whitespace()
            .nth(1)
            .and_then(flynnos_mcp::keyid::fingerprint_of_blob);
        let agent = fp.as_deref().and_then(|x| p.agent_of(x));
        let runs_flynnos = opt(&opts, "command").is_some_and(|c| c.contains("flynnos-mcp"));
        if agent.is_none() && !runs_flynnos {
            continue;
        }
        managed += 1;
        let who = agent.map_or_else(String::new, |a| format!(" ({a})"));

        match opt(&opts, "from") {
            None => f.push(warn(
                "from limit",
                format!(
                    "line {at}{who}: no from=: a stolen key would work from anywhere; add from=\"...\" inside [ssh] allowed_from (`flynnos bridge keyline` prints a whole line)"
                ),
            )),
            Some(v) if !p.allowed_from.is_empty() => {
                for pat in sp::from_patterns(v) {
                    if !sp::pattern_within(pat, &p.allowed_from) {
                        f.push(warn(
                            "from limit",
                            format!(
                                "line {at}{who}: from= has `{}`, which is not inside [ssh] allowed_from",
                                show(pat)
                            ),
                        ));
                    }
                }
            }
            Some(_) => {}
        }

        let line_exp = opt(&opts, "expiry-time");
        let cfg_exp = agent.and_then(|a| p.expiry_of(a));
        if let (Some(d), None) = (cfg_exp, line_exp) {
            f.push(warn(
                "expiry",
                format!(
                    "line {at}{who}: [sextant.ssh_expires] ends this key on {d} but the line has no expiry-time=\"{}\"; sshd would keep accepting it",
                    d.replace('-', "")
                ),
            ));
        }
        let mut end: Option<(String, bool)> = None;
        if let Some(v) = line_exp {
            match sp::parse_expiry(v) {
                Some(t) => end = Some(t),
                None => f.push(warn(
                    "expiry",
                    format!(
                        "line {at}{who}: expiry-time=\"{}\" is not YYYYMMDD, YYYYMMDDHHMM or YYYYMMDDHHMMSS (with an optional Z)",
                        show(v)
                    ),
                )),
            }
            if let Some(d) = cfg_exp
                && sp::expiry_value(d).as_deref() != Some(v)
            {
                f.push(warn(
                    "expiry",
                    format!(
                        "line {at}{who}: expiry-time=\"{}\" differs from [sextant.ssh_expires] ({d}, written {})",
                        show(v),
                        d.replace('-', "")
                    ),
                ));
            }
        }
        // the line decides when sshd stops; if it is unreadable, the config's day
        let end = end.or_else(|| {
            cfg_exp
                .and_then(sp::expiry_value)
                .and_then(|v| sp::parse_expiry(&v))
        });
        if let Some((t, utc)) = end {
            let clock = if utc { &now.utc } else { &now.local };
            let left = sp::norm_days(&t)
                .zip(sp::norm_days(clock))
                .map(|(a, b)| a - b);
            if *clock >= t {
                f.push(warn(
                    "expiry",
                    format!(
                        "line {at}{who}: the key is past its end date (sshd already refuses it); remove the line or give it a new date"
                    ),
                ));
            } else if let Some(n) = left.filter(|n| *n <= NEAR_DAYS) {
                f.push(warn(
                    "expiry",
                    format!(
                        "line {at}{who}: the key stops working in {n} day(s); renew or retire it"
                    ),
                ));
            }
        }
    }
    if managed > 0 && p.allowed_from.is_empty() {
        f.push(warn(
            "from limit",
            "[ssh] allowed_from is empty: from= is only checked for being present, not against a list"
                .into(),
        ));
    }
    f
}

/// What `flynnos bridge keyline` is asked for.
#[derive(Clone, Debug, Default)]
pub struct Door {
    /// The agent name, or `flynn` for the `--human` door.
    pub name: String,
    pub read_only: Option<bool>,
    pub allow_tools: Option<String>,
    pub allow_ops: Option<String>,
    /// `--limit OP:name=value:...`, repeatable (FT-1357).
    pub limits: Vec<String>,
    pub exe: Option<String>,
    pub data: Option<String>,
    /// `--from` patterns; empty: use all of `allowed_from`.
    pub from: Vec<String>,
    /// `--expires YYYY-MM-DD`; empty: use `[sextant.ssh_expires]`.
    pub expires: Option<String>,
    /// A worker key: it must end (refused when no date is known).
    pub worker: bool,
}

/// sshd runs `command=` through the user's shell, so only a short allowlist
/// of characters may reach it from a flag: letters, digits and `. _ , / : -`.
fn plain(what: &str, s: &str) -> Result<(), String> {
    if s.is_empty()
        || !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ',' | '/' | ':' | '-'))
    {
        return Err(format!(
            "{what} may hold only letters, digits and . _ , / : - (it ends up in a shell command)"
        ));
    }
    Ok(())
}

/// [`plain`] that also allows `+` (the joiner of a limit's field list).
fn plain_limit(what: &str, s: &str) -> Result<(), String> {
    if s.is_empty()
        || !s.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ',' | '/' | ':' | '-' | '+' | '=')
        })
    {
        return Err(format!(
            "{what} may hold only letters, digits and . _ , / : - + = (it ends up in a shell command)"
        ));
    }
    Ok(())
}

/// The recommended `authorized_keys` line for one door and one public key,
/// and notes for the admin (the fingerprint to pin). The line is for adding
/// by hand: nothing here touches any file.
pub fn keyline(d: &Door, pubkey: &str, p: &Policy) -> Result<(String, Vec<String>), String> {
    let human = d.name == flynnos_mcp::cli::HUMAN_NAME;
    if !human && !flynnos_mcp::cli::ok_local_agent(&d.name) {
        return Err(format!(
            "`{}` is not a door name (an agent name: letters, digits, . _ -; or `flynn` for the human door)",
            d.name
        ));
    }
    if pubkey.contains("PRIVATE KEY") {
        return Err("that is a private key; give the .pub file".into());
    }
    let mut body = pubkey
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let first = body.next().ok_or("the key file is empty")?;
    if body.next().is_some() {
        return Err("the key file has more than one key line; give a file with exactly one".into());
    }
    let mut parts = first.split_ascii_whitespace();
    let ktype = parts.next().unwrap_or("");
    let blob = parts.next().unwrap_or("");
    let typed =
        ktype.starts_with("ssh-") || ktype.starts_with("ecdsa-") || ktype.starts_with("sk-");
    let fp = typed
        .then(|| flynnos_mcp::keyid::fingerprint_of_blob(blob))
        .flatten()
        .ok_or("that is not a public key file (expected `ssh-ed25519 AAAA...`)")?;
    if flynnos_mcp::keyid::blob_key_type(blob).as_deref() != Some(ktype) {
        return Err("the key type on the line does not match the key inside it".into());
    }

    let from: Vec<String> = if d.from.is_empty() {
        p.allowed_from.clone()
    } else {
        d.from.clone()
    };
    if from.is_empty() {
        return Err(
            "no from= to pin the key to: set [ssh] allowed_from with `flynnos apply`, or give --from".into(),
        );
    }
    for pat in &from {
        if !sp::valid_allowed_from(pat) {
            return Err(format!(
                "`{pat}` is not an address, CIDR block or host-name pattern"
            ));
        }
        if !p.allowed_from.is_empty() && !sp::pattern_within(pat, &p.allowed_from) {
            return Err(format!("--from `{pat}` is not inside [ssh] allowed_from"));
        }
    }

    let expires = d
        .expires
        .as_deref()
        .or_else(|| p.expiry_of(&d.name))
        .map(str::to_string);
    let expiry = match &expires {
        Some(e) => {
            Some(sp::expiry_value(e).ok_or_else(|| format!("`{e}` is not a YYYY-MM-DD date"))?)
        }
        None => None,
    };
    if d.worker && expiry.is_none() {
        return Err(
            "a worker key needs an end date: give --expires YYYY-MM-DD or set [sextant.ssh_expires]".into(),
        );
    }

    let exe = d.exe.as_deref().unwrap_or(DEFAULT_EXE);
    let data = d.data.as_deref().unwrap_or(DEFAULT_DATA);
    plain("--exe", exe)?;
    plain("--data", data)?;
    let mut cmd = format!("{exe} --data {data}");
    if human {
        cmd.push_str(" --human flynn");
    } else {
        cmd.push_str(&format!(" --agent {}", d.name));
    }
    if let Some(r) = d.read_only {
        cmd.push_str(&format!(" --read-only {r}"));
    }
    if let Some(t) = &d.allow_tools {
        plain("--allow-tools", t)?;
        cmd.push_str(&format!(" --allow-tools {t}"));
    }
    if let Some(o) = &d.allow_ops {
        if d.allow_tools.is_none() {
            return Err("--allow-ops needs --allow-tools".into());
        }
        plain("--allow-ops", o)?;
        cmd.push_str(&format!(" --allow-ops {o}"));
    }
    // limits (FT-1357): the door's own parser says whether they make sense
    // for the tools and ops listed
    if !d.limits.is_empty() {
        let (Some(t), Some(o)) = (&d.allow_tools, &d.allow_ops) else {
            return Err("--limit needs --allow-tools and --allow-ops".into());
        };
        flynnos_mcp::hub::allow::AllowSpec::parse(t, Some(o))?.with_limits(&d.limits)?;
        for l in &d.limits {
            plain_limit("--limit", l)?;
            cmd.push_str(&format!(" --limit {l}"));
        }
    }

    let mut line = format!("restrict,from=\"{}\"", from.join(","));
    if let Some(e) = &expiry {
        line.push_str(&format!(",expiry-time=\"{e}\""));
    }
    line.push_str(&format!(
        ",command=\"{cmd}\" {ktype} {blob} flynnos-{}",
        d.name
    ));

    let mut notes = vec![format!(
        "fingerprint {fp}: list it as {} = \"{fp}\" in [sextant.ssh_keys] with `flynnos apply`",
        d.name
    )];
    if let Some((_, listed)) = p.keys.iter().find(|(a, _)| *a == d.name)
        && *listed != fp
    {
        notes.push(format!(
            "[sextant.ssh_keys] lists a different key for {} ({listed}); this line would not match it",
            d.name
        ));
    }
    if d.worker || expires.is_some() {
        notes.push(
            "expiry-time makes sshd refuse the key from the start of that day (system time zone); list the same day under [sextant.ssh_expires]".into(),
        );
    }
    notes.push("add the line to the service user's ~/.ssh/authorized_keys by hand; this command never edits that file".into());
    Ok((line, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    // synthetic ed25519 blobs: 11 + "ssh-ed25519" + 32 bytes of one value
    fn blob(n: u8) -> String {
        let mut b = Vec::new();
        b.extend_from_slice(&11u32.to_be_bytes());
        b.extend_from_slice(b"ssh-ed25519");
        b.extend_from_slice(&32u32.to_be_bytes());
        b.extend_from_slice(&[n; 32]);
        flynnos_sextant::b64::encode(&b)
    }

    fn fp(n: u8) -> String {
        flynnos_mcp::keyid::fingerprint_of_blob(&blob(n)).unwrap()
    }

    fn pubkey(n: u8) -> String {
        format!("ssh-ed25519 {} someone@host\n", blob(n))
    }

    fn policy() -> Policy {
        Policy {
            allowed_from: ["192.0.2.0/24", "203.0.113.0/24"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            keys: vec![("desk-a".into(), fp(1)), ("runner".into(), fp(2))],
            expires: vec![("runner".into(), "2027-01-31".into())],
        }
    }

    // a clock whose local and UTC readings are the same 14 digits
    fn at(t: &str) -> Clock {
        Clock {
            local: t.into(),
            utc: t.into(),
        }
    }

    // 2027-01-01
    fn today() -> Clock {
        at("20270101000000")
    }

    fn details(f: &[Finding]) -> Vec<String> {
        f.iter().map(|x| x.detail.clone()).collect()
    }

    #[test]
    fn a_missing_or_stray_from_is_a_warning() {
        let text = format!(
            "# comment\n\
             restrict,from=\"192.0.2.0/25,203.0.113.1\",command=\"/usr/local/bin/flynnos-mcp --agent a\" ssh-ed25519 {b1} fine\n\
             restrict,command=\"/usr/local/bin/flynnos-mcp --agent b\" ssh-ed25519 {b9} no from\n\
             restrict,from=\"198.51.100.0/24,!192.0.2.9\",command=\"/usr/local/bin/flynnos-mcp --agent c\" ssh-ed25519 {b9} outside\n\
             ssh-ed25519 {b1} bare listed key\n\
             restrict,command=\"/bin/true\" ssh-ed25519 {b9} not ours\n",
            b1 = blob(1),
            b9 = blob(9)
        );
        let f = policy_findings(&text, &policy(), &today());
        let d = details(&f);
        assert_eq!(d.len(), 3, "{d:?}");
        assert!(
            d[0].starts_with("line 3") && d[0].contains("no from="),
            "{d:?}"
        );
        assert!(
            d[1].starts_with("line 4") && d[1].contains("198.51.100.0/24"),
            "{d:?}"
        );
        assert!(!d[1].contains("192.0.2.9"));
        assert!(
            d[2].starts_with("line 5 (desk-a)") && d[2].contains("no from="),
            "{d:?}"
        );
        assert!(f.iter().all(|x| x.level == Level::Warn));
        // no key text ever appears
        assert!(
            d.iter()
                .all(|x| !x.contains(&blob(1)) && !x.contains(&blob(9)))
        );
    }

    #[test]
    fn an_empty_allowed_from_is_said_once() {
        let text = format!(
            "restrict,from=\"192.0.2.1\",command=\"/usr/local/bin/flynnos-mcp --agent a\" ssh-ed25519 {} x\n",
            blob(9)
        );
        let mut p = policy();
        p.allowed_from.clear();
        let d = details(&policy_findings(&text, &p, &today()));
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].contains("allowed_from is empty"));
        assert!(policy_findings("", &p, &today()).is_empty());
    }

    #[test]
    fn worker_keys_warn_when_past_near_or_unlimited() {
        let line = |exp: &str| {
            format!(
                "restrict,from=\"192.0.2.1\"{exp},command=\"/usr/local/bin/flynnos-mcp --agent runner\" ssh-ed25519 {} w\n",
                blob(2)
            )
        };
        let p = policy();
        // far from the end: quiet
        let ok = line(",expiry-time=\"20270131\"");
        assert!(policy_findings(&ok, &p, &today()).is_empty());
        // within 14 days
        let near = details(&policy_findings(&ok, &p, &at("20270120000000")));
        assert_eq!(near.len(), 1);
        assert!(
            near[0].contains("11 day(s)") && near[0].contains("(runner)"),
            "{near:?}"
        );
        // the day itself and after: sshd already refuses
        let past = details(&policy_findings(&ok, &p, &at("20270131000000")));
        assert!(past[0].contains("past its end date"), "{past:?}");
        // the config wants an end date the line lacks
        let missing = details(&policy_findings(&line(""), &p, &today()));
        assert_eq!(missing.len(), 1);
        assert!(
            missing[0].contains("expiry-time=\"20270131\""),
            "{missing:?}"
        );
        // the line disagrees with the config
        let other = details(&policy_findings(
            &line(",expiry-time=\"20270228\""),
            &p,
            &today(),
        ));
        assert_eq!(other.len(), 1);
        assert!(other[0].contains("differs"), "{other:?}");
        // whole values are compared: a timed line is not the config's day
        let timed = line(",expiry-time=\"202701311200Z\"");
        let d = details(&policy_findings(&timed, &p, &today()));
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].contains("differs"), "{d:?}");
        // with no day in the config a timed line is judged by its own clock:
        // a Z time by UTC, a plain one by local time
        let mut free = p.clone();
        free.expires.clear();
        assert!(policy_findings(&timed, &free, &today()).is_empty());
        let clock = Clock {
            local: "20270131110000".into(),
            utc: "20270131130000".into(),
        };
        let d = details(&policy_findings(&timed, &free, &clock));
        assert!(d[0].contains("past its end date"), "{d:?}");
        let plain_t = line(",expiry-time=\"202701311200\"");
        let d = details(&policy_findings(&plain_t, &free, &clock));
        assert!(d.len() == 1 && d[0].contains("0 day(s)"), "{d:?}");
        // junk is reported, with control characters escaped
        for junk in ["soon", "2027-01-31", "20270230", "+2027013", "20270131 "] {
            let d = details(&policy_findings(
                &line(&format!(",expiry-time=\"{junk}\"")),
                &free,
                &today(),
            ));
            assert!(
                d.iter().any(|x| x.contains("is not YYYYMMDD")),
                "{junk}: {d:?}"
            );
        }
        let d = details(&policy_findings(
            &line(",expiry-time=\"2027\u{1b}[2J\""),
            &free,
            &today(),
        ));
        assert!(d.iter().all(|x| !x.contains('\u{1b}')), "{d:?}");
        assert!(d.iter().any(|x| x.contains("\\u{1b}")), "{d:?}");
    }

    #[test]
    fn echoed_from_text_has_no_control_characters() {
        let text = format!(
            "restrict,from=\"198.51.100.1\u{1b}[31m\u{7}\",command=\"/usr/local/bin/flynnos-mcp --agent a\" ssh-ed25519 {} x\n",
            blob(9)
        );
        let d = details(&policy_findings(&text, &policy(), &today()));
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].chars().all(|c| !c.is_control()), "{d:?}");
        assert!(d[0].contains("u{1b}"), "{d:?}");
        // and long text is cut
        let long = "x".repeat(500);
        let text = format!(
            "restrict,from=\"{long}\",command=\"/usr/local/bin/flynnos-mcp --agent a\" ssh-ed25519 {} x\n",
            blob(9)
        );
        let d = details(&policy_findings(&text, &policy(), &today()));
        assert!(d[0].len() < 300, "{}", d[0].len());
    }

    #[test]
    fn wildcards_are_checked_pattern_against_pattern() {
        let mut p = policy();
        p.allowed_from = vec!["desk*.x".into()];
        let text = |from: &str| {
            format!(
                "restrict,from=\"{from}\",command=\"/usr/local/bin/flynnos-mcp --agent a\" ssh-ed25519 {} x\n",
                blob(9)
            )
        };
        assert!(policy_findings(&text("desk?.x"), &p, &today()).is_empty());
        assert!(policy_findings(&text("desk*.x"), &p, &today()).is_empty());
        p.allowed_from = vec!["desk?.x".into()];
        assert!(policy_findings(&text("desk?.x"), &p, &today()).is_empty());
        assert_eq!(policy_findings(&text("desk*.x"), &p, &today()).len(), 1);
    }

    #[test]
    fn the_keyline_carries_the_limits_of_a_door_and_checks_them() {
        let p = policy();
        let ok = Door {
            name: "periscope".into(),
            read_only: Some(false),
            allow_tools: Some("brief,find,get,comment,plan,apply".into()),
            allow_ops: Some("link,update,create,reopen".into()),
            limits: vec![
                "create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent"
                    .into(),
                "reopen:tag=periscope:by=periscope".into(),
                "update:fields=status+waiting_on+prs".into(),
            ],
            ..Door::default()
        };
        let (line, _) = keyline(&ok, &pubkey(1), &p).unwrap();
        assert!(
            line.contains(" --allow-ops link,update,create,reopen --limit create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent --limit reopen:tag=periscope:by=periscope --limit update:fields=status+waiting_on+prs\""),
            "{line}"
        );
        assert!(policy_findings(&line, &p, &today()).is_empty());
        for bad in [
            Door {
                allow_ops: Some("link,update".into()),
                ..ok.clone()
            },
            Door {
                allow_tools: None,
                allow_ops: None,
                ..ok.clone()
            },
            Door {
                limits: vec!["create:kind=bug".into()],
                ..ok.clone()
            },
            Door {
                limits: vec!["reopen:tag=a;b".into()],
                ..ok.clone()
            },
        ] {
            assert!(keyline(&bad, &pubkey(1), &p).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_keyline_is_a_whole_recommended_line() {
        let p = policy();
        let d = Door {
            name: "desk-a".into(),
            ..Door::default()
        };
        let (line, notes) = keyline(&d, &pubkey(1), &p).unwrap();
        assert!(
            line.contains("from=\"192.0.2.0/24,203.0.113.0/24\""),
            "{line}"
        );
        assert_eq!(
            line,
            format!(
                "restrict,from=\"192.0.2.0/24,203.0.113.0/24\",command=\"/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent desk-a\" ssh-ed25519 {} flynnos-desk-a",
                blob(1)
            )
        );
        assert!(notes[0].contains(&fp(1)));
        assert!(notes.iter().all(|n| !n.contains(&blob(1))));
        // the line passes the doctor's own checks
        assert!(policy_findings(&line, &p, &today()).is_empty());
        assert!(bridge::authorized_keys_findings(&line).is_empty());

        // a narrow worker door with an end date from the config
        let w = Door {
            name: "runner".into(),
            worker: true,
            read_only: Some(false),
            allow_tools: Some("brief,comment".into()),
            from: vec!["192.0.2.64/26".into()],
            ..Door::default()
        };
        let (line, notes) = keyline(&w, &pubkey(2), &p).unwrap();
        assert!(line.starts_with(
            "restrict,from=\"192.0.2.64/26\",expiry-time=\"20270131\",command=\"/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent runner --read-only false --allow-tools brief,comment\" ssh-ed25519 "
        ), "{line}");
        assert!(policy_findings(&line, &p, &today()).is_empty());
        assert!(bridge::authorized_keys_findings(&line).is_empty());
        assert!(notes.iter().any(|n| n.contains("never edits")));

        // the human door
        let h = Door {
            name: "flynn".into(),
            ..Door::default()
        };
        let (line, _) = keyline(&h, &pubkey(3), &p).unwrap();
        assert!(
            line.contains("--human flynn") && !line.contains("--agent"),
            "{line}"
        );
    }

    #[test]
    fn the_keyline_refuses_what_it_cannot_make_safely() {
        let p = policy();
        let door = |name: &str| Door {
            name: name.into(),
            ..Door::default()
        };
        let err = |d: &Door, k: &str, p: &Policy| keyline(d, k, p).unwrap_err();
        // no from= known
        let mut bare = p.clone();
        bare.allowed_from.clear();
        assert!(err(&door("desk-a"), &pubkey(1), &bare).contains("allowed_from"));
        // --from outside the list
        let mut d = door("desk-a");
        d.from = vec!["198.51.100.0/24".into()];
        assert!(err(&d, &pubkey(1), &p).contains("not inside"));
        // a worker without a date
        let mut w = door("other");
        w.worker = true;
        assert!(err(&w, &pubkey(1), &p).contains("end date"));
        w.expires = Some("2027-02-30".into());
        assert!(err(&w, &pubkey(1), &p).contains("YYYY-MM-DD"));
        // a private key, junk and a bad door name
        assert!(
            err(
                &door("desk-a"),
                "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n",
                &p
            )
            .contains("private")
        );
        assert!(err(&door("desk-a"), "hello world\n", &p).contains("not a public key"));
        assert!(err(&door("desk-a"), "", &p).contains("empty"));
        assert!(err(&door("a b"), &pubkey(1), &p).contains("not a door name"));
        // sshd runs command= through a shell: only [A-Za-z0-9._,/:-] gets in
        for bad in [
            "a;id", "a$(id)", "a`id`", "a|b", "a&b", "a>b", "a<b", "a#b", "a\nb", "a b", "a\"b",
            "a'b", "a\\b", "a*b", "a$b", "a(b", "a{b", "a!b", "a~b", "",
        ] {
            for field in 0..4 {
                let mut q = door("desk-a");
                match field {
                    0 => q.exe = Some(bad.into()),
                    1 => q.data = Some(bad.into()),
                    2 => q.allow_tools = Some(bad.into()),
                    _ => {
                        q.allow_tools = Some("get".into());
                        q.allow_ops = Some(bad.into());
                    }
                }
                let e = err(&q, &pubkey(1), &p);
                assert!(e.contains("only letters"), "{bad:?} field {field}: {e}");
            }
        }
        let mut q = door("desk-a");
        q.exe = Some("/opt/f-1/flynnos-mcp".into());
        q.data = Some("/var/lib/f_1/disc.seg".into());
        q.allow_tools = Some("brief,comment".into());
        assert!(keyline(&q, &pubkey(1), &p).is_ok());
        // exactly one key line, and the type must match the blob
        let two = format!("{}{}", pubkey(1), pubkey(2));
        assert!(err(&door("desk-a"), &two, &p).contains("more than one"));
        let with_comments = format!("# mine\n\n{}\n# end\n", pubkey(1).trim());
        assert!(keyline(&door("desk-a"), &with_comments, &p).is_ok());
        let wrong = format!("ssh-rsa {} x\n", blob(1));
        assert!(err(&door("desk-a"), &wrong, &p).contains("does not match"));
        let wrong = format!("sk-ssh-ed25519@openssh.com {} x\n", blob(1));
        assert!(err(&door("desk-a"), &wrong, &p).contains("does not match"));
        let mut o = door("desk-a");
        o.allow_ops = Some("link".into());
        assert!(err(&o, &pubkey(1), &p).contains("needs --allow-tools"));
        // a key that is not the one pinned for the door is noted
        let (_, notes) = keyline(&door("desk-a"), &pubkey(7), &p).unwrap();
        assert!(
            notes.iter().any(|n| n.contains("different key")),
            "{notes:?}"
        );
    }
}
