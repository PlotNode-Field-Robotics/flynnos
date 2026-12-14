//! The screen of a computer behind a PiKVM (FT-751): what the `screen` tool
//! knows before and after the call. `screen.py` does the work on the PiKVM;
//! it is sent with every call and leaves nothing there.
//!
//! - A chat gives points in the pixels of a picture it got. Each picture has
//!   a number, and [`View`] turns its points into the computer's own, whatever
//!   was cut off or made smaller.
//! - [`steps`] reads the steps of an act and refuses a wrong one before
//!   anything is sent.
//! - One chat at a time works a screen ([`Screens::take`]).

use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

/// What runs on the PiKVM.
pub const PROGRAM: &str = include_str!("screen.py");
/// The most steps of one act, and of one with a picture after every step.
pub const MAX_STEPS: usize = 40;
pub const MAX_STEPS_EACH: usize = 12;
/// The longest text of one step, in characters.
pub const MAX_TEXT: usize = 2_500;
/// The longest pause of one step, in seconds, and how long a step waits for
/// something when it does not say.
pub const MAX_WAIT: f64 = 30.0;
const WAIT_FOR: f64 = 15.0;
/// How long a screen stays with the chat that worked it last.
const HOLD_MS: i64 = 120_000;
/// How many pictures are remembered: their measures only, never the picture.
const VIEWS: usize = 100;

/// Left, top, right, bottom.
pub type Area = [f64; 4];

/// A picture a chat got.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub no: u64,
    pub device: String,
    /// The chat that got it.
    pub chat: String,
    /// The whole picture the PiKVM took, in pixels.
    pub frame: [u32; 2],
    /// The computer's screen in it, without black bars.
    pub screen: Area,
    /// The part of it the chat got.
    pub shown: Area,
    /// How big that part was when the chat got it.
    pub size: [u32; 2],
}

impl View {
    /// A point of the chat's picture in the PiKVM's picture.
    fn in_frame(&self, x: f64, y: f64) -> Result<(f64, f64), String> {
        let [w, h] = self.size.map(f64::from);
        if !(0.0..=w).contains(&x) || !(0.0..=h).contains(&y) {
            return Err(format!(
                "the point {x} {y} is not on picture {}: it is {w} by {h}",
                self.no
            ));
        }
        let [x0, y0, x1, y1] = self.shown;
        Ok((x0 + x / w * (x1 - x0), y0 + y / h * (y1 - y0)))
    }

    /// The same point as the mouse says it: 0 to 32767 over the screen.
    fn for_mouse(&self, x: f64, y: f64) -> Result<[u16; 2], String> {
        let (fx, fy) = self.in_frame(x, y)?;
        let [x0, y0, x1, y1] = self.screen;
        let to = |p: f64, a: f64, b: f64| ((p - a) / (b - a) * 32767.0).round().clamp(0.0, 32767.0);
        Ok([to(fx, x0, x1) as u16, to(fy, y0, y1) as u16])
    }

    /// A box of the chat's picture in the PiKVM's picture.
    pub fn area(&self, b: Area) -> Result<Area, String> {
        if b[0] >= b[2] || b[1] >= b[3] {
            return Err("a box is left, top, right, bottom".into());
        }
        let (x0, y0) = self.in_frame(b[0], b[1])?;
        let (x1, y1) = self.in_frame(b[2], b[3])?;
        Ok([x0, y0, x1, y1])
    }

    /// What the program has to know about the last picture.
    pub fn known(&self) -> Value {
        json!({"frame": self.frame, "screen": self.screen})
    }
}

#[derive(Clone, Debug)]
struct Hold {
    chat: String,
    by: String,
    why: String,
    until_ms: i64,
}

#[derive(Debug, Default)]
struct Inner {
    next: u64,
    views: VecDeque<View>,
    held: BTreeMap<String, Hold>,
}

/// Every screen this service knows. In memory only.
#[derive(Debug, Default)]
pub struct Screens(Mutex<Inner>);

impl Screens {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Let `chat` work the screen of `device`, or say who does.
    pub fn take(
        &self,
        device: &str,
        chat: &str,
        by: &str,
        why: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        let mut s = self.lock();
        if let Some(h) = s.held.get(device)
            && h.chat != chat
            && h.until_ms > now_ms
        {
            return Err(format!(
                "another chat is working this screen: {} ({}), for: {}. It is free {} seconds after its last call; looking is fine meanwhile",
                h.by,
                h.chat,
                h.why,
                (h.until_ms - now_ms + 999) / 1000
            ));
        }
        s.held.insert(
            device.to_owned(),
            Hold {
                chat: chat.to_owned(),
                by: by.to_owned(),
                why: why.to_owned(),
                until_ms: now_ms + HOLD_MS,
            },
        );
        Ok(())
    }

