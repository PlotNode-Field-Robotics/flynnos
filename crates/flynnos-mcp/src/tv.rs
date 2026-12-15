//! The `tv` tool (FT-756): show something on one of Flynn's screens (a TV
//! with the FlynnOS TV app) from any chat, and pair a new screen.
//!
//! `flynnos_devices::tv` holds the program that runs on ARCADE: it talks to
//! the screen over TLS, trusting only the certificate its record names
//! (`screen_pin`), with the key set at pairing, which never leaves ARCADE.
//! Home Assistant (the screen's `ha_entity`) wakes it and, at pairing, opens
//! the app's pairing window and reads its certificate over ADB. The kernel
//! records every show before it is sent; what was shown is not kept, only
//! what kind of thing it was.

use crate::core::{Core, Ident};
use crate::reach::{is_screen, machine, ready_machines, system_of, text};
use crate::result::{error, read_ok};
use flynnos_devices::plugin::Scope;
use flynnos_devices::reach::Machine;
use flynnos_devices::tv::{self, Show};
use flynnos_ha::Ha;
use flynnos_items::model::ItemState;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::time::Duration;

/// How long the program on ARCADE may take for one call.
const TIMEOUT: Duration = Duration::from_secs(50);
/// How long Home Assistant may take, all its requests together.
const HA_LIMIT: Duration = Duration::from_secs(30);

fn bad(m: impl Into<String>) -> CallToolResult {
    error("invalid_argument", m, json!({}), &[])
}

/// A screen of the list, as the program needs it.
struct Screen {
    id: String,
    name: String,
    host: String,
    port: u16,
    pin: String,
    entity: String,
}

