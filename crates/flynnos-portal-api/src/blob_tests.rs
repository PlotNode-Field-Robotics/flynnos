//! Tests for the blob route (stage 8). Synthetic data only. Which blobs are
//! visible is the daemon's rule and is tested there; here a fixed source
//! stands in and these tests check the gate, the shape checks, the headers
//! and the streamed bytes.

use crate::test_support::{Rig, phone, rq, send};
use crate::{
    BlobAnswer, BlobFile, BlobSource, PageAnswer, StatusCode, VariantAnswer, markup_name, router,
};
use axum::Router;
use axum::body::Body;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const PNG_HASH: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const SVG_HASH: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const ODD_HASH: &str = "3333333333333333333333333333333333333333333333333333333333333333";
const BIG_HASH: &str = "4444444444444444444444444444444444444444444444444444444444444444";
const PDF_HASH: &str = "6666666666666666666666666666666666666666666666666666666666666666";
/// Over a megabyte: more than the stream's channel holds, so a download that
/// is not read keeps its slot.
const HUGE_HASH: &str = "7777777777777777777777777777777777777777777777777777777777777777";
/// Known to the source as hidden: the source answers `NotFound`, as the daemon does.
const HIDDEN_HASH: &str = "5555555555555555555555555555555555555555555555555555555555555555";

struct Fixed {
    dir: PathBuf,
    /// hash to (file name on disk, media type, attachment file name)
    known: HashMap<&'static str, (&'static str, &'static str, &'static str)>,
    asked: Mutex<Vec<String>>,
}

impl Fixed {
    fn new() -> Fixed {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "portal-blob-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), b"synthetic png bytes").unwrap();
        std::fs::write(dir.join("b"), b"<svg onload=alert(1)></svg>").unwrap();
        std::fs::write(dir.join("c"), b"synthetic odd bytes").unwrap();
        // a file longer than one chunk, to prove the stream is whole
        std::fs::write(dir.join("d"), vec![b'x'; 200_000]).unwrap();
        std::fs::write(dir.join("e"), vec![b'y'; 2_000_000]).unwrap();
        let mut known = HashMap::new();
        known.insert(PNG_HASH, ("a", "image/png", "wiring diagram.png"));
        known.insert(SVG_HASH, ("b", "text/plain", "logo.svg"));
        known.insert(
            ODD_HASH,
            (
                "c",
                "application/zip",
                "bad\"name\r\nX-Evil: 1\u{202E}\u{e9}.zip",
            ),
        );
        known.insert(BIG_HASH, ("d", "text/plain", "big.txt"));
        known.insert(PDF_HASH, ("a", "application/pdf", "manual.pdf"));
        known.insert(HUGE_HASH, ("e", "text/plain", "huge.txt"));
        Fixed {
            dir,
            known,
            asked: Mutex::new(Vec::new()),
        }
    }
}

impl Drop for Fixed {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl BlobSource for Fixed {
    fn blob(&self, hex: &str) -> BlobAnswer {
        self.asked.lock().unwrap().push(hex.to_string());
        let Some((file, mt, name)) = self.known.get(hex) else {
            return BlobAnswer::NotFound;
        };
        let f = std::fs::File::open(self.dir.join(file)).unwrap();
        let size = f.metadata().unwrap().len();
        BlobAnswer::Found(BlobFile {
            file: f,
            size,
            media_type: (*mt).to_string(),
            filename: (*name).to_string(),
            show: !markup_name(name),
        })
    }

    fn unattached_page(&self, hex: &str, page: u32, width: u32) -> PageAnswer {
        self.asked
            .lock()
            .unwrap()
            .push(format!("loose {hex}?page={page}&w={width}"));
        if hex == PDF_HASH && page == 1 {
            let png = b"\x89PNG\r\n\x1a\nloose".to_vec();
            PageAnswer::Png { png, pages: 1 }
        } else {
            PageAnswer::NotFound
        }
    }

