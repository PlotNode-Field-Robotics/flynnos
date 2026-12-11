//! The list of Portal web screens (`surface::WEB_SCREENS`) is the router's list:
//! a screen added to `web/src/screens/` needs a line in the list
//! (and so a GEM page), and a line cannot outlive its screen.

use gem_check::surface::{self, WEB_SCREENS};

/// `(id, path)` of every screen file in `web/src/screens`.
fn router_paths() -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/screens");
    std::fs::read_dir(dir)
        .expect("the screen files are in the repo")
        .filter_map(|e| {
            let p = e.ok()?.path();
            if p.extension()? != "json" {
                return None;
            }
            let text = std::fs::read_to_string(&p).ok()?;
            let field = |k: &str| -> Option<String> {
                let rest = text.split(&format!("\"{k}\": \"")).nth(1)?;
                Some(rest.split('"').next()?.to_string())
            };
            Some((field("id")?, field("path")?))
        })
        .collect()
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
