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

use crate::blobs::{ReadErr, base64_encode};
use crate::core::{Core, Ident};
use crate::reach::{is_screen, machine, ready_machines, text};
use crate::result::{error, read_ok};
use flynnos_devices::plugin::Scope;
use flynnos_devices::reach::Machine;
use flynnos_devices::tv::{self, Show};
use flynnos_ha::Ha;
use flynnos_items::model::ItemState;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::time::Duration;

/// How long the program on ARCADE may take for one call (pairing).
const TIMEOUT: Duration = Duration::from_secs(50);
/// A whole show, a wake and a second try included, stays under this.
const SHOW_LIMIT: Duration = Duration::from_secs(45);
/// The first try of a show; a screen that is asleep fails in about 8 s.
const FIRST_TRY: Duration = Duration::from_secs(25);
/// After Home Assistant was asked to wake a screen.
const WAKE_WAIT: Duration = Duration::from_secs(4);
/// A picture or PDF page is carried to ARCADE and drawn there first: its
/// first try, and the whole show.
const FILE_FIRST_TRY: Duration = Duration::from_secs(45);
const FILE_LIMIT: Duration = Duration::from_secs(55);
/// How long Home Assistant may take, all its requests together.
const HA_LIMIT: Duration = Duration::from_secs(30);
/// ... and to wake a screen in the middle of a show.
const HA_WAKE_LIMIT: Duration = Duration::from_secs(6);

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

/// What FlynnOS last put on screen `id` (`DV-12`), and when (ms): the
/// newest recorded show, home or rest the screen said it did (FT-997). The
/// record holds the show's label (its kind and size, a page's host), never
/// its words.
fn last_shown(v: &flynnos_items::model::View, id: &str) -> Option<(String, i64)> {
    let done: std::collections::BTreeSet<u64> = v
        .device_actions
        .values()
        .filter(|d| d.rec.phase == "outcome" && d.rec.ok == Some(true))
        .filter_map(|d| d.rec.intent)
        .collect();
    v.device_actions
        .values()
        .filter(|d| {
            d.rec.phase == "intent" && d.rec.device == id && d.rec.action.starts_with("tv.")
        })
        .filter(|d| done.contains(&d.no))
        .max_by_key(|d| (d.meta.t, d.no))
        .map(|d| {
            let what = d
                .rec
                .args
                .as_ref()
                .and_then(|a| a["command"].as_str())
                .unwrap_or(&d.rec.action)
                .chars()
                .take(120)
                .collect();
            (what, d.meta.t)
        })
}

