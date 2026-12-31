//! The eight program pages are on the checker's list (FT-2009).

use std::path::Path;

#[test]
fn the_program_pages_are_known_and_stamped() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let things = gem_check::surface::collect();
    for id in [
        "tentacle",
        "tentacle-act",
        "tentacle-fleet",
        "flynnos-preview",
        "eg4-reader",
        "sok-reader",
        "eero-reader",
        "ecoflow-reader",
    ] {
        let it = things
            .iter()
            .find(|i| i.kind == "command" && i.id == id)
            .unwrap_or_else(|| panic!("command/{id} is not on the list"));
        let page = std::fs::read_to_string(root.join(it.path())).expect(id);
        let stamp = format!("spec_hash: {}", it.spec_hash());
        assert!(page.lines().any(|l| l == stamp), "{id}: {stamp}");
    }
}
