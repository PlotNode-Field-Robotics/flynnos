//! The item page's read route (Portal stage 5, server side).
//!
//! `GET /api/v1/items/{id}`: one item, read only, for the page at `/i/<ID>`.
//! Same gate as every other `/api/v1` route (a signed-in person; an agent
//! token is refused), and the answer is `no-store`.
//!
//! * The id must look like an item id (one to three capital letters, a dash,
//!   digits): anything else is 400 `bad_id`, after the gate.
//! * An id that names nothing, a voided item, or a kind the Portal never shows
//!   (people records, the strictest privacy class, RL-53) is the same 404
//!   `not_found`, so the answer never says that a person record exists.
//!
//! The data comes from an [`ItemSource`] the daemon supplies (it owns the
//! allowlist: no field a kind marks sensitive is ever in the answer); this
//! crate has no ledger. Without a source the route answers 501 after the gate.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// What the source says about one id.
#[derive(Clone, Debug, PartialEq)]
pub enum ItemAnswer {
    /// The item, as the JSON the page shows (see the daemon's `portal_item`).
    Found(Value),
    /// No such item, a voided one, or one the Portal never shows.
    NotFound,
}

/// Where one item's page data comes from. Blocking.
pub trait ItemSource: Send + Sync + 'static {
    /// The item named by this display id (`FT-21`). The route has checked the
    /// shape of `id`; a prefix the model does not know is `NotFound`.
    fn item(&self, id: &str) -> ItemAnswer;

    /// An item as it stood at an old version (`?at=N`): only a Codex article
    /// has one (C6, FT-1033); the default is `NotFound`.
    fn item_at(&self, _id: &str, _at: u32) -> ItemAnswer {
        ItemAnswer::NotFound
    }
}

/// `at=N`, the only query the item route takes: a version, 1 or more.
fn at_query(q: &str) -> Option<u32> {
    let n = q.strip_prefix("at=")?;
    if n.is_empty() || n.len() > 9 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok().filter(|n| *n >= 1)
}

/// One to three capital letters, a dash, one to twelve digits.
pub(crate) fn id_shape_ok(id: &str) -> bool {
    let Some((p, n)) = id.split_once('-') else {
        return false;
    };
    (1..=3).contains(&p.len())
        && p.bytes().all(|b| b.is_ascii_uppercase())
        && (1..=12).contains(&n.len())
        && n.bytes().all(|b| b.is_ascii_digit())
}

/// `GET /api/v1/items/{id}`.
pub(crate) async fn item(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even whether
    // the id is well formed
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(source) = s.items.clone() else {
        return crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        );
    };
    let id = req
        .uri()
        .path()
        .strip_prefix("/api/v1/items/")
        .unwrap_or("")
        .to_string();
    let r = if !id_shape_ok(&id) {
        reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_id", "message": "an item id looks like FT-21"}),
        )
    } else if req.uri().query().is_some_and(|q| at_query(q).is_none()) {
        reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "this route takes only at=N, a version"}),
        )
    } else {
        let at = req.uri().query().and_then(at_query);
        tokio::task::spawn_blocking(move || {
            match at.map_or_else(|| source.item(&id), |n| source.item_at(&id, n)) {
                ItemAnswer::Found(v) => reply(StatusCode::OK, v),
                ItemAnswer::NotFound => reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
            }
        })
        .await
        .unwrap_or_else(|_| {
            reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "internal"}),
            )
        })
    };
    crate::gate::with_cookie(r, &access)
}

#[cfg(test)]
pub(crate) mod fixed {
    use super::*;
    use std::sync::Mutex;

    /// A source with one known item that remembers what it was asked.
    #[derive(Default)]
    pub struct FixedItems {
        pub asked: Mutex<Vec<String>>,
    }

    impl ItemSource for FixedItems {
        fn item(&self, id: &str) -> ItemAnswer {
            self.asked.lock().unwrap().push(id.to_string());
            if id == "FT-1" {
                ItemAnswer::Found(json!({"id": "FT-1", "kind": "task", "title": "Synthetic"}))
            } else {
                ItemAnswer::NotFound
            }
        }

        fn item_at(&self, id: &str, at: u32) -> ItemAnswer {
            self.asked.lock().unwrap().push(format!("{id}@{at}"));
            if id == "FT-1" && at == 1 {
                ItemAnswer::Found(json!({"id": "FT-1", "at": 1}))
            } else {
                ItemAnswer::NotFound
            }
        }
    }
}