    fn variant(&self, hex: &str, width: u32) -> VariantAnswer {
        self.asked.lock().unwrap().push(format!("{hex}?w={width}"));
        match hex {
            // a synthetic PNG: the signature and the width as text
            PNG_HASH => {
                let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
                b.extend_from_slice(width.to_string().as_bytes());
                VariantAnswer::Png(b)
            }
            // a picture the worker answered with something that is no PNG
            ODD_HASH => VariantAnswer::Png(b"<svg onload=alert(1)>".to_vec()),
            BIG_HASH => VariantAnswer::Unavailable,
            _ => VariantAnswer::NotFound,
        }
    }

    fn page(&self, hex: &str, page: u32, width: u32) -> PageAnswer {
        self.asked
            .lock()
            .unwrap()
            .push(format!("{hex}?page={page}&w={width}"));
        match hex {
            // a synthetic three-page PDF: the page and width as text
            PDF_HASH if page <= 3 => {
                let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
                b.extend_from_slice(format!("p{page}w{width}").as_bytes());
                PageAnswer::Png { png: b, pages: 3 }
            }
            ODD_HASH => PageAnswer::Png {
                png: b"%PDF-1.7 not a picture".to_vec(),
                pages: 1,
            },
            BIG_HASH => PageAnswer::Unavailable,
            _ => PageAnswer::NotFound,
        }
    }
}

struct Rigged {
    _rig: Rig,
    app: Router,
    cookie: String,
    src: Arc<Fixed>,
}

async fn rigged() -> Rigged {
    let rig = Rig::new();
    let src = Arc::new(Fixed::new());
    let app = router(rig.state().with_blobs(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        _rig: rig,
        app,
        cookie,
        src,
    }
}

fn get(path: &str, cookie: Option<&str>) -> http::Request<Body> {
    let mut b = rq("GET", path);
    if let Some(c) = cookie {
        b = b.header("cookie", c);
    }
    b.body(Body::empty()).unwrap()
}

fn h<'a>(r: &'a crate::test_support::Resp, k: &str) -> &'a str {
    r.headers[k].to_str().unwrap()
}

#[tokio::test]
async fn signed_out_is_401_and_reads_nothing() {
    let r = rigged().await;
    for p in [
        format!("/api/v1/blob/{PNG_HASH}"),
        "/api/v1/blob/nonsense".to_string(),
        format!("/api/v1/blob/{HIDDEN_HASH}"),
    ] {
        let resp = send(&r.app, get(&p, None)).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{p}");
        assert!(resp.body.contains("sign_in_required"), "{}", resp.body);
        assert!(!resp.body.contains("synthetic png bytes"));
    }
    assert!(r.src.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_visible_image_is_served_with_strict_headers() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        get(&format!("/api/v1/blob/{PNG_HASH}"), Some(&r.cookie)),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(resp.body, "synthetic png bytes");
    assert_eq!(h(&resp, "content-type"), "image/png");
    assert_eq!(h(&resp, "content-length"), "19");
    assert_eq!(h(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(
        h(&resp, "content-security-policy"),
        "default-src 'none'; sandbox"
    );
    assert_eq!(h(&resp, "cache-control"), "private, no-store");
    assert_eq!(
        h(&resp, "content-disposition"),
        "inline; filename=\"wiring diagram.png\""
    );
    assert_eq!(*r.src.asked.lock().unwrap(), [PNG_HASH]);
}

#[tokio::test]
async fn anything_off_the_allowlist_is_a_download_of_octet_stream() {
    let r = rigged().await;
    // text that is really an SVG, by its name
    let svg = send(
        &r.app,
        get(&format!("/api/v1/blob/{SVG_HASH}"), Some(&r.cookie)),
    )
    .await;
    assert_eq!(svg.status, StatusCode::OK);
    assert_eq!(h(&svg, "content-type"), "application/octet-stream");
    assert!(h(&svg, "content-disposition").starts_with("attachment;"));
    assert_eq!(h(&svg, "x-content-type-options"), "nosniff");
    // an archive
    let zip = send(
        &r.app,
        get(&format!("/api/v1/blob/{ODD_HASH}"), Some(&r.cookie)),
    )
    .await;
    assert_eq!(h(&zip, "content-type"), "application/octet-stream");
    assert_eq!(h(&zip, "cache-control"), "private, no-store");
    // a PDF is a download too: the sandbox CSP breaks the inline viewer
    let pdf = send(
        &r.app,
        get(&format!("/api/v1/blob/{PDF_HASH}"), Some(&r.cookie)),
    )
    .await;
    assert_eq!(pdf.status, StatusCode::OK);
    assert_eq!(h(&pdf, "content-type"), "application/octet-stream");
    assert_eq!(
        h(&pdf, "content-disposition"),
        "attachment; filename=\"manual.pdf\""
    );
}

#[tokio::test]
async fn a_hostile_file_name_cannot_split_the_header_or_leave_the_quotes() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        get(&format!("/api/v1/blob/{ODD_HASH}"), Some(&r.cookie)),
    )
    .await;
    let d = h(&resp, "content-disposition");
    assert!(
        d.is_ascii() && !d.contains('\r') && !d.contains('\n'),
        "{d:?}"
    );
    assert!(
        resp.headers.get("x-evil").is_none(),
        "the name started a header"
    );
    assert_eq!(
        d,
        "attachment; filename=\"bad_nameX-Evil: 1_.zip\"; filename*=UTF-8''bad%22nameX-Evil%3A%201%C3%A9.zip"
    );
}

#[tokio::test]
async fn a_big_file_arrives_whole() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        get(&format!("/api/v1/blob/{BIG_HASH}"), Some(&r.cookie)),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(resp.body.len(), 200_000);
    assert_eq!(h(&resp, "content-length"), "200000");
    assert_eq!(h(&resp, "content-type"), "text/plain; charset=utf-8");
}

