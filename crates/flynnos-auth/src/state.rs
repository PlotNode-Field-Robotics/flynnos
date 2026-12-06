//! What the grant store holds (`auth/grants.json`) and its JSON form.
//! Secrets appear only as SHA-256 hashes. The PIN hash is a separate file
//! (`auth/pin`), not part of this state.

use crate::scope::ScopeSet;
use serde_json::{Map, Value, json};

pub const FORMAT: u64 = 1;

/// A consent page waiting for the owner (PIN, or `grants approve`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Consent {
    pub id: String,
    /// Short id shown on the page and by `grants pending`.
    pub display: String,
    /// The browser cookie that ties the page to this request.
    pub cookie_hash: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub challenge: String,
    pub oauth_state: Option<String>,
    pub requested: ScopeSet,
    pub resource: String,
    pub created: i64,
    pub expires: i64,
    pub tries: u32,
    /// The source address that opened it (logs, `grants pending`, limits).
    pub source: String,
    /// Set by `flynnosd grants approve`: the scopes and label approved from
    /// the shell. The code is still issued only when the page is submitted.
    pub local_approval: Option<(ScopeSet, String)>,
}

/// An authorization code (single use).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    pub hash: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub challenge: String,
    pub resource: String,
    pub scopes: ScopeSet,
    pub label: String,
    pub approved_by: String,
    pub expires: i64,
    /// The grant made when it was exchanged (so a reuse can revoke it).
    pub grant_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    pub hash: String,
    pub expires: i64,
    /// The refresh generation it was issued with.
    pub generation: u64,
    pub scopes: ScopeSet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refresh {
    pub hash: String,
    pub expires: i64,
    pub generation: u64,
    /// The token this one replaced, usable in the grace window.
    pub prev_hash: Option<String>,
    pub rotated_at: i64,
    pub grace_used: u32,
    /// Older retired hashes: their reuse revokes the grant.
    pub retired: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revoked {
    pub at: i64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub id: String,
    pub client_id: String,
    /// Tells apart several grants of one client (e.g. two Claude accounts).
    pub label: String,
    pub agent: String,
    pub scopes: ScopeSet,
    pub resource: String,
    pub created: i64,
    /// The absolute end (`grant_max_days`); `i64::MAX` for none.
    pub ends: i64,
    pub last_used: i64,
    /// `pin` or `local`.
    pub approved_by: String,
    pub refresh: Refresh,
    pub access: Vec<Access>,
    pub revoked: Option<Revoked>,
}

impl Grant {
    pub fn live(&self) -> bool {
        self.revoked.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PinLock {
    /// PIN tries since the last right one, counted before each check.
    pub failures: u32,
    /// Locked: no PIN is checked until `grants unlock` or `set-pin`.
    pub locked: bool,
}

/// What one source address has done on `/authorize*`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    pub addr: String,
    /// Start of the current hour window for `consents`.
    pub window_start: i64,
    pub consents: u32,
    pub wrong_pins: u32,
    pub blocked: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Bumped on every save.
    pub generation: u64,
    pub grants: Vec<Grant>,
    pub consents: Vec<Consent>,
    pub codes: Vec<Code>,
    pub pin_lock: PinLock,
    pub sources: Vec<Source>,
}

// ---- JSON ----

fn s(v: &Value, k: &str) -> Result<String, String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{k}: missing or not a string"))
}
fn os(v: &Value, k: &str) -> Result<Option<String>, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(x)) => Ok(Some(x.clone())),
        _ => Err(format!("{k}: not a string")),
    }
}
fn i(v: &Value, k: &str) -> Result<i64, String> {
    v.get(k)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("{k}: missing or not an integer"))
}
fn u32_(v: &Value, k: &str) -> Result<u32, String> {
    u32::try_from(u(v, k)?).map_err(|_| format!("{k}: out of range"))
}
fn u(v: &Value, k: &str) -> Result<u64, String> {
    v.get(k)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{k}: missing or not an integer"))
}
fn sc(v: &Value, k: &str) -> Result<ScopeSet, String> {
    ScopeSet::parse(&s(v, k)?)
}
fn arr<'a>(v: &'a Value, k: &str) -> Result<&'a Vec<Value>, String> {
    v.get(k)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{k}: missing or not a list"))
}

impl Consent {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "display": self.display, "cookie_hash": self.cookie_hash,
            "client_id": self.client_id, "redirect_uri": self.redirect_uri,
            "challenge": self.challenge, "oauth_state": self.oauth_state,
            "requested": self.requested.to_string(), "resource": self.resource,
            "created": self.created, "expires": self.expires, "tries": self.tries,
            "source": self.source,
            "local_approval": self.local_approval.as_ref().map(|(sc, l)| json!({"scopes": sc.to_string(), "label": l})),
        })
    }
    fn from_json(v: &Value) -> Result<Consent, String> {
        Ok(Consent {
            id: s(v, "id")?,
            display: s(v, "display")?,
            cookie_hash: s(v, "cookie_hash")?,
            client_id: s(v, "client_id")?,
            redirect_uri: s(v, "redirect_uri")?,
            challenge: s(v, "challenge")?,
            oauth_state: os(v, "oauth_state")?,
            requested: sc(v, "requested")?,
            resource: s(v, "resource")?,
            created: i(v, "created")?,
            expires: i(v, "expires")?,
            tries: u32_(v, "tries")?,
            source: s(v, "source")?,
            local_approval: match v.get("local_approval") {
                None | Some(Value::Null) => None,
                Some(x) => Some((sc(x, "scopes")?, s(x, "label")?)),
            },
        })
    }
}

