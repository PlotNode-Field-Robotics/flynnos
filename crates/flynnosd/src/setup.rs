//! The setup line of a new device (HydraP0id, FT-730, FT-731): the script it
//! runs, the SD card file for a fresh Raspberry Pi, and the row it gets on
//! the device list. The routes are `flynnos_portal_api`'s; this is the desk
//! behind them.

use flynnos_devices::reach::{Reach, valid_address, valid_login};
use flynnos_items::model::ItemState;
use flynnos_records::kinds::DEVICE;
use flynnos_tron::{Principal, Tron};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const SCRIPT: &str = include_str!("setup.sh");

/// How many devices may wait for a yes at once: anybody on the home network
/// can ask, so the list must not fill up.
const WAITING_MAX: usize = 10;
/// Anybody on the home network can fill these in, and agents read them:
/// room for a name and a job, not for a story.
const NAME_MAX: usize = 40;
const JOB_MAX: usize = 60;

pub struct Desk<S: disc::Store> {
    pub tron: Arc<Tron<S>>,
    pub reach: Arc<Reach>,
    /// One join at a time, so the count below is true.
    pub joining: Mutex<()>,
}

/// A name or a job: letters, digits, spaces and a few signs, so it is safe
/// inside the script's line and the card file.
fn plain(s: &str, max: usize) -> bool {
    s.chars().count() <= max && s.chars().all(plain_char)
}

fn plain_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || " ._-,()+/:".contains(c)
}

/// Which rule a name, job or system text breaks, in words (FT-870).
fn plain_problem(field: &str, s: &str, max: usize) -> Option<String> {
    let n = s.chars().count();
    if n > max {
        return Some(format!("the {field} is {n} characters; the most is {max}"));
    }
    s.chars().find(|c| !plain_char(*c)).map(|c| {
        format!(
            "the {field} has {c:?}, which is not allowed; letters, digits, space and . _ - , ( ) + / : are"
        )
    })
}

fn get<'a>(form: &'a [(String, String)], k: &str) -> &'a str {
    form.iter()
        .find(|(n, _)| n == k)
        .map_or("", |(_, v)| v.trim())
}

/// The name as a network name: `Shop Pi 5` is `shop-pi-5`.
fn host_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(40);
    out.trim_end_matches('-').to_owned()
}

/// What makes two host key lines the same key: the fingerprint the owner is
/// shown. One key can be spelled more than one way (`=` added to its end), and
/// the join must see through that. A line that is no key is only itself.
fn key_id(line: &str) -> String {
    flynnos_devices::fingerprint::of(line).unwrap_or_else(|| line.to_owned())
}

fn field<'a>(it: &'a ItemState, f: &str) -> &'a str {
    it.fields.get(f).and_then(Value::as_str).unwrap_or("")
}

