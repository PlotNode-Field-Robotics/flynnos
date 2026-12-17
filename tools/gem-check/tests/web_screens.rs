//! The list of Portal web screens (`surface::WEB_SCREENS`) is the router's list:
//! a screen added to `web/src/screens/` needs a line in the list
//! (and so a GEM page), and a line cannot outlive its screen.

use gem_check::surface::{self, WEB_SCREENS};

const WEB_SRC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src");

/// `(file stem, file text)` of every screen file in `web/src/screens`.
fn screen_files() -> Vec<(String, String)> {
    std::fs::read_dir(format!("{WEB_SRC}/screens"))
        .expect("the screen files are in the repo")
        .filter_map(|e| {
            let p = e.expect("a readable screen dir").path();
            if p.extension()? != "json" {
                return None;
            }
            let stem = p.file_stem()?.to_str()?.to_string();
            Some((stem, std::fs::read_to_string(&p).unwrap()))
        })
        .collect()
}

/// The string value of `"key": "..."` in a screen file, if any.
fn field(text: &str, k: &str) -> Option<String> {
    let rest = text.split(&format!("\"{k}\": \"")).nth(1)?;
    Some(rest.split('"').next()?.to_string())
}

/// `(id, path)` of every screen file in `web/src/screens`; a file without
/// either fails (skipping it would hide the screen from the check).
fn router_paths() -> Vec<(String, String)> {
    screen_files()
        .into_iter()
        .map(|(stem, text)| {
            let get = |k: &str| field(&text, k).unwrap_or_else(|| panic!("{stem}.json has no {k}"));
            (get("id"), get("path"))
        })
        .collect()
}

/// Every `.ts` and `.svelte` file under `web/src`.
fn web_sources(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            web_sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "ts" || x == "svelte") {
            out.push((
                p.display().to_string(),
                std::fs::read_to_string(&p).unwrap(),
            ));
        }
    }
}

/// ViewId is a plain string, so the type checker no longer catches a mistyped
/// screen id or a screen file that names a missing view: this test does.
#[test]
fn every_screen_file_is_whole_and_every_screen_id_in_the_code_exists() {
    let files = screen_files();
    let mut ids = Vec::new();
    let mut paths = Vec::new();
    for (stem, text) in &files {
        let get = |k: &str| field(text, k).unwrap_or_else(|| panic!("{stem}.json has no {k}"));
        let id = get("id");
        assert_eq!(&id, stem, "{stem}.json: id must be the file name");
        let view = format!("{WEB_SRC}/views/{}.svelte", get("component"));
        assert!(
            std::path::Path::new(&view).is_file(),
            "{stem}.json names a view that does not exist: {view}"
        );
        assert!(text.contains("\"order\": "), "{stem}.json has no order");
        for k in ["under", "up"] {
            if let Some(u) = field(text, k) {
                assert!(
                    files.iter().any(|(s, _)| *s == u),
                    "{stem}.json: {k} {u:?} is not a screen"
                );
            }
        }
        paths.push(get("path"));
        ids.push(id);
    }
    paths.sort();
    let n = paths.len();
    paths.dedup();
    assert_eq!(paths.len(), n, "two screen files share a path");

    // every literal screen id handed to the router, compared with one, or
    // listed in NAV_VIEWS / MOVABLE_FROM names a screen file
    const CALLS: &[&str] = &[
        "hrefFor('",
        "navigate('",
        "redirect('",
        "linkClick(e, '",
        "view === '",
        "view !== '",
    ];
    let mut srcs = Vec::new();
    web_sources(std::path::Path::new(WEB_SRC), &mut srcs);
    let mut seen = 0;
    for (file, src) in &srcs {
        let mut used: Vec<String> = Vec::new();
        for call in CALLS {
            for rest in src.split(call).skip(1) {
                used.push(rest.split('\'').next().unwrap_or_default().to_string());
            }
        }
        for list in ["NAV_VIEWS = [", "MOVABLE_FROM: readonly ViewId[] = ["] {
            for rest in src.split(list).skip(1) {
                let inner = rest.split(']').next().unwrap_or_default();
                used.extend(
                    inner
                        .split(',')
                        .map(|s| s.trim().trim_matches('\'').to_string())
                        .filter(|s| !s.is_empty()),
                );
            }
        }
        for id in used {
            seen += 1;
            assert!(
                ids.contains(&id),
                "{file}: screen id {id:?} has no file in web/src/screens"
            );
        }
    }
    assert!(seen >= 20, "found the screen ids in the code: {seen}");
}

#[test]
fn every_router_path_has_a_listed_screen_and_the_reverse() {
    let mut router = router_paths();
    router.sort();
    let mut listed: Vec<(String, String)> = WEB_SCREENS
        .iter()
        .map(|(id, path, _)| ((*id).to_string(), (*path).to_string()))
        .collect();
    listed.sort();
    assert!(router.len() >= 8, "parsed the router table: {router:?}");
    assert_eq!(
        router, listed,
        "surface::WEB_SCREENS must match the screen files in web/src/screens"
    );
}

#[test]
fn the_surface_carries_the_web_screens() {
    let all = surface::collect();
    let n = all.iter().filter(|i| i.kind == "web-screen").count();
    assert_eq!(n, WEB_SCREENS.len());
}