fn screen_of(it: &ItemState) -> Screen {
    let m = machine(it);
    Screen {
        host: m.addresses.first().cloned().unwrap_or_default(),
        port: it
            .fields
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or(tv::PORT),
        pin: text(it, "screen_pin").to_owned(),
        entity: text(it, "ha_entity").to_owned(),
        id: m.id,
        name: m.name,
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// ARCADE itself: the program runs there, where the keys are.
    fn arcade(&self) -> Result<Machine, CallToolResult> {
        self.store
            .read(|v, _| {
                ready_machines(v)
                    .into_iter()
                    .find(|m| m.addresses.iter().any(|a| a == "localhost"))
            })
            .ok_or_else(|| {
                error(
                    "illegal_state",
                    "ARCADE itself is not on the device list (a ready device with the address localhost), and the tv tool runs there",
                    json!({}),
                    &[],
                )
            })
    }

    /// Home Assistant, when this FlynnOS holds its key.
    fn home_assistant_open(&self) -> Result<(Machine, Ha), CallToolResult> {
        let Some(key) = &self.ha_key else {
            return Err(error(
                "not_supported",
                "this FlynnOS has no way to Home Assistant: only the service on ARCADE holds the key",
                json!({}),
                &[],
            ));
        };
        let Some(m) = self.store.read(|v, _| {
            ready_machines(v).into_iter().find(|m| {
                system_of(v, &m.id)
                    .to_lowercase()
                    .contains("home assistant")
            })
        }) else {
            return Err(error(
                "not_found",
                "no ready device on the list runs Home Assistant (its system says so)",
                json!({}),
                &[],
            ));
        };
        match Ha::open(&m.addresses, key, HA_LIMIT) {
            Ok(h) => Ok((m, h)),
            Err(f) => Err(error(
                "unavailable",
                format!("Home Assistant did not answer: {}", f.message),
                json!({"device": m.id}),
                &[],
            )),
        }
    }

    /// The ready screens, and the one `name` means (the only one, without a name).
    fn find_screen(&self, name: Option<&str>) -> Result<Screen, CallToolResult> {
        let (all, waiting) = self.store.read(|v, _| {
            let listed = |it: &&ItemState| {
                it.kind == flynnos_records::kinds::DEVICE
                    && it.closed.is_none()
                    && !it.voided
                    && is_screen(it)
            };
            let all: Vec<Screen> = v
                .items
                .values()
                .filter(listed)
                .filter(|it| text(it, "state") == "ready")
                .map(screen_of)
                .collect();
            let waiting: Vec<String> = v
                .items
                .values()
                .filter(listed)
                .filter(|it| text(it, "state") == "waiting")
                .map(|it| format!("{} {}", machine(it).id, text(it, "name")))
                .collect();
            (all, waiting)
        });
        let list: Vec<String> = all.iter().map(|s| format!("{} {}", s.id, s.name)).collect();
        let mut hits: Vec<Screen> = match name {
            None => all,
            Some(n) => all
                .into_iter()
                .filter(|s| s.id.eq_ignore_ascii_case(n) || s.name.eq_ignore_ascii_case(n))
                .collect(),
        };
        if hits.len() == 1 {
            return Ok(hits.remove(0));
        }
        let why = match (list.is_empty(), hits.is_empty()) {
            (true, _) if !waiting.is_empty() => {
                "no screen is ready yet: one waits for Flynn's yes (the Portal's Devices page)"
            }
            (true, _) => "no screen is on the device list yet: pair one with do pair",
            (_, true) => "no ready screen is called that",
            _ => "there are several screens: say which one as screen",
        };
        Err(error(
            "not_found",
            why,
            json!({"screens": list, "waiting": waiting}),
            &[],
        ))
    }

    /// Run the program on ARCADE with `req`, and read its one line.
    fn tv_run(&self, home: &Machine, req: &Value) -> Result<Value, CallToolResult> {
        let reach = self.reach.as_ref().expect("the door checked it");
        let now = self.tron.reader().now_ms();
        let raw = reach
            .ask(home, now, tv::PROGRAM, req.to_string().as_bytes(), TIMEOUT)
            .map_err(|f| self.trouble(home, None, &f))?;
        tv::read(&raw).ok_or_else(|| {
            error(
                "unavailable",
                "the sender on ARCADE gave no answer that could be read",
                json!({}),
                &[],
            )
        })
    }

    /// The `tv` tool.
    pub(crate) fn tv(&self, args: &Value, who: &Ident) -> CallToolResult {
        if let Some(r) = self.device_door(who, Scope::Write) {
            return r;
        }
        let what = args["do"].as_str().unwrap_or("");
        let get = |k: &str| args[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        if what == "list" {
            return match self.find_screen(None) {
                Ok(s) => read_ok(json!({"screens": [{"id": s.id, "name": s.name}]})),
                Err(r) => match r.structured_content.as_ref().map(|c| &c["error"]) {
                    Some(e) if e["screens"].as_array().is_some_and(|l| !l.is_empty()) => {
                        read_ok(json!({"screens": e["screens"], "waiting": e["waiting"]}))
                    }
                    Some(e) => read_ok(json!({"screens": [], "waiting": e["waiting"],
                        "note": "pair a screen with do pair: it needs the TV's Home Assistant player and its address"})),
                    None => r,
                },
            };
        }
        let actor = match self.writer("tv", who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        if what == "pair" {
            return self.tv_pair(args, &actor);
        }
        let show = match what {
            "status" => Show::Ping,
            "show" => {
                let item = match get("item") {
                    Some(id) => match self.item_text(id) {
                        Ok(t) => Some(t),
                        Err(r) => return r,
                    },
                    None => None,
                };
                match tv::show(
                    get("text").or(item.as_deref()),
                    get("url"),
                    get("youtube"),
                    args["width"].as_u64(),
                    args["bare"] == true,
                    args["fit"] == true,
                ) {
                    Ok(s) => s,
                    Err(e) => return bad(e),
                }
            }
            "home" => Show::Home,
            "rest" => match get("url") {
                Some(u) => match tv::rest(
                    u,
                    args["width"].as_u64(),
                    args["bare"] == true,
                    args["fit"] == true,
                ) {
                    Ok(s) => s,
                    Err(e) => return bad(e),
                },
                None => return bad("rest needs url: the page the screen shows while it rests"),
            },
            _ => return bad("do is list, show, status, home, rest or pair"),
        };
        let s = match self.find_screen(get("screen")) {
            Ok(s) => s,
            Err(r) => return r,
        };
        let home = match self.arcade() {
            Ok(h) => h,
            Err(r) => return r,
        };

        // a show changes what is on the screen: recorded first, with why
        let p = self.principal(&actor);
        let record = if matches!(show, Show::Ping) {
            None
        } else {
            let Some(why) = get("why") else {
                return bad("say why; it is recorded (what was shown is not)");
            };
            match self.tron.sent_intent(
                &p,
                &s.id,
                &format!("tv.{}", show.kind()),
                &show.label(),
                why,
            ) {
                Ok(no) => Some(no),
                Err(e) => {
                    return error(
                        "unavailable",
                        format!("it could not be recorded ({e}), so nothing was shown"),
                        json!({"screen": s.id}),
                        &[],
                    );
                }
            }
        };
        let done = |ok: Option<bool>, says: &str| {
            if let Some(no) = record {
                self.tron.sent_outcome(&p, no, ok, says);
            }
        };
        let req = show.request(&s.host, s.port, &s.pin);
        let mut woke = false;
        let mut a = match self.tv_run(&home, &req) {
            Ok(a) => a,
            Err(r) => {
                done(Some(false), "ARCADE could not run the sender");
                return r;
            }
        };
        // no answer: the stick may be asleep; Home Assistant wakes it, then once more
        if a["ok"] != true
            && a["unreachable"] == true
            && !s.entity.is_empty()
            && let Ok((_, ha)) = self.home_assistant_open()
            && ha
                .rest(
                    "POST",
                    "/api/services/media_player/turn_on",
                    Some(&json!({"entity_id": s.entity})),
                )
                .is_ok()
        {
            woke = true;
            std::thread::sleep(Duration::from_secs(4));
            if let Ok(b) = self.tv_run(&home, &req) {
                a = b;
            }
        }
        let ok = a["ok"] == true;
        let said = a["error"].as_str().unwrap_or("").to_owned();
        done(Some(ok), if ok { "shown" } else { &said });
        if !ok {
            let mut m = if said.is_empty() {
                "the screen said no".to_owned()
            } else {
                said
            };
            if a["unreachable"] == true {
                m.push_str(if woke {
                    ". Home Assistant was asked to wake it and it still did not answer: the TV or the stick may be off at the wall"
                } else {
                    ". It could not be woken through Home Assistant"
                });
            }
            return error(
                "unavailable",
                m,
                json!({"screen": s.id, "record": record, "untrusted_device_data": true}),
                &[],
            );
        }
        let mut o = json!({"screen": s.id, "name": s.name});
        if let Some(no) = record {
            o["record"] = json!(no);
        }
        if woke {
            o["woke"] = json!("it was asleep; Home Assistant woke it");
        }
        for k in [
            "drawn_ms",
            "total_ms",
            "front",
            "resting",
            "css_width",
            "api",
        ] {
            if !a[k].is_null() {
                o[k] = a[k].clone();
            }
        }
        read_ok(o)
    }

    /// An item as plain text for the screen: its title and its body.
    fn item_text(&self, id: &str) -> Result<String, CallToolResult> {
        let schema = self.store.schema();
        let Ok(no) = flynnos_items::plan::parse_id(&**schema, id) else {
            return Err(bad("item is an id like FT-12"));
        };
        self.store
            .read(|v, _| {
                v.items.get(&no).filter(|it| !it.voided).map(|it| {
                    let title = ["subject", "title", "name"]
                        .iter()
                        .map(|f| text(it, f))
                        .find(|t| !t.is_empty())
                        .unwrap_or("");
                    let body = ["body", "text", "description", "md", "notes"]
                        .iter()
                        .map(|f| text(it, f))
                        .find(|t| !t.is_empty())
                        .unwrap_or("");
                    tv::item_text(&id.to_uppercase(), title, body)
                })
            })
            .ok_or_else(|| error("not_found", format!("no item {id}"), json!({}), &[]))
    }

    /// Pair a new screen: open the app's pairing window over ADB, read its
    /// certificate, hand it a key, and put it on the list as waiting.
    fn tv_pair(&self, args: &Value, actor: &flynnos_items::model::Actor) -> CallToolResult {
        let get = |k: &str| args[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        let (Some(name), Some(entity), Some(host)) = (get("name"), get("entity"), get("address"))
        else {
            return bad(
                "pair needs name (what Flynn calls the TV), entity (its Home Assistant media_player) and address (on the home network)",
            );
        };
        if !flynnos_records::is_media_player(entity) {
            return bad(
                "entity is a Home Assistant media player, like media_player.fire_tv_living_room",
            );
        }
        if !tv::is_host(host) {
            return bad("address is a host name or an IP address");
        }
        let home = match self.arcade() {
            Ok(h) => h,
            Err(r) => return r,
        };
        let (_, ha) = match self.home_assistant_open() {
            Ok(h) => h,
            Err(r) => return r,
        };
        let a = match self.tv_run(&home, &json!({"do": "pair_prepare"})) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let Some(code) = a["code"].as_str().filter(|c| tv::is_code(c)) else {
            return error(
                "unavailable",
                "ARCADE could not start a pairing",
                json!({}),
                &[],
            );
        };
        let adb = |cmd: String| -> Result<String, String> {
            ha.rest(
                "POST",
                "/api/services/androidtv/adb_command",
                Some(&json!({"entity_id": entity, "command": cmd})),
            )
            .map_err(|f| f.message)?;
            let st = ha
                .rest("GET", &format!("/api/states/{entity}"), None)
                .map_err(|f| f.message)?;
            Ok(st["attributes"]["adb_response"]
                .as_str()
                .unwrap_or("")
                .to_owned())
        };
        let _ = adb(format!("logcat -c; {}", tv::open_pairing(code)));
        std::thread::sleep(Duration::from_secs(3));
        let log = match adb(tv::READ_PIN.to_owned()) {
            Ok(l) => l,
            Err(e) => {
                return error(
                    "unavailable",
                    format!("Home Assistant could not reach the TV over ADB: {e}"),
                    json!({}),
                    &[],
                );
            }
        };
        let Some(pin) = tv::pin_from_log(&log) else {
            return error(
                "unavailable",
                "the TV app did not open pairing: is the FlynnOS TV app installed and is the stick on? (It needs ADB in Home Assistant's Android TV integration.)",
                json!({}),
                &[],
            );
        };
        let req = json!({"do": "pair", "host": host, "port": tv::PORT, "pin": pin, "code": code});
        let a = match self.tv_run(&home, &req) {
            Ok(a) => a,
            Err(r) => return r,
        };
        if a["ok"] != true {
            return error(
                "unavailable",
                a["error"].as_str().unwrap_or("pairing failed").to_owned(),
                json!({}),
                &[],
            );
        }
        let op = json!({"op": "create", "kind": "device", "fields": {
            "name": name, "reach": "screen", "job": "a screen for the tv tool",
            "addresses": [host], "port": tv::PORT, "screen_pin": pin, "ha_entity": entity}});
        let p = self.principal(actor);
        let made = self
            .tron
            .plan(&p, &json!([op]), None)
            .map_err(|r| {
                r.problems
                    .first()
                    .map_or("refused".to_owned(), |x| x.message.clone())
            })
            .and_then(|plan| {
                self.tron
                    .apply(&p, plan.n, &format!("tv-pair-{}", &pin[..16]))
                    .map(|_| ())
                    .map_err(|_| "it changed at the same moment; try again".to_owned())
            });
        if let Err(m) = made {
            return error(
                "conflict",
                format!("the screen is paired, but its record could not be made: {m}"),
                json!({}),
                &[],
            );
        }
        read_ok(
            json!({"paired": name, "state": "waiting", "screen_pin": pin,
            "next": "Flynn approves it on the Portal's Devices page (or says yes here, then device accept); until then nothing is shown on it"}),
        )
    }
}
