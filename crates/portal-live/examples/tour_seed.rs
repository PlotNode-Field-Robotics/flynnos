//! Seeds a temporary ledger with realistic tickets for the PORTAL UI tour
//! (`.github/workflows/portal-ui-tour.yml`). It talks to the real
//! `flynnos-mcp` over stdio, as two agents, so the tickets view has tasks,
//! a question, a blocking bug, an idea, a chore, comments and a change made
//! by a second agent.
//!
//! ```text
//! cargo run -p portal-live --example tour_seed -- <flynnos-mcp binary> <ledger file>
//! ```

use portal_live::client::McpClient;
use portal_live::config::CommandSpec;
use portal_live::tickets_backend::b64_encode;
use serde_json::{Value, json};
use std::time::Duration;

const T: Duration = Duration::from_secs(30);

struct Seeder {
    bin: String,
    ledger: String,
    n: u32,
}

impl Seeder {
    fn spec(&self, agent: &str) -> CommandSpec {
        CommandSpec {
            program: self.bin.clone(),
            args: [
                "--data",
                &self.ledger,
                "--agent",
                agent,
                "--session",
                "tour",
                "--read-only",
                "false",
                "--time-zone",
                "America/Phoenix",
                // keep the shared ledger service up until PORTAL connects
                "--hub-idle",
                "900",
            ]
            .map(String::from)
            .to_vec(),
        }
    }

    fn key(&mut self) -> String {
        self.n += 1;
        format!("k-tour-{:04}", self.n)
    }

    /// One plan and its apply, as `agent`.
    fn apply(&mut self, agent: &str, ops: Value) {
        let mut c = McpClient::connect(&self.spec(agent), T).expect("flynnos-mcp starts");
        let plan = c
            .call("plan", json!({ "ops": ops }), T)
            .expect("the plan is accepted");
        let key = self.key();
        c.call(
            "apply",
            json!({"plan_id": plan["plan_id"], "idempotency_key": key}),
            T,
        )
        .expect("the plan applies");
    }

    fn comment(&mut self, agent: &str, id: &str, body: &str) {
        let mut c = McpClient::connect(&self.spec(agent), T).expect("flynnos-mcp starts");
        let key = self.key();
        c.call(
            "comment",
            json!({"id": id, "body": body, "idempotency_key": key}),
            T,
        )
        .expect("the comment is accepted");
    }

    /// Files on FT-1 for the viewer steps: a PDF, a Markdown note and a
    /// picture (uploaded, then attached through plan/apply).
    fn attachments(&mut self, agent: &str) {
        let mut c = McpClient::connect(&self.spec(agent), T).expect("flynnos-mcp starts");
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let files = [
            ("shed-wiring.pdf", b64_encode(&tiny_pdf())),
            ("shed-notes.md", b64_encode(NOTES.as_bytes())),
            ("panel.png", png.to_string()),
        ];
        let mut ops = Vec::new();
        for (name, b64) in files {
            let key = self.key();
            let up = c
                .call(
                    "upload",
                    json!({"files": [{"base64": b64, "filename": name}], "idempotency_key": key}),
                    T,
                )
                .expect("the upload is accepted");
            let blob = up["data"]["blobs"][0]["blob"].clone();
            ops.push(json!({"op": "attach", "id": "FT-1", "blob": blob, "filename": name}));
        }
        drop(c);
        self.apply(agent, Value::Array(ops));
    }

    /// `agent` takes a one-hour lease on `ids`, so edits by anyone else show
    /// the claim preview. The lease lives in the shared service's memory.
    fn claim(&mut self, agent: &str, ids: &[&str], note: &str) {
        let mut c = McpClient::connect(&self.spec(agent), T).expect("flynnos-mcp starts");
        let key = self.key();
        c.call(
            "claim",
            json!({"ids": ids, "ttl_s": 3600, "note": note, "idempotency_key": key}),
            T,
        )
        .expect("the claim is accepted");
    }

    /// Calls the server with arguments it refuses, so the log feed (I/O
    /// TOWER) has `mcp` warnings for the Logs step of the tour. The refusals
    /// are the point; the results are ignored.
    fn refusals(&mut self, agent: &str) {
        let mut c = McpClient::connect(&self.spec(agent), T).expect("flynnos-mcp starts");
        let _ = c.call("get", json!({"ids": ["FT-404"]}), T);
        let _ = c.call("history", json!({"id": "FT-405"}), T);
        let _ = c.call("claim", json!({"id": "FT-406"}), T);
    }
}

/// The Markdown note the tour opens, edits and saves.
const NOTES: &str = "# Shed wiring\n\nRun 6 AWG from the main panel to the shed.\n\n- breaker: 30 A (see the question)\n- conduit: 1 inch, buried 18 inches\n- ground rod at the shed\n\n## Before pulling wire\n\nCheck the conduit is clear end to end.\n";