impl<S: disc::Store + Send + 'static> flynnos_portal_api::SetupDesk for Desk<S>
where
    S::Error: std::fmt::Debug,
    Tron<S>: Send + Sync,
{
    fn script(&self, origin: &str) -> Result<String, String> {
        let key = self.reach.public_key()?;
        if origin.contains('\'') || key.contains('\'') {
            return Err("this host cannot be named in the script".into());
        }
        Ok(SCRIPT.replace("@ORIGIN@", origin).replace("@KEY@", &key))
    }

    fn card(&self, origin: &str, form: &[(String, String)]) -> Result<String, String> {
        let (name, job) = (get(form, "name"), get(form, "job"));
        let host = host_name(name);
        if host.is_empty() || !plain(name, NAME_MAX) || !plain(job, JOB_MAX) {
            return Err("give the device a plain name: /api/v1/setup/card?name=bench".into());
        }
        let key = self.reach.public_key()?;
        // A Pi has no clock of its own: until it has asked for the time, every
        // certificate looks wrong. So the line is tried for ten minutes.
        Ok(format!(
            "#cloud-config\n\
             # HydraP0id: the first start of a fresh Raspberry Pi. Put this file on the\n\
             # card's boot partition as `user-data`. It holds no password or secret.\n\
             hostname: \"{host}\"\n\
             manage_etc_hosts: true\n\
             ssh_pwauth: false\n\
             # Raspberry Pi OS's own switch for SSH\n\
             enable_ssh: true\n\
             users:\n\
             \x20 - name: claude\n\
             \x20   shell: /bin/bash\n\
             \x20   lock_passwd: true\n\
             \x20   sudo: \"ALL=(ALL) NOPASSWD:ALL\"\n\
             \x20   ssh_authorized_keys:\n\
             \x20     - \"{key}\"\n\
             runcmd:\n\
             \x20 - systemctl enable --now ssh\n\
             \x20 - |\n\
             \x20   for n in $(seq 1 60); do\n\
             \x20     if curl -fsSL --connect-timeout 10 --max-time 60 '{origin}/api/v1/setup' -o /run/flynnos-setup.sh; then\n\
             \x20       sh /run/flynnos-setup.sh '{name}' '{job}' >> /var/log/flynnos-setup.log 2>&1 && break\n\
             \x20     fi\n\
             \x20     sleep 10\n\
             \x20   done\n"
        ))
    }

    fn join(&self, form: &[(String, String)]) -> Result<String, String> {
        let (name, job, system) = (get(form, "name"), get(form, "job"), get(form, "system"));
        let (login, host_key) = (get(form, "login"), get(form, "host_key"));
        let why = if name.is_empty() {
            Some("the name is empty".to_owned())
        } else {
            plain_problem("name", name, NAME_MAX)
                .or_else(|| plain_problem("job", job, JOB_MAX))
                .or_else(|| plain_problem("system", system, 80))
        };
        if let Some(why) = why {
            // the field and the rule, never the value
            eprintln!("setup: a join was refused: {why}");
            return Err(why);
        }
        if name.to_ascii_uppercase().starts_with("DV-") {
            return Err("a name cannot look like a device number".into());
        }
        if !valid_login(login) {
            return Err("the login name is not usable".into());
        }
        let mut addresses: Vec<&str> = form
            .iter()
            .filter(|(k, _)| k == "address")
            .map(|(_, v)| v.trim())
            .filter(|a| valid_address(a))
            .collect();
        addresses.dedup();
        addresses.truncate(8);
        if addresses.is_empty() || host_key.is_empty() {
            return Err("no address or no identity came along".into());
        }
        // absent from a line that could not tell
        let port: Option<u16> = get(form, "port").parse().ok().filter(|p| *p > 0);
        let _one = self.joining.lock().unwrap_or_else(|e| e.into_inner());
        // the records with this identity that already say what came now: a
        // device that moved, or has another login, does not count
        let says_this = |it: &ItemState| {
            let have = it.fields.get("addresses").and_then(Value::as_array);
            let old_login = match field(it, "login") {
                "" => "claude",
                l => l,
            };
            let old_port = it.fields.get("port").and_then(Value::as_u64);
            old_login == login
                && port.is_none_or(|p| u64::from(p) == old_port.unwrap_or(22))
                && addresses.iter().all(|a| {
                    have.is_some_and(|h| {
                        h.iter()
                            .any(|h| h.as_str().is_some_and(|h| h.eq_ignore_ascii_case(a)))
                    })
                })
        };
        let (current, ready, others, twin, waiting) = self.tron.reader().read(|v, _| {
            let list: Vec<&ItemState> = v
                .items
                .values()
                .filter(|it| {
                    it.kind == DEVICE
                        && !it.voided
                        && it.closed.is_none()
                        && field(it, "state") != "retired"
                })
                .collect();
            let id = |it: &ItemState| flynnos_items::ids::display(it.id);
            let wanted = key_id(host_key);
            let same: Vec<&ItemState> = list
                .iter()
                .copied()
                .filter(|it| {
                    it.fields
                        .get("host_keys")
                        .and_then(Value::as_array)
                        .is_some_and(|k| {
                            k.iter()
                                .any(|k| k.as_str().is_some_and(|k| key_id(k) == wanted))
                        })
                })
                .collect();
            let is_ready = |it: &&&ItemState| field(it, "state") == "ready";
            let current = same
                .iter()
                .filter(|it| says_this(it))
                .max_by_key(|it| field(it, "state") == "ready")
                .map(|it| (id(it), field(it, "state") == "ready"));
            let ready = same
                .iter()
                .find(is_ready)
                .map(|it| (id(it), field(it, "name").to_owned()));
            // waiting records that say something else. This join has no
            // sign-in, so it never voids or changes them: it adds beside them
            let others: Vec<String> = same
                .iter()
                .filter(|it| !is_ready(it))
                .map(|it| id(it))
                .collect();
            let twin = list
                .iter()
                .find(|it| field(it, "name").eq_ignore_ascii_case(name))
                .map(|it| id(it));
            let waiting = list
                .iter()
                .filter(|it| field(it, "state") == "waiting")
                .count();
            (current, ready, others, twin, waiting)
        });
        match current {
            Some((id, true)) => {
                return Ok(format!(
                    "{name} is on FlynnOS's list already ({id}) and ready.\n"
                ));
            }
            Some((id, false)) => return Ok(waits(name, &id)),
            None => {}
        }
        if waiting >= WAITING_MAX {
            return Err(format!(
                "{waiting} devices are waiting for Flynn's yes already; answer those first"
            ));
        }
        // a ready device that moved: the new record has its name, so it can be
        // accepted as the same device set up again
        let record_name = ready.as_ref().map_or(name, |(_, n)| n.as_str());
        let mut fields = json!({"name": record_name, "login": login, "addresses": addresses,
            "host_keys": [host_key], "state": "waiting"});
        for (k, v) in [("job", job), ("system", system)] {
            if !v.is_empty() {
                fields[k] = json!(v);
            }
        }
        if let Some(p) = port {
            fields["port"] = json!(p);
        }
        let mut notes = Vec::new();
        if let Some(p) = port.filter(|p| *p != 22) {
            notes.push(format!("It gives {p} as its SSH port."));
        }
        if !others.is_empty() {
            notes.push(format!(
                "{} also waits with the same host key, but another address or login. Check the address before accepting.",
                others.join(", ")
            ));
        }
        if let Some((r, _)) = &ready {
            notes.push(format!(
                "{r} has this identity, with another address, login or port. Check them before accepting; the same device: accept this one with replaces {r}."
            ));
        } else if let Some(t) = twin.filter(|t| !others.contains(t)) {
            notes.push(format!(
                "{t} has the same name. Is this the same device, set up again?"
            ));
        }
        if !notes.is_empty() {
            fields["notes"] = json!(notes.join(" "));
        }
        let who = Principal::connector("device-setup", "setup-line");
        let plan = self
            .tron
            .plan(
                &who,
                &json!([{"op": "create", "kind": DEVICE, "fields": fields}]),
                None,
            )
            .map_err(|r| match r.problems.first() {
                Some(p) => format!("FlynnOS refused the device: {}", p.message),
                None => "FlynnOS refused the device".into(),
            })?;
        let key = format!("setup-{}-{}", crate::up::now_ms(), plan.n);
        self.tron
            .apply(&who, plan.n, &key)
            .map_err(|_| "FlynnOS could not write the device down".to_owned())?;
        let id = self.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|it| it.kind == DEVICE && field(it, "name") == record_name)
                .map(|it| it.id)
                .max()
                .map(flynnos_items::ids::display)
        });
        let id = id.as_deref().unwrap_or("new");
        Ok(match ready {
            Some((r, _)) => format!(
                "{name} is {r} on FlynnOS's list, with another address, login or port.\n\
                 {id} waits for Flynn's yes. Say it to Claude in any chat: \"yes, {id} is {r} set up again\".\n"
            ),
            None if !others.is_empty() => format!(
                "{name} is on FlynnOS's list ({id}) and waits for Flynn's yes.\n\
                 {} waits with the same identity and other details: check the address before saying yes.\n",
                others.join(", ")
            ),
            None => waits(name, id),
        })
    }
}

