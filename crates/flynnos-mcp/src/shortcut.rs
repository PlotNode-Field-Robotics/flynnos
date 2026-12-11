//! iPhone Shortcuts doors (FT-208): `flynnos-mcp --shortcut card|capture`.
//!
//! A Shortcut on the phone runs one fixed command over SSH ("Run Script Over
//! SSH"). Each of the two Shortcuts has its own key, and each key's forced
//! command in `authorized_keys` names its one verb:
//!
//! ```text
//! restrict,from="<lan>",command="flynnos-mcp --data … --agent phone-card --shortcut card" <key>
//! restrict,from="<lan>",command="flynnos-mcp --data … --agent phone-capture --shortcut capture" <key>
//! ```
//!
//! - `card` prints the signed orientation card (one JSON line) and nothing
//!   else. It is a read: the connection's door allows only `brief`, is
//!   read-only, and the program sends one `resources/read`.
//! - `capture` reads one line of plain text from stdin (bounded, no control
//!   characters, no second line), files it as one capture through TRON under
//!   the key's own agent name, and prints the new id. Its door allows only
//!   `apply` with the op kind `capture`. A retry of the same line on the same
//!   UTC day carries the same idempotency key, so it files once and prints
//!   the same id.
//!
//! The verb is fixed by the forced command. The program never takes anything
//! from `SSH_ORIGINAL_COMMAND` except a check: it may be empty or exactly the
//! verb (a Shortcut can say which verb it means); anything else is refused
//! before the ledger is touched. There is no shell, no arguments, no other
//! tool. The ledger service enforces the door's list as for any narrow door
//! ([`crate::hub::allow`]), so even a broken client could not do more.
//!
//! The pure parts (verb, input checks, request and reply shapes, the key)
//! live here and are unit tested; the binary connects and calls [`exchange`].

use crate::hub::allow::AllowSpec;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncWrite, AsyncWriteExt};

/// The most bytes of stdin `capture` reads (a subject is at most 200
/// characters; four bytes each, and room for the line end).
pub const MAX_INPUT_BYTES: usize = 802;
/// The most characters in a capture (the ticket subject's own limit).
pub const MAX_CHARS: usize = 200;
/// How long the whole exchange may take.
pub const TIMEOUT_SECS: u64 = 30;

/// What a Shortcut key may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Card,
    Capture,
}

impl Verb {
    pub fn parse(s: &str) -> Result<Verb, String> {
        match s {
            "card" => Ok(Verb::Card),
            "capture" => Ok(Verb::Capture),
            other => Err(format!(
                "--shortcut is card or capture, got {:?}",
                other.chars().take(24).collect::<String>()
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Verb::Card => "card",
            Verb::Capture => "capture",
        }
    }

    /// The narrow door this verb runs behind.
    pub fn allow(self) -> AllowSpec {
        match self {
            Verb::Card => AllowSpec::parse("brief", None),
            Verb::Capture => AllowSpec::parse("apply", Some("capture")),
        }
        .expect("the shortcut doors name real tools and ops")
    }

    /// `card` never writes; the service refuses every write on its connection.
    pub fn read_only(self) -> bool {
        self == Verb::Card
    }
}

/// `SSH_ORIGINAL_COMMAND` against the verb: absent, empty or exactly the
/// verb passes (the Shortcut may say which verb it means); anything else is
/// refused. Nothing in it is ever used as an argument.
pub fn check_original(verb: Verb, original: Option<&std::ffi::OsStr>) -> Result<(), String> {
    let Some(o) = original else { return Ok(()) };
    let Some(s) = o.to_str() else {
        return Err(refusal(verb));
    };
    let s = s.trim();
    if s.is_empty() || s == verb.as_str() {
        Ok(())
    } else {
        Err(refusal(verb))
    }
}

fn refusal(verb: Verb) -> String {
    format!("this key runs only `{}`; nothing was done", verb.as_str())
}

/// What a bad capture line was refused for. Plain words, shown to the phone.
fn bad(why: &str) -> String {
    format!("capture refused: {why}; nothing was filed")
}

/// Read at most [`MAX_INPUT_BYTES`] from `r` (waiting at most the exchange's
/// own timeout), refusing more than that. Returns the raw bytes.
pub async fn read_bounded<R: tokio::io::AsyncRead + Unpin>(mut r: R) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let mut limited = (&mut r).take(MAX_INPUT_BYTES as u64 + 1);
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(TIMEOUT_SECS),
        limited.read_to_end(&mut buf),
    )
    .await
    .map_err(|_| bad("no input arrived"))?;
    read.map_err(|e| bad(&format!("input could not be read ({e})")))?;
    if buf.len() > MAX_INPUT_BYTES {
        return Err(bad("the line is too long"));
    }
    Ok(buf)
}

