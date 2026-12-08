//! A small client for Home Assistant's REST API on localhost: onboarding, the
//! MQTT config flow, states, templates and services. Tokens come from the
//! onboarding flow (a refresh token and 30-minute access tokens; the long-lived
//! token API is websocket only) and are refreshed on 401.

use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub const CLIENT_ID: &str = "http://127.0.0.1:8123/";

pub struct Ha {
    pub base: String,
    agent: ureq::Agent,
    pub access: String,
    pub refresh: String,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into()
}

fn form(pairs: &[(&str, &str)]) -> String {
    let enc = |s: &str| {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}

impl Ha {
    pub fn anonymous(base: &str) -> Ha {
        Ha {
            base: base.trim_end_matches('/').to_string(),
            agent: agent(),
            access: String::new(),
            refresh: String::new(),
        }
    }

    /// `ha-auth.json` as `bootstrap` wrote it.
    pub fn from_file(base: &str, path: &str) -> Result<Ha, String> {
        let t = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let v: Value = serde_json::from_str(&t).map_err(|e| e.to_string())?;
        let mut h = Ha::anonymous(base);
        h.access = v["access_token"].as_str().unwrap_or("").into();
        h.refresh = v["refresh_token"].as_str().unwrap_or("").into();
        if h.refresh.is_empty() {
            return Err("no refresh token in the auth file".into());
        }
        Ok(h)
    }

    pub fn save(&self, path: &str) -> Result<(), String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| e.to_string())?;
        f.write_all(
            json!({"access_token": self.access, "refresh_token": self.refresh, "client_id": CLIENT_ID})
                .to_string()
                .as_bytes(),
        )
        .map_err(|e| e.to_string())
    }

    fn raw(
        &self,
        method: &str,
        path: &str,
        content_type: &str,
        body: Option<&str>,
        bearer: bool,
    ) -> Result<(u16, String), String> {
        let url = format!("{}{path}", self.base);
        let auth = format!("Bearer {}", self.access);
        let mut resp = match method {
            "GET" => {
                let mut r = self.agent.get(&url);
                if bearer {
                    r = r.header("Authorization", &auth);
                }
                r.call()
            }
            _ => {
                let mut r = self.agent.post(&url).header("Content-Type", content_type);
                if bearer {
                    r = r.header("Authorization", &auth);
                }
                r.send(body.unwrap_or("").as_bytes())
            }
        }
        .map_err(|e| format!("{method} {path}: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("{method} {path}: {e}"))?;
        Ok((status, text))
    }

    fn token_call(&mut self, body: String) -> Result<Value, String> {
        let (s, t) = self.raw(
            "POST",
            "/auth/token",
            "application/x-www-form-urlencoded",
            Some(&body),
            false,
        )?;
        if s != 200 {
            return Err(format!("/auth/token answered {s}"));
        }
        serde_json::from_str(&t).map_err(|e| e.to_string())
    }

    pub fn refresh_token(&mut self) -> Result<(), String> {
        let b = form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &self.refresh.clone()),
            ("client_id", CLIENT_ID),
        ]);
        let v = self.token_call(b)?;
        self.access = v["access_token"].as_str().ok_or("no access_token")?.into();
        Ok(())
    }

    /// An authenticated call; one refresh and retry on 401.
    pub fn call(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, String), String> {
        let b = body.map(Value::to_string);
        let mut r = self.raw(method, path, "application/json", b.as_deref(), true)?;
        if r.0 == 401 {
            self.refresh_token()?;
            r = self.raw(method, path, "application/json", b.as_deref(), true)?;
        }
        Ok(r)
    }

    pub fn json(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        let (s, t) = self.call(method, path, body)?;
        if !(200..300).contains(&s) {
            return Err(format!(
                "{method} {path} answered {s}: {}",
                t.chars().take(300).collect::<String>()
            ));
        }
        serde_json::from_str(&t).map_err(|e| format!("{path}: {e}"))
    }

    /// Wait until Home Assistant answers the (unauthenticated) onboarding status.
    pub fn wait_up(&self, timeout: Duration) -> Result<(), String> {
        let end = Instant::now() + timeout;
        loop {
            if let Ok((200, _)) = self.raw("GET", "/api/onboarding", "", None, false) {
                return Ok(());
            }
            if Instant::now() > end {
                return Err("Home Assistant did not come up".into());
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    /// First-run onboarding through the API: create the owner, get tokens, and
    /// finish the remaining onboarding steps.
    pub fn onboard(&mut self, password: &str) -> Result<(), String> {
        let body = json!({"client_id": CLIENT_ID, "name": "Testbench", "username": "testbench",
                          "password": password, "language": "en"});
        let (s, t) = self.raw(
            "POST",
            "/api/onboarding/users",
            "application/json",
            Some(&body.to_string()),
            false,
        )?;
        if s != 200 {
            return Err(format!(
                "onboarding/users answered {s}: {}",
                t.chars().take(200).collect::<String>()
            ));
        }
        let code = serde_json::from_str::<Value>(&t)
            .ok()
            .and_then(|v| v["auth_code"].as_str().map(String::from))
            .ok_or("no auth_code")?;
        let v = self.token_call(form(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", CLIENT_ID),
        ]))?;
        self.access = v["access_token"].as_str().ok_or("no access_token")?.into();
        self.refresh = v["refresh_token"]
            .as_str()
            .ok_or("no refresh_token")?
            .into();
        // The remaining steps only mark onboarding done; failures are not fatal.
        for (step, b) in [
            ("core_config", json!({})),
            ("analytics", json!({})),
            (
                "integration",
                json!({"client_id": CLIENT_ID, "redirect_uri": format!("{CLIENT_ID}?auth_callback=1")}),
            ),
        ] {
            let _ = self.call("POST", &format!("/api/onboarding/{step}"), Some(&b));
        }
        Ok(())
    }

    /// Add the MQTT integration through its config flow.
    pub fn add_mqtt(
        &mut self,
        host: &str,
        port: u16,
        user: &str,
        pass: &str,
    ) -> Result<(), String> {
        let mut v = self.json(
            "POST",
            "/api/config/config_entries/flow",
            Some(&json!({"handler": "mqtt", "show_advanced_options": false})),
        )?;
        for _ in 0..6 {
            match v["type"].as_str() {
                Some("create_entry") => return Ok(()),
                Some("abort") => return Err(format!("mqtt flow aborted: {}", v["reason"])),
                Some("menu") => {
                    let id = v["flow_id"].as_str().ok_or("no flow_id")?.to_string();
                    let next = v["menu_options"]
                        .as_array()
                        .and_then(|o| o.iter().find_map(|x| x.as_str().filter(|s| *s == "broker")))
                        .unwrap_or("broker")
                        .to_string();
                    v = self.json(
                        "POST",
                        &format!("/api/config/config_entries/flow/{id}"),
                        Some(&json!({"next_step_id": next})),
                    )?;
                }
                Some("form") => {
                    let id = v["flow_id"].as_str().ok_or("no flow_id")?.to_string();
                    let data = if v["step_id"] == "broker" {
                        json!({"broker": host, "port": port, "username": user, "password": pass, "other_settings": {"set_client_cert": false, "set_ca_cert": "off"}})
                    } else {
                        json!({})
                    };
                    v = self.json(
                        "POST",
                        &format!("/api/config/config_entries/flow/{id}"),
                        Some(&data),
                    )?;
                    if let Some(e) = v["errors"].as_object().filter(|e| !e.is_empty()) {
                        return Err(format!("mqtt flow errors: {e:?}"));
                    }
                }
                other => return Err(format!("unexpected mqtt flow step: {other:?}")),
            }
        }
        Err("mqtt flow did not finish".into())
    }

    pub fn state(&mut self, entity: &str) -> Result<Option<Value>, String> {
        let (s, t) = self.call("GET", &format!("/api/states/{entity}"), None)?;
        match s {
            200 => Ok(serde_json::from_str(&t).ok()),
            404 => Ok(None),
            _ => Err(format!("states/{entity} answered {s}")),
        }
    }

    pub fn states(&mut self) -> Result<Vec<Value>, String> {
        match self.json("GET", "/api/states", None)? {
            Value::Array(a) => Ok(a),
            _ => Err("states is not a list".into()),
        }
    }

    /// Render a Jinja template (also how the device registry is read).
    pub fn template(&mut self, t: &str) -> Result<String, String> {
        let (s, body) = self.call("POST", "/api/template", Some(&json!({"template": t})))?;
        if s != 200 {
            return Err(format!("template answered {s}: {body}"));
        }
        Ok(body)
    }

    pub fn service(&mut self, domain: &str, service: &str, data: &Value) -> Result<(), String> {
        let (s, t) = self.call(
            "POST",
            &format!("/api/services/{domain}/{service}"),
            Some(data),
        )?;
        if s != 200 {
            return Err(format!(
                "service {domain}.{service} answered {s}: {}",
                t.chars().take(200).collect::<String>()
            ));
        }
        Ok(())
    }

    /// Wait for an entity to have a state that is not unknown/unavailable.
    pub fn wait_state(&mut self, entity: &str, timeout: Duration) -> Option<Value> {
        let end = Instant::now() + timeout;
        loop {
            if let Ok(Some(v)) = self.state(entity)
                && !matches!(
                    v["state"].as_str(),
                    Some("unknown") | Some("unavailable") | None
                )
            {
                return Some(v);
            }
            if Instant::now() > end {
                return self.state(entity).ok().flatten();
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_encoding() {
        assert_eq!(
            form(&[("a", "b c"), ("u", "http://x/")]),
            "a=b%20c&u=http%3A%2F%2Fx%2F"
        );
    }
}
