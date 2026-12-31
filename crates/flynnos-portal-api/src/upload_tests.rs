//! Tests for the upload route (FT-676). Synthetic data only. What storing
//! does is the daemon's and is tested there; here a recorder stands in and
//! these tests check the gate, the headers, the limits and the writer.

use crate::test_support::{Rig, get, phone, rq, send};
use crate::upload::{EXPECT_HEADER, KEY_HEADER, MAX_UPLOAD_BYTES, NAME_HEADER};
use crate::{CommandReply, StatusCode, UploadSink, router};
use axum::Router;
use axum::body::Body;
use flynnos_auth::portal_session::{Role, Stamp};
use serde_json::json;
use std::sync::{Arc, Mutex};

/// (writer, role, name, bytes, key)
type Seen = (String, Role, String, usize, String);

#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<Seen>>,
}

impl UploadSink for Recorder {
    fn clean_name(&self, raw: &str) -> Result<String, String> {
        if raw.contains('/') {
            return Err("one name".into());
        }
        Ok(raw.to_owned())
    }

    fn store(&self, who: &Stamp, name: &str, bytes: Vec<u8>, key: &str) -> CommandReply {
        self.seen.lock().unwrap().push((
            who.writer_name().to_string(),
            who.role(),
            name.to_owned(),
            bytes.len(),
            key.to_owned(),
        ));
        CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true}),
        }
    }
}

struct Rigged {
    rig: Rig,
    app: Router,
    cookie: String,
    rec: Arc<Recorder>,
}

async fn rigged() -> Rigged {
    let rig = Rig::new();
    let rec = Arc::new(Recorder::default());
    let app = router(rig.state().with_uploads(rec.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        rig,
        app,
        cookie,
        rec,
    }
}

impl Rigged {
    fn nothing_stored(&self) {
        assert!(self.rec.seen.lock().unwrap().is_empty());
    }
}

/// A good upload request but for what the test changes.
fn up(name: &str, cookie: Option<&str>) -> http::request::Builder {
    let mut b = rq("POST", "/api/v1/upload")
        .header(NAME_HEADER, name)
        .header(KEY_HEADER, "key-upload-0001");
    if let Some(c) = cookie {
        b = b.header("cookie", c);
    }
    b
}

#[tokio::test]
async fn a_person_uploads_under_their_own_name() {
    let r = rigged().await;
    let req = up("chat%20notes.md", Some(&r.cookie))
        // nothing in the request can name another writer
        .header("x-flynnos-agent", "desk-a")
        .body(Body::from("# synthetic"))
        .unwrap();
    let resp = send(&r.app, req).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(
        *r.rec.seen.lock().unwrap(),
        [(
            "flynn".to_string(),
            Role::Human,
            "chat notes.md".to_string(),
            11,
            "key-upload-0001".to_string()
        )]
    );
}

#[tokio::test]
async fn no_session_or_an_agent_token_is_401_and_stores_nothing() {
    let r = rigged().await;
    let resp = send(&r.app, up("a.md", None).body(Body::from("x")).unwrap()).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    let bearer = format!("Bearer fos_at_{}", "A".repeat(43));
    let req = up("a.md", None)
        .header("authorization", bearer.as_str())
        .body(Body::from("x"))
        .unwrap();
    assert_eq!(send(&r.app, req).await.status, StatusCode::UNAUTHORIZED);
    // an agent token beside a good cookie is still refused
    let req = up("a.md", Some(&r.cookie))
        .header("authorization", bearer.as_str())
        .body(Body::from("x"))
        .unwrap();
    assert_eq!(send(&r.app, req).await.status, StatusCode::UNAUTHORIZED);
    r.nothing_stored();
}

#[tokio::test]
async fn another_site_cannot_upload() {
    let r = rigged().await;
    for (site, origin) in [
        (Some("cross-site"), Some("https://evil.example")),
        (Some("same-site"), None),
        (Some("same-origin"), Some("https://evil.example")),
        (None, Some("https://portal.example.test:8443")),
        (None, None),
    ] {
        let mut req = up("a.md", Some(&r.cookie)).body(Body::from("x")).unwrap();
        for (k, v) in [("sec-fetch-site", site), ("origin", origin)] {
            req.headers_mut().remove(k);
            if let Some(v) = v {
                req.headers_mut().insert(k, v.parse().unwrap());
            }
        }
        let resp = send(&r.app, req).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN, "{site:?} {origin:?}");
    }
    r.nothing_stored();
}