/// The one capture line in `raw`: UTF-8 text, one line (a single trailing
/// line end is fine), no control or direction-changing characters, not blank,
/// at most [`MAX_CHARS`] characters. Surrounding spaces are trimmed.
pub fn check_line(raw: &[u8]) -> Result<String, String> {
    if raw.len() > MAX_INPUT_BYTES {
        return Err(bad("the line is too long"));
    }
    let text = std::str::from_utf8(raw).map_err(|_| bad("the input is not plain text"))?;
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    for c in text.chars() {
        if c == '\n' || c == '\r' || c == '\u{2028}' || c == '\u{2029}' {
            return Err(bad("one line only"));
        }
    }
    if !flynnos_links::display_text_ok(text) {
        return Err(bad("the input is not plain text"));
    }
    let text = text.trim();
    if text.is_empty() {
        return Err(bad("the line is empty"));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(bad(&format!("the line is over {MAX_CHARS} characters")));
    }
    Ok(text.to_owned())
}

/// The idempotency key of a capture: the line's SHA-256 (first 128 bits) and
/// the UTC day number, so a retry of the same line on the same day replays
/// and the same words another day are a new capture.
pub fn capture_key(line: &str, unix_secs: u64) -> String {
    let h = disc_sha256::sha256(line.as_bytes());
    let mut hex = String::with_capacity(32);
    for b in &h[..16] {
        hex.push_str(&format!("{b:02x}"));
    }
    format!("shortcut-{hex}-d{}", unix_secs / 86_400)
}

/// The `apply` arguments for one capture.
pub fn capture_args(line: &str, key: &str, session: Option<&str>) -> Value {
    let mut a = json!({
        "ops": [{"op": "capture", "subject": line}],
        "idempotency_key": key,
    });
    if let Some(s) = session {
        a["session"] = json!(s);
    }
    a
}

/// The card document text from a `resources/read` reply: one compact JSON
/// line holding the signed card (and the key that signed it).
pub fn card_text(reply: &Value) -> Result<String, String> {
    if let Some(e) = reply.get("error") {
        return Err(format!(
            "the card was refused: {}",
            e["message"].as_str().unwrap_or("no reason given")
        ));
    }
    let text = reply["result"]["contents"][0]["text"]
        .as_str()
        .ok_or("the service sent no card")?;
    let doc: Value = serde_json::from_str(text).map_err(|_| "the card is not JSON")?;
    if !doc["card"].is_object() {
        return Err("the service has no card to give".into());
    }
    Ok(doc.to_string())
}

/// The id a capture made, from an `apply` reply. A replay carries it too.
pub fn created_id(reply: &Value) -> Result<String, String> {
    if let Some(e) = reply.get("error") {
        return Err(format!(
            "the capture was refused: {}",
            e["message"].as_str().unwrap_or("no reason given")
        ));
    }
    let r = &reply["result"];
    if r["isError"] == json!(true) {
        let m = r["structuredContent"]["error"]["message"]
            .as_str()
            .unwrap_or("no reason given");
        return Err(format!("the capture was refused: {m}"));
    }
    match r["structuredContent"]["data"]["created_ids"][0].as_str() {
        Some(id) if ok_id(id) => Ok(id.to_owned()),
        _ => Err("the capture did not report an id; check the ledger before retrying".into()),
    }
}

fn ok_id(s: &str) -> bool {
    let Some((p, n)) = s.split_once('-') else {
        return false;
    };
    !p.is_empty()
        && p.len() <= 8
        && p.bytes().all(|b| b.is_ascii_uppercase())
        && !n.is_empty()
        && n.len() <= 12
        && n.bytes().all(|b| b.is_ascii_digit())
}

/// The session a gate refusal minted (`orient_required`), if that is what
/// the reply is. The refusal counts as the orient, so the same call with the
/// session goes through.
pub fn orient_session(reply: &Value) -> Option<String> {
    let e = &reply["result"]["structuredContent"]["error"];
    (e["code"] == json!("orient_required"))
        .then(|| e["session"].as_str().map(str::to_owned))
        .flatten()
}