    /// `chat` is still there: the time it has starts again, if it has the screen.
    pub fn stay(&self, device: &str, chat: &str, now_ms: i64) {
        if let Some(h) = self.lock().held.get_mut(device)
            && h.chat == chat
            && h.until_ms > now_ms
        {
            h.until_ms = now_ms + HOLD_MS;
        }
    }

    /// `chat` did not get to work after all: the screen is free again.
    pub fn free(&self, device: &str, chat: &str) {
        let mut s = self.lock();
        if s.held.get(device).is_some_and(|h| h.chat == chat) {
            s.held.remove(device);
        }
    }

    /// Who works the screen now, and why.
    pub fn busy(&self, device: &str, now_ms: i64) -> Option<String> {
        let s = self.lock();
        let h = s.held.get(device).filter(|h| h.until_ms > now_ms)?;
        Some(format!("{} ({}): {}", h.by, h.chat, h.why))
    }

    /// Picture `no` of `device`, or the last one, of those `chat` got.
    pub fn view(&self, device: &str, chat: &str, no: Option<u64>) -> Option<View> {
        let s = self.lock();
        s.views
            .iter()
            .rev()
            .find(|v| v.device == device && v.chat == chat && no.is_none_or(|n| v.no == n))
            .cloned()
    }

    /// Remember the picture the program's `head` describes.
    pub fn keep(&self, device: &str, chat: &str, head: &Value, now_ms: i64) -> Option<View> {
        let nums = |k: &str| -> Option<Vec<f64>> {
            head[k].as_array()?.iter().map(Value::as_f64).collect()
        };
        let area = |k: &str| {
            nums(k)?
                .try_into()
                .ok()
                .filter(|a: &Area| a[0] < a[2] && a[1] < a[3])
        };
        let size = |k: &str| -> Option<[u32; 2]> {
            let l: [f64; 2] = nums(k)?.try_into().ok()?;
            (l[0] >= 1.0 && l[1] >= 1.0).then(|| l.map(|n| n as u32))
        };
        let mut s = self.lock();
        // numbers go on after a restart, so an old one never means a new picture
        s.next = (s.next + 1).max(now_ms.div_euclid(1000).rem_euclid(100_000_000) as u64);
        let v = View {
            no: s.next,
            device: device.to_owned(),
            chat: chat.to_owned(),
            frame: size("frame")?,
            screen: area("screen")?,
            shown: area("shown")?,
            size: size("size")?,
        };
        s.views.push_back(v.clone());
        if s.views.len() > VIEWS {
            s.views.pop_front();
        }
        Some(v)
    }
}

/// Is `name` the name of an image, as `status` lists them: a path inside the
/// images folder and nothing else? The program checks the file itself.
pub fn is_image(name: &str) -> bool {
    !name.chars().any(char::is_control) && name.split('/').all(|p| !matches!(p, "" | "." | ".."))
}

/// The steps of an act, ready to send.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Steps {
    /// What the program gets.
    pub send: Vec<Value>,
    /// What the record says: texts by their length only.
    pub label: String,
    /// Whether a step holds a point or a box, so the picture must still fit.
    pub exact: bool,
}

/// The name of a key as the PiKVM has it.
fn key(name: &str) -> Option<String> {
    let k = name.to_ascii_lowercase();
    let mut c = k.chars();
    if let (Some(one), None) = (c.next(), c.next()) {
        return Some(match one {
            'a'..='z' => format!("Key{}", one.to_ascii_uppercase()),
            '0'..='9' => format!("Digit{one}"),
            _ => match one {
                '-' => "Minus",
                '=' => "Equal",
                '[' => "BracketLeft",
                ']' => "BracketRight",
                '\\' => "Backslash",
                ';' => "Semicolon",
                '\'' => "Quote",
                '`' => "Backquote",
                ',' => "Comma",
                '.' => "Period",
                '/' => "Slash",
                _ => return None,
            }
            .into(),
        });
    }
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        return (1..=12).contains(&n).then(|| format!("F{n}"));
    }
    Some(
        match k.as_str() {
            "cmd" | "command" | "win" | "super" | "meta" => "MetaLeft",
            "ctrl" | "control" => "ControlLeft",
            "alt" | "option" | "opt" => "AltLeft",
            "altgr" => "AltRight",
            "shift" => "ShiftLeft",
            "enter" | "return" => "Enter",
            "esc" | "escape" => "Escape",
            "tab" => "Tab",
            "space" => "Space",
            "backspace" => "Backspace",
            "delete" | "del" => "Delete",
            "insert" => "Insert",
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "left" => "ArrowLeft",
            "right" => "ArrowRight",
            "home" => "Home",
            "end" => "End",
            "pageup" | "pgup" => "PageUp",
            "pagedown" | "pgdn" => "PageDown",
            "capslock" => "CapsLock",
            "printscreen" => "PrintScreen",
            "menu" => "ContextMenu",
            _ => return None,
        }
        .into(),
    )
}