impl Code {
    fn to_json(&self) -> Value {
        json!({
            "hash": self.hash, "client_id": self.client_id, "redirect_uri": self.redirect_uri,
            "challenge": self.challenge, "resource": self.resource,
            "scopes": self.scopes.to_string(), "label": self.label, "approved_by": self.approved_by,
            "expires": self.expires, "grant_id": self.grant_id,
        })
    }
    fn from_json(v: &Value) -> Result<Code, String> {
        Ok(Code {
            hash: s(v, "hash")?,
            client_id: s(v, "client_id")?,
            redirect_uri: s(v, "redirect_uri")?,
            challenge: s(v, "challenge")?,
            resource: s(v, "resource")?,
            scopes: sc(v, "scopes")?,
            label: s(v, "label")?,
            approved_by: s(v, "approved_by")?,
            expires: i(v, "expires")?,
            grant_id: os(v, "grant_id")?,
        })
    }
}

impl Grant {
    fn to_json(&self) -> Value {
        let r = &self.refresh;
        json!({
            "id": self.id, "client_id": self.client_id, "label": self.label, "agent": self.agent,
            "scopes": self.scopes.to_string(), "resource": self.resource,
            "created": self.created, "ends": self.ends, "last_used": self.last_used,
            "approved_by": self.approved_by,
            "refresh": {
                "hash": r.hash, "expires": r.expires, "generation": r.generation,
                "prev_hash": r.prev_hash, "rotated_at": r.rotated_at,
                "grace_used": r.grace_used, "retired": r.retired,
            },
            "access": self.access.iter().map(|a| json!({
                "hash": a.hash, "expires": a.expires, "generation": a.generation,
                "scopes": a.scopes.to_string(),
            })).collect::<Vec<_>>(),
            "revoked": self.revoked.as_ref().map(|x| json!({"at": x.at, "reason": x.reason})),
        })
    }
    fn from_json(v: &Value) -> Result<Grant, String> {
        let r = v.get("refresh").ok_or("refresh: missing")?;
        let retired = arr(r, "retired")?
            .iter()
            .map(|x| x.as_str().map(str::to_owned).ok_or("retired: not a string"))
            .collect::<Result<Vec<_>, _>>()?;
        let access = arr(v, "access")?
            .iter()
            .map(|a| {
                Ok(Access {
                    hash: s(a, "hash")?,
                    expires: i(a, "expires")?,
                    generation: u(a, "generation")?,
                    scopes: sc(a, "scopes")?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let revoked = match v.get("revoked") {
            None | Some(Value::Null) => None,
            Some(x) => Some(Revoked {
                at: i(x, "at")?,
                reason: s(x, "reason")?,
            }),
        };
        Ok(Grant {
            id: s(v, "id")?,
            client_id: s(v, "client_id")?,
            label: s(v, "label")?,
            agent: s(v, "agent")?,
            scopes: sc(v, "scopes")?,
            resource: s(v, "resource")?,
            created: i(v, "created")?,
            ends: i(v, "ends")?,
            last_used: i(v, "last_used")?,
            approved_by: s(v, "approved_by")?,
            refresh: Refresh {
                hash: s(r, "hash")?,
                expires: i(r, "expires")?,
                generation: u(r, "generation")?,
                prev_hash: os(r, "prev_hash")?,
                rotated_at: i(r, "rotated_at")?,
                grace_used: u32_(r, "grace_used")?,
                retired,
            },
            access,
            revoked,
        })
    }
}

impl State {
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("format".into(), json!(FORMAT));
        m.insert("generation".into(), json!(self.generation));
        m.insert(
            "grants".into(),
            Value::Array(self.grants.iter().map(Grant::to_json).collect()),
        );
        m.insert(
            "consents".into(),
            Value::Array(self.consents.iter().map(Consent::to_json).collect()),
        );
        m.insert(
            "codes".into(),
            Value::Array(self.codes.iter().map(Code::to_json).collect()),
        );
        let p = &self.pin_lock;
        m.insert(
            "pin_lock".into(),
            json!({"failures": p.failures, "locked": p.locked}),
        );
        m.insert(
            "sources".into(),
            Value::Array(
                self.sources
                    .iter()
                    .map(|x| json!({"addr": x.addr, "window_start": x.window_start, "consents": x.consents, "wrong_pins": x.wrong_pins, "blocked": x.blocked}))
                    .collect(),
            ),
        );
        Value::Object(m)
    }

    pub fn from_json(v: &Value) -> Result<State, String> {
        if u(v, "format")? != FORMAT {
            return Err(format!("grant store format is not {FORMAT}"));
        }
        let p = v.get("pin_lock").ok_or("pin_lock: missing")?;
        Ok(State {
            generation: u(v, "generation")?,
            grants: arr(v, "grants")?
                .iter()
                .map(Grant::from_json)
                .collect::<Result<_, _>>()?,
            consents: arr(v, "consents")?
                .iter()
                .map(Consent::from_json)
                .collect::<Result<_, _>>()?,
            codes: arr(v, "codes")?
                .iter()
                .map(Code::from_json)
                .collect::<Result<_, _>>()?,
            pin_lock: PinLock {
                failures: u32_(p, "failures")?,
                locked: p
                    .get("locked")
                    .and_then(Value::as_bool)
                    .ok_or("locked: missing")?,
            },
            sources: arr(v, "sources")?
                .iter()
                .map(|x| {
                    Ok(Source {
                        addr: s(x, "addr")?,
                        window_start: i(x, "window_start")?,
                        consents: u32_(x, "consents")?,
                        wrong_pins: u32_(x, "wrong_pins")?,
                        blocked: x
                            .get("blocked")
                            .and_then(Value::as_bool)
                            .ok_or("blocked: missing")?,
                    })
                })
                .collect::<Result<_, String>>()?,
        })
    }
}
