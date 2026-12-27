//! `--join --join-wait SECS` (FT-1630): the client of a long job. It only
//! joins a running ledger service, like `--join`, but a service that is away
//! (restarting for an update) is waited for, at the start and in the middle,
//! up to the limit each time. Then the job carries on.
//!
//! A call whose answer was lost with the service is sent again only when
//! that cannot write twice: a read, or a write whose `idempotency_key` the
//! service answers as a repeat (keys are read back from the ledger at
//! start, before anything else is looked at). Every other call gets one
//! error that says it is not known if it was written, and the connection
//! stays open for the next.

use super::{
    Attempt, ClientOptions, Connected, JOIN_REPLY, LOST_CALL, path_fits, replay, request_id,
    response_id, rpc_error, say_connected, socket_path, try_connect,
};
use crate::tools::ToolDef;
use serde_json::Value;
use std::collections::VecDeque;
use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader, Lines};

/// The pause between two tries: it doubles from the first to the last.
const FIRST_PAUSE: Duration = Duration::from_millis(100);
const LAST_PAUSE: Duration = Duration::from_secs(2);
/// A link that held this long, or brought an answer, ends an outage.
const STEADY: Duration = Duration::from_secs(10);
/// How often one call is sent at most: a call that takes the service down
/// each time must not do so for ever.
const MAX_SENDS: u32 = 3;
const CANCELLED: &str = "notifications/cancelled";
/// A request that has no answer yet.
struct Call {
    id: String,
    line: String,
    /// Sending it again cannot write twice.
    repeat: bool,
    sends: u32,
}

/// May this request be sent again when its answer was lost? `narrow`: the
/// door has an allowlist.
fn may_repeat(v: &Value, narrow: bool, tools: &[ToolDef]) -> bool {
    match v["method"].as_str().unwrap_or("") {
        "initialize"
        | "ping"
        | "tools/list"
        | "resources/list"
        | "resources/templates/list"
        | "resources/read"
        | "prompts/list"
        | "prompts/get" => true,
        "tools/call" => {
            let args = &v["params"]["arguments"];
            let name = v["params"]["name"].as_str().unwrap_or("");
            let Some(def) = tools.iter().find(|t| t.name == name) else {
                return false;
            };
            if def.read_only
                || (name == "device" && matches!(args["do"].as_str(), Some("list" | "check")))
            {
                return true;
            }
            let takes_key = def.schema["required"]
                .as_array()
                .is_some_and(|r| r.iter().any(|x| x == "idempotency_key"));
            let keyed = takes_key
                && args["idempotency_key"]
                    .as_str()
                    .is_some_and(|k| !k.trim().is_empty());
            // a narrow door applies only plans of its own connection and
            // says "nothing was done" of any other before the key is looked
            // at
            keyed && !(narrow && name == "apply" && args.get("plan_id").is_some())
        }
        _ => false,
    }
}

/// The error of a sent call that is not sent again.
fn not_known(id: &str) -> String {
    rpc_error(
        id,
        &format!(
            "{LOST_CALL}; it is not known if it was written, and it was not sent again. Check with get or find before you retry; the connection is open for the next call"
        ),
    )
}

/// Drop every call the app cancelled while the service was away: it is
/// never sent, and the new service knows nothing to cancel.
fn drop_cancelled(calls: &mut Vec<Call>, queued: &mut VecDeque<String>) {
    let mut keep: Vec<(Option<String>, String)> = Vec::new();
    for l in queued.drain(..) {
        let v: Value = serde_json::from_str(&l).unwrap_or(Value::Null);
        if v["method"] == CANCELLED {
            let id = v["params"]["requestId"].to_string();
            calls.retain(|c| c.id != id);
            keep.retain(|(i, _)| i.as_ref() != Some(&id));
        } else {
            keep.push((request_id(&v), l));
        }
    }
    queued.extend(keep.into_iter().map(|(_, l)| l));
}

/// One time the service is away.
struct Outage {
    since: Instant,
    limit: Duration,
    pause: Duration,
    said: bool,
}

impl Outage {
    fn new(limit: Duration) -> Outage {
        Outage {
            since: Instant::now(),
            limit,
            pause: FIRST_PAUSE,
            said: false,
        }
    }

    fn left(&self) -> Duration {
        self.limit.saturating_sub(self.since.elapsed())
    }

    fn next_pause(&mut self) -> Duration {
        let p = self.pause.min(self.left());
        self.pause = (self.pause * 2).min(LAST_PAUSE);
        p
    }

    /// On stderr, once: the wait starts.
    fn say(&mut self, sock: &Path) {
        if !self.said {
            self.said = true;
            eprintln!(
                "flynnos-mcp: the ledger service does not answer on {}; waiting up to {} s for it",
                sock.display(),
                self.limit.as_secs()
            );
        }
    }

