//! The list of Portal web screens (`surface::WEB_SCREENS`) is the router's list:
//! a screen added to `web/src/lib/router.svelte.ts` needs a line in the list
//! (and so a GEM page), and a line cannot outlive its screen.

use gem_check::surface::{self, WEB_SCREENS};

/// `id: '/path'` pairs from the router's `PATHS` table.
fn router_paths() -> Vec<(String, String)> {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../web/src/lib/router.svelte.ts"
    ))
    .expect("the router source is in the repo");
    let table = src
        .split("const PATHS")
        .nth(1)
        .and_then(|t| t.split("};").next())
        .expect("router.svelte.ts has a PATHS table");
    table
        .lines()
        .filter_map(|l| {
            let (id, path) = l.trim().trim_end_matches(',').split_once(": '")?;
            Some((
                id.trim_matches('\'').to_string(),
                path.trim_end_matches('\'').to_string(),
            ))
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
        "surface::WEB_SCREENS must match PATHS in web/src/lib/router.svelte.ts"
    );
}

#[test]
fn the_surface_carries_the_web_screens() {
    let all = surface::collect();
    let n = all.iter().filter(|i| i.kind == "web-screen").count();
    assert_eq!(n, WEB_SCREENS.len());
}