#[tokio::test]
async fn unknown_and_hidden_are_the_same_404() {
    let r = rigged().await;
    let unknown = format!("/api/v1/blob/{}", "9".repeat(64));
    let a = send(&r.app, get(&unknown, Some(&r.cookie))).await;
    let b = send(
        &r.app,
        get(&format!("/api/v1/blob/{HIDDEN_HASH}"), Some(&r.cookie)),
    )
    .await;
    assert_eq!(a.status, StatusCode::NOT_FOUND);
    assert_eq!(b.status, StatusCode::NOT_FOUND);
    assert_eq!(a.body, b.body);
    // every header the same, so nothing tells a hidden file from an unknown one
    assert_eq!(a.headers, b.headers);
    assert_eq!(h(&a, "cache-control"), "no-store");
}

#[tokio::test]
async fn a_bad_hash_or_a_query_is_400_and_never_reaches_the_source() {
    let r = rigged().await;
    for p in [
        "/api/v1/blob/nonsense".to_string(),
        format!("/api/v1/blob/{}", "A".repeat(64)),
        format!("/api/v1/blob/{}", "a".repeat(63)),
        format!("/api/v1/blob/{PNG_HASH}?x=1"),
    ] {
        let resp = send(&r.app, get(&p, Some(&r.cookie))).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{p}");
    }
    assert!(r.src.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn other_methods_are_not_this_route() {
    let r = rigged().await;
    let req = rq("DELETE", &format!("/api/v1/blob/{PNG_HASH}"))
        .header("cookie", &r.cookie)
        .body(Body::empty())
        .unwrap();
    let resp = send(&r.app, req).await;
    assert_ne!(resp.status, StatusCode::OK);
    assert!(r.src.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_source_it_says_not_implemented_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let resp = send(
        &app,
        get(&format!("/api/v1/blob/{PNG_HASH}"), Some(&cookie)),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn too_many_downloads_at_once_get_503_and_a_slot_comes_back() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::new());
    let app = router(rig.state().with_blobs(src.clone()).with_blob_slots(1));
    let cookie = rig.first_session(&app, &phone()).await;
    let path = format!("/api/v1/blob/{HUGE_HASH}");
    // the first download is started and its body is not read: it holds the slot
    let first = tower::ServiceExt::oneshot(app.clone(), get(&path, Some(&cookie)))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let second = send(&app, get(&path, Some(&cookie))).await;
    assert_eq!(second.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(second.body.contains("busy"));
    assert!(second.headers.contains_key("retry-after"));
    // a refused request did not reach the source
    assert_eq!(src.asked.lock().unwrap().len(), 1);
    // drop the first (the client went away): the reader stops and frees the slot
    drop(first);
    let mut ok = false;
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let r = send(
            &app,
            get(&format!("/api/v1/blob/{PNG_HASH}"), Some(&cookie)),
        )
        .await;
        if r.status == StatusCode::OK {
            ok = true;
            break;
        }
        assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    }
    assert!(ok, "the slot was never given back");
}

#[tokio::test]
async fn regression_2010_a_download_waits_for_a_slot_and_holds_up_no_other_request() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::new());
    let app = router(rig.state().with_blobs(src.clone()).with_blob_slots(1));
    let cookie = rig.first_session(&app, &phone()).await;
    let huge = format!("/api/v1/blob/{HUGE_HASH}");
    let first = tower::ServiceExt::oneshot(app.clone(), get(&huge, Some(&cookie)))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let png = get(&format!("/api/v1/blob/{PNG_HASH}"), Some(&cookie));
    let waiting = tokio::spawn(tower::ServiceExt::oneshot(app.clone(), png));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!waiting.is_finished(), "it was refused without waiting");
    // the waiter has not reached the source, and another signed-in request is answered
    assert_eq!(src.asked.lock().unwrap().len(), 1);
    let other = send(&app, get("/api/v1/no-such-route", Some(&cookie))).await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    assert!(!waiting.is_finished());
    // the slot comes free: the waiter gets it
    drop(first);
    assert_eq!(waiting.await.unwrap().unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn regression_2010_a_full_line_of_waiting_downloads_is_refused_at_once() {
    let rig = Rig::new();
    let state = rig
        .state()
        .with_blobs(Arc::new(Fixed::new()))
        .with_blob_slots(0);
    let line = state.blob_waiters.clone();
    let app = router(state);
    let cookie = rig.first_session(&app, &phone()).await;
    let _full = line
        .try_acquire_many(u32::try_from(crate::blob::MAX_BLOB_WAITERS).unwrap())
        .unwrap();
    let png = get(&format!("/api/v1/blob/{PNG_HASH}"), Some(&cookie));
    let r = tokio::time::timeout(std::time::Duration::from_secs(1), send(&app, png))
        .await
        .expect("it waited although the line was full");
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_size_variant_is_a_png_with_strict_headers() {
    let r = rigged().await;
    for w in [400, 1200] {
        let resp = send(
            &r.app,
            get(&format!("/api/v1/blob/{PNG_HASH}?w={w}"), Some(&r.cookie)),
        )
        .await;
        assert_eq!(resp.status, StatusCode::OK, "{w}");
        assert_eq!(h(&resp, "content-type"), "image/png");
        assert_eq!(h(&resp, "x-content-type-options"), "nosniff");
        assert_eq!(
            h(&resp, "content-security-policy"),
            "default-src 'none'; sandbox"
        );
        assert_eq!(h(&resp, "cache-control"), "private, max-age=3600");
        assert!(resp.body.ends_with(&w.to_string()), "{}", resp.body);
    }
    assert_eq!(
        *r.src.asked.lock().unwrap(),
        vec![format!("{PNG_HASH}?w=400"), format!("{PNG_HASH}?w=1200")]
    );
}

#[tokio::test]
async fn variants_take_only_the_listed_widths_and_keep_the_404_and_503_rules() {
    let r = rigged().await;
    for q in ["w=401", "w=0400", "w=2048", "w=400&w=1200", "w="] {
        let resp = send(
            &r.app,
            get(&format!("/api/v1/blob/{PNG_HASH}?{q}"), Some(&r.cookie)),
        )
        .await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{q}");
    }
    assert!(r.src.asked.lock().unwrap().is_empty());
    // hidden, unknown and not-a-picture are the same 404
    for hash in [HIDDEN_HASH, PDF_HASH] {
        let resp = send(
            &r.app,
            get(&format!("/api/v1/blob/{hash}?w=400"), Some(&r.cookie)),
        )
        .await;
        assert_eq!(resp.status, StatusCode::NOT_FOUND, "{hash}");
    }
    // no worker, or an answer that is no PNG: 503, the page uses the original
    for hash in [BIG_HASH, ODD_HASH] {
        let resp = send(
            &r.app,
            get(&format!("/api/v1/blob/{hash}?w=400"), Some(&r.cookie)),
        )
        .await;
        assert_eq!(resp.status, StatusCode::SERVICE_UNAVAILABLE, "{hash}");
        assert_ne!(h(&resp, "content-type"), "image/png");
    }
    // signed out reads nothing
    let resp = send(&r.app, get(&format!("/api/v1/blob/{PNG_HASH}?w=400"), None)).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_pdf_page_is_a_png_with_its_page_count() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        get(
            &format!("/api/v1/blob/{PDF_HASH}?page=2&w=1200"),
            Some(&r.cookie),
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(h(&resp, "content-type"), "image/png");
    assert_eq!(h(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(
        h(&resp, "content-security-policy"),
        "default-src 'none'; sandbox"
    );
    assert_eq!(h(&resp, "x-page-count"), "3");
    assert!(resp.body.ends_with("p2w1200"), "{}", resp.body);
    // past the last page, or a file with no pages: the same 404
    for (hash, page) in [(PDF_HASH, 4), (PNG_HASH, 1), (HIDDEN_HASH, 1)] {
        let resp = send(
            &r.app,
            get(
                &format!("/api/v1/blob/{hash}?page={page}&w=400"),
                Some(&r.cookie),
            ),
        )
        .await;
        assert_eq!(resp.status, StatusCode::NOT_FOUND, "{hash} {page}");
    }
    // no worker, or an answer that is no PNG: 503 and no page count
    for hash in [BIG_HASH, ODD_HASH] {
        let resp = send(
            &r.app,
            get(
                &format!("/api/v1/blob/{hash}?page=1&w=400"),
                Some(&r.cookie),
            ),
        )
        .await;
        assert_eq!(resp.status, StatusCode::SERVICE_UNAVAILABLE, "{hash}");
        assert!(resp.headers.get("x-page-count").is_none(), "{hash}");
    }
}

#[tokio::test]
async fn a_page_query_with_another_spelling_is_refused_before_the_worker() {
    let r = rigged().await;
    for q in [
        "page=0&w=400",
        "page=01&w=400",
        "page=20001&w=400",
        "page=1&w=401",
        "w=400&page=1",
        "page=1",
    ] {
        let resp = send(
            &r.app,
            get(&format!("/api/v1/blob/{PDF_HASH}?{q}"), Some(&r.cookie)),
        )
        .await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{q}");
    }
    assert!(r.src.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_loose_file_has_pdf_pages_and_no_other_query() {
    let r = rigged().await;
    let at = |q: &str| format!("/api/v1/owner/files/{PDF_HASH}?{q}");
    let resp = send(&r.app, get(&at("page=1&w=1200"), Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(h(&resp, "content-type"), "image/png");
    assert_eq!(h(&resp, "x-content-type-options"), "nosniff");
    assert_eq!(h(&resp, "x-page-count"), "1");
    // unlike an attached file's pages, never kept by the browser
    assert_eq!(h(&resp, "cache-control"), "private, no-store");
    let resp = send(&r.app, get(&at("w=400"), Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        *r.src.asked.lock().unwrap(),
        vec![format!("loose {PDF_HASH}?page=1&w=1200")]
    );
}