    fn gave_up(&self, sock: &Path) -> String {
        format!(
            "no ledger service answered on {} for {} s (--join-wait), so this stopped; check `systemctl status flynnosd`, then run it again (a write sent again with the same idempotency_key is written once)",
            sock.display(),
            self.limit.as_secs()
        )
    }
}

/// `f`, keeping what the app sends meanwhile for later. `None`: the app
/// closed its input.
async fn watching<T, R: AsyncBufRead + Unpin>(
    input: &mut Lines<R>,
    queued: &mut VecDeque<String>,
    f: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(f);
    loop {
        tokio::select! {
            biased;
            r = &mut f => return Some(r),
            l = input.next_line() => match l {
                Ok(Some(l)) => queued.push_back(l),
                _ => return None,
            },
        }
    }
}

/// A greeted service, waited for until the outage's limit. `None`: the app
/// closed its input first. A refusal is final and is not waited out.
async fn reach<R: AsyncBufRead + Unpin>(
    opts: &ClientOptions,
    sock: &Path,
    o: &mut Outage,
    input: &mut Lines<R>,
    queued: &mut VecDeque<String>,
) -> Result<Option<Connected>, String> {
    loop {
        let left = o.left();
        if left.is_zero() {
            return Err(o.gave_up(sock));
        }
        // a service that starts takes the connection at once and answers
        // when it has read its ledger: that is waiting too
        let attempt = async {
            let t = try_connect(sock, &opts.hello, left);
            tokio::pin!(t);
            match tokio::time::timeout(JOIN_REPLY, &mut t).await {
                Ok(r) => r,
                Err(_) => {
                    o.say(sock);
                    t.await
                }
            }
        };
        match watching(input, queued, attempt).await {
            None => return Ok(None),
            Some(Ok(Attempt::Ready(c))) => return Ok(Some(c)),
            Some(Ok(Attempt::Nobody | Attempt::Lost)) => {}
            Some(Err(_)) if o.left().is_zero() => return Err(o.gave_up(sock)),
            Some(Err(e)) => return Err(e),
        }
        o.say(sock);
        let pause = tokio::time::sleep(o.next_pause());
        if watching(input, queued, pause).await.is_none() {
            return Ok(None);
        }
    }
}

async fn next_input<R: AsyncBufRead + Unpin>(
    input: &mut Lines<R>,
    queued: &mut VecDeque<String>,
) -> Option<String> {
    match queued.pop_front() {
        Some(l) => Some(l),
        None => input.next_line().await.ok().flatten(),
    }
}

