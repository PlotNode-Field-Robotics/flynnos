//! Ids that are meant to be seen stay visible, and the one random token
//! that used to leak goes (FT-1169). All data here is synthetic.

use kora_core::scrub::{Scrubber, looks_secret};

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

const SHA: &str = "b3f8a472829173df4ea92168ec4eb2d7775a2dff";
const HEX32: &str = "6261893c930b99b6b2cd09009030b4e0";
const WG_PUB: &str = "wbxYc55q5qUauhY3YStyfIoZuC/cBc2PGO9E6KUYpG8=";

/// A line kept exactly as it was.
fn kept(line: &str) {
    assert_eq!(clean(line), line, "{line}");
}

/// A line whose token is cut.
fn cut(line: &str, token: &str) {
    let out = clean(line);
    assert!(!out.contains(token), "{line} -> {out}");
    assert!(out.contains("<secret>"), "{line} -> {out}");
}

// ------------------------------------------------------------ git commit ids

#[test]
fn a_git_commit_id_stays_after_a_commit_label() {
    kept(&format!(
        "git: HEAD is now at {SHA} Merge pull request from feature branch"
    ));
    kept(&format!(
        "actions/checkout: Checking out the ref, commit {SHA}"
    ));
    kept(&format!(
        "runner: fetched https://git.example/org/repo/commit/{SHA}"
    ));
    kept(&format!("deploy: commit_hash={SHA} host=worker-1"));
    kept(&format!("deploy: COMMIT_HASH={SHA}"));
    kept(&format!("deploy: Commit hash: {SHA} built"));
    kept(&format!("{{\"level\":\"info\",\"commit\":\"{SHA}\"}}"));
    kept(&format!("build: revision {SHA}"));
    kept(&format!("build: git sha: {SHA}"));
    kept(&format!("build: sha={SHA}"));
}

#[test]
fn a_git_commit_id_at_the_end_of_a_url_path_stays() {
    kept(&format!("web: GET /repo/commit/{SHA} 200"));
    kept(&format!(
        "runner: fetched https://git.example/org/repo/commit/{SHA}"
    ));
    // The path in front of the id is judged on its own: a secret segment in
    // it is cut and the id is not kept for it.
    let tok = "Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao";
    let out = clean(&format!("web: GET /commit/{tok}/commit/{SHA} 200"));
    assert!(!out.contains(tok), "{out}");
    // No commit label in front: the id is cut.
    cut(&format!("web: GET /repo/blob/{SHA} 200"), SHA);
}

#[test]
fn a_git_commit_id_at_the_end_of_a_line_stays() {
    // The end of a line is judged as half of a secret too.
    kept(&format!("checkout: commit {SHA}"));
    kept(&format!("deploy: commit_id={SHA}"));
}

#[test]
fn the_same_hex_without_a_commit_label_is_cut() {
    cut(&format!("job finished with {SHA} done"), SHA);
    cut(&format!("value {SHA}"), SHA);
    // After a name that says secret.
    cut(&format!("api_key={SHA}"), SHA);
    cut(&format!("token {SHA}"), SHA);
}

#[test]
fn only_a_lower_case_forty_digit_hex_is_a_commit_id() {
    let upper = SHA.to_ascii_uppercase();
    cut(&format!("commit {upper} done"), &upper);
    let longer = format!("{SHA}0");
    cut(&format!("commit {longer} done"), &longer);
    let shorter = &SHA[..39];
    cut(&format!("commit {shorter} done"), shorter);
    // Not hex at all: random base64 of the same length.
    let b64 = "Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5AoXiV1kWtB";
    assert_eq!(b64.len(), 40);
    cut(&format!("commit {b64} done"), b64);
}

#[test]
fn a_commit_label_that_is_part_of_a_longer_word_is_not_a_label() {
    cut(&format!("recommit {SHA} done"), SHA);
    cut(&format!("secret_commits {SHA} done"), SHA);
}

// ---------------------------------------------------- request, trace, span ids

#[test]
fn request_trace_and_span_ids_stay_after_their_names() {
    kept(&format!(
        "nginx: request_id={HEX32} status=200 upstream=app:8080 rt=0.012"
    ));
    kept(&format!("nginx: request-id: {HEX32} status=200"));
    kept(&format!("app: Request ID {HEX32} accepted"));
    kept(&format!("app: req_id={HEX32} accepted"));
    kept(&format!("otel: trace_id={HEX32} span finished"));
    kept(&format!("otel: traceId: {HEX32} span finished"));
    kept("otel: span_id=7a1be36a5af354e4 span finished");
    kept(&format!("app: correlation_id={HEX32} accepted"));
    kept(&format!("{{\"request_id\":\"{HEX32}\",\"msg\":\"done\"}}"));
}