/// A one-page manual (US Letter) with a heading and 9-point body text, as a
/// datasheet or a scanned page has: the viewer's picture must make it
/// readable at fit-width. Offsets in the xref are exact.
fn tiny_pdf() -> Vec<u8> {
    let mut content = String::from("BT /F1 18 Tf 54 740 Td (Shed wiring plan) Tj ET\n");
    let lines = [
        "1  Run 6 AWG THHN from the main panel to the shed sub-panel, in 1 inch conduit.",
        "2  Bury the conduit 18 inches deep; mark the trench with warning tape at 12 inches.",
        "3  Breaker: 30 A double pole at the main panel (see the question on FT-2).",
        "4  Drive a ground rod at the shed; bond it to the sub-panel ground bar only.",
        "5  Keep neutral and ground separate in the sub-panel (remove the bonding screw).",
        "6  Torque the lugs to the values printed on the panel label (in-lb, not N m).",
        "7  Test: continuity of every conductor, insulation resistance, then polarity.",
        "8  Label the breaker SHED and note the date and the circuit in the panel log.",
    ];
    for (i, l) in lines.iter().cycle().take(32).enumerate() {
        let y = 700 - i * 18;
        content.push_str(&format!("BT /F1 9 Tf 54 {y} Td ({l}) Tj ET\n"));
    }
    let stream = format!(
        "<< /Length {} >>\nstream\n{content}endstream",
        content.len()
    );
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        stream,
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn main() {
    let mut a = std::env::args().skip(1);
    let (Some(bin), Some(ledger)) = (a.next(), a.next()) else {
        eprintln!("usage: tour_seed <flynnos-mcp binary> <ledger file>");
        std::process::exit(2);
    };
    let mut s = Seeder { bin, ledger, n: 0 };
    s.apply(
        "claude",
        json!([
            {"op":"create","kind":"task","as":"$a","fields":{"subject":"wire the shed","status":"todo","priority":"high","due":"2026-12-20","tags":["solar"],"body":"run the conduit from the panel to the shed and pull the 6 AWG"}},
            {"op":"ask","fields":{"subject":"which breaker for the shed?","choices":["20A","30A"],"recommendation":"30A"}},
            {"op":"create","kind":"bug","as":"$b","fields":{"subject":"battery gauge reads zero","status":"confirmed","priority":"urgent"}},
            {"op":"link","from":"$b","type":"blocks","to":"$a"},
            {"op":"create","kind":"idea","fields":{"subject":"weather station on the mast","status":"new"}},
            {"op":"create","kind":"chore","fields":{"subject":"clean the filters","status":"todo"}},
            {"op":"create","kind":"task","fields":{"subject":"label the shed breakers","status":"doing","priority":"normal","tags":["solar","home"]}},
            {"op":"create","kind":"task","fields":{"subject":"order the inverter cable","status":"todo","priority":"low","due":"2026-12-28"}},
            {"op":"create","kind":"chore","fields":{"subject":"rotate the tires on the truck","status":"todo","tags":["vehicles"]}},
            {"op":"create","kind":"idea","fields":{"subject":"log the generator hours automatically","status":"new","tags":["home"]}}
        ]),
    );
    s.comment(
        "claude",
        "FT-1",
        "Conduit is on order; I will start once the bug is fixed.",
    );
    // a second agent changes a ticket with a reason: the "since you looked" view
    s.apply(
        "codex",
        json!([{"op":"update","id":"FT-3","expected_version":"v:1","set":{"priority":"high"},"reason":"less urgent now, the workaround holds"}]),
    );
    s.comment(
        "claude",
        "FT-3",
        "Seen on two readings in a row, so it is the sensor and not the bus.",
    );
    s.comment(
        "codex",
        "FT-3",
        "Workaround in place: read the gauge from the inverter instead.",
    );
    s.attachments("claude");
    // Claude holds FT-6 while it labels the breakers
    s.claim("claude", &["FT-6"], "labelling the breakers");
    s.refusals("codex");
    // a small project for the roadmap: three stages of three kinds, one step
    // tracking a ticket, one stage waiting on another
    s.apply(
        "claude",
        json!([
            {"op":"create","kind":"project","as":"$p","fields":{"name":"Shed power"}},
            {"op":"create","kind":"stage","as":"$s1","parent":"$p","fields":{"name":"Design the feed","type":"software","status":"in_progress","goal":"Decide the breaker and the cable run.","exit":["Breaker chosen","Cable run drawn"]}},
            {"op":"create","kind":"step","as":"$t1","parent":"$s1","fields":{"text":"Pick the breaker","effort":2}},
            {"op":"create","kind":"step","parent":"$s1","fields":{"text":"Draw the run","effort":1,"done":true}},
            {"op":"create","kind":"stage","as":"$s2","parent":"$p","fields":{"name":"Pull the cable","type":"hardware","status":"ready","goal":"Conduit and 6 AWG from the panel to the shed."}},
            {"op":"create","kind":"step","parent":"$s2","fields":{"text":"Run the conduit","effort":3}},
            {"op":"create","kind":"stage","as":"$s3","parent":"$p","fields":{"name":"Gauge firmware","type":"firmware","status":"blocked","blocked_note":"Waiting on the battery gauge bug.","goal":"Read the gauge from the inverter."}},
            {"op":"depend","stage":"$s2","on":"$s1"},
            {"op":"track","step":"$t1","item":"FT-1"}
        ]),
    );
    eprintln!(
        "tour_seed: seeded {}",
        std::env::args().nth(2).unwrap_or_default()
    );
}
