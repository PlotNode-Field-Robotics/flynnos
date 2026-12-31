//! FT-207: forms for small questions. The real binary over stdio, a fake
//! client: "is this what you said?" (`apply` op `confirm_words`) asks Flynn
//! with an elicitation form (MCP form mode) in both revisions, only when the
//! client declared the capability; accept moves a decision's words from
//! `relayed` to `relayed_form_yes`; decline, cancel and "no" write nothing; the
//! schema sent is flat and holds no secret; no form answer is ever owner
//! proof. Synthetic data only.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const NEW: &str = "2026-07-28";
const OLD: &str = "2025-11-25";

struct Srv {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    next: u64,
    dir: std::path::PathBuf,
    /// The revision this client speaks, and the capabilities it declared.
    new: bool,
    caps: Value,
    /// Every request the server sent the client.
    asked: Vec<Value>,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Stop the hub now, not after its idle second: one that has redacted
        // text holds the scrubber (about 50 MB), and several of them at once
        // did not fit beside the memory hog of the virtual ARCADE (FT-46).
        // The guard removes the folder once the hub is stopped.
        drop(crate::hub::Hubs(self.dir.join("disc.seg")));
    }
}

fn start(tag: &str, new: bool, caps: Value) -> Srv {
    let dir = std::env::temp_dir().join(format!("fmforms-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ledger = dir.join("disc.seg");
    let mut child = Command::new(env!("CARGO_BIN_EXE_flynnos-mcp"))
        .args([
            "--data",
            ledger.to_str().unwrap(),
            "--agent",
            "code",
            "--session",
            "s-forms",
            "--hub-idle",
            "1",
        ])
        .env_remove("FLYNNOS_AGENT")
        .env_remove("FLYNNOS_SESSION")
        .env_remove("FLYNNOS_READ_ONLY")
        .env_remove("FLYNNOS_TIME_ZONE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let out = BufReader::new(child.stdout.take().unwrap());
    let mut s = Srv {
        child,
        stdin,
        out,
        next: 0,
        dir,
        new,
        caps,
        asked: Vec::new(),
    };
    if new {
        let d = s.raw("server/discover", json!({"_meta": s.meta()}), &mut |_| {
            json!({})
        });
        assert!(d.get("error").is_none(), "{d}");
    } else {
        let i = s.raw(
            "initialize",
            json!({"protocolVersion": OLD, "capabilities": s.caps,
                "clientInfo": {"name": "t", "version": "1"}}),
            &mut |_| json!({}),
        );
        assert_eq!(i["result"]["protocolVersion"], OLD, "{i}");
        s.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    }
    s
}

impl Srv {
    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn meta(&self) -> Value {
        json!({
            "io.modelcontextprotocol/protocolVersion": NEW,
            "io.modelcontextprotocol/clientInfo": {"name": "t", "version": "1"},
            "io.modelcontextprotocol/clientCapabilities": self.caps,
        })
    }

    /// One request and its response; a request the server sends meanwhile is
    /// recorded and answered by `on_ask`.
    fn raw(
        &mut self,
        method: &str,
        params: Value,
        on_ask: &mut dyn FnMut(&Value) -> Value,
    ) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        loop {
            let mut line = String::new();
            assert!(
                self.out.read_line(&mut line).unwrap() > 0,
                "closed on {method}"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            if v.get("method").is_some() {
                if v.get("id").is_some() {
                    self.asked.push(v.clone());
                    let result = on_ask(&v);
                    self.send(&json!({"jsonrpc":"2.0","id":v["id"].clone(),"result":result}));
                }
                continue;
            }
            if v["id"] == json!(id) {
                return v;
            }
        }
    }

    /// A tool call; `extra` goes beside `name` and `arguments` in the params.
    fn tool(
        &mut self,
        name: &str,
        args: Value,
        extra: Value,
        on_ask: &mut dyn FnMut(&Value) -> Value,
    ) -> Value {
        let mut p = json!({"name": name, "arguments": args});
        if self.new {
            p["_meta"] = self.meta();
        }
        if let Some(o) = extra.as_object() {
            for (k, v) in o {
                p[k] = v.clone();
            }
        }
        self.raw("tools/call", p, on_ask)
    }

    /// A call the server must not turn into a question.
    fn plain(&mut self, name: &str, args: Value) -> Value {
        let r = self.tool(name, args, json!({}), &mut |v| {
            panic!("unexpected request {v}")
        });
        assert!(r.get("error").is_none(), "{r}");
        r["result"].clone()
    }

    /// A decision whose words an agent relayed; its id.
    fn relayed(&mut self, words: &str) -> String {
        let p = self.plain(
            "plan",
            json!({"ops": [{"op": "create", "kind": "decision",
                "fields": {"title": "synthetic decision", "words": words, "words_label": "relayed"}}]}),
        );
        let plan_id = p["structuredContent"]["plan_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let a = self.plain(
            "apply",
            json!({"plan_id": plan_id, "idempotency_key": format!("k-make-{}", self.next)}),
        );
        assert_ne!(a["isError"], json!(true), "{a}");
        a["structuredContent"]["data"]["created_ids"][0]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn label(&mut self, id: &str) -> Value {
        let g = self.plain("get", json!({"ids": [id], "view": "full"}));
        g["structuredContent"]["items"][0]["fields"]["words_label"].clone()
    }

    fn confirm(
        &mut self,
        id: &str,
        key: &str,
        extra: Value,
        on_ask: &mut dyn FnMut(&Value) -> Value,
    ) -> Value {
        let r = self.tool(
            "apply",
            json!({"ops": [{"op": "confirm_words", "id": id}], "idempotency_key": key}),
            extra,
            on_ask,
        );
        assert!(r.get("error").is_none(), "{r}");
        r["result"].clone()
    }
}

fn accept(said: &str) -> Value {
    json!({"action": "accept", "content": {"said_it": said}})
}

fn code_of(r: &Value) -> &Value {
    &r["structuredContent"]["error"]["code"]
}

/// What the wire form must look like, whatever the revision: a flat object of
/// a few short properties, nothing nested, no default, no secret.
fn assert_flat_and_clean(ask: &Value) {
    let p = &ask["params"];
    assert_eq!(p["mode"], "form", "{ask}");
    assert!(
        p["message"]
            .as_str()
            .unwrap()
            .contains("Is this what you said?"),
        "{ask}"
    );
    let s = &p["requestedSchema"];
    assert_eq!(s["type"], "object", "{ask}");
    let props = s["properties"].as_object().unwrap();
    assert!(!props.is_empty() && props.len() <= 4, "{ask}");
    for (name, prop) in props {
        for secret in ["password", "secret", "token", "key", "card", "pin"] {
            assert!(!name.to_lowercase().contains(secret), "{ask}");
        }
        assert!(
            matches!(prop["type"].as_str(), Some("string" | "boolean")),
            "{ask}"
        );
        assert!(prop.get("default").is_none(), "{ask}");
        assert!(
            prop.get("properties").is_none() && prop.get("items").is_none(),
            "{ask}"
        );
    }
}

// ---- 2025-11-25 session: the server sends elicitation/create

#[test]
fn session_accept_moves_relayed_words_to_relayed_form_yes() {
    let mut s = start("acc", false, json!({"elicitation": {"form": {}}}));
    let id = s.relayed("synthetic words one");
    assert_eq!(s.label(&id), "relayed");
    let r = s.confirm(&id, "k-confirm-1", json!({}), &mut |_| accept("yes"));
    assert_ne!(r["isError"], json!(true), "{r}");
    assert_eq!(r["structuredContent"]["mws"]["outcome"], "applied", "{r}");
    assert_eq!(
        r["structuredContent"]["mws"]["form"]["label"], "relayed_form_yes",
        "{r}"
    );
    assert_eq!(s.asked.len(), 1);
    assert_eq!(s.asked[0]["method"], "elicitation/create");
    assert!(
        s.asked[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("synthetic words one")
    );
    assert_flat_and_clean(&s.asked[0]);
    assert_eq!(s.label(&id), "relayed_form_yes");
    // the write is the agent's: the record carries the form's reason and the
    // provenance of an agent, never the owner's
    let g = s.plain("get", json!({"ids": [id], "view": "full"}));
    assert_eq!(g["structuredContent"]["items"][0]["prov"], "agent", "{g}");
    // the same key again is the same answer, and asks nothing more
    let again = s.confirm(&id, "k-confirm-1", json!({}), &mut |v| {
        panic!("asked again: {v}")
    });
    assert_ne!(again["isError"], json!(true), "{again}");
    assert_eq!(
        again["structuredContent"]["mws"]["replayed"],
        json!(true),
        "{again}"
    );
}

#[test]
fn empty_elicitation_capability_means_form_mode() {
    let mut s = start("empty", false, json!({"elicitation": {}}));
    let id = s.relayed("synthetic words two");
    let r = s.confirm(&id, "k-confirm-2", json!({}), &mut |_| accept("yes"));
    assert_eq!(r["structuredContent"]["mws"]["outcome"], "applied", "{r}");
    assert_eq!(s.label(&id), "relayed_form_yes");
}

#[test]
fn session_decline_cancel_and_no_write_nothing() {
    let mut s = start("dc", false, json!({"elicitation": {}}));
    let id = s.relayed("synthetic words three");
    let answers = [
        ("declined", json!({"action": "decline"})),
        ("cancelled", json!({"action": "cancel"})),
        ("not_his_words", accept("no")),
    ];
    for (i, (result, answer)) in answers.into_iter().enumerate() {
        let r = s.confirm(&id, &format!("k-confirm-3-{i}"), json!({}), &mut |_| {
            answer.clone()
        });
        assert_ne!(r["isError"], json!(true), "{r}");
        assert_eq!(
            r["structuredContent"]["mws"]["outcome"], "not_applied",
            "{r}"
        );
        assert_eq!(
            r["structuredContent"]["mws"]["form"]["result"], result,
            "{r}"
        );
        assert_eq!(s.label(&id), "relayed", "{result} must write nothing");
    }
}

#[test]
fn an_answer_that_does_not_fit_the_form_writes_nothing() {
    let mut s = start("fit", false, json!({"elicitation": {}}));
    let id = s.relayed("synthetic words four");
    let bad = [
        json!({"action": "accept", "content": {"said_it": "maybe"}}),
        json!({"action": "accept", "content": {"said_it": "yes", "password": "x"}}),
        json!({"action": "accept", "content": {}}),
        json!({"action": "accept"}),
    ];
    for (i, b) in bad.into_iter().enumerate() {
        let r = s.confirm(&id, &format!("k-confirm-4-{i}"), json!({}), &mut |_| {
            b.clone()
        });
        assert_eq!(r["isError"], json!(true), "{b}: {r}");
        assert_eq!(code_of(&r), "invalid_argument", "{r}");
        assert_eq!(s.label(&id), "relayed");
    }
}

#[test]
fn without_the_capability_no_form_is_sent_and_a_question_is_suggested() {
    for (tag, new, caps) in [
        ("nocap-old", false, json!({})),
        ("nocap-new", true, json!({})),
        ("urlonly", false, json!({"elicitation": {"url": {}}})),
    ] {
        let mut s = start(tag, new, caps);
        let id = s.relayed("synthetic words five");
        let r = s.confirm(&id, "k-confirm-5", json!({}), &mut |v| {
            panic!("{tag}: asked {v}")
        });
        assert_eq!(r["isError"], json!(true), "{tag}: {r}");
        assert_eq!(code_of(&r), "not_supported", "{tag}: {r}");
        let next = &r["structuredContent"]["error"]["legal_next"];
        let hint = next
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["tool"] == "plan")
            .unwrap();
        assert_eq!(
            hint["arguments"]["ops"][0]["fields"]["status"], "asked",
            "{tag}"
        );
        assert_eq!(
            hint["arguments"]["ops"][0]["fields"]["waiting_on"], "owner",
            "{tag}"
        );
        assert!(s.asked.is_empty(), "{tag}");
        assert_eq!(s.label(&id), "relayed", "{tag}");
    }
}

// ---- 2026-07-28: the form travels in an InputRequiredResult

/// The first call of a confirm: the question the server asked, its key.
fn asked_key(s: &mut Srv, id: &str, idem: &str) -> (String, Value) {
    let first = s.confirm(id, idem, json!({}), &mut |v| {
        panic!("a request in 2026-07-28: {v}")
    });
    assert_eq!(first["resultType"], "input_required", "{first}");
    let reqs = first["inputRequests"].as_object().unwrap();
    assert_eq!(reqs.len(), 1, "{first}");
    let (key, ask) = reqs.iter().next().unwrap();
    (key.clone(), ask.clone())
}

#[test]
fn new_revision_asks_in_the_result_and_writes_on_the_retry() {
    let mut s = start("mrtr", true, json!({"elicitation": {}}));
    let id = s.relayed("synthetic words six");
    let (key, ask) = asked_key(&mut s, &id, "k-confirm-6");
    assert!(s.asked.is_empty());
    assert_eq!(ask["method"], "elicitation/create", "{ask}");
    assert_flat_and_clean(&ask);
    assert_eq!(s.label(&id), "relayed", "asking writes nothing");
    // an answer under another key is not this question's answer: asked again
    let wrong = s.confirm(
        &id,
        "k-confirm-6",
        json!({"inputResponses": {"some-other-key": accept("yes")}}),
        &mut |v| panic!("{v}"),
    );
    assert_eq!(wrong["resultType"], "input_required", "{wrong}");
    assert_eq!(s.label(&id), "relayed");
    // accepted on the retry, under the key the server issued
    let done = s.confirm(
        &id,
        "k-confirm-6",
        json!({"inputResponses": {key.clone(): accept("yes")}}),
        &mut |v| panic!("{v}"),
    );
    assert_eq!(
        done["structuredContent"]["mws"]["outcome"], "applied",
        "{done}"
    );
    assert_eq!(s.label(&id), "relayed_form_yes");
    // the same call again is the stored result, not a new question
    let again = s.confirm(
        &id,
        "k-confirm-6",
        json!({"inputResponses": {key: accept("yes")}}),
        &mut |v| panic!("{v}"),
    );
    assert_ne!(again["isError"], json!(true), "{again}");
    assert_eq!(
        again["structuredContent"]["mws"]["replayed"],
        json!(true),
        "{again}"
    );
}

#[test]
fn new_revision_decline_cancel_and_no_write_nothing() {
    let mut s = start("mrtr-no", true, json!({"elicitation": {"form": {}}}));
    let id = s.relayed("synthetic words seven");
    for (i, (result, answer)) in [
        ("declined", json!({"action": "decline"})),
        ("cancelled", json!({"action": "cancel"})),
        ("not_his_words", accept("no")),
    ]
    .into_iter()
    .enumerate()
    {
        let idem = format!("k-confirm-7-{i}");
        let (key, _) = asked_key(&mut s, &id, &idem);
        let r = s.confirm(
            &id,
            &idem,
            json!({"inputResponses": {key.clone(): answer}}),
            &mut |v| panic!("{v}"),
        );
        assert_eq!(
            r["structuredContent"]["mws"]["form"]["result"], result,
            "{r}"
        );
        assert_eq!(s.label(&id), "relayed");
        // an answered question is used up: the key does not answer twice
        let twice = s.confirm(
            &id,
            &idem,
            json!({"inputResponses": {key: accept("yes")}}),
            &mut |v| panic!("{v}"),
        );
        assert_eq!(twice["isError"], json!(true), "{twice}");
        assert_eq!(s.label(&id), "relayed");
    }
}

#[test]
fn an_unprompted_input_response_is_refused() {
    let mut s = start("mrtr-un", true, json!({"elicitation": {}}));
    let id = s.relayed("synthetic words eight");
    let display = id.clone();
    // a made-up key on the very first call: the server never asked
    let guess = format!("confirm_words-{display}-00000000000000000000000000000000");
    let r = s.confirm(
        &id,
        "k-confirm-8",
        json!({"inputResponses": {guess: accept("yes")}}),
        &mut |v| panic!("{v}"),
    );
    assert_eq!(r["isError"], json!(true), "{r}");
    assert_eq!(code_of(&r), "invalid_argument", "{r}");
    assert_eq!(s.label(&id), "relayed");
    // a question asked about one item does not answer for another
    let other = s.relayed("synthetic words eight b");
    let (key, _) = asked_key(&mut s, &id, "k-confirm-8b");
    let r = s.confirm(
        &other,
        "k-confirm-8c",
        json!({"inputResponses": {key: accept("yes")}}),
        &mut |v| panic!("{v}"),
    );
    assert_eq!(r["isError"], json!(true), "{r}");
    assert_eq!(s.label(&other), "relayed");
    assert_eq!(s.label(&id), "relayed");
}

// ---- the label and the owner

/// Plans the ops and, if the plan is allowed, applies it: the label must
/// stay `relayed` either way, and the refusal must be RC-015's.
fn assert_form_label_refused(s: &mut Srv, ops: Value, what: &str) {
    let p = s.tool("plan", json!({"ops": ops}), json!({}), &mut |v| {
        panic!("{v}")
    });
    let refused = if p["result"]["isError"] == json!(true) {
        p["result"].clone()
    } else {
        let pid = p["result"]["structuredContent"]["plan_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{what}: {p}"))
            .to_owned();
        let a = s.tool(
            "apply",
            json!({"plan_id": pid, "idempotency_key": format!("k-resv-{what}")}),
            json!({}),
            &mut |v| panic!("{v}"),
        );
        a["result"].clone()
    };
    assert_eq!(refused["isError"], json!(true), "{what}: {refused}");
    assert!(refused.to_string().contains("RC-015"), "{what}: {refused}");
}

#[test]
fn an_agent_cannot_write_the_form_label_itself() {
    let mut s = start("resv", false, json!({"elicitation": {}}));
    let id = s.relayed("synthetic words nine");
    // a plain update, by plan
    assert_form_label_refused(
        &mut s,
        json!([{"op": "update", "id": id, "expected_version": "v:1", "set": {"words_label": "relayed_form_yes"}}]),
        "update",
    );
    // the same text built by a template, so no string in the request is the label
    assert_form_label_refused(
        &mut s,
        json!([{"op": "for_each", "values": ["form_yes"],
            "template": {"op": "update", "id": id, "expected_version": "v:1",
                "set": {"words_label": "relayed_{value}"}}}]),
        "for_each",
    );
    // a create that carries it
    assert_form_label_refused(
        &mut s,
        json!([{"op": "create", "kind": "decision",
            "fields": {"title": "x", "words": "w", "words_label": "relayed_form_yes"}}]),
        "create",
    );
    // an inline apply that sets it
    let r = s.tool(
        "apply",
        json!({"ops": [{"op": "update", "id": id, "expected_version": "v:1", "set": {"words_label": "relayed_form_yes"}}],
            "idempotency_key": "k-resv-inline"}),
        json!({}),
        &mut |v| panic!("{v}"),
    );
    assert_eq!(r["result"]["isError"], json!(true), "{r}");
    assert!(r.to_string().contains("RC-015"), "{r}");
    assert_eq!(s.label(&id), "relayed");
    // a title that merely says the label is not a write of it
    let p = s.plain(
        "plan",
        json!({"ops": [{"op": "create", "kind": "task", "fields": {"subject": "mention relayed_form_yes in a title"}}]}),
    );
    assert_ne!(p["isError"], json!(true), "{p}");
}

#[test]
fn a_form_answer_never_counts_as_the_owner() {
    let mut s = start("owner", false, json!({"elicitation": {}}));
    let id = s.relayed("synthetic words ten");
    let r = s.confirm(&id, "k-confirm-10", json!({}), &mut |_| accept("yes"));
    assert_eq!(r["structuredContent"]["mws"]["outcome"], "applied", "{r}");
    // the labels only the owner writes (RC-012) stay closed after a form yes
    for label in ["owner", "owner_confirmed"] {
        let g = s.plain("get", json!({"ids": [id], "view": "full"}));
        let v = g["structuredContent"]["items"][0]["v"]
            .as_str()
            .unwrap()
            .to_owned();
        let r = s.tool(
            "apply",
            json!({"ops": [{"op": "update", "id": id, "expected_version": v, "set": {"words_label": label},
                "reason": "form said yes"}], "idempotency_key": format!("k-own-{label}")}),
            json!({}),
            &mut |v| panic!("{v}"),
        );
        assert_eq!(r["result"]["isError"], json!(true), "{label}: {r}");
        assert_eq!(s.label(&id), "relayed_form_yes", "{label}");
    }
    // the answer of a question is the owner's (RL-56): still refused to this caller
    let p = s.plain(
        "plan",
        json!({"ops": [{"op": "create", "kind": "question", "fields": {"subject": "synthetic question?"}}]}),
    );
    let pid = p["structuredContent"]["plan_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let a = s.plain(
        "apply",
        json!({"plan_id": pid, "idempotency_key": "k-q-make"}),
    );
    let q = a["structuredContent"]["data"]["created_ids"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let g = s.plain("get", json!({"ids": [q], "view": "full"}));
    let v = g["structuredContent"]["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = s.tool(
        "apply",
        json!({"ops": [{"op": "update", "id": q, "expected_version": v, "set": {"answer": "yes"}}],
            "idempotency_key": "k-q-answer"}),
        json!({}),
        &mut |v| panic!("{v}"),
    );
    assert_eq!(r["result"]["isError"], json!(true), "{r}");
}

#[test]
fn only_words_a_decision_relayed_can_be_confirmed() {
    let mut s = start("kinds", false, json!({"elicitation": {}}));
    // a task has no words
    let p = s.plain(
        "plan",
        json!({"ops": [{"op": "create", "kind": "task", "fields": {"subject": "synthetic task"}}]}),
    );
    let pid = p["structuredContent"]["plan_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let a = s.plain(
        "apply",
        json!({"plan_id": pid, "idempotency_key": "k-t-make"}),
    );
    let t = a["structuredContent"]["data"]["created_ids"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let r = s.confirm(&t, "k-confirm-t", json!({}), &mut |v| panic!("{v}"));
    assert_eq!(code_of(&r), "illegal_state", "{r}");
    // a missing id
    let r = s.confirm("F-9999", "k-confirm-nf", json!({}), &mut |v| panic!("{v}"));
    assert_eq!(r["isError"], json!(true), "{r}");
    assert!(
        matches!(code_of(&r).as_str(), Some("not_found" | "invalid_argument")),
        "{r}"
    );
    // the op goes alone, with only op and id
    let r = s.tool(
        "apply",
        json!({"ops": [{"op": "confirm_words", "id": t, "set": {"x": 1}}], "idempotency_key": "k-confirm-x"}),
        json!({}),
        &mut |v| panic!("{v}"),
    );
    assert_eq!(r["result"]["isError"], json!(true), "{r}");
    assert!(s.asked.is_empty());
}

#[test]
fn ft1913_a_confirmed_words_record_carries_the_model() {
    let mut s = start("model", false, json!({"elicitation": {"form": {}}}));
    let id = s.relayed("synthetic words with a model");
    let b = s.plain("brief", json!({"mode": "session", "model": "test-model-1"}));
    let session = b["structuredContent"]["session"].clone();
    let r = s.tool(
        "apply",
        json!({"ops": [{"op": "confirm_words", "id": id}],
            "idempotency_key": "k-confirm-model", "session": session}),
        json!({}),
        &mut |_| accept("yes"),
    );
    let out = &r["result"]["structuredContent"];
    assert_eq!(out["mws"]["outcome"], "applied", "{r}");
    let rc = out["data"]["ledger"]["receipt"].clone();
    let got = s.plain("get", json!({"ids": [rc], "session": session}));
    assert_eq!(
        got["structuredContent"]["items"][0]["model"], "test-model-1",
        "{got}"
    );
}
