//! A service or a person refused admin rights (FT-1375). sudo writes one line
//! that names the user and the command, and PAM one that names only the user.
//! Kora keeps one report per device and user for both, report only, and says
//! it again only when the problem was really over ([`rows`]).
//!
//! The user and the program are read here, from the scrubbed line, into the
//! fields the `sudo_denied` playbook asks for. The Tentacle does not set them,
//! so only Kora makes this report.

use super::*;
use kora_core::logprefix;

/// The playbook of a refused sudo.
pub(super) const SUDO: &str = "sudo_denied";
/// The two lines of one refusal come this close together.
const SAME_REFUSAL_MS: i64 = 60 * 1000;
/// Most programs named on one report.
const MAX_PROGRAMS: usize = 4;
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

/// What one refusal line says.
pub(super) struct Denial {
    user: String,
    /// The program's path; none on PAM's line.
    program: Option<String>,
    /// Caddy installing its own certificate authority.
    caddy_trust: bool,
    /// Typed at a terminal.
    terminal: bool,
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'$'))
}

/// The refusal in a journal line that no container wrote.
pub(super) fn denial(e: &Event) -> Option<Denial> {
    if e.source != Source::Journal || e.container.is_some() {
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
            caddy_trust: false,
            terminal: false,
        });
    }
    let (user, rest) = line.split_once(" : ")?;
    let user = user.trim();
    if !name_ok(user) || !REFUSALS.iter().any(|r| rest.starts_with(r)) {
        return None;
    }
    let command = rest.split_once("COMMAND=").map_or("", |(_, c)| c);
    let mut words = command.split_whitespace();
    let program = words.next().filter(|p| {
        p.starts_with('/')
            && p.len() <= 128
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-.+".contains(&b))
    });
    let caddy_trust = user == "caddy"
        && program.is_some_and(|p| p.ends_with("/tee"))
        && words.any(|w| w.starts_with("/usr/local/share/ca-certificates/"));
    Some(Denial {
        user: user.to_string(),
        program: program.map(str::to_string),
        caddy_trust,
        terminal: rest.contains("TTY="),
    })
}

fn service_user(user: &str) -> bool {
    user.starts_with('_') || SERVICE_USERS.contains(&user)
}

/// The report's text.
fn words(user: &str, programs: &[String], service: bool, caddy_trust: bool) -> String {
    let mut s = if programs.is_empty() {
        format!("{user} asked for admin rights (sudo) with no password it could give: nothing ran.")
    } else {
        format!(
            "{user} was refused admin rights (sudo): {} did not run.",
            programs.join(", ")
        )
    };
    if caddy_trust {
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
    s
}

impl Engine {
    /// One refusal line: count it on the open report of its user, or make one.
    pub(super) fn sudo_denied(&mut self, e: &Event, d: Denial, now_ms: i64) -> Outcome {
        let mut out = Outcome::default();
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
                unheard: Default::default(),
            });
        if rec.closed_ms.take().is_some() {
            rec.reopens = rec.reopens.saturating_add(1);
        }
        rec.last_ms = rec.last_ms.max(e.time_ms);
        rec.count = rec.count.saturating_add(1);
        rec.urgency = rec.urgency.max(urgency);
        rec.title = format!("{}: {} was refused admin rights", e.device, d.user);
        if rec.events.iter().all(|x| x.fingerprint != e.fingerprint)
            && rec.events.len() < EVIDENCE_LINES
        {
            rec.events.push(IncidentEvent {
                fingerprint: e.fingerprint.clone(),
                node: None,
                first_ms: e.time_ms,
                last_ms: e.time_ms,
                count: 1,
                message: message.clone(),
            });
        }
        let evidence = Self::evidence_of(rec);
        out.touched.push(id.clone());
        self.dirty.insert(id.clone());

        let mut programs = row.as_ref().map(|r| r.programs.clone()).unwrap_or_default();
        let new_program = d
            .program
            .clone()
            .filter(|p| !programs.contains(p) && programs.len() < MAX_PROGRAMS);
        programs.extend(new_program.clone());
        // harmless only while every command seen was Caddy's certificate one
        let was_caddy = row.as_ref().is_some_and(|r| r.caddy_trust);
        let first = row.as_ref().is_none_or(|r| r.programs.is_empty());
        let caddy_trust = match d.program {
            Some(_) => d.caddy_trust && (first || was_caddy),
            None => was_caddy,
        };
        if let Some(row) = &row {
            let scored = !self.mark_history(&row.wh).is_empty();
            // PAM's line came first: the row has no command yet, so this one
            // completes it, whatever it says about how urgent it is
            let completes = row.programs.is_empty();
            let worse = !completes && row.urgency.is_some_and(|u| urgency > u);
            let news = new_program.is_some() || was_caddy != caddy_trust;
            if !worse && !(scored && news) {
                let again = now_ms.saturating_sub(row.last_ms) >= SAME_REFUSAL_MS;
                let shown = row.urgency.map_or(urgency, |u| u.max(urgency));
                if news
                    && !scored
                    && let Some(mut w) = self.would_have(&row.wh).cloned()
                {
                    w.plan.explain = words(&d.user, &programs, service, caddy_trust);
                    w.plan.urgency = shown;
                    w.evidence = evidence;
                    self.replace_would_have(w);
                }
                let wh = row.wh.clone();
                if let Some(r) = self.rows.get_mut(&key) {
                    r.count = r.count.saturating_add(u64::from(again));
                    r.last_ms = r.last_ms.max(now_ms);
                    r.urgency = Some(shown);
                    r.programs = programs;
                    r.caddy_trust = caddy_trust;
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
            plan.explain = words(&d.user, &programs, service, caddy_trust);
            plan.urgency = urgency;
            out.plans.push(plan.id.clone());
            self.new_sudo_row(key.clone(), &plan, &id, programs.clone(), caddy_trust);
            self.list_plan(&id, plan.id.clone());
            self.keep_would_have(StoredWouldHave {
                ns: self.cfg.ns.to_string(),
                origin: Origin::Kora,
                received_ms: now_ms,
                incident: Some(id.clone()),
                evidence: evidence.clone(),
                plan,
            });
        }
        out
    }
}