#[test]
fn a_w3c_traceparent_stays() {
    kept(
        "otel: traceparent=00-1dd74ae78c45cb5ff0c34666a6b0d29d-7a1be36a5af354e4-01 span finished in 12ms",
    );
    kept("proxy: traceparent: 00-1dd74ae78c45cb5ff0c34666a6b0d29d-7a1be36a5af354e4-01");
}

#[test]
fn a_malformed_traceparent_is_cut() {
    // Version part too long.
    let bad = "000-1dd74ae78c45cb5ff0c34666a6b0d29d-7a1be36a5af354e4-01";
    cut(&format!("otel: traceparent={bad} end"), "1dd74ae78c45");
    // Upper case digits are not a traceparent.
    let up = "00-1DD74AE78C45CB5FF0C34666A6B0D29D-7A1BE36A5AF354E4-01";
    cut(&format!("otel: traceparent={up} end"), "1DD74AE78C45");
    // Only three parts.
    let three = "00-1dd74ae78c45cb5ff0c34666a6b0d29d-7a1be36a5af354e4";
    cut(&format!("otel: traceparent={three} end"), "1dd74ae78c45");
    // The right shape after a label that is not traceparent.
    let ok = "00-1dd74ae78c45cb5ff0c34666a6b0d29d-7a1be36a5af354e4-01";
    cut(&format!("otel: header={ok} end"), "1dd74ae78c45");
}

#[test]
fn an_id_hex_of_another_length_or_label_is_cut() {
    // 24 digits under a request label.
    let h24 = "6261893c930b99b6b2cd0900";
    cut(&format!("nginx: request_id={h24} status=200"), h24);
    // 32 digits under a label that is not an id name.
    cut(&format!("nginx: upstream={HEX32} status=200"), HEX32);
    // A header-style name: a secret put under a made-up header cannot be
    // told from a request id, so it is cut.
    cut(&format!("X-Request-ID: {HEX32}"), HEX32);
    cut(&format!("x-correlation-id: {HEX32}"), HEX32);
    // Not hex: 32 base64 characters under a request label.
    let b64 = "Zq7vK2mT4xPw9RbN3cYdLs8HfJgUe5Ao";
    cut(&format!("nginx: request_id={b64} status=200"), b64);
}

// ------------------------------------------------------ dashless UUIDs

#[test]
fn a_dashless_uuid_stays_only_under_a_qualified_id_label() {
    let u = "38a5778abc434d3eb6e02ece6ae8ae2e";
    // The qualifier is right before the label, or joined to it.
    kept(&format!("request uuid {u}"));
    kept(&format!("trace id {u}"));
    kept(&format!("request guid {u}"));
    kept(&format!("request-id: {u} status=200"));
    kept(&format!("build id {u} done"));
    kept(&format!("build_id={u} done"));
    kept(&format!("buildId: {u} done"));
    kept(&format!("job uuid {u} finished"));
    kept(&format!("run_id={u} finished"));
    kept(&format!("commit guid {u}"));
    kept(&format!("revision item {u}"));
    kept(&format!("sha entry {u}"));
    kept(&format!("{{\"job_id\":\"{u}\",\"msg\":\"done\"}}"));
}

