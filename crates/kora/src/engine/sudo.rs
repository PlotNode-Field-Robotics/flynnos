//! A service or a person refused admin rights (FT-1375). sudo writes one line
//! that names the user and the command, and PAM one that names only the user.
//! Kora keeps one report per device and user for both, report only, and says
//! it again only when the problem was really over ([`rows`]).
//!
//! Only lines sudo itself wrote count (the journal's `sudo` identifier).
//! After [`MAX_USERS`] new names on a device in a day, the rest share one
//! report that says so, and names the latest of them and its command. Any
//! local user can write as `sudo` (`logger -t sudo`); journald's own
//! `_COMM` and `_UID` do not reach the server, so they cannot tell.
//!
//! The user and the program are read here, from the scrubbed line, into the
//! fields the `sudo_denied` playbook asks for. The Tentacle does not set them,
//! so only Kora makes this report.

use super::*;
use kora_core::logprefix;
use kora_core::wire::Evidence;

/// The playbook of a refused sudo.
pub(super) const SUDO: &str = "sudo_denied";
/// The two lines of one refusal come this close together.
const SAME_REFUSAL_MS: i64 = 60 * 1000;
/// Most programs named on one report, before "and N more".
const MAX_PROGRAMS: usize = 4;
/// Most programs remembered for it.
const MAX_SEEN_PROGRAMS: usize = 32;
/// Most new names of a device with a report of their own, in a day.
const MAX_USERS: usize = 5;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// The one report of all further names. No real name has this character.
const MANY: &str = "*";
const UNUSUAL: &str = "a command with an unusual path";
/// The one command that is known to be harmless, and where it writes.
const TEE: &str = "/usr/bin/tee";
const CA_DIR: &str = "/usr/local/share/ca-certificates/";
/// The certificate's file name as the scrubber leaves it.
const HIDDEN_NAME: &str = "<secret>.crt";
/// A longer line is not that command (it may have been cut).
const MAX_HARMLESS_LINE: usize = 300;
const PAM: &str = "pam_unix(sudo:auth): auth could not identify password for [";
/// What sudo says when it refuses.
const REFUSALS: &[&str] = &[
    "user NOT in sudoers",
    "command not allowed",
    "a password is required",
];
/// Accounts a system service runs as. Any other name is taken for a person's.
const SERVICE_USERS: &[&str] = &[
    "nobody",
    "daemon",
    "www-data",
    "http",
    "caddy",
    "nginx",
    "apache",
    "httpd",
    "postgres",
    "mysql",
    "redis",
    "mosquitto",
    "grafana",
    "prometheus",
    "jellyfin",
    "sonarr",
    "radarr",
    "vaultwarden",
];

/// Is a command Caddy installing its own certificate authority?
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum CaddyTee {
    /// No, or it cannot be told at all.
    #[default]
    No,
    /// The exact command: known to be harmless.
    Exact,
    /// That command, but the scrubber hid the file's name.
    NameHidden,
}

/// What one refusal line says.
pub(super) struct Denial {
    user: String,
    /// The program's path; none on PAM's line.
    program: Option<String>,
    caddy: CaddyTee,
    /// Typed at a terminal.
    terminal: bool,
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'$'))
}

/// Is it Caddy writing its own certificate authority: user `caddy`, as root,
/// `tee` with one file directly in the certificate folder? Only a name that
/// can be read makes it [`CaddyTee::Exact`]. Anything else is not it.
fn caddy_tee(user: &str, line: &str) -> CaddyTee {
    let Some((head, command)) = line.split_once(" ; COMMAND=") else {
        return CaddyTee::No;
    };
    let mut as_user = head.split(" ; ").filter(|s| s.starts_with("USER="));
    let as_root = as_user.next() == Some("USER=root") && as_user.next().is_none();
    let mut words = command.trim_end().split(' ');
    let (Some(TEE), Some(file), None) = (words.next(), words.next(), words.next()) else {
        return CaddyTee::No;
    };
    if user != "caddy" || !as_root || line.len() > MAX_HARMLESS_LINE {
        return CaddyTee::No;
    }
    match file.strip_prefix(CA_DIR) {
        Some(HIDDEN_NAME) => CaddyTee::NameHidden,
        Some(name)
            if name.ends_with(".crt")
                && name.len() > ".crt".len()
                && !name.contains("..")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.+".contains(&b)) =>
        {
            CaddyTee::Exact
        }
        _ => CaddyTee::No,
    }
}

