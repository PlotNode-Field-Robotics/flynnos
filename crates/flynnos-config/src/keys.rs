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

/// Today as days since the epoch (UTC).
pub fn today_days() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0)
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
pub fn policy_findings(text: &str, p: &Policy, today: i64) -> Vec<Finding> {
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
                                "line {at}{who}: from= has `{pat}`, which is not inside [ssh] allowed_from"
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
        let days = line_exp
            .and_then(sp::expiry_days)
            .or_else(|| cfg_exp.and_then(sp::date_days));
        if let (Some(v), Some(d)) = (line_exp, cfg_exp)
            && sp::expiry_value(d).as_deref() != v.get(..8)
        {
            f.push(warn(
                "expiry",
                format!(
                    "line {at}{who}: expiry-time=\"{v}\" differs from [sextant.ssh_expires] ({d})"
                ),
            ));
        }
        if line_exp.is_some() && days.is_none() {
            f.push(warn(
                "expiry",
                format!("line {at}{who}: expiry-time is not a YYYYMMDD date or time sshd reads"),
            ));
        }
        if let Some(d) = days {
            if d <= today {
                f.push(warn(
                    "expiry",
                    format!(
                        "line {at}{who}: the key is past its end date (sshd already refuses it); remove the line or give it a new date"
                    ),
                ));
            } else if d - today <= NEAR_DAYS {
                f.push(warn(
                    "expiry",
                    format!(
                        "line {at}{who}: the key stops working in {} day(s); renew or retire it",
                        d - today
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
    pub exe: Option<String>,
    pub data: Option<String>,
    /// `--from` patterns; empty: use all of `allowed_from`.
    pub from: Vec<String>,
    /// `--expires YYYY-MM-DD`; empty: use `[sextant.ssh_expires]`.
    pub expires: Option<String>,
    /// A worker key: it must end (refused when no date is known).
    pub worker: bool,
}

fn plain(what: &str, s: &str) -> Result<(), String> {
    if s.is_empty()
        || s.chars()
            .any(|c| c.is_whitespace() || c == '"' || c == '\\')
    {
        return Err(format!(
            "{what} must not be empty or hold spaces, quotes or backslashes"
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
    let first = pubkey.lines().map(str::trim).find(|l| !l.is_empty());
    let first = first.ok_or("the key file is empty")?;
    let mut parts = first.split_ascii_whitespace();
    let ktype = parts.next().unwrap_or("");
    let blob = parts.next().unwrap_or("");
    let typed =
        ktype.starts_with("ssh-") || ktype.starts_with("ecdsa-") || ktype.starts_with("sk-");
    let fp = typed
        .then(|| flynnos_mcp::keyid::fingerprint_of_blob(blob))
        .flatten()
        .ok_or("that is not a public key file (expected `ssh-ed25519 AAAA...`)")?;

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
            allowed_from: ["192.0.2.0/24", "100.64.0.0/10"]
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            keys: vec![("desk-a".into(), fp(1)), ("runner".into(), fp(2))],
            expires: vec![("runner".into(), "2027-01-31".into())],
        }
    }

    // 2027-01-01
    fn today() -> i64 {
        sp::date_days("2027-01-01").unwrap()
    }

    fn details(f: &[Finding]) -> Vec<String> {
        f.iter().map(|x| x.detail.clone()).collect()
    }

    #[test]
    fn a_missing_or_stray_from_is_a_warning() {
        let text = format!(
            "# comment\n\
             restrict,from=\"192.0.2.0/25,100.64.1.1\",command=\"/usr/local/bin/flynnos-mcp --agent a\" ssh-ed25519 {b1} fine\n\
             restrict,command=\"/usr/local/bin/flynnos-mcp --agent b\" ssh-ed25519 {b9} no from\n\
             restrict,from=\"198.51.100.0/24,!192.0.2.9\",command=\"/usr/local/bin/flynnos-mcp --agent c\" ssh-ed25519 {b9} outside\n\
             ssh-ed25519 {b1} bare listed key\n\
             restrict,command=\"/bin/true\" ssh-ed25519 {b9} not ours\n",
            b1 = blob(1),
            b9 = blob(9)
        );
        let f = policy_findings(&text, &policy(), today());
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
        let d = details(&policy_findings(&text, &p, today()));
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].contains("allowed_from is empty"));
        assert!(policy_findings("", &p, today()).is_empty());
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
        assert!(policy_findings(&ok, &p, today()).is_empty());
        // within 14 days
        let near = details(&policy_findings(
            &ok,
            &p,
            sp::date_days("2027-01-20").unwrap(),
        ));
        assert_eq!(near.len(), 1);
        assert!(
            near[0].contains("11 day(s)") && near[0].contains("(runner)"),
            "{near:?}"
        );
        // the day itself and after: sshd already refuses
        let past = details(&policy_findings(
            &ok,
            &p,
            sp::date_days("2027-01-31").unwrap(),
        ));
        assert!(past[0].contains("past its end date"), "{past:?}");
        // the config wants an end date the line lacks
        let missing = details(&policy_findings(&line(""), &p, today()));
        assert_eq!(missing.len(), 1);
        assert!(
            missing[0].contains("expiry-time=\"20270131\""),
            "{missing:?}"
        );
        // the line disagrees with the config
        let other = details(&policy_findings(
            &line(",expiry-time=\"20270228\""),
            &p,
            today(),
        ));
        assert_eq!(other.len(), 1);
        assert!(other[0].contains("differs"), "{other:?}");
        // a time part is read as its date; junk is reported
        let timed = line(",expiry-time=\"202701311200Z\"");
        assert!(policy_findings(&timed, &p, today()).is_empty());
        let junk = details(&policy_findings(
            &line(",expiry-time=\"soon\""),
            &p,
            today(),
        ));
        assert!(
            junk.iter().any(|x| x.contains("not a YYYYMMDD")),
            "{junk:?}"
        );
    }

    #[test]
    fn the_keyline_is_a_whole_recommended_line() {
        let p = policy();
        let d = Door {
            name: "desk-a".into(),
            ..Door::default()
        };
        let (line, notes) = keyline(&d, &pubkey(1), &p).unwrap();
        assert_eq!(
            line,
            format!(
                "restrict,from=\"192.0.2.0/24,100.64.0.0/10\",command=\"/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent desk-a\" ssh-ed25519 {} flynnos-desk-a",
                blob(1)
            )
        );
        assert!(notes[0].contains(&fp(1)));
        assert!(notes.iter().all(|n| !n.contains(&blob(1))));
        // the line passes the doctor's own checks
        assert!(policy_findings(&line, &p, today()).is_empty());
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
        assert!(policy_findings(&line, &p, today()).is_empty());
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
        // quoting cannot be broken out of
        let mut q = door("desk-a");
        q.exe = Some("/bin/x\" --evil".into());
        assert!(err(&q, &pubkey(1), &p).contains("--exe"));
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