#[test]
fn a_dashless_uuid_is_cut_unless_a_listed_word_qualifies_the_label() {
    let u = "38a5778abc434d3eb6e02ece6ae8ae2e";
    // A lead-in word, a word in between, nothing at all, or an unknown word.
    cut(&format!("created session with uuid {u}"), u);
    cut(&format!("session the uuid {u}"), u);
    cut(&format!("token for item {u}"), u);
    cut(&format!("uuid {u}"), u);
    cut(&format!("id: {u}"), u);
    cut(&format!("id={u}"), u);
    cut(&format!("db: row id {u} updated"), u);
    cut(&format!("db: item_id={u} updated"), u);
    cut(&format!("db: ItemId={u} updated"), u);
    cut(&format!("db: uuid={u} updated"), u);
    let up = u.to_uppercase();
    cut(&format!("db: GUID: {up} updated"), &up);
    cut(&format!("jellyfin: Item {u} added to library Movies"), u);
    cut(&format!("db: order_id={u} updated"), u);
    // The word in front says secret.
    cut(&format!("{{\"session\":{{\"uuid\":\"{u}\"}}}}"), u);
    cut(&format!("session uuid {u}"), u);
    cut(&format!("token item {u}"), u);
    cut(&format!("auth guid {u}"), u);
    cut(&format!("api_key uuid {u}"), u);
    cut(&format!("secret entry {u}"), u);
    cut(&format!("csrf object {u}"), u);
    cut(&format!("db: session id {u} opened"), u);
    cut(&format!("db: session_id={u} opened"), u);
    cut(&format!("db: client_id={u} opened"), u);
    cut(&format!("db: api_id={u} opened"), u);
    cut(&format!("db: sid {u} opened"), u);
    cut(&format!("db: opened {u}"), u);
    // A qualifier that is not right before the label, or only a part of it.
    cut(&format!("request was for uuid {u}"), u);
    cut(&format!("session_request_id={u}"), u);
    cut(&format!("rerun id {u}"), u);
    cut(&format!("X-Build-ID: {u}"), u);
    // Ends in `id` but is not an id label.
    cut(&format!("db: valid {u} opened"), u);
    cut(&format!("db: android {u} opened"), u);
    // Wrong length.
    let long = format!("{u}0");
    cut(&format!("build_id={long} opened"), &long);
}

// ------------------------------------------------------ WireGuard public keys

#[test]
fn a_wireguard_public_key_stays_after_peer_or_public_key() {
    kept(&format!(
        "wg: peer {WG_PUB} latest handshake 42 seconds ago"
    ));
    kept(&format!("peer: {WG_PUB}"));
    kept(&format!("  public key: {WG_PUB}"));
    kept(&format!("PublicKey = {WG_PUB}"));
    kept(&format!("wg0: pubkey={WG_PUB} added"));
}

#[test]
fn a_wireguard_private_or_preshared_key_goes() {
    let key = &WG_PUB[..43];
    cut(&format!("PrivateKey = {WG_PUB}"), key);
    cut(&format!("private key: {WG_PUB}"), key);
    cut(&format!("PresharedKey = {WG_PUB}"), key);
    cut(&format!("wg: key {WG_PUB} loaded"), key);
    cut(&format!("wg: loaded {WG_PUB}"), key);
}

#[test]
fn only_a_key_shaped_token_is_a_public_key() {
    // The last character of a 32-byte base64 key has two clear low bits;
    // `9` does not, so this is not a key.
    let bad_end = format!("{}9=", &WG_PUB[..42]);
    cut(
        &format!("wg: peer {bad_end} latest handshake"),
        &bad_end[..43],
    );
    // No padding, 43 characters.
    let no_pad = &WG_PUB[..43];
    cut(&format!("wg: peer {no_pad} latest handshake"), no_pad);
    // Two pads, 44 characters.
    let two_pad = format!("{}==", &WG_PUB[..42]);
    cut(
        &format!("wg: peer {two_pad} latest handshake"),
        &two_pad[..42],
    );
}

// ------------------------------------------------------ one decoded to text

#[test]
fn an_id_that_decodes_to_text_is_cut_anyway() {
    // 40 hex digits that are the text `password=Zq7vK2mT4xP`.
    let text = "password=Zq7vK2mT4xP";
    let hex: String = text.bytes().map(|b| format!("{b:02x}")).collect();
    assert_eq!(hex.len(), 40);
    cut(&format!("deploy: commit {hex} done"), &hex);
}

// ------------------------------------------------------ the leak of FT-1169

#[test]
fn a_random_token_with_a_long_lower_case_run_is_cut() {
    // 37 random base64 characters with a 13-letter run (`ygozoldzvliqo`)
    // and 14 changes of character class: 0.378 per character. It used to
    // read as an identifier and leaked.
    let core = "CSWgaB7RlYbAUCygozoldzvliqoUYVEqerr3O";
    assert_eq!(core.len(), 37);
    assert!(looks_secret(core));
    assert!(looks_secret(&format!("{core}==")));
    cut(
        &format!("sshd[1234]: Accepted publickey for {core}== from 192.0.2.42 port 54321 ssh2"),
        &core[..12],
    );
}

#[test]
fn a_long_identifier_is_still_kept() {
    kept("loader: ExampleServiceConfigurationLoader2026 started");
    kept("loader: ExampleServiceConfigurationLoaderFactoryImpl started");
    assert!(!looks_secret("ExampleServiceConfigurationLoader2026"));
}
