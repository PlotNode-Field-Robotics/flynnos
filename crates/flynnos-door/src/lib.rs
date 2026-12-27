//! The door: one MCP tool call at a time, as line JSON-RPC over a child
//! process's stdio (`ssh <host>` whose forced command is `flynnos-mcp
//! --agent importer`). No shell is involved: the command is an argument
//! list. Errors never carry the server's text. Shared by flynnos-pin,
//! flynnos-exam and flynnos-periscope.
#![forbid(unsafe_code)]

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

/// The MCP revision asked for in `initialize`.
const PROTOCOL: &str = "2025-06-18";

/// One tool reply.
#[derive(Debug, Clone)]
pub struct Reply {
    pub body: Value,
    pub is_error: bool,
}

/// Why a call did not get a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoorError {
    Closed,
    Timeout,
    Protocol(&'static str),
}

impl std::fmt::Display for DoorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DoorError::Closed => write!(f, "the door closed"),
            DoorError::Timeout => write!(f, "the door timed out"),
            DoorError::Protocol(w) => write!(f, "door protocol error: {w}"),
        }
    }
}

impl std::error::Error for DoorError {}

/// Anything that can call a FlynnOS tool.
pub trait Door {
    fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError>;

    /// The bytes of a stored file (`resources/read flynn://blob/sha256:<hex>`),
    /// checked against their hash. `hex` is 64 lower-case hex digits.
    fn read_blob(&mut self, _hex: &str) -> Result<Vec<u8>, DoorError> {
        Err(DoorError::Protocol("this door cannot read stored files"))
    }
}

/// A line JSON-RPC client over a reader and a writer.
pub struct LineRpc {
    w: Box<dyn Write + Send>,
    rx: Receiver<String>,
    next_id: u64,
    timeout: Duration,
    child: Option<Child>,
}

impl Drop for LineRpc {
    fn drop(&mut self) {
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl LineRpc {
    /// Wrap a reader and a writer and run the MCP handshake.
    pub fn connect<R, W>(r: R, w: W, timeout: Duration) -> Result<LineRpc, DoorError>
    where
        R: std::io::Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(r);
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let mut c = LineRpc {
            w: Box::new(w),
            rx,
            next_id: 1,
            timeout,
            child: None,
        };
        c.request(
            "initialize",
            json!({"protocolVersion": PROTOCOL, "capabilities": {},
                   "clientInfo": {"name": "flynnos-door", "version": env!("CARGO_PKG_VERSION")}}),
        )?;
        c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(c)
    }

    /// Start `cmd` (program and arguments, no shell) and connect to its stdio.
    pub fn spawn(cmd: &[String], timeout: Duration) -> Result<LineRpc, DoorError> {
        let (prog, args) = cmd.split_first().ok_or(DoorError::Protocol("no command"))?;
        let mut child = Command::new(prog)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| DoorError::Closed)?;
        let stdin = child.stdin.take().ok_or(DoorError::Closed)?;
        let stdout = child.stdout.take().ok_or(DoorError::Closed)?;
        match LineRpc::connect(stdout, stdin, timeout) {
            Ok(mut c) => {
                c.child = Some(child);
                Ok(c)
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }

    fn send(&mut self, msg: &Value) -> Result<(), DoorError> {
        let mut line = msg.to_string();
        line.push('\n');
        self.w
            .write_all(line.as_bytes())
            .and_then(|()| self.w.flush())
            .map_err(|_| DoorError::Closed)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, DoorError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        loop {
            let line = match self.rx.recv_timeout(self.timeout) {
                Ok(l) => l,
                Err(RecvTimeoutError::Timeout) => return Err(DoorError::Timeout),
                Err(RecvTimeoutError::Disconnected) => return Err(DoorError::Closed),
            };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("id") != Some(&json!(id)) || msg.get("method").is_some() {
                continue;
            }
            if msg.get("error").is_some() {
                return Err(DoorError::Protocol("the server refused the request"));
            }
            return Ok(msg["result"].clone());
        }
    }
}

impl Door for LineRpc {
    fn read_blob(&mut self, hex: &str) -> Result<Vec<u8>, DoorError> {
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(DoorError::Protocol("not a blob hash"));
        }
        let r = self.request(
            "resources/read",
            json!({"uri": format!("flynn://blob/sha256:{hex}")}),
        )?;
        let b64 = r["contents"][0]["blob"]
            .as_str()
            .ok_or(DoorError::Protocol("blob reply has no bytes"))?;
        let bytes = base64_decode(b64).ok_or(DoorError::Protocol("bad base64"))?;
        if sha_hex(&bytes) != hex {
            return Err(DoorError::Protocol("blob bytes do not match their hash"));
        }
        Ok(bytes)
    }

    fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}))?;
        let body = match r.get("structuredContent") {
            Some(v) if !v.is_null() => v.clone(),
            _ => {
                let text = r["content"][0]["text"].as_str().unwrap_or("");
                serde_json::from_str(text).map_err(|_| DoorError::Protocol("reply is not JSON"))?
            }
        };
        Ok(Reply {
            body,
            is_error: r["isError"].as_bool() == Some(true),
        })
    }
}

