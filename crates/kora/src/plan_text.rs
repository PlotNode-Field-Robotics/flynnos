//! Words about a plan for a ticket (FT-1367).

use kora_core::wire::WouldHave;

use crate::enrol_safe;

/// What a ticket says for a plan that has no step: why, in the plan's own
/// words (the reasons it was blocked, then its notes), never a bare "no
/// action". The words come from the planner and carry device text (a unit
/// name), so they are cut and cleaned like all device text.
pub fn no_action_text(p: &WouldHave) -> String {
    let mut why: Vec<String> = Vec::new();
    for r in p.blocked.iter().chain(&p.notes).take(4) {
        let r = enrol_safe(r, 160);
        if !r.is_empty() && !why.contains(&r) {
            why.push(r);
        }
    }
    if why.is_empty() {
        "no action: nothing to do for it".to_string()
    } else {
        format!("no action: {}", why.join("; "))
    }
}