/// The refusal in a journal line that sudo wrote, outside any container.
pub(super) fn denial(e: &Event) -> Option<Denial> {
    if e.source != Source::Journal || e.container.is_some() || e.field("identifier") != Some("sudo")
    {
        return None;
    }
    let line = logprefix::strip(&e.message)
        .unwrap_or(&e.message)
        .trim_start();
    if let Some(rest) = line.strip_prefix(PAM) {
        let user = rest.split_once(']')?.0;
        return name_ok(user).then(|| Denial {
            user: user.to_string(),
            program: None,
            caddy: CaddyTee::No,
            terminal: false,
        });
    }
    let (user, rest) = line.split_once(" : ")?;
    let user = user.trim();
    if !name_ok(user) || !REFUSALS.iter().any(|r| rest.starts_with(r)) {
        return None;
    }
    let command = rest.split_once("COMMAND=").map_or("", |(_, c)| c);
    // a command whose path cannot be shown is still a command
    let program = command.split_whitespace().next().map(|p| {
        let plain = p.starts_with('/')
            && p.len() <= 128
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-.+".contains(&b));
        if plain { p } else { UNUSUAL }
    });
    let caddy = caddy_tee(user, line);
    Some(Denial {
        user: user.to_string(),
        program: program.map(str::to_string),
        caddy,
        terminal: rest.contains("TTY="),
    })
}

fn service_user(user: &str) -> bool {
    user.starts_with('_') || SERVICE_USERS.contains(&user)
}

/// The report's text.
fn words(user: &str, programs: &[String], service: bool, caddy: CaddyTee) -> String {
    if user == MANY {
        let mut s = format!(
            "Many different names (more than {MAX_USERS} in a day) were refused admin rights (sudo) here: nothing ran. That is itself worth a look."
        );
        if let Some(latest) = programs.last() {
            s.push_str(&format!(" The latest command refused: {latest}."));
        }
        return s;
    }
    let mut s = if programs.is_empty() {
        format!("{user} asked for admin rights (sudo) with no password it could give: nothing ran.")
    } else {
        let mut named = programs[..programs.len().min(MAX_PROGRAMS)].join(", ");
        if let Some(newest) = programs.last().filter(|_| programs.len() > MAX_PROGRAMS) {
            let more = programs.len() - MAX_PROGRAMS;
            named = format!("{named} and {more} more (the newest: {newest})");
        }
        format!("{user} was refused admin rights (sudo): {named} did not run.")
    };
    if caddy == CaddyTee::Exact {
        s.push_str(
            " Known to be harmless: Caddy tries to add its own local certificate authority to the system's trust store at each start. Its global option skip_install_trust stops this.",
        );
    } else if service {
        s.push_str(" It is a service account, which normally has no admin rights.");
    } else {
        s.push_str(
            " If this was meant to work, the account needs the right; if not, look at what asked.",
        );
    }
    if caddy == CaddyTee::NameHidden {
        s.push_str(
            " Caddy does this when it installs its own certificate, and its global option skip_install_trust stops it; if that is already set, this deserves a look (the file name was hidden, so it cannot be confirmed).",
        );
    }
    s
}

impl Engine {
    /// Would this be one new name too many on the device today?
    fn too_many_names(&self, device: &str, user: &str, now_ms: i64) -> bool {
        let prefix = format!("sudo:{device}:");
        let own = format!("{prefix}{user}");
        let many = format!("{prefix}{MANY}");
        let mut today = 0usize;
        for r in self.incidents.values() {
            if r.fingerprint == own {
                return false;
            }
            if r.fingerprint.starts_with(&prefix)
                && r.fingerprint != many
                && now_ms.saturating_sub(r.opened_ms) < DAY_MS
            {
                today += 1;
            }
        }
        today >= MAX_USERS
    }

    /// The rows the shared report of a device has had in the last day.
    fn shared_rows_today(&self, device: &str, now_ms: i64) -> usize {
        let many = format!("sudo:{device}:{MANY}");
        self.would_haves
            .iter()
            .filter(|w| w.plan.playbook == SUDO && now_ms.saturating_sub(w.received_ms) < DAY_MS)
            .filter_map(|w| self.incidents.get(w.incident.as_deref()?))
            .filter(|r| r.fingerprint == many)
            .count()
    }