fn waits(name: &str, id: &str) -> String {
    format!(
        "{name} is on FlynnOS's list ({id}) and waits for Flynn's yes.\n\
         Say it to Claude in any chat: \"yes, use {name}\".\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_portal_api::SetupDesk;
    use flynnos_tron::TronConfig;

    fn desk(name: &str) -> Desk<MemStore> {
        let dir = std::env::temp_dir().join(format!("setup-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("id.pub"), "ssh-ed25519 AAAAsynthetic flynnos\n").unwrap();
        let zone = flynnos_platform::HomeZone::default();
        let tron = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&zone).unwrap(),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_796_472_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        Desk {
            tron: Arc::new(tron),
            reach: Arc::new(Reach::with_carry(
                &dir,
                Arc::new(flynnos_devices::reach::SystemCarry),
            )),
            joining: Mutex::new(()),
        }
    }

    fn form(name: &str, key: &str) -> Vec<(String, String)> {
        [
            ("name", name),
            ("job", "test bench"),
            ("system", "Synthetic Linux 1 (one)"),
            ("login", "claude"),
            ("address", "bench.local"),
            ("address", ""),
            ("host_key", key),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into()
    }

    #[test]
    fn the_script_names_this_host_and_only_the_public_key() {
        let s = desk("script").script("https://portal.example").unwrap();
        assert!(s.contains("ORIGIN='https://portal.example'"));
        assert!(s.contains("KEY='ssh-ed25519 AAAAsynthetic flynnos'"));
        assert!(!s.contains("@ORIGIN@") && !s.contains("@KEY@") && !s.contains("PRIVATE"));
    }

    #[test]
    fn a_device_joins_once_and_waits() {
        let d = desk("join");
        let says = d.join(&form("bench", "ssh-ed25519 AAAA1")).unwrap();
        assert!(says.contains("(DV-1) and waits"), "{says}");
        // run again: the same row
        let says = d.join(&form("bench", "ssh-ed25519 AAAA1")).unwrap();
        assert!(says.contains("DV-1"), "{says}");
        // wiped: a new identity is a new row that says so
        let says = d.join(&form("bench", "ssh-ed25519 AAAA2")).unwrap();
        assert!(says.contains("DV-2"), "{says}");
        d.tron.reader().read(|v, _| {
            let l: Vec<&ItemState> = v.items.values().filter(|i| i.kind == DEVICE).collect();
            assert_eq!(l.len(), 2);
            assert!(l.iter().all(|i| field(i, "state") == "waiting"));
            assert!(field(l[1], "notes").contains("DV-1 has the same name"));
            assert_eq!(l[0].fields["addresses"], json!(["bench.local"]));
        });
        // the list cannot be filled up
        for n in 3..=10 {
            d.join(&form(
                &format!("bench {n}"),
                &format!("ssh-ed25519 AAAA{n}"),
            ))
            .unwrap();
        }
        assert!(d.join(&form("more", "ssh-ed25519 AAAA99")).is_err());
    }

    const REAL_KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEes/YKi+hfQyEN1HK0vQtAc8a8kroYoi40mxRvsWM1s";

    /// The bench's join, saying it is also at `a`.
    fn at(a: &str) -> Vec<(String, String)> {
        let mut f = form("bench", REAL_KEY);
        f.push(("address".into(), a.into()));
        f
    }

    /// Id, state and addresses of every device not voided.
    fn devices(d: &Desk<MemStore>) -> Vec<(String, String, Value)> {
        d.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == DEVICE && !i.voided)
                .map(|i| {
                    (
                        flynnos_items::ids::display(i.id),
                        field(i, "state").to_owned(),
                        i.fields["addresses"].clone(),
                    )
                })
                .collect()
        })
    }

    fn notes(d: &Desk<MemStore>) -> Vec<String> {
        d.tron.reader().read(|v, _| {
            v.items
                .values()
                .filter(|i| i.kind == DEVICE)
                .map(|i| field(i, "notes").to_owned())
                .collect()
        })
    }

    fn accept(d: &Desk<MemStore>, id: &str, replaces: Option<&str>) {
        let ops = d
            .tron
            .reader()
            .read(|v, _| flynnos_tron::device_accept::accept_ops(v, id, replaces))
            .unwrap()
            .1;
        let me = Principal::web_owner("flynn", "portal:1", "pk-synthetic");
        let plan = d.tron.plan(&me, &ops, None).unwrap();
        d.tron
            .apply(&me, plan.n, &format!("k-synthetic-accept-{id}"))
            .unwrap();
    }

    #[test]
    fn a_new_address_waits_for_a_yes_instead_of_being_dropped() {
        let d = desk("moved");
        d.join(&at("192.0.2.2")).unwrap();
        accept(&d, "DV-1", None);
        // ready and moved: the ready record keeps its address until a yes
        let says = d.join(&at("192.0.2.3")).unwrap();
        assert!(says.contains("DV-2 waits"), "{says}");
        assert!(says.contains("DV-1 set up again"), "{says}");
        let l = devices(&d);
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(l[0].1, "ready");
        assert_eq!(l[0].2, json!(["bench.local", "192.0.2.2"]));
        assert_eq!(l[1].1, "waiting");
        assert_eq!(l[1].2, json!(["bench.local", "192.0.2.3"]));
        // the same line again adds nothing
        let says = d.join(&at("192.0.2.3")).unwrap();
        assert!(says.contains("DV-2"), "{says}");
        assert_eq!(devices(&d), l);
        // and the yes is the accept with replaces
        accept(&d, "DV-2", Some("DV-1"));
        assert_eq!(devices(&d)[0].2, json!(["bench.local", "192.0.2.3"]));
    }

    #[test]
    fn a_device_set_up_again_on_port_22_does_not_keep_the_old_port() {
        let d = desk("port");
        let on = |p: &str| {
            let mut f = form("bench", REAL_KEY);
            f.push(("port".into(), p.into()));
            f
        };
        let port = |d: &Desk<MemStore>| {
            d.tron.reader().read(|v, _| {
                let it = v.items.values().find(|i| i.kind == DEVICE).unwrap();
                it.fields.get("port").and_then(Value::as_u64)
            })
        };
        d.join(&on("2222")).unwrap();
        assert!(notes(&d)[0].contains("2222 as its SSH port"));
        accept(&d, "DV-1", None);
        assert_eq!(port(&d), Some(2222));
        // the same port, or a line that could not tell: nothing new
        for f in [on("2222"), form("bench", REAL_KEY)] {
            assert!(d.join(&f).unwrap().contains("already"));
        }
        // SSH is on 22 now: that waits for a yes, and the yes takes it over
        let says = d.join(&on("22")).unwrap();
        assert!(says.contains("DV-2 waits"), "{says}");
        assert_eq!(port(&d), Some(2222));
        accept(&d, "DV-2", Some("DV-1"));
        assert_eq!(port(&d), Some(22));
    }

    #[test]
    fn a_waiting_record_somebody_changed_is_not_replaced() {
        let d = desk("kept");
        d.join(&at("192.0.2.1")).unwrap();
        let who = Principal::connector("device-setup", "setup-line");
        let ops = json!([{"op": "update", "id": "DV-1", "expected_version": "v:1",
            "set": {"notes": "synthetic"}, "reason": "synthetic check"}]);
        let plan = d.tron.plan(&who, &ops, None).unwrap();
        d.tron.apply(&who, plan.n, "k-synthetic-note").unwrap();
        let says = d.join(&at("192.0.2.2")).unwrap();
        assert!(says.contains("(DV-2)") && says.contains("DV-1"), "{says}");
        assert_eq!(notes(&d)[0], "synthetic");
        assert_eq!(devices(&d)[0].2, json!(["bench.local", "192.0.2.1"]));
    }

    #[test]
    fn a_second_join_with_the_same_key_never_voids_the_first_waiting_record() {
        let d = desk("second");
        d.join(&at("192.0.2.1")).unwrap();
        d.join(&at("192.0.2.66")).unwrap();
        let waiting = |id: &str, a: &str| {
            (
                id.to_owned(),
                "waiting".to_owned(),
                json!(["bench.local", a]),
            )
        };
        assert_eq!(
            devices(&d),
            [waiting("DV-1", "192.0.2.1"), waiting("DV-2", "192.0.2.66")]
        );
        let n = notes(&d);
        assert!(
            n[1].contains("DV-1 also waits with the same host key")
                && n[1].contains("Check the address before accepting"),
            "{n:?}"
        );
        // a yes by name does not pick one of them
        let e = d
            .tron
            .reader()
            .read(|v, _| flynnos_tron::device_accept::accept_ops(v, "bench", None))
            .unwrap_err();
        assert!(e.0 == "conflict" && e.1.contains("give the id"), "{e:?}");
    }

    /// A join under `name` with the bench's key, `tail` added to it, at a new
    /// address.
    fn respelled(name: &str, tail: &str) -> Vec<(String, String)> {
        let mut f = form(name, &format!("{REAL_KEY}{tail}"));
        f.push(("address".into(), "192.0.2.66".into()));
        f
    }

    const NOT_A_KEY: &str = "a host key is its type and the key";

    #[test]
    fn a_key_with_a_comment_appended_is_refused_at_the_door() {
        let d = desk("comment-ready");
        d.join(&at("192.0.2.1")).unwrap();
        accept(&d, "DV-1", None);
        let before = devices(&d);
        let e = d
            .join(&respelled("bench", " synthetic-comment"))
            .unwrap_err();
        assert!(e.contains(NOT_A_KEY), "{e}");
        assert_eq!(devices(&d), before);
    }

    #[test]
    fn a_key_with_a_comment_appended_under_another_name_is_refused_and_leaves_no_record() {
        let d = desk("comment-waiting");
        d.join(&at("192.0.2.1")).unwrap();
        let before = devices(&d);
        let e = d
            .join(&respelled("other", " synthetic-comment"))
            .unwrap_err();
        assert!(e.contains(NOT_A_KEY), "{e}");
        assert_eq!(devices(&d), before);
    }

    #[test]
    fn another_spelling_of_the_same_key_still_gets_the_clash_note() {
        let d = desk("padded");
        d.join(&at("192.0.2.1")).unwrap();
        d.join(&respelled("other", "=")).unwrap();
        let n = notes(&d);
        assert!(
            n[1].contains("DV-1 also waits with the same host key"),
            "{n:?}"
        );
    }

    #[test]
    fn a_flood_of_new_addresses_stops_at_the_waiting_limit() {
        let d = desk("flood");
        d.join(&at("192.0.2.1")).unwrap();
        accept(&d, "DV-1", None);
        for n in 0..WAITING_MAX {
            d.join(&at(&format!("192.0.2.{}", n + 2))).unwrap();
        }
        let full = devices(&d);
        assert_eq!(full.len(), WAITING_MAX + 1);
        for n in 100..103 {
            assert!(d.join(&at(&format!("192.0.2.{n}"))).is_err());
        }
        // one that is listed already is still answered, and writes nothing
        d.join(&at("192.0.2.2")).unwrap();
        assert_eq!(devices(&d), full);
    }

    #[test]
    fn what_the_setup_line_sends_is_all_the_page_can_show() {
        // the shapes the script makes: two words from the host key file, a
        // name up to its limit, the longest job, eight addresses
        let d = desk("shown");
        let key =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEes/YKi+hfQyEN1HK0vQtAc8a8kroYoi40mxRvsWM1s";
        let mut f = form(&"b".repeat(NAME_MAX), key);
        f.retain(|(k, _)| k != "address");
        for n in 1..=9 {
            f.push(("address".into(), format!("192.0.2.{n}")));
        }
        f.push(("address".into(), "bench.local".into()));
        d.join(&f).unwrap();
        d.tron.reader().read(|v, _| {
            let it = v.items.values().find(|i| i.kind == DEVICE).unwrap();
            assert_eq!(it.fields["addresses"].as_array().unwrap().len(), 8);
            flynnos_tron::device_accept::fully_shown(it).unwrap();
        });
    }

    #[test]
    fn a_refused_join_names_the_field_and_the_rule() {
        let d = desk("named");
        let mut f = form("bench two", "ssh-ed25519 AAAA2");
        for (k, v) in f.iter_mut() {
            if k == "job" {
                *v = "x".repeat(JOB_MAX + 1);
            }
        }
        let e = d.join(&f).unwrap_err();
        assert!(e.contains("job") && e.contains("most is 60"), "{e}");
        for (k, v) in f.iter_mut() {
            if k == "job" {
                *v = "lab: bench; probe".into();
            }
        }
        let e = d.join(&f).unwrap_err();
        assert!(e.contains("job") && e.contains("';'"), "{e}");
        // dots, colons and commas are fine in the job
        for (k, v) in f.iter_mut() {
            if k == "job" {
                *v = "lab v2.1: bench, probe".into();
            }
        }
        d.join(&f).unwrap();
    }

    #[test]
    fn strange_signs_are_refused() {
        let d = desk("strange");
        assert!(d.join(&form("a'; reboot; '", "ssh-ed25519 AAAA1")).is_err());
        assert!(d.join(&form("bench", "ssh-ed25519 AAAA1\nx")).is_err());
        assert!(d.join(&form("DV-3", "ssh-ed25519 AAAA1")).is_err());
        assert!(
            d.join(&form(&"a ".repeat(30), "ssh-ed25519 AAAA1"))
                .is_err()
        );
        let q = |n: &str| vec![("name".to_owned(), n.to_owned())];
        assert!(d.card("https://portal.example", &q("a'b")).is_err());
        let c = d.card("https://portal.example", &q("Shop Pi 5")).unwrap();
        assert!(c.starts_with("#cloud-config\n") && c.contains("\nhostname: \"shop-pi-5\"\n"));
        assert!(
            c.contains("\n  - name: claude\n    shell: /bin/bash\n"),
            "{c}"
        );
    }
}
