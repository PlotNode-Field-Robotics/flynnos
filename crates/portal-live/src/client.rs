//! A small MCP client over a child process's stdio.
//!
//! MCP on stdio is one JSON-RPC message per line. PORTAL starts
//! `ssh <arcade>` (whose forced command is `flynnos-mcp`) and speaks
//! initialize, then `tools/call`. That is all PORTAL needs, so this is a few
//! lines of `serde_json` instead of an async MCP SDK in the GUI binary.
//!
//! Failure is part of the contract: every call has a timeout, a dead child
//! or a closed pipe is [`LinkError::Closed`] (with the last line the child
//! wrote on stderr, which is where ssh says why), and dropping the client
//! kills the child.

use crate::config::CommandSpec;
use crate::text::{Line, clean, read_line_capped};
use serde_json::{Value, json};
use std::io::{BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The MCP revision PORTAL asks for. The server answers with the one it
/// speaks; PORTAL only uses `tools/call`, which has not changed.
/// The longest line PORTAL accepts from the server (a reply is one line).
const MAX_LINE: usize = 8 << 20;
/// The longest stderr line kept.
const MAX_STDERR_LINE: usize = 4096;

const PROTOCOL: &str = "2025-06-18";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    /// The child could not be started (no `ssh` on the PATH, say).
    Spawn(String),
    /// No answer in time.
    Timeout,
    /// The child ended or its pipe closed; the detail is its last stderr line.
    Closed(String),
    /// JSON-RPC error or a reply that is not MCP.
    Protocol(String),
    /// The tool ran and said no: (code, message).
    Tool(String, String),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::Spawn(e) => write!(f, "cannot start: {e}"),
            LinkError::Timeout => write!(f, "no answer"),
            LinkError::Closed(d) if d.is_empty() => write!(f, "connection closed"),
            LinkError::Closed(d) => write!(f, "{d}"),
            LinkError::Protocol(e) => write!(f, "protocol: {e}"),
            LinkError::Tool(c, m) => write!(f, "{c}: {m}"),
        }
    }
}

/// What the server said about itself in `initialize`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
}

pub struct McpClient {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    stderr_tail: Arc<Mutex<String>>,
    next_id: u64,
    pub server: ServerInfo,
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl McpClient {
    /// Starts the child and runs the MCP handshake.
    pub fn connect(spec: &CommandSpec, timeout: Duration) -> Result<McpClient, LinkError> {
        let mut child = Command::new(&spec.program)
            .args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| LinkError::Spawn(format!("{}: {e}", spec.program)))?;
        let stdin = child.stdin.take().ok_or(LinkError::Closed(String::new()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(LinkError::Closed(String::new()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or(LinkError::Closed(String::new()))?;

        let (tx, rx) = channel();
        // What the child last said on stderr (where ssh says why), or why PORTAL
        // cut it off.
        let tail = Arc::new(Mutex::new(String::new()));
        let note = Arc::clone(&tail);
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                match read_line_capped(&mut r, MAX_LINE) {
                    Ok(Line::Text(line)) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&line)
                            && tx.send(v).is_err()
                        {
                            break;
                        }
                    }
                    Ok(Line::TooLong) => {
                        *note.lock().unwrap_or_else(|e| e.into_inner()) =
                            "the server sent a line that is too long".into();
                        break;
                    }
                    _ => break,
                }
            }
            // dropping the sender tells the caller the pipe closed
        });
        let t2 = Arc::clone(&tail);
        std::thread::spawn(move || {
            let mut r = BufReader::new(stderr);
            loop {
                match read_line_capped(&mut r, MAX_STDERR_LINE) {
                    Ok(Line::Text(line)) => {
                        let line = clean(&line);
                        if !line.trim().is_empty() {
                            *t2.lock().unwrap_or_else(|e| e.into_inner()) = line.trim().to_string();
                        }
                    }
                    // an over-long line is read on in pieces, each bounded
                    Ok(Line::TooLong) => {}
                    _ => break,
                }
            }
        });

        let mut c = McpClient {
            child,
            stdin,
            rx,
            stderr_tail: tail,
            next_id: 1,
            server: ServerInfo {
                name: String::new(),
                version: String::new(),
            },
        };
        let init = c.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": {"name": "portal", "version": env!("CARGO_PKG_VERSION")},
            }),
            timeout,
        )?;
        c.server = ServerInfo {
            name: clean(init["serverInfo"]["name"].as_str().unwrap_or("")),
            version: clean(init["serverInfo"]["version"].as_str().unwrap_or("")),
        };
        c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        Ok(c)
    }

    fn closed(&self) -> LinkError {
        // The stderr reader may lag a moment behind the pipe closing.
        std::thread::sleep(Duration::from_millis(50));
        LinkError::Closed(
            self.stderr_tail
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        )
    }

    fn send(&mut self, msg: &Value) -> Result<(), LinkError> {
        let mut line = msg.to_string();
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|_| self.closed())
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, LinkError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let msg = match self.rx.recv_timeout(left) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => return Err(LinkError::Timeout),
                Err(RecvTimeoutError::Disconnected) => return Err(self.closed()),
            };
            // Notifications and requests from the server have no id of ours.
            if msg.get("id") != Some(&json!(id)) || msg.get("method").is_some() {
                continue;
            }
            if let Some(e) = msg.get("error") {
                return Err(LinkError::Protocol(clean(
                    e["message"].as_str().unwrap_or("error"),
                )));
            }
            return Ok(msg["result"].clone());
        }
    }

    /// `resources/read`: the result (`contents`).
    pub fn read_resource(&mut self, uri: &str, timeout: Duration) -> Result<Value, LinkError> {
        self.request("resources/read", json!({"uri": uri}), timeout)
    }

    /// `tools/call`: the tool's structured result.
    pub fn call(&mut self, tool: &str, args: Value, timeout: Duration) -> Result<Value, LinkError> {
        match self.call_full(tool, args, timeout)? {
            (false, body) => Ok(body),
            (true, body) => {
                let e = &body["error"];
                Err(LinkError::Tool(
                    clean(e["code"].as_str().unwrap_or("error")),
                    clean(e["message"].as_str().unwrap_or("")),
                ))
            }
        }
    }

    /// `tools/call` keeping a refused call's whole body: `(is_error, body)`.
    /// A refusal carries more than a code (the `fix`, a conflict's fields).
    pub fn call_full(
        &mut self,
        tool: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<(bool, Value), LinkError> {
        let r = self.request(
            "tools/call",
            json!({"name": tool, "arguments": args}),
            timeout,
        )?;
        let body = match r.get("structuredContent") {
            Some(v) if !v.is_null() => v.clone(),
            _ => {
                let text = r["content"][0]["text"].as_str().unwrap_or("");
                serde_json::from_str(text)
                    .map_err(|_| LinkError::Protocol("the reply is not JSON".into()))?
            }
        };
        Ok((r["isError"].as_bool() == Some(true), body))
    }
}