/// One chord, like `cmd+space`.
fn chord(s: &str) -> Result<Vec<String>, String> {
    if s.split('+').count() > 6 {
        return Err("a keyboard holds at most 6 keys at once".into());
    }
    s.split('+')
        .map(|k| {
            key(k).ok_or_else(|| {
                format!("there is no key {k:?} in {s:?}: write cmd+space, enter, f5, shift+=")
            })
        })
        .collect()
}

/// What the record says of a chord: a letter on its own may be typed text.
fn shown(c: &str) -> &str {
    let alone = c.strip_prefix("shift+").unwrap_or(c);
    if alone.chars().count() == 1 {
        "1 key"
    } else {
        c
    }
}

fn numbers<const N: usize>(words: &[&str], need: &str) -> Result<[f64; N], String> {
    words
        .iter()
        .map(|w| w.parse::<f64>().ok().filter(|n| n.is_finite()))
        .collect::<Option<Vec<f64>>>()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| need.to_owned())
}

/// A box at the start, like `[10 20 300 400] Sign in`, and what follows it.
fn boxed(rest: &str) -> Result<(Option<Area>, &str), String> {
    let Some((b, text)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) else {
        return Ok((None, rest));
    };
    let words: Vec<&str> = b.split([' ', ',']).filter(|w| !w.is_empty()).collect();
    // a text may start with a bracket too
    match numbers::<4>(&words, "") {
        Ok(a) => Ok((Some(a), text.trim())),
        Err(_) if words.iter().all(|w| w.parse::<f64>().is_ok()) => {
            Err("a box is [left top right bottom]".into())
        }
        Err(_) => Ok((None, rest)),
    }
}

/// Read the steps of an act. `view` is the picture its points belong to.
pub fn steps(list: &[&str], view: Option<&View>) -> Result<Steps, String> {
    let mut out = Steps::default();
    let mut label = Vec::new();
    for (i, s) in list.iter().enumerate() {
        let at = |m: String| format!("step {}: {m}; nothing was done", i + 1);
        let (send, say, exact) = step(s, view).map_err(at)?;
        out.send.push(send);
        out.exact |= exact;
        label.push(say);
    }
    out.label = label.join("; ");
    Ok(out)
}

