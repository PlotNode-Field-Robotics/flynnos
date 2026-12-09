//! Lists `gem-check` reads (docs/gem/README.md). Flynn reviews changes to this
//! file (.github/CODEOWNERS).

/// The keys of `[connectors.arcade]` (also what GEM documents; the parser
/// refuses any other).
pub const CONNECTOR_KEYS: &[(&str, &str)] = &[
    ("transport", "ssh (default) or command"),
    ("host", "ssh destination: user@host or an alias"),
    ("identity", "optional key file name, never a secret"),
    ("ssh_args", "optional list of extra ssh arguments"),
    ("program", "transport command: the program to run"),
    ("args", "transport command: its arguments"),
];

/// The keys of `[portal.terminal]`.
pub const TERMINAL_KEYS: &[(&str, &str)] = &[("host", "a Host from the owner's ssh config")];

/// The one list of the main view's lenses, over some shared state. The live
/// worker and the GEM tool ([`crate::registry_lenses`]) both use it, so a lens
/// added here is seen by both.
pub(crate) fn lenses_over(
    shared: std::sync::Arc<crate::state::Shared>,
    gem: Box<dyn flynnos_ui_core::gem::GemBackend>,
    roadmap: Box<dyn flynnos_ui_core::roadmap::RoadmapBackend>,
    codex: Box<dyn flynnos_ui_core::codex::CodexBackend>,
) -> Vec<Box<dyn flynnos_ui_core::Lens>> {
    vec![
        Box::new(crate::system::SystemLens {
            shared: shared.clone(),
            detail: None,
        }),
        Box::new(crate::tickets::TicketsLens {
            shared: shared.clone(),
        }),
        Box::new(crate::logs::LogsLens::new(shared.clone())),
        Box::new(crate::claude::ClaudeLens { shared }),
        // the GEM viewer: reads the pages over its own link, on first use
        Box::new(flynnos_ui_core::gem::GemLens::new(gem)),
        // the Codex: reads and writes over its own link, made on first use
        Box::new(flynnos_ui_core::codex::CodexLens::new(codex)),
        // the Projects roadmap: `get @roadmap` over its own link, on first use
        Box::new(flynnos_ui_core::roadmap::RoadmapLens::new(roadmap)),
    ]
}

/// What GEM enumerates: the lenses the app installs once the link is up, so
/// the full tickets view (list, lanes, edits, dialogs) stands in for the
/// summary panel, as `Live::take_full_tickets` swaps it at run time. Its
/// backend is an inert in-memory one: only what the lens registers is read.
pub(crate) fn lenses_as_installed(
    shared: std::sync::Arc<crate::state::Shared>,
    gem: Box<dyn flynnos_ui_core::gem::GemBackend>,
    roadmap: Box<dyn flynnos_ui_core::roadmap::RoadmapBackend>,
    codex: Box<dyn flynnos_ui_core::codex::CodexBackend>,
) -> Vec<Box<dyn flynnos_ui_core::Lens>> {
    lenses_over(shared, gem, roadmap, codex)
        .into_iter()
        .map(|l| {
            if l.id() == "tickets" {
                Box::new(flynnos_ui_core::tickets::TicketsLens::new(Box::new(
                    flynnos_ui_core::tickets::FakeBackend::sample(),
                ))) as Box<dyn flynnos_ui_core::Lens>
            } else {
                l
            }
        })
        .collect()
}