/// Lower-case hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char);
    }
    s
}

/// sha256 of `data` as 64 hex digits.
pub fn sha_hex(data: &[u8]) -> String {
    hex(&disc_sha256::sha256(data))
}

/// Decode standard base64 (padding optional, no whitespace).
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_of_abc() {
        assert_eq!(
            sha_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn base64_decodes_known_values() {
        for (s, want) in [
            ("", &b""[..]),
            ("Zg==", b"f"),
            ("Zg", b"f"),
            ("Zm8=", b"fo"),
            ("Zm9v", b"foo"),
            ("Zm9vYmFy", b"foobar"),
            ("AP8KDQ==", &[0, 255, 10, 13]),
            ("+/+/", &[0xfb, 0xff, 0xbf]),
        ] {
            assert_eq!(base64_decode(s).as_deref(), Some(want), "{s}");
        }
        assert!(base64_decode("a*b").is_none());
        assert!(base64_decode("Zm9v\n").is_none());
    }

    /// A server that answers from a fixed script. Before each answer it writes
    /// what a client must skip: a line that is no JSON, a request of its own
    /// with the same id, and an answer to another id.
    fn scripted() -> LineRpc {
        let (req_r, req_w) = std::io::pipe().unwrap();
        let (resp_r, mut out) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            let mut greeted = false;
            for line in BufReader::new(req_r).lines() {
                let Ok(line) = line else { break };
                let m: Value = serde_json::from_str(&line).unwrap();
                let Some(id) = m.get("id").cloned() else {
                    greeted |= m["method"] == "notifications/initialized";
                    continue;
                };
                let p = &m["params"];
                let answer = match (m["method"].as_str().unwrap(), p["name"].as_str()) {
                    ("initialize", _) => json!({"result": {"serverInfo": {"name": "t"}}}),
                    ("tools/call", Some("find")) => json!({"result": {
                        "structuredContent": {"greeted": greeted, "echo": p["arguments"]},
                        "isError": false}}),
                    ("tools/call", Some("text")) => json!({"result": {
                        "content": [{"type": "text", "text": "{\"code\":\"not_found\"}"}],
                        "isError": true}}),
                    ("tools/call", Some("hang_up")) => break,
                    // always the bytes of "abc", whatever was asked for
                    ("resources/read", _) => json!({"result": {"contents": [{"blob": "YWJj"}]}}),
                    _ => json!({"error": {"code": -32601, "message": "private words"}}),
                };
                let mut answer = answer;
                answer["jsonrpc"] = json!("2.0");
                answer["id"] = id.clone();
                writeln!(out, "not json").unwrap();
                writeln!(out, "{}", json!({"id": id, "method": "ping"})).unwrap();
                writeln!(out, "{}", json!({"id": 9999, "result": {}})).unwrap();
                writeln!(out, "{answer}").unwrap();
            }
        });
        LineRpc::connect(resp_r, req_w, Duration::from_secs(20)).unwrap()
    }

    #[test]
    fn line_rpc_speaks_to_a_server_over_pipes() {
        let mut rpc = scripted();
        let r = rpc.call("find", json!({"queries": [1]})).unwrap();
        assert!(!r.is_error);
        assert_eq!(
            r.body,
            json!({"greeted": true, "echo": {"queries": [1]}}),
            "the handshake is finished and the arguments arrive as sent"
        );
        // a reply with text only, and a tool error
        let r = rpc.call("text", json!({})).unwrap();
        assert!(r.is_error);
        assert_eq!(r.body["code"], "not_found");
        // a refusal never carries the server's words
        let e = rpc.call("other", json!({})).unwrap_err();
        assert_eq!(e, DoorError::Protocol("the server refused the request"));
        assert_eq!(
            rpc.call("hang_up", json!({})).unwrap_err(),
            DoorError::Closed
        );
    }

    #[test]
    fn a_stored_file_is_checked_against_its_hash() {
        let mut rpc = scripted();
        assert_eq!(rpc.read_blob(&sha_hex(b"abc")).unwrap(), b"abc");
        assert_eq!(
            rpc.read_blob(&sha_hex(b"abd")).unwrap_err(),
            DoorError::Protocol("blob bytes do not match their hash")
        );
        assert_eq!(
            rpc.read_blob("ABC").unwrap_err(),
            DoorError::Protocol("not a blob hash")
        );
    }
}