    /// One refusal line: count it on the open report of its user, or make one.
    pub(super) fn sudo_denied(&mut self, e: &Event, mut d: Denial, now_ms: i64) -> Outcome {
        let mut out = Outcome::default();
        let many = self.too_many_names(&e.device, &d.user, now_ms);
        if many {
            d = Denial {
                program: d.program.map(|p| format!("{} ran {p}", d.user)),
                user: MANY.to_string(),
                caddy: CaddyTee::No,
                terminal: true,
            };
        }
        let fingerprint = format!("sudo:{}:{}", e.device, d.user);
        let key = format!("{SUDO}|0|{}|{}", e.device, d.user);
        let service = service_user(&d.user) && !d.terminal;
        let urgency = if service {
            Urgency::Low
        } else {
            Urgency::Normal
        };
        let old = self
            .incidents
            .values()
            .filter(|r| r.fingerprint == fingerprint)
            .max_by_key(|r| (r.is_open(), r.closed_ms, r.last_ms))
            .map(|r| r.id.clone());
        let row = self.open_row(&key, old.as_deref(), now_ms).cloned();
        let id = old
            .filter(|i| row.is_some() || self.incidents.get(i).is_some_and(IncidentRecord::is_open))
            .unwrap_or_else(|| hash::id("pinc-", &[&fingerprint, &now_ms.to_string()]));
        let message = clean(&e.message, 300);
        let rec = self
            .incidents
            .entry(id.clone())
            .or_insert_with(|| IncidentRecord {
                id: id.clone(),
                fingerprint: fingerprint.clone(),
                kind: IncidentKind::Events,
                devices: vec![e.device.clone()],
                title: String::new(),
                urgency,
                severity: Severity::Warning,
                opened_ms: e.time_ms,
                last_ms: e.time_ms,
                closed_ms: None,
                count: 0,
                cause: Cause {
                    fingerprint: e.fingerprint.clone(),
                    node: None,
                    message: message.clone(),
                    suspect: None,
                },
                events: Vec::new(),
                playbooks: vec![SUDO.to_string()],
                would_haves: Vec::new(),
                cross: None,
                ticket: None,
                alerted_ms: None,
                reopens: 0,
                returned_ms: Vec::new(),
                unheard: Default::default(),
                units: Default::default(),
            });
        if rec.closed_ms.take().is_some() {
            rec.came_back(now_ms);
        }
        rec.last_ms = rec.last_ms.max(e.time_ms);
        rec.count = rec.count.saturating_add(1);
        rec.urgency = rec.urgency.max(urgency);
        rec.title = if d.user == MANY {
            format!("{}: many names were refused admin rights", e.device)
        } else {
            format!("{}: {} was refused admin rights", e.device, d.user)
        };
        // the shared report shows its newest lines, one user's its first
        if d.user == MANY {
            rec.events.retain(|x| x.fingerprint != e.fingerprint);
            rec.events.truncate(EVIDENCE_LINES - 1);
        }
        if rec.events.iter().all(|x| x.fingerprint != e.fingerprint)
            && rec.events.len() < EVIDENCE_LINES
        {
            let at = if d.user == MANY { 0 } else { rec.events.len() };
            rec.events.insert(
                at,
                IncidentEvent {
                    fingerprint: e.fingerprint.clone(),
                    node: None,
                    first_ms: e.time_ms,
                    last_ms: e.time_ms,
                    count: 1,
                    message: message.clone(),
                },
            );
        }
        let evidence = Self::evidence_of(rec);
        out.touched.push(id.clone());
        self.dirty.insert(id.clone());

        let mut programs = row.as_ref().map(|r| r.programs.clone()).unwrap_or_default();
        let new_program = d.program.clone().filter(|p| {
            if many {
                programs.last() != Some(p)
            } else {
                !programs.contains(p)
            }
        });
        if many && new_program.is_some() {
            programs.clear();
        }
        if new_program.is_some() && programs.len() >= MAX_SEEN_PROGRAMS {
            programs.remove(MAX_PROGRAMS);
        }
        programs.extend(new_program.clone());
        // said only while every command seen was Caddy's certificate one, and
        // harmless only while every file name could be read
        let was_caddy = row.as_ref().map_or(CaddyTee::No, |r| r.caddy);
        let first = row.as_ref().is_none_or(|r| r.programs.is_empty());
        let caddy = match d.program {
            Some(_) if first || was_caddy == d.caddy => d.caddy,
            Some(_) if was_caddy == CaddyTee::No || d.caddy == CaddyTee::No => CaddyTee::No,
            Some(_) => CaddyTee::NameHidden,
            None => was_caddy,
        };
        if let Some(row) = &row {
            let scored = !self.mark_history(&row.wh).is_empty();
            // PAM's line came first: the row has no command yet, so this one
            // completes it, whatever it says about how urgent it is
            let completes = row.programs.is_empty();
            let worse = !completes && row.urgency.is_some_and(|u| urgency > u);
            let news = new_program.is_some() || was_caddy != caddy;
            // the shared report gets only so many new rows a day
            let full = many && self.shared_rows_today(&e.device, now_ms) >= MAX_USERS;
            if !worse && !(scored && news && !full) {
                let again = now_ms.saturating_sub(row.last_ms) >= SAME_REFUSAL_MS;
                let shown = row.urgency.map_or(urgency, |u| u.max(urgency));
                if news
                    && !scored
                    && let Some(mut w) = self.would_have(&row.wh).cloned()
                {
                    w.plan.explain = words(&d.user, &programs, service, caddy);
                    w.plan.urgency = shown;
                    w.evidence = evidence;
                    // a row's view shows its trigger first: on the shared
                    // report that is the latest line. No device plans this,
                    // so no copy is paired by the trigger.
                    if many {
                        w.plan.trigger = Evidence::of(e);
                    }
                    self.replace_would_have(w);
                }
                let wh = row.wh.clone();
                if let Some(r) = self.rows.get_mut(&key) {
                    r.count = r.count.saturating_add(u64::from(again));
                    r.last_ms = r.last_ms.max(now_ms);
                    r.urgency = Some(shown);
                    r.programs = programs;
                    r.caddy = caddy;
                    if !r.incidents.contains(&id) {
                        r.incidents.push(id.clone());
                        let over = r.incidents.len().saturating_sub(EVIDENCE_LINES);
                        r.incidents.drain(..over);
                    }
                }
                self.list_plan(&id, wh);
                return out;
            }
        }

        let event = e.clone().with_field("sudo_user", d.user.clone());
        let ctx = PlanContext {
            now_ms,
            ..PlanContext::default()
        };
        // the row says when it was last said, not the planner's cooldown
        self.planner.resolved(SUDO, &e.device, &event.fingerprint);
        for mut plan in self.planner.plan(&event, &ctx).plans {
            if plan.playbook != SUDO {
                continue;
            }
            plan.explain = words(&d.user, &programs, service, caddy);
            plan.urgency = urgency;
            out.plans.push(plan.id.clone());
            self.new_sudo_row(key.clone(), &plan, &id, programs.clone(), caddy);
            self.list_plan(&id, plan.id.clone());
            self.keep_would_have(StoredWouldHave {
                ns: self.cfg.ns.to_string(),
                on_row: false,
                on_row_of: None,
                seen: None,
                job_notes: Vec::new(),
                origin: Origin::Kora,
                received_ms: now_ms,
                before_ms: None,
                before_at_ms: None,
                incident: Some(id.clone()),
                evidence: evidence.clone(),
                plan,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{CaddyTee, caddy_tee};

    const HEAD: &str = "caddy : user NOT in sudoers ; PWD=<secret> ; USER=root ; COMMAND=";
    const FILE: &str = "/usr/local/share/ca-certificates/Example_CA.crt";

    #[test]
    fn only_the_exact_command_is_called_harmless() {
        let harmless = |user, line: &str| caddy_tee(user, line) == CaddyTee::Exact;
        let good = format!("{HEAD}/usr/bin/tee {FILE}");
        assert!(harmless("caddy", &good));
        assert!(!harmless("www-data", &good));
        let dir = "/usr/local/share/ca-certificates";
        for command in [
            "/usr/bin/tee".to_string(),
            format!("/tmp/tee {FILE}"),
            format!("/usr/bin/tee {FILE} /etc/passwd"),
            format!("/usr/bin/tee /etc/passwd {FILE}"),
            format!("/usr/bin/tee -a {FILE}"),
            format!("/usr/bin/tee {dir}/../../../etc/x.crt"),
            format!("/usr/bin/tee {dir}/sub/x.crt"),
            format!("/usr/bin/tee {dir}/x.sh"),
            format!("/usr/bin/tee {dir}/.crt"),
            format!("/usr/bin/tee {dir}/x.crt;id"),
            format!("/usr/bin/tee {dir}/$(id).crt"),
            format!("/usr/bin/tee {dir}/<high_entropy>"),
            // the scrubber took the name out: it cannot be told
            format!("/usr/bin/tee {dir}/<secret>.crt"),
            format!("/usr/bin/tee {dir}/{}.crt", "a".repeat(300)),
        ] {
            assert!(!harmless("caddy", &format!("{HEAD}{command}")), "{command}");
        }
        for line in [
            good.replace("USER=root", "USER=postgres"),
            good.replace("USER=root", "USER=root ; USER=other"),
            good.replace(" ; USER=root", ""),
        ] {
            assert!(!harmless("caddy", &line), "{line}");
        }
    }

    #[test]
    fn a_hidden_file_name_is_told_apart_from_another_command() {
        let line = |c: &str| format!("{HEAD}{c}");
        let dir = "/usr/local/share/ca-certificates";
        let hidden = line(&format!("/usr/bin/tee {dir}/<secret>.crt"));
        assert_eq!(caddy_tee("caddy", &hidden), CaddyTee::NameHidden);
        assert_eq!(caddy_tee("www-data", &hidden), CaddyTee::No);
        for c in [
            format!("/tmp/tee {dir}/<secret>.crt"),
            format!("/usr/bin/tee {dir}/<secret>.crt /etc/passwd"),
            format!("/usr/bin/tee {dir}/sub/<secret>.crt"),
            "/usr/bin/tee <secret>".to_string(),
        ] {
            assert_eq!(caddy_tee("caddy", &line(&c)), CaddyTee::No, "{c}");
        }
    }
}