/// One line for a status answer (FT-997): whether it answers, whether the
/// FlynnOS app is in front, and whether it rests.
fn status_say(name: &str, a: &Value, woke: bool, shown_before: bool) -> String {
    let mut s = format!("{name} answers");
    if woke {
        s.push_str(" (it was asleep; Home Assistant woke it)");
    }
    s.push_str(match (a["front"].as_bool(), a["resting"].as_bool()) {
        (Some(true), Some(true)) => "; the FlynnOS app is in front, resting (nothing of ours is showing)",
        (Some(true), _) if shown_before => "; the FlynnOS app is in front, showing what was last sent",
        (Some(true), _) => "; the FlynnOS app is in front",
        (Some(false), _) => {
            "; the FlynnOS app is not in front: the TV is in another app or its screen is off, so a show would bring the app forward"
        }
        _ => "",
    });
    if !shown_before {
        s.push_str("; nothing was shown on it through FlynnOS yet");
    }
    s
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
    fn home_assistant_open(&self, limit: Duration) -> Result<(Machine, Ha), CallToolResult> {
        let Some(key) = &self.ha_key else {
            return Err(error(
                "not_supported",
                "this FlynnOS has no way to Home Assistant: only the service on ARCADE holds the key",
                json!({}),
                &[],
            ));
        };
        let (m, open) = self.ha_connect(key, limit)?;
        match open {
            Ok(h) => Ok((m, h)),
            Err(f) => Err(error(
                "unavailable",
                format!("Home Assistant did not answer: {}", f.message),
                json!({"device": m.id}),
                &[],
            )),
        }
    }

    /// The ready screens, and the waiting ones as "DV-n name".
    fn screens(&self) -> (Vec<Screen>, Vec<String>) {
        self.store.read(|v, _| {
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
        })
    }

    /// The ready screen `name` means (the only one, without a name).
    fn find_screen(&self, name: Option<&str>) -> Result<Screen, CallToolResult> {
        let (all, waiting) = self.screens();
        let list: Vec<String> = all.iter().map(|s| format!("{} {}", s.id, s.name)).collect();
        let mut hits: Vec<Screen> = match name {
            None => all,
            Some(n) => all
                .into_iter()
                .filter(|s| s.id.eq_ignore_ascii_case(n) || s.name.eq_ignore_ascii_case(n))
                .collect(),
        };
        if hits.len() == 1 {
            let s = hits.remove(0);
            if s.host.is_empty() {
                return Err(error(
                    "illegal_state",
                    format!("{} has no address on the device list: pair it again", s.id),
                    json!({"screen": s.id}),
                    &[],
                ));
            }
            return Ok(s);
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
    fn tv_run(
        &self,
        home: &Machine,
        req: &mut Value,
        limit: Duration,
    ) -> Result<Value, CallToolResult> {
        let reach = self.reach.as_ref().expect("the door checked it");
        let now = self.tron.reader().now_ms();
        // the program gives up a little before ARCADE is given up on
        req["limit_s"] = json!(limit.as_secs().saturating_sub(3).max(1));
        let raw = reach
            .ask(home, now, tv::PROGRAM, req.to_string().as_bytes(), limit)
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
        let what = args["do"].as_str().unwrap_or("");
        let scope = if what == "list" {
            Scope::Read
        } else {
            Scope::Write
        };
        if let Some(r) = self.device_door(who, scope) {
            return r;
        }
        let get = |k: &str| args[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        if what == "list" {
            let (ready, waiting) = self.screens();
            let screens: Vec<Value> = ready
                .iter()
                .map(|s| json!({"id": s.id, "name": s.name}))
                .collect();
            let mut o = json!({"screens": screens, "waiting": waiting});
            if ready.is_empty() && waiting.is_empty() {
                o["note"] = json!(
                    "pair a screen with do pair: it needs the TV's Home Assistant player and its address"
                );
            }
            return read_ok(o);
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
            "show" if get("file").is_some() => {
                if ["text", "item", "url", "youtube"]
                    .iter()
                    .any(|k| get(k).is_some())
                {
                    return bad("show takes one of text, item, url, youtube or file");
                }
                match self.tv_file(get("file").unwrap_or(""), &args["page"], who) {
                    Ok(s) => s,
                    Err(r) => return r,
                }
            }
            "show" => {
                let item = match get("item") {
                    Some(id) => match self.item_text(id) {
                        Ok(t) => Some((id.to_uppercase(), t)),
                        Err(r) => return r,
                    },
                    None => None,
                };
                if item.is_some() && get("text").is_some() {
                    return bad("show takes one of text, item, url or youtube");
                }
                match tv::show(
                    get("text").or(item.as_ref().map(|(_, t)| t.as_str())),
                    get("url"),
                    get("youtube"),
                    args["width"].as_u64(),
                    args["bare"] == true,
                    args["fit"] == true,
                ) {
                    Ok(Show::Text(text)) if item.is_some() => Show::Item {
                        id: item.map(|(id, _)| id).unwrap_or_default(),
                        text,
                    },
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
        let mut req = show.request(&s.host, s.port, &s.pin);
        let mut woke = false;
        let start = std::time::Instant::now();
        let (first, whole) = if matches!(show, Show::Picture { .. } | Show::Pdf { .. }) {
            (FILE_FIRST_TRY, FILE_LIMIT)
        } else {
            (FIRST_TRY, SHOW_LIMIT)
        };
        let mut a = match self.tv_run(&home, &mut req, first) {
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
            && let Ok((_, ha)) = self.home_assistant_open(HA_WAKE_LIMIT)
            && ha
                .rest(
                    "POST",
                    "/api/services/media_player/turn_on",
                    Some(&json!({"entity_id": s.entity})),
                )
                .is_ok()
        {
            woke = true;
            std::thread::sleep(WAKE_WAIT);
            let left = whole.saturating_sub(start.elapsed());
            if left >= Duration::from_secs(8)
                && let Ok(b) = self.tv_run(&home, &mut req, left)
            {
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
            // the TV is fine, the page is not: not drawn, and sending it again will not help (FT-762)
            if flynnos_devices::tv::page_failed(&m) {
                m.push_str(". Nothing was drawn. Check the address loads from the TV's network: .local names do not resolve on a Fire TV; use the box's address and the port it really listens on");
                return error(
                    "invalid_argument",
                    m,
                    json!({"screen": s.id, "record": record, "page_failed": true,
                        "untrusted_device_data": true}),
                    &[],
                );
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
        // FT-997: plain names; the app's own words are kept for a show
        let ping = what == "status";
        for (k, name) in [
            ("page", "page"),
            ("pages", "pages"),
            ("drawn_ms", "drawn_ms"),
            ("total_ms", "total_ms"),
            ("front", if ping { "app_in_front" } else { "front" }),
            ("resting", "resting"),
            ("css_width", "css_width"),
            ("api", if ping { "app_api_level" } else { "api" }),
        ] {
            if !a[k].is_null() {
                o[name] = a[k].clone();
            }
        }
        if ping {
            o["answers"] = json!(true);
            let last = self.store.read(|v, _| last_shown(v, &s.id));
            if let Some((what, at)) = &last {
                o["last_shown"] = json!({"what": what, "at": self.local(*at)});
            }
            o["say"] = json!(status_say(&s.name, &a, woke, last.is_some()));
        }
        read_ok(o)
    }

    /// A stored file for the screen: `file` names its blob, `page` a PDF's page.
    fn tv_file(&self, file: &str, page: &Value, who: &Ident) -> Result<Show, CallToolResult> {
        if let Some(scope) = who.missing_scope(false) {
            return Err(error(
                "not_permitted",
                format!("reading a stored file needs the {scope} scope"),
                json!({"needs_scope": scope}),
                &[],
            ));
        }
        let hex = file
            .strip_prefix("flynn://blob/")
            .or_else(|| file.strip_prefix("blob:"))
            .unwrap_or(file);
        let hex = hex.strip_prefix("sha256:").unwrap_or(hex);
        if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(bad(
                "file is a stored file's blob id, like blob:sha256:<64 hex> (upload gives one; get on an item lists its files)",
            ));
        }
        let page = match page {
            Value::Null => None,
            v => match v.as_u64() {
                Some(n) => Some(n),
                None => return Err(bad("page is a number from 1")),
            },
        };
        let (mime, bytes) = self.stored_bytes(hex, tv::MAX_FILE).map_err(|e| match e {
            ReadErr::NotFound => error("not_found", "no stored file has that id", json!({}), &[]),
            ReadErr::TooLarge(n) => bad(format!(
                "that file is {n} bytes; a screen takes up to 20 MB"
            )),
            ReadErr::NotPermitted => bad("not permitted"),
            ReadErr::Unavailable(m) => error("unavailable", m, json!({}), &[]),
        })?;
        let n = bytes.len();
        tv::file(&mime, base64_encode(&bytes), n, page).map_err(bad)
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
        if !tv::is_private_address(host) {
            return bad(
                "address is the TV's IP address on the home network (10.x, 172.16 to 172.31, 192.168.x, or IPv6 fc00::/7)",
            );
        }
        let home = match self.arcade() {
            Ok(h) => h,
            Err(r) => return r,
        };
        let (_, ha) = match self.home_assistant_open(HA_LIMIT) {
            Ok(h) => h,
            Err(r) => return r,
        };
        let a = match self.tv_run(&home, &mut json!({"do": "pair_prepare"}), TIMEOUT) {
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
        let mut req =
            json!({"do": "pair", "host": host, "port": tv::PORT, "pin": pin, "code": code});
        let a = match self.tv_run(&home, &mut req, TIMEOUT) {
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
        // the same TV paired again: ARCADE holds its new key. A record that
        // already says this stays; one that says something else is never
        // changed here, a new one waits for Flynn's yes (RC-040)
        let (current, ready, kept, stale) = self.store.read(|v, _| {
            let same: Vec<&ItemState> = v
                .items
                .values()
                .filter(|it| {
                    it.kind == flynnos_records::kinds::DEVICE
                        && it.closed.is_none()
                        && !it.voided
                        && text(it, "screen_pin") == pin
                })
                .collect();
            let current = same
                .iter()
                .filter(|it| {
                    let m = machine(it);
                    text(it, "state") != "retired"
                        && m.addresses
                            .first()
                            .is_some_and(|a| a.eq_ignore_ascii_case(host))
                        && m.port == tv::PORT
                        && text(it, "ha_entity") == entity
                })
                .max_by_key(|it| text(it, "state") == "ready")
                .map(|it| (machine(it).id, text(it, "state").to_owned()));
            let ready = same
                .iter()
                .find(|it| text(it, "state") == "ready")
                .map(|it| (machine(it).id, text(it, "name").to_owned()));
            let open = |it: &&&ItemState| !matches!(text(it, "state"), "ready" | "retired");
            // a waiting record somebody changed since it was made stays
            let kept = same
                .iter()
                .find(|it| open(it) && it.version > 1)
                .map(|it| (machine(it).id, text(it, "state").to_owned()));
            let stale: Vec<(String, String)> = same
                .iter()
                .filter(|it| open(it) && it.version == 1)
                .map(|it| {
                    let ver = flynnos_items::engine::version_token(it.version);
                    (machine(it).id, ver)
                })
                .collect();
            (current, ready, kept, stale)
        });
        if let Some((id, state)) = current {
            return read_ok(json!({"paired": name, "again": id, "state": state,
                "next": "it was on the list already: ARCADE now holds its new key, and its record is unchanged"}));
        }
        if let (None, Some((id, state))) = (&ready, kept) {
            return read_ok(json!({"paired": name, "again": id, "state": state,
                "next": "it is on the list with another address or player, and its record is unchanged: set the new ones on it (anyone may while it waits)"}));
        }
        let mut fields = json!({"name": name, "reach": "screen", "job": "a screen for the tv tool",
            "addresses": [host], "port": tv::PORT, "screen_pin": pin, "ha_entity": entity});
        if let Some((id, old_name)) = &ready {
            // the same name, so the Portal offers it as that screen set up
            // again; no job, so that screen keeps its own
            fields["name"] = json!(old_name);
            if let Some(f) = fields.as_object_mut() {
                f.remove("job");
            }
            fields["notes"] = json!(format!(
                "{id} has this screen's certificate, with another address or player. The same screen: approve this one as {id} set up again."
            ));
        }
        let mut ops: Vec<Value> = stale
            .iter()
            .map(|(id, ver)| {
                json!({"op": "void", "id": id, "expected_version": ver,
                    "reason": "the screen was paired again with other details"})
            })
            .collect();
        ops.push(json!({"op": "create", "kind": "device", "fields": fields}));
        let p = self.principal(actor);
        let made = self
            .tron
            .plan(&p, &Value::Array(ops), None)
            .map_err(|r| {
                r.problems
                    .first()
                    .map_or("refused".to_owned(), |x| x.message.clone())
            })
            .and_then(|plan| {
                self.tron
                    .apply(&p, plan.n, &format!("tv-pair-{}-{}", &pin[..16], plan.n))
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
        let mut o = json!({"paired": name, "state": "waiting", "screen_pin": pin,
            "next": "Flynn approves it on the Portal's Devices page; until then nothing is shown on it"});
        if let Some((id, _)) = &ready {
            o["replaces"] = json!(id);
            o["next"] = json!(format!(
                "{id} is unchanged and a new record waits: Flynn approves it on the Portal's Devices page as {id} set up again"
            ));
        }
        read_ok(o)
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;

    #[test]
    fn a_status_says_in_words_what_the_tv_is_doing() {
        let a = json!({"front": false, "resting": false, "api": 30});
        let s = status_say("Den TV", &a, false, true);
        assert!(s.starts_with("Den TV answers"), "{s}");
        assert!(s.contains("not in front"), "{s}");
        let a = json!({"front": true, "resting": true});
        assert!(status_say("Den TV", &a, true, false).contains("resting"));
        assert!(status_say("Den TV", &a, true, false).contains("woke"));
    }
}