async fn send<W: AsyncWrite + Unpin>(w: &mut W, v: &Value) -> Result<(), String> {
    let mut line = v.to_string();
    line.push('\n');
    w.write_all(line.as_bytes())
        .await
        .map_err(|e| format!("the ledger service closed the connection ({e})"))?;
    w.flush().await.map_err(|e| e.to_string())
}

async fn call<R, W>(
    rd: &mut tokio::io::Lines<R>,
    wr: &mut W,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value, String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    send(
        wr,
        &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
    )
    .await?;
    loop {
        let line = rd
            .next_line()
            .await
            .map_err(|e| e.to_string())?
            .ok_or("the ledger service closed the connection")?;
        if let Ok(v) = serde_json::from_str::<Value>(&line)
            && v["id"] == json!(id)
            && (v.get("result").is_some() || v.get("error").is_some())
        {
            return Ok(v);
        }
    }
}

/// Speak MCP over a greeted hub connection: initialize, then the verb's one
/// call. `line` is the checked capture line (`capture` only), `key` its
/// idempotency key. Returns what the Shortcut prints (without the line end).
pub async fn exchange<R, W>(
    verb: Verb,
    line: Option<&str>,
    key: &str,
    rd: &mut tokio::io::Lines<R>,
    wr: &mut W,
) -> Result<String, String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let init = call(
        rd,
        wr,
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "flynnos-shortcut", "version": "1"}}),
    )
    .await?;
    if init.get("error").is_some() {
        return Err("the ledger service refused the connection".into());
    }
    send(
        wr,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await?;
    match verb {
        Verb::Card => {
            let r = call(
                rd,
                wr,
                2,
                "resources/read",
                json!({"uri": crate::gate::CARD_URI}),
            )
            .await?;
            card_text(&r)
        }
        Verb::Capture => {
            let line = line.ok_or("capture needs its line")?;
            let params = |session: Option<&str>| json!({"name": "apply", "arguments": capture_args(line, key, session)});
            let mut r = call(rd, wr, 2, "tools/call", params(None)).await?;
            if let Some(s) = orient_session(&r) {
                r = call(rd, wr, 3, "tools/call", params(Some(&s))).await?;
            }
            created_id(&r)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn verbs_parse_and_nothing_else() {
        assert_eq!(Verb::parse("card"), Ok(Verb::Card));
        assert_eq!(Verb::parse("capture"), Ok(Verb::Capture));
        for v in ["", "Card", "card ", "shell", "capture;id", "brief"] {
            assert!(Verb::parse(v).is_err(), "{v:?}");
        }
        assert!(Verb::Card.read_only());
        assert!(!Verb::Capture.read_only());
    }

    #[test]
    fn each_verb_has_its_own_narrow_door() {
        let c = Verb::Card.allow();
        assert_eq!(c.tools.iter().collect::<Vec<_>>(), ["brief"]);
        assert!(c.ops.is_empty());
        let w = Verb::Capture.allow();
        assert_eq!(w.tools.iter().collect::<Vec<_>>(), ["apply"]);
        assert_eq!(w.ops.iter().collect::<Vec<_>>(), ["capture"]);
    }

    #[test]
    fn the_original_command_may_only_repeat_the_verb() {
        let ok = |v, s: Option<&str>| check_original(v, s.map(OsStr::new));
        assert!(ok(Verb::Card, None).is_ok());
        assert!(ok(Verb::Card, Some("")).is_ok());
        assert!(ok(Verb::Card, Some(" card\n")).is_ok());
        assert!(ok(Verb::Capture, Some("capture")).is_ok());
        for s in [
            "capture",
            "card extra",
            "card; id",
            "/bin/sh",
            "brief",
            "CARD",
            "card\ncard",
        ] {
            let e = ok(Verb::Card, Some(s));
            assert!(
                e.as_ref().unwrap_err().contains("only `card`"),
                "{s:?}: {e:?}"
            );
        }
        assert!(ok(Verb::Capture, Some("card")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            assert!(check_original(Verb::Card, Some(OsStr::from_bytes(b"card\xff"))).is_err());
        }
    }

    #[test]
    fn a_capture_line_is_one_short_line_of_plain_text() {
        assert_eq!(check_line(b"buy light bulbs\n").unwrap(), "buy light bulbs");
        assert_eq!(
            check_line(b"  buy light bulbs \r\n").unwrap(),
            "buy light bulbs"
        );
        assert_eq!(
            check_line("caf\u{e9} \u{1f4a1}".as_bytes()).unwrap(),
            "caf\u{e9} \u{1f4a1}"
        );
        let long = "x".repeat(MAX_CHARS);
        assert!(check_line(long.as_bytes()).is_ok());
        let longer = "x".repeat(MAX_CHARS + 1);
        assert!(
            check_line(longer.as_bytes())
                .unwrap_err()
                .contains("over 200")
        );
        for (raw, why) in [
            (&b""[..], "empty"),
            (b"\n", "empty"),
            (b"   \n", "empty"),
            (b"one\ntwo\n", "one line only"),
            (b"one\ntwo", "one line only"),
            (b"one\r\ntwo", "one line only"),
            (b"one\n\n", "one line only"),
            (b"one\rtwo", "one line only"),
            (b"a\x00b", "not plain text"),
            (b"a\tb", "not plain text"),
            (b"a\x1b[31mb", "not plain text"),
            (b"\xff\xfe\x00binary", "not plain text"),
            ("a\u{202e}b".as_bytes(), "not plain text"),
            ("a\u{2028}b".as_bytes(), "one line only"),
            ("a\u{200f}b".as_bytes(), "not plain text"),
            ("a\u{e0049}b".as_bytes(), "not plain text"),
        ] {
            let e = check_line(raw).unwrap_err();
            assert!(e.contains(why), "{raw:?}: {e}");
            assert!(e.ends_with("nothing was filed"), "{e}");
        }
        let huge = vec![b'x'; MAX_INPUT_BYTES + 1];
        assert!(check_line(&huge).unwrap_err().contains("too long"));
    }

    #[tokio::test]
    async fn input_over_the_bound_is_refused_without_reading_it_all() {
        let ok = vec![b'x'; MAX_INPUT_BYTES];
        assert_eq!(read_bounded(&ok[..]).await.unwrap().len(), MAX_INPUT_BYTES);
        let big = vec![b'x'; MAX_INPUT_BYTES * 50];
        assert!(
            read_bounded(&big[..])
                .await
                .unwrap_err()
                .contains("too long")
        );
    }

    #[test]
    fn the_key_repeats_for_a_line_and_a_day() {
        let a = capture_key("buy light bulbs", 86_400 * 20_000 + 5);
        assert_eq!(a, capture_key("buy light bulbs", 86_400 * 20_000 + 80_000));
        assert_ne!(a, capture_key("buy light bulbs", 86_400 * 20_001));
        assert_ne!(a, capture_key("buy light bulb", 86_400 * 20_000));
        assert!((8..=128).contains(&a.len()), "{a}");
        assert!(a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    }

    #[test]
    fn replies_are_read_strictly() {
        let card =
            json!({"result": {"contents": [{"text": "{\"card\":{\"sig\":\"x\"},\"kid\":\"k\"}"}]}});
        assert_eq!(
            card_text(&card).unwrap(),
            "{\"card\":{\"sig\":\"x\"},\"kid\":\"k\"}"
        );
        let none = json!({"result": {"contents": [{"text": "{\"card\":null}"}]}});
        assert!(card_text(&none).is_err());
        assert!(card_text(&json!({"error": {"message": "no"}})).is_err());
        assert!(card_text(&json!({"result": {"contents": []}})).is_err());

        let ok = json!({"result": {"structuredContent": {"data": {"created_ids": ["FT-12"]}}}});
        assert_eq!(created_id(&ok).unwrap(), "FT-12");
        for id in ["", "ft-1", "FT-", "FT-1x", "FT-1\n", "../x"] {
            let r = json!({"result": {"structuredContent": {"data": {"created_ids": [id]}}}});
            assert!(created_id(&r).is_err(), "{id:?}");
        }
        let refused = json!({"result": {"isError": true,
            "structuredContent": {"error": {"message": "not_permitted here"}}}});
        assert!(created_id(&refused).unwrap_err().contains("not_permitted"));
        assert!(created_id(&json!({"result": {}})).is_err());

        let gate = json!({"result": {"isError": true,
            "structuredContent": {"error": {"code": "orient_required", "session": "s-9-ab"}}}});
        assert_eq!(orient_session(&gate).as_deref(), Some("s-9-ab"));
        assert_eq!(orient_session(&refused), None);
    }

    #[test]
    fn the_apply_arguments_carry_one_capture_op() {
        let a = capture_args("hello", "shortcut-k", None);
        assert_eq!(a["ops"], json!([{"op": "capture", "subject": "hello"}]));
        assert_eq!(a["idempotency_key"], "shortcut-k");
        assert!(a.get("session").is_none());
        assert_eq!(capture_args("hello", "k", Some("s-1"))["session"], "s-1");
    }
}