fn step(s: &str, view: Option<&View>) -> Result<(Value, String, bool), String> {
    let need = || {
        view.ok_or_else(|| {
            "points and boxes belong to a picture: look first, then send its number as picture"
                .to_owned()
        })
    };
    let (what, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
    let words: Vec<&str> = rest.split_whitespace().collect();
    let length = |t: &str| t.chars().count();
    let area = |b: Option<Area>| b.map(|b| need()?.area(b)).transpose();
    Ok(match what {
        "click" | "double" | "right" => {
            let [x, y] = numbers(&words, &format!("write {what} X Y"))?;
            let [mx, my] = need()?.for_mouse(x, y)?;
            let (button, times) = match what {
                "click" => (1, 1),
                "double" => (1, 2),
                _ => (2, 1),
            };
            (json!(["click", mx, my, button, times]), s.to_owned(), true)
        }
        "move" => {
            let [x, y] = numbers(&words, "write move X Y")?;
            let [mx, my] = need()?.for_mouse(x, y)?;
            (json!(["move", mx, my]), s.to_owned(), true)
        }
        "drag" => {
            let [a, b, c, d] = numbers(&words, "write drag X Y X Y")?;
            let v = need()?;
            let ([ax, ay], [bx, by]) = (v.for_mouse(a, b)?, v.for_mouse(c, d)?);
            (json!(["drag", ax, ay, bx, by]), s.to_owned(), true)
        }
        "scroll" => {
            let how = "write scroll X Y down 5 (or up)";
            let (way, n) = match words.get(2..) {
                Some([w]) => (*w, 5),
                Some([w, n]) => (
                    *w,
                    n.parse::<i32>()
                        .ok()
                        .filter(|n| (1..=100).contains(n))
                        .ok_or(how)?,
                ),
                _ => return Err(how.into()),
            };
            let n = match way {
                "down" => -n,
                "up" => n,
                _ => return Err(how.into()),
            };
            let [x, y] = numbers(&words[..2], how)?;
            let [mx, my] = need()?.for_mouse(x, y)?;
            (json!(["scroll", mx, my, n]), s.to_owned(), true)
        }
        "type" => {
            let text = rest.replace("\r\n", "\n");
            let n = length(&text);
            if n == 0 || n > MAX_TEXT {
                return Err(format!("type takes 1 to {MAX_TEXT} characters"));
            }
            (
                json!(["type", text]),
                format!("type {n} characters"),
                false,
            )
        }
        "keys" => {
            if words.is_empty() || words.len() > 50 {
                return Err("write keys cmd+space, or several: keys down down enter".into());
            }
            let chords = words
                .iter()
                .map(|c| chord(c))
                .collect::<Result<Vec<_>, _>>()?;
            let say: Vec<&str> = words.iter().map(|c| shown(c)).collect();
            (
                json!(["keys", chords]),
                format!("keys {}", say.join(" ")),
                false,
            )
        }
        "expect" => {
            let (b, text) = boxed(rest.trim())?;
            let n = length(text);
            if n == 0 || n > 200 {
                return Err("write expect TEXT, or expect [left top right bottom] TEXT".into());
            }
            (
                json!(["expect", text, area(b)?]),
                format!("expect {n} characters"),
                b.is_some(),
            )
        }
        "wait" => {
            let how = "write wait 2, wait for TEXT, wait gone TEXT or wait still; a limit goes first: wait 20 for TEXT";
            let (limit, rest) = match rest.split_once(char::is_whitespace) {
                _ if words.is_empty() => return Err(how.into()),
                Some((n, r)) if n.parse::<f64>().is_ok() => (n.parse().ok(), r.trim()),
                None if rest.parse::<f64>().is_ok() => (rest.parse().ok(), ""),
                _ => (None, rest.trim()),
            };
            if limit.is_some_and(|n: f64| !(0.0..=MAX_WAIT).contains(&n)) {
                return Err(format!("a wait is at most {MAX_WAIT} seconds"));
            }
            let (kind, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let (b, text) = boxed(rest.trim())?;
            let n = length(text);
            let secs = limit.unwrap_or(WAIT_FOR);
            let a = area(b)?;
            match kind {
                "" => (json!(["wait", secs]), format!("wait {secs}"), false),
                "still" if n == 0 => (
                    json!(["still", secs, a]),
                    "wait until it is still".into(),
                    b.is_some(),
                ),
                "for" | "gone" if (1..=200).contains(&n) => (
                    json!([kind, secs, text, a]),
                    format!("wait {kind} {n} characters"),
                    b.is_some(),
                ),
                _ => return Err(how.into()),
            }
        }
        _ => return Err(
            "a step starts with click, double, right, drag, move, scroll, type, keys, wait or expect"
                .into(),
        ),
    })
}

/// The program's answer: its header, the pictures after single steps (the
/// step's number and the picture), and the last picture.
pub struct Answer {
    pub head: Value,
    pub proof: Vec<(u64, Vec<u8>)>,
    pub picture: Vec<u8>,
}

/// Read the program's answer. `None`: it is none.
pub fn read(raw: &[u8]) -> Option<Answer> {
    let end = raw.iter().position(|b| *b == b'\n')?;
    let head: Value = serde_json::from_slice(&raw[..end]).ok()?;
    head.as_object()?;
    let mut rest = &raw[end + 1..];
    let mut proof = Vec::new();
    for p in head["proof"].as_array().into_iter().flatten() {
        let n = usize::try_from(p[1].as_u64()?).ok()?;
        let (one, after) = rest.split_at_checked(n)?;
        proof.push((p[0].as_u64()?, one.to_vec()));
        rest = after;
    }
    Some(Answer {
        head,
        proof,
        picture: rest.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    /// A screen of 1512 x 982 in a picture of 1920 x 1080, made smaller.
    fn view(s: &Screens, chat: &str) -> View {
        let head = json!({"frame": [1920, 1080], "screen": [128, 0, 1792, 1080],
            "shown": [128, 0, 1792, 1080], "size": [832, 540]});
        s.keep("DV-3", chat, &head, 1_800_000_000_000).unwrap()
    }

    #[test]
    fn points_go_through_the_bars_and_the_smaller_picture() {
        let s = Screens::default();
        let v = view(&s, "a");
        assert_eq!(v.for_mouse(0.0, 0.0).unwrap(), [0, 0]);
        assert_eq!(v.for_mouse(832.0, 540.0).unwrap(), [32767, 32767]);
        assert_eq!(v.for_mouse(416.0, 135.0).unwrap(), [16384, 8192]);
        assert!(v.for_mouse(833.0, 1.0).is_err());
        assert_eq!(
            v.area([0.0, 0.0, 416.0, 270.0]).unwrap(),
            [128.0, 0.0, 960.0, 540.0]
        );
        // a point of a part is the same place
        let part = json!({"frame": [1920, 1080], "screen": [128, 0, 1792, 1080],
            "shown": [960, 270, 1160, 370], "size": [200, 100]});
        let p = s.keep("DV-3", "a", &part, 0).unwrap();
        assert_eq!(p.for_mouse(0.0, 0.0).unwrap(), [16384, 8192]);
        assert!(p.no > v.no);
        assert_eq!(s.view("DV-3", "a", None), Some(p));
        assert_eq!(s.view("DV-3", "a", Some(v.no)), Some(v.clone()));
        // a number of another chat's picture means nothing here
        assert_eq!(s.view("DV-3", "b", Some(v.no)), None);
        assert_eq!(s.view("DV-3", "b", None), None);
        assert!(s.keep("DV-3", "a", &json!({"frame": [1, 1]}), 0).is_none());
    }

    #[test]
    fn steps_are_read_and_the_record_keeps_no_text() {
        let s = Screens::default();
        let v = view(&s, "a");
        let r = steps(
            &[
                "click 416 135",
                "type  Synthetic words\n",
                "keys cmd+space a shift+b enter",
                "scroll 0 0 down 12",
                "wait 2",
                "wait 20 for [0 0 416 270] Sign in",
                "wait gone Loading",
                "wait still",
                "expect [draft] note",
            ],
            Some(&v),
        )
        .unwrap();
        assert_eq!(r.send[0], json!(["click", 16384, 8192, 1, 1]));
        assert_eq!(r.send[1], json!(["type", " Synthetic words\n"]));
        assert_eq!(
            r.send[2],
            json!([
                "keys",
                [
                    ["MetaLeft", "Space"],
                    ["KeyA"],
                    ["ShiftLeft", "KeyB"],
                    ["Enter"]
                ]
            ])
        );
        assert_eq!(r.send[3], json!(["scroll", 0, 0, -12]));
        assert_eq!(r.send[4], json!(["wait", 2.0]));
        assert_eq!(
            r.send[5],
            json!(["for", 20.0, "Sign in", [128.0, 0.0, 960.0, 540.0]])
        );
        assert_eq!(r.send[6], json!(["gone", 15.0, "Loading", null]));
        assert_eq!(r.send[7], json!(["still", 15.0, null]));
        assert_eq!(r.send[8], json!(["expect", "[draft] note", null]));
        assert!(r.exact);
        assert_eq!(
            r.label,
            "click 416 135; type 17 characters; keys cmd+space 1 key 1 key enter; scroll 0 0 down 12; wait 2; wait for 7 characters; wait gone 7 characters; wait until it is still; expect 12 characters"
        );
        // without points no picture is needed
        assert!(!steps(&["keys esc", "type x"], None).unwrap().exact);
    }

    #[test]
    fn a_wrong_step_says_what_is_right() {
        let s = Screens::default();
        let v = view(&s, "a");
        for (bad, says) in [
            ("click 5", "write click X Y"),
            ("click 900 5", "not on picture"),
            ("keys cmd+spcae", "no key \"spcae\""),
            ("scroll 1 2 sideways", "write scroll"),
            ("keys a+b+c+d+e+f+g", "at most 6 keys"),
            ("wait 31", "at most 30"),
            ("wait", "write wait"),
            ("wait for", "write wait"),
            ("type", "1 to"),
            ("expect [1 2 3] x", "a box is"),
            ("paste x", "a step starts with"),
        ] {
            let e = steps(&["keys esc", bad], Some(&v)).unwrap_err();
            assert!(e.contains(says) && e.starts_with("step 2"), "{bad}: {e}");
        }
        assert!(
            steps(&["click 1 2"], None)
                .unwrap_err()
                .contains("look first")
        );
    }

    #[test]
    fn one_chat_at_a_time() {
        let s = Screens::default();
        s.take("DV-3", "s-1", "desk", "try it", 0).unwrap();
        s.take("DV-3", "s-1", "desk", "go on", 1_000).unwrap();
        let e = s.take("DV-3", "s-2", "phone", "me too", 2_000).unwrap_err();
        assert!(e.contains("desk (s-1), for: go on"), "{e}");
        s.take("DV-4", "s-2", "phone", "another one", 2_000)
            .unwrap();
        s.stay("DV-3", "s-1", 100_000);
        s.stay("DV-3", "s-2", 100_000);
        assert!(s.take("DV-3", "s-2", "phone", "me too", 219_000).is_err());
        assert!(s.busy("DV-3", 219_000).is_some());
        s.take("DV-3", "s-2", "phone", "me too", 221_000).unwrap();
        s.free("DV-3", "s-1");
        assert!(s.busy("DV-3", 221_000).is_some());
        s.free("DV-3", "s-2");
        assert!(s.busy("DV-3", 221_000).is_none());
    }

    #[test]
    fn an_image_is_a_name_inside_the_folder() {
        for good in ["a.iso", "linux/b.img", "..b.img", "with space.img"] {
            assert!(is_image(good), "{good}");
        }
        for bad in [
            "/etc/shadow",
            "../x",
            "a/../../x",
            "a//b",
            "./a",
            "",
            "a\nb",
            "a/",
        ] {
            assert!(!is_image(bad), "{bad}");
        }
    }

    #[test]
    fn the_answer_is_taken_apart() {
        let a = read(b"{\"proof\": [[1, 2], [3, 1]]}\nAABCCC").unwrap();
        assert_eq!(a.proof, [(1, b"AA".to_vec()), (3, b"B".to_vec())]);
        assert_eq!(a.picture, b"CCC");
        assert!(read(b"{\"proof\": [[1, 20]]}\nAA").is_none());
        assert!(read(b"nothing").is_none());
    }

    /// Runs the program's own functions with a made-up PiKVM.
    fn python(test: &str) {
        let mut c = Command::new("python3")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let text = format!(
            "__name__ = 't'\nexec({})\n{test}\nprint('fine')\n",
            json!(PROGRAM)
        );
        c.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        assert!(
            o.stdout.ends_with(b"fine\n"),
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    #[test]
    fn black_bars_are_found_and_a_dark_screen_is_not_taken_for_them() {
        python(
            r#"
full = [0, 0, 1920, 1080]
assert bars(1920, 1080, (0, 0, 1920, 1080)) == full
assert bars(1920, 1080, (128, 0, 1792, 1080)) == [128, 0, 1792, 1080]
assert bars(1920, 1080, (0, 60, 1920, 1020)) == [0, 60, 1920, 1020]
assert bars(1920, 1080, (800, 500, 1120, 580)) is None   # a logo
assert bars(1920, 1080, (0, 0, 700, 1080)) is None       # a terminal
assert bars(1920, 1080, None) is None
assert cut(1, full, [10.2, 5, 99.5, 60]) == [10, 5, 100, 60]
assert cut(1, full, [10, 5, 12, 6]) == full
assert loose("Sign  In\n“now”") == loose('sign in "NOW"')
"#,
        );
    }

    /// The whole of `act` with a keyboard, a mouse and a camera that only
    /// write down what they get.
    const FAKE: &str = r#"
class Img:
    size = (1920, 1080)
    def crop(self, box): return self
class FakeCam:
    sock = "x"
    def __enter__(self): return self
    def __exit__(self, *_): pass
    def shot(self): return Img()
log, texts = [], []
class Usb:
    def __init__(self, n): self.n, self.is_modifier = n, n in ("ShiftLeft", "MetaLeft")
    def __hash__(self): return hash(self.n)
    def __eq__(self, o): return self.n == o.n
class Key:
    def __init__(self, n): self.usb = Usb(n)
class FakeHands(Hands):
    def __init__(self):
        self.keymap = {n: Key(n) for n in ("KeyA", "KeyB", "ShiftLeft", "MetaLeft", "Space")}
        self.symbols = None
        self.keys_of = lambda t, _: [(k, d) for c in t if c in "ab" for k in ["Key" + c.upper()] for d in (True, False)]
        self.keyboard = lambda m, k: ("keys", sorted(u.n for u in m), [u.n for u in k if u])
        self.mouse = lambda a, b, x, y, wx, wy: ("mouse", b, x, y, wx, wy)
        self.mods, self.held, self.at, self.buttons, self.moved, self.report = set(), [], (0, 0), 0, False, 7
        self.keyed = False
    def out(self, dev, report):
        global sent
        sent = True
        log.append(report)
Hands, Camera = FakeHands, FakeCam
time.sleep = lambda s: None
online = lambda s: True
screen_of = lambda img, known: [0, 0, 1920, 1080]
small = lambda img, edge, most: (b"J", [1568, 882])
words = lambda img: texts.pop(0)
def run(steps, **more):
    global sent
    sent = False
    log.clear()
    stuck.clear()
    known = {"frame": [1920, 1080], "screen": [0, 0, 1920, 1080]}
    return act({"steps": steps, "exact": False, "each": False, "known": known, **more})
"#;

    #[test]
    fn the_hands_press_and_always_let_go() {
        python(&format!(
            "{FAKE}{}",
            r#"
head, raw = run([["click", 5, 6, 1, 1], ["scroll", 5, 6, -7], ["keys", [["MetaLeft", "Space"]]], ["type", "ab"]], exact=True)
assert head["done"] == 4 and "stopped" not in head and raw == b"J", head
mouse = [r[1:] for r in log if r[0] == "mouse"]
assert mouse[:4] == [(0, 5, 6, 0, 0), (1, 5, 6, 0, 0), (0, 5, 6, 0, 0), (0, 5, 6, 0, 0)], mouse
assert [m[4] for m in mouse if m[4]] == [-5, -2]
keys = [r[1:] for r in log if r[0] == "keys"]
assert keys[:4] == [(["MetaLeft"], []), (["MetaLeft"], ["Space"]), (["MetaLeft"], []), ([], [])], keys
assert keys[-1] == ([], [])
# a letter the keyboard does not have: nothing at all is sent
try:
    run([["keys", [["KeyA"]]], ["type", "aé"]])
    raise SystemExit("typed")
except No as e:
    assert "é" in str(e) and not log
    # the ledger gets no character of it
    assert "é" not in e.record and "1 of the characters" in e.record
# the screen has another size than in the picture
try:
    run([["click", 5, 6, 1, 1]], exact=True, known={"frame": [800, 600], "screen": [0, 0, 800, 600]})
    raise SystemExit("clicked")
except No as e:
    assert "look again" in str(e) and not log
"#
        ));
    }

    #[test]
    fn expect_and_wait_for_stop_before_the_next_step() {
        python(&format!(
            "{FAKE}{}",
            r#"
texts[:] = ["File  Edit\nSIGN in"]
head, _ = run([["expect", "Sign In", None], ["type", "a"]])
assert head["done"] == 2 and [r for r in log if r[0] == "keys"] == log[:2]
texts[:] = ["something else"]
head, raw = run([["type", "b"], ["expect", "Sign in", [0, 0, 50, 50]], ["type", "a"]])
assert head["done"] == 1 and "is not on the screen part" in head["stopped"] and raw == b"J", head
assert not any("KeyA" in r[2] for r in log if r[0] == "keys")
# it shows up, then it goes away
texts[:] = ["", "", "Ready", "Loading", ""]
head, _ = run([["for", 9, "ready", None], ["gone", 9, "loading", None], ["type", "a"]])
assert head["done"] == 3 and not texts
texts[:] = ["Loading"] * 3
head, _ = run([["gone", 0, "loading", None], ["type", "a"]])
assert head["done"] == 0 and "is still on" in head["stopped"] and not log
# a picture after every step but the last, which has its own
head, raw = run([["type", "a"], ["wait", 0], ["type", "b"]], each=True)
assert head["proof"] == [[1, 1], [2, 1]] and raw == b"JJJ", head
# a call ends in time and says what is left
head, _ = run([["type", "a"], ["wait", 50], ["type", "b"]])
assert head["done"] == 1 and "time of one call" in head["stopped"]
"#
        ));
    }

    #[test]
    fn letting_go_tries_both_and_says_what_failed() {
        python(&format!(
            "{FAKE}{}",
            r#"
head, _ = run([["click", 5, 6, 1, 1], ["keys", [["KeyA"]]]])
assert not stuck
class Bad(FakeHands):
    def release(self):
        self.out = lambda dev, r: self.last(dev, r)
        super().release()
    def last(self, dev, report):
        log.append(("released", dev))
        if dev in self.dead: raise No("gone")
Hands = Bad
for dead, says in (((MOUSE,), ["a mouse button"]), ((KEYBOARD,), ["a key"]),
                   ((MOUSE, KEYBOARD), ["a key", "a mouse button"]), ((), [])):
    Bad.dead = dead
    head, _ = run([["click", 5, 6, 1, 1], ["keys", [["KeyA"]]]])
    assert stuck == says, stuck
    assert sorted(r[1] for r in log if r[0] == "released") == sorted([MOUSE, KEYBOARD]), log
# a key whose own release failed is let go again
class Up(FakeHands):
    n = 0
    def out(self, dev, report):
        Up.n += 1
        if Up.n == 2: raise No("gone")
        super().out(dev, report)
Hands = Up
head, _ = run([["keys", [["KeyA"]]]])
assert Up.n == 3 and not stuck and head["stopped"] == "gone", (Up.n, head)
"#
        ));
    }

    #[test]
    fn an_answer_is_never_too_big_to_be_read() {
        let most = format!("MOST = {}", crate::reach::ANSWER_MAX);
        python(&format!(
            "{FAKE}{most}{}",
            r#"
small = lambda img, edge, most: (b"J" * 300_000, [1568, 882])
head, raw = run([["type", "a"]] * 12, each=True)
assert head["done"] == 12 and head["dropped"] == 9, head
assert [p[0] for p in head["proof"]] == [1, 2] and len(raw) == 900_000
assert TOTAL + 100_000 < MOST
"#
        ));
    }

    #[test]
    fn only_real_files_of_the_folder_are_images() {
        python(
            r#"
import tempfile, shutil
top = os.path.realpath(tempfile.mkdtemp())
IMAGES = top + "/msd"
try:
    os.makedirs(IMAGES + "/sub")
    os.makedirs(top + "/msd-other")
    for f in ("/msd/a.iso", "/msd/sub/b.img", "/secret", "/msd-other/c.img"):
        with open(top + f, "wb") as out: out.write(b"x" * 600)
    os.symlink(top + "/secret", IMAGES + "/link.img")
    os.symlink(IMAGES + "/a.iso", IMAGES + "/inside.img")
    os.mkfifo(IMAGES + "/pipe.img")
    assert image("a.iso") == IMAGES + "/a.iso" and image("sub/b.img")
    assert image("inside.img") == IMAGES + "/a.iso"
    for bad in (top + "/secret", "../secret", "../msd-other/c.img", "link.img", "pipe.img",
                "sub", "", ".", "nothing", "../nothing"):
        assert image(bad) is None, bad
    assert [i["image"] for i in images()] == ["a.iso", "inside.img", "sub/b.img"], images()
    says = set()
    for bad in ("../secret", "../nothing", "nothing", "link.img"):
        try: drive({"as": "stick", "image": bad, "replug": False, "writable": True})
        except No as e: says.add(str(e))
    assert len(says) == 1 and not sent, says
finally:
    shutil.rmtree(top)
"#,
        );
    }

    #[test]
    fn the_power_button_is_let_go_and_a_stuck_one_is_said() {
        python(
            r#"
time.sleep = lambda s: None
calls, level, fails = [], {}, []
class Done:
    def __init__(self, out): self.stdout = out
def run(args, **_):
    calls.append(args[1:])
    _, do, pin, *rest = args
    if do == "set":
        if rest[-1] in fails:
            if fails.count(rest[-1]) < 9: fails.remove(rest[-1])
            raise subprocess.CalledProcessError(1, "pinctrl")
        if "ignored" not in fails: level[pin] = rest[-1]
    return Done("%s: op -- pd | %s // x" % (pin, "hi" if level.get(pin) == "dh" else "lo"))
subprocess.run = run
board = lambda: {"power_led_pin": 4, "power_led_inverted": False, "power_switch_pin": 23, "reset_switch_pin": 27}
def press(what, *f):
    global sent
    sent = False
    calls.clear(); level.clear(); stuck.clear(); fails[:] = f
    try: power({"press": what}); return None
    except (No, subprocess.CalledProcessError) as e: return str(e)
assert press("power") is None and sent and not stuck
assert [c for c in calls if c[0] == "set"] == [["set", "23", "op", "dh"], ["set", "23", "op", "dl"]], calls
assert press("reset") is None and calls[1][1] == "27"
# letting go fails twice, then works
assert press("hold", "dl", "dl") is None and level["23"] == "dl" and not stuck
# it never works
assert "letting it go failed" in press("power", *["dl"] * 9) and sent
assert stuck == ["the power button of the computer"]
# the press itself did not go out
assert press("power", "dh") and not sent and not stuck
assert "was not pressed" in press("power", "ignored") and not sent and not stuck
"#,
        );
    }

    #[test]
    fn a_program_that_is_ended_lets_go_first() {
        python(&format!(
            "{FAKE}{}",
            r#"
signal.signal(signal.SIGTERM, ended)
class Killed(FakeHands):
    def out(self, dev, report):
        super().out(dev, report)
        if len(log) == 2: os.kill(os.getpid(), signal.SIGTERM)
Hands = Killed
try:
    run([["keys", [["MetaLeft", "KeyA"]]], ["type", "b"]])
    raise SystemExit("went on")
except Ended:
    assert log[-1] == bytes(8) and len(log) == 3, log
"#
        ));
    }

    #[test]
    fn status_answers_without_the_power_board() {
        python(
            r#"
subprocess.run = lambda *a, **k: type("R", (), {"stdout": "\tActive width: 800\n\tActive height: 600\n"})
def board(): raise ValueError("no")
usb, in_drive, images, online = lambda: "configured", lambda: None, lambda: [], lambda s: None
head, _ = status({})
assert head["power_light"] == "could not be read" and head["picture"] == "800x600", head
"#,
        );
    }
}