async fn put<W: AsyncWrite + Unpin>(out: &mut W, line: &str) -> Result<(), String> {
    out.write_all(line.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    out.flush().await.map_err(|e| e.to_string())
}

/// [`super::proxy_io`] for `--join-wait`.
pub(super) async fn proxy<R, W>(
    opts: &ClientOptions,
    limit: Duration,
    mut input: Lines<R>,
    out: &mut W,
) -> Result<(), String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let sock = socket_path(&opts.ledger);
    path_fits(&sock).map_err(|e| e.to_string())?;
    let tools = crate::tools::catalog();
    let narrow = opts.hello.allow.is_some();
    let mut init: Option<(String, String)> = None; // (line, id)
    let mut initialized: Option<String> = None;
    let mut calls: Vec<Call> = Vec::new();
    let mut queued: VecDeque<String> = VecDeque::new();
    let mut first = true;
    let mut o = Outage::new(limit);
    loop {
        let conn = match reach(opts, &sock, &mut o, &mut input, &mut queued).await? {
            Some(c) => c,
            // the app is done; with calls open it was cut short
            None if calls.is_empty() && queued.is_empty() => return Ok(()),
            None => {
                return Err(
                    "the app closed its input while the ledger service was away; its last calls were not answered"
                        .into(),
                );
            }
        };
        let pid = conn.hub_pid;
        if first && !o.said {
            say_connected(&conn);
        }
        let (rd, mut wr) = conn.stream.into_split();
        let mut hub = BufReader::new(rd).lines();
        if let Some((line, id)) = &init {
            let again = replay(&mut wr, &mut hub, line, id, initialized.as_deref());
            let again = tokio::time::timeout(o.left(), again);
            let answer = match watching(&mut input, &mut queued, again).await {
                Some(Ok(Ok(v))) => v,
                // gone again, silent to the limit, or the app is done:
                // `reach` decides
                _ => {
                    o.say(&sock);
                    let pause = tokio::time::sleep(o.next_pause());
                    let _ = watching(&mut input, &mut queued, pause).await;
                    continue;
                }
            };
            if let Some(at) = calls.iter().position(|c| c.id == *id) {
                // the app still waits for this answer
                calls.remove(at);
                put(out, &format!("{answer}\n")).await?;
            } else if answer.get("result").is_none() {
                return Err(format!(
                    "the ledger service came back but refused this client's hello ({}); run this again",
                    answer["error"]["message"]
                        .as_str()
                        .unwrap_or("no reason given")
                ));
            }
        }
        if o.said {
            eprintln!(
                "flynnos-mcp: the ledger service is back (pid {pid}) after {} s; carrying on",
                o.since.elapsed().as_secs()
            );
        } else if !first {
            eprintln!("flynnos-mcp: reconnected to the ledger service (pid {pid})");
        }
        first = false;
        drop_cancelled(&mut calls, &mut queued);
        let mut alive = true;
        let mut answered = false;
        let up = Instant::now();
        for c in &mut calls {
            c.sends += 1;
            if wr.write_all(c.line.as_bytes()).await.is_err() {
                alive = false;
                break;
            }
        }
        while alive {
            tokio::select! {
                l = next_input(&mut input, &mut queued) => {
                    let Some(mut l) = l else {
                        // the app closed stdin: done
                        let _ = wr.shutdown().await;
                        return Ok(());
                    };
                    let v: Value = serde_json::from_str(&l).unwrap_or(Value::Null);
                    let method = v["method"].as_str().unwrap_or("");
                    if method == "notifications/initialized" {
                        initialized = Some(l.clone());
                    } else if method == CANCELLED {
                        // the app wants no answer: never send it again
                        let id = v["params"]["requestId"].to_string();
                        calls.retain(|c| c.id != id);
                    }
                    let id = request_id(&v);
                    if method == "initialize" && let Some(id) = &id {
                        init = Some((l.clone(), id.clone()));
                    }
                    l.push('\n');
                    alive = wr.write_all(l.as_bytes()).await.is_ok();
                    if let Some(id) = id {
                        let repeat = may_repeat(&v, narrow, &tools);
                        calls.push(Call { id, line: l, repeat, sends: 1 });
                    }
                }
                l = hub.next_line() => {
                    let Ok(Some(l)) = l else { break };
                    // a line cut short by the service's end is no message
                    let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
                    if let Some(id) = response_id(&v) {
                        answered = true;
                        calls.retain(|c| c.id != id);
                    }
                    put(out, &format!("{l}\n")).await?;
                }
            }
        }
        // the link is lost: answer what must not be repeated now, keep the rest
        let (keep, lost): (Vec<Call>, Vec<Call>) = calls
            .into_iter()
            .partition(|c| c.repeat && c.sends < MAX_SENDS);
        calls = keep;
        for c in &lost {
            put(out, &not_known(&c.id)).await?;
        }
        if answered || up.elapsed() >= STEADY {
            o = Outage::new(limit);
        } else {
            // it greets and hangs up, again and again: still the same outage,
            // so the pause grows on and the limit holds
            o.said = false;
            let pause = tokio::time::sleep(o.next_pause());
            let _ = watching(&mut input, &mut queued, pause).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, args: Value) -> Value {
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})
    }

    #[test]
    fn only_reads_and_keyed_writes_are_sent_again() {
        let tools = crate::tools::catalog();
        let k = "k-join-wait-1";
        for (v, wide, narrow) in [
            (json!({"id":1,"method":"tools/list"}), true, true),
            (json!({"id":1,"method":"something/new"}), false, false),
            (call("find", json!({"queries":[{}]})), true, true),
            (call("plan", json!({"ops":[]})), true, true),
            (
                call("device", json!({"do":"check","job":"J-1"})),
                true,
                true,
            ),
            (
                call("device", json!({"do":"run","command":"x"})),
                false,
                false,
            ),
            // a key where the tool takes none protects nothing
            (
                call("device", json!({"do":"run","idempotency_key":k})),
                false,
                false,
            ),
            (
                call("home_assistant", json!({"do":"ws","name":"call_service"})),
                false,
                false,
            ),
            (
                call(
                    "comment",
                    json!({"id":"FT-1","body":"x","idempotency_key":k}),
                ),
                true,
                true,
            ),
            (
                call("comment", json!({"id":"FT-1","body":"x"})),
                false,
                false,
            ),
            (
                call("comment", json!({"id":"FT-1","idempotency_key":" "})),
                false,
                false,
            ),
            // the plan of another connection is refused on a narrow door
            (
                call("apply", json!({"plan_id":"pl-1","idempotency_key":k})),
                true,
                false,
            ),
            (
                call(
                    "apply",
                    json!({"ops":[{"op":"capture","subject":"x"}],"idempotency_key":k}),
                ),
                true,
                true,
            ),
            (
                call("not_a_tool", json!({"idempotency_key":k})),
                false,
                false,
            ),
        ] {
            assert_eq!(may_repeat(&v, false, &tools), wide, "wide: {v}");
            assert_eq!(may_repeat(&v, true, &tools), narrow, "narrow: {v}");
        }
    }

    #[test]
    fn the_pause_grows_to_its_cap_and_never_passes_the_limit() {
        let mut o = Outage::new(Duration::from_secs(3600));
        let p: Vec<u128> = (0..7).map(|_| o.next_pause().as_millis()).collect();
        assert_eq!(p, [100, 200, 400, 800, 1600, 2000, 2000]);
        assert!(Outage::new(Duration::ZERO).next_pause().is_zero());
    }
}