#[tokio::test]
async fn too_large_is_413_whatever_the_length_header_says() {
    let r = rigged().await;
    let big = vec![b'x'; MAX_UPLOAD_BYTES + 1];
    for length in [None, Some("3"), Some("99999999999")] {
        let mut b = up("a.md", Some(&r.cookie));
        if let Some(l) = length {
            b = b.header("content-length", l);
        }
        let resp = send(&r.app, b.body(Body::from(big.clone())).unwrap()).await;
        assert_eq!(resp.status, StatusCode::PAYLOAD_TOO_LARGE, "{length:?}");
        assert_eq!(resp.json()["max_bytes"], MAX_UPLOAD_BYTES);
    }
    r.nothing_stored();
    // exactly the limit is taken
    let full = Body::from(big[1..].to_vec());
    let resp = send(&r.app, up("a.md", Some(&r.cookie)).body(full).unwrap()).await;
    assert_eq!(resp.status, StatusCode::OK);
}

#[tokio::test]
async fn bad_names_keys_queries_and_empty_files_are_400() {
    let r = rigged().await;
    let long = "a".repeat(4000);
    for name in ["a%2Fb.md", "a%zz", "a b.md", "%ff", long.as_str()] {
        let req = up(name, Some(&r.cookie)).body(Body::from("x")).unwrap();
        let resp = send(&r.app, req).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{name}");
        assert_eq!(resp.json()["error"], "bad_name", "{name}");
    }
    let code = async |change: &dyn Fn(&mut http::Request<Body>)| {
        let mut req = up("a.md", Some(&r.cookie)).body(Body::from("x")).unwrap();
        change(&mut req);
        let resp = send(&r.app, req).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{}", resp.body);
        resp.json()["error"].as_str().unwrap().to_owned()
    };
    let no_name = code(&|q| {
        q.headers_mut().remove(NAME_HEADER);
    })
    .await;
    assert_eq!(no_name, "bad_name");
    let two = code(&|q| {
        q.headers_mut().append(NAME_HEADER, "b.md".parse().unwrap());
    })
    .await;
    assert_eq!(two, "bad_name");
    let no_key = code(&|q| {
        q.headers_mut().remove(KEY_HEADER);
    })
    .await;
    assert_eq!(no_key, "bad_key");
    let query = code(&|q| *q.uri_mut() = "/api/v1/upload?name=a.md".parse().unwrap()).await;
    assert_eq!(query, "bad_query");
    assert_eq!(code(&|q| *q.body_mut() = Body::empty()).await, "empty");
    r.nothing_stored();
}

/// FT-2008: an upload that says it is a picture is stored only if it is one.
#[tokio::test]
async fn a_picture_is_judged_by_its_bytes() {
    let r = rigged().await;
    let want = |name: &str, what: &str, body: &'static [u8]| {
        up(name, Some(&r.cookie))
            .header(EXPECT_HEADER, what)
            .body(Body::from(body))
            .unwrap()
    };
    for body in [
        b"# words".as_slice(),
        b"%PDF-1.7",
        b"RIFF\0\0\0\0WAVE",
        b"RIFF",
    ] {
        // the name does not make it one
        let resp = send(&r.app, want("a.png", "picture", body)).await;
        assert_eq!(resp.status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{body:?}");
        assert_eq!(resp.json()["error"], "not_a_picture");
    }
    let resp = send(&r.app, want("a.png", "movie", b"GIF89a")).await;
    assert_eq!(resp.json()["error"], "bad_expect");
    r.nothing_stored();
    for body in [
        b"\x89PNG\r\n\x1a\n".as_slice(),
        &[0xff, 0xd8, 0xff, 0xd9],
        b"GIF87a",
        b"GIF89a",
        b"RIFF\0\0\0\0WEBP",
    ] {
        let resp = send(&r.app, want("a.bin", "picture", body)).await;
        assert_eq!(resp.status, StatusCode::OK, "{body:?}");
    }
    assert_eq!(r.rec.seen.lock().unwrap().len(), 5);
}

#[tokio::test]
async fn a_full_house_is_503_and_other_methods_are_not_this_route() {
    let r = rigged().await;
    let app = router(
        r.rig
            .state()
            .with_uploads(r.rec.clone())
            .with_upload_slots(0),
    );
    let req = up("a.md", Some(&r.cookie)).body(Body::from("x")).unwrap();
    let resp = send(&app, req).await;
    assert_eq!(resp.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(resp.headers.contains_key("retry-after"));
    let resp = send(&r.app, get("/api/v1/upload", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    r.nothing_stored();
}

#[tokio::test]
async fn without_a_sink_it_says_not_implemented_after_the_gate() {
    let r = rigged().await;
    let app = router(r.rig.state());
    let req = up("a.md", Some(&r.cookie)).body(Body::from("x")).unwrap();
    assert_eq!(send(&app, req).await.status, StatusCode::NOT_IMPLEMENTED);
}
