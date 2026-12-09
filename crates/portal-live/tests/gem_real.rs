//! The GEM viewer against the REAL `flynnos-mcp` binary over stdio: the whole
//! library read with `get @gem` and `get @gem/<kind>/<slug>`, then the viewer
//! driven through the UI core. (`cargo test --workspace` builds the binary;
//! locally run `cargo build -p flynnos-mcp` first.)

use flynnos_ui_core::gem::{GemBackend, GemLens};
use flynnos_ui_core::view::{Body, OverlayVm};
use flynnos_ui_core::{Event, KeyPress, KeySeq, Model};
use portal_live::config::CommandSpec;
use portal_live::gem_backend::{FAVOURITES_FILE, McpGem};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn server() -> PathBuf {
    // FLYNNOS_MCP_BIN names a prebuilt server (nightly mutants builds it once, as
    // its scratch trees have no flynnos-mcp binary); otherwise it sits beside the
    // test's target dir.
    if let Some(p) = std::env::var_os("FLYNNOS_MCP_BIN") {
        let bin = PathBuf::from(p);
        assert!(bin.exists(), "FLYNNOS_MCP_BIN {} is missing", bin.display());
        return bin;
    }
    let exe = std::env::current_exe().expect("test exe");
    let bin = exe
        .parent()
        .and_then(|d| d.parent())
        .expect("target dir")
        .join(format!("flynnos-mcp{}", std::env::consts::EXE_SUFFIX));
    assert!(
        bin.exists(),
        "{} is missing: run `cargo build -p flynnos-mcp`",
        bin.display()
    );
    bin
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("portal-gem-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn spec(dir: &std::path::Path) -> CommandSpec {
    CommandSpec {
        program: server().to_string_lossy().into_owned(),
        args: [
            "--data",
            &dir.join("disc.seg").to_string_lossy(),
            "--agent",
            "portal",
            "--session",
            "t",
            "--read-only",
            "true",
        ]
        .map(String::from)
        .to_vec(),
    }
}

fn wait(g: &mut McpGem) -> Result<flynnos_ui_core::gem::Library, String> {
    let t0 = Instant::now();
    loop {
        if let Some(r) = g.poll() {
            return r;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(60),
            "the load never ended"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_whole_library_loads_over_mcp() {
    let dir = temp("lib");
    let mut g = McpGem::new(Some(spec(&dir)), Some(dir.clone()));
    g.load();
    let lib = wait(&mut g).expect("loads");
    let n = lib.pages().len();
    assert!(n > 100, "{n} pages");
    let get = lib
        .pages()
        .iter()
        .find(|p| p.key == "mcp-tool/get")
        .expect("the get tool has a page");
    assert!(get.body.contains("# get"), "{}", get.body);
    assert!(!get.stub);
    // a placeholder page is not fetched; it says what it is
    if let Some(stub) = lib.pages().iter().find(|p| p.stub) {
        assert!(stub.body.contains("Nobody has written this page"));
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn keys(m: &mut Model, seq: &str) {
    for k in KeySeq::parse(seq).unwrap().keys() {
        m.update(Event::Key(*k));
    }
}

#[test]
fn the_viewer_reads_searches_and_stars_against_the_real_server() {
    let dir = temp("viewer");
    let backend = McpGem::new(Some(spec(&dir)), Some(dir.clone()));
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 140,
        rows: 40,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    m.install(Box::new(GemLens::new(Box::new(backend))))
        .unwrap();
    keys(&mut m, "s");
    keys(&mut m, "K");
    // the pages arrive on ticks, in the background
    let t0 = Instant::now();
    let doc = loop {
        m.update(Event::Tick { elapsed_ms: 1 });
        if let Some(OverlayVm::Lens {
            body: Some(Body::Doc(d)),
            ..
        }) = m.view().overlay
            && !d.list.is_empty()
        {
            break d;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "never loaded");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(doc.right.contains("pages"), "{}", doc.right);
    // search the real pages, offline
    keys(&mut m, "/");
    for c in "devices".chars() {
        m.update(Event::Key(KeyPress::ch(c)));
    }
    keys(&mut m, "enter");
    let Some(OverlayVm::Lens {
        body: Some(Body::Doc(d)),
        ..
    }) = m.view().overlay
    else {
        panic!("no viewer")
    };
    assert!(
        d.list.iter().any(|r| r.label == "@devices"),
        "{:?}",
        d.list.iter().map(|r| &r.label).collect::<Vec<_>>()
    );
    // star the first hit: it is written beside the config
    keys(&mut m, "*");
    let saved = std::fs::read_to_string(dir.join(FAVOURITES_FILE)).unwrap();
    assert_eq!(saved.lines().count(), 1, "{saved}");
    let _ = std::fs::remove_dir_all(dir);
}
