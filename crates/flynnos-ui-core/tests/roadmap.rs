//! The projects roadmap through the UI core's public API: keys in, view model out.

use flynnos_ui_core::roadmap::{FakeRoadmap, RoadmapLens, RoadmapVm};
use flynnos_ui_core::view::{Body, OverlayVm};
use flynnos_ui_core::{Event, KeyPress, KeySeq, Model};

fn keys(m: &mut Model, seq: &str) {
    if seq.trim().is_empty() {
        return;
    }
    for k in KeySeq::parse(seq).unwrap().keys() {
        m.update(Event::Key(*k));
    }
}

fn model(b: FakeRoadmap) -> Model {
    let mut m = Model::new();
    m.update(Event::Resize {
        cols: 160,
        rows: 48,
    });
    m.update(Event::Key(KeyPress::parse("esc").unwrap()));
    m.install(Box::new(RoadmapLens::new(Box::new(b)))).unwrap();
    m
}

fn vm(m: &mut Model) -> RoadmapVm {
    m.update(Event::Tick { elapsed_ms: 10_000 });
    match m.view().overlay {
        Some(OverlayVm::Lens {
            body: Some(Body::Roadmap(r)),
            ..
        }) => *r,
        other => panic!("no roadmap overlay: {other:?}"),
    }
}

#[test]
fn p_opens_the_chart_with_every_stage_and_q_closes_it() {
    let mut m = model(FakeRoadmap::sample());
    keys(&mut m, "P");
    assert_eq!(m.overlays(), ["roadmap.chart"]);
    let r = vm(&mut m);
    assert_eq!(r.boxes.len(), 12);
    assert!(r.boxes[0].selected);
    assert!(!r.edges.is_empty(), "the dependencies are drawn");
    assert!(r.popup.is_none());
    keys(&mut m, "q");
    assert!(m.overlays().is_empty());
}

#[test]
fn the_selection_moves_and_enter_opens_the_stage() {
    let mut m = model(FakeRoadmap::sample());
    keys(&mut m, "P");
    vm(&mut m);
    keys(&mut m, "l l");
    let r = vm(&mut m);
    assert!(r.boxes[2].selected);
    keys(&mut m, "enter");
    assert_eq!(m.overlays(), ["roadmap.chart", "roadmap.stage"]);
    let r = vm(&mut m);
    let p = r.popup.expect("the pop-up");
    assert_eq!(p.id, r.boxes[2].id);
    // q closes the pop-up only
    keys(&mut m, "q");
    assert_eq!(m.overlays(), ["roadmap.chart"]);
    keys(&mut m, "G");
    assert!(vm(&mut m).boxes.last().unwrap().selected);
    keys(&mut m, "g g");
    assert!(vm(&mut m).boxes[0].selected);
}

#[test]
fn letters_open_a_stage_and_chips_jump_to_one() {
    let mut m = model(FakeRoadmap::sample());
    keys(&mut m, "P");
    vm(&mut m);
    keys(&mut m, "f");
    let r = vm(&mut m);
    let labels: Vec<&str> = r.boxes.iter().map(|b| b.label.as_str()).collect();
    assert!(labels.iter().all(|l| !l.is_empty()), "{labels:?}");
    // typing a box's label opens its pop-up
    let want = r.boxes[3].id.clone();
    for c in r.boxes[3].label.chars() {
        m.update(Event::Key(KeyPress::ch(c)));
    }
    let p = vm(&mut m).popup.expect("pop-up opened by letter");
    assert_eq!(p.id, want);
    // a stage with dependencies has chips; a letter on one jumps there
    let with_needs = (0..12).find(|i| {
        let mut m = model(FakeRoadmap::sample());
        keys(&mut m, "P");
        vm(&mut m);
        keys(&mut m, &"l ".repeat(*i));
        keys(&mut m, "enter");
        vm(&mut m).popup.is_some_and(|p| !p.needs.is_empty())
    });
    let i = with_needs.expect("some stage depends on another");
    let mut m = model(FakeRoadmap::sample());
    keys(&mut m, "P");
    vm(&mut m);
    keys(&mut m, &"l ".repeat(i));
    keys(&mut m, "enter");
    keys(&mut m, "f");
    let p = vm(&mut m).popup.unwrap();
    let chip = p.needs[0].clone();
    assert!(!chip.label.is_empty());
    for c in chip.label.chars() {
        m.update(Event::Key(KeyPress::ch(c)));
    }
    assert_eq!(vm(&mut m).popup.unwrap().id, chip.id);
}

#[test]
fn a_failed_read_says_so_and_r_tries_again() {
    let mut b = FakeRoadmap::sample();
    b.fail = Some("the link is down".to_string());
    let mut m = model(b);
    keys(&mut m, "P");
    let r = vm(&mut m);
    assert!(r.boxes.is_empty());
    assert!(r.message.as_deref().unwrap_or("").contains("link is down"));
    keys(&mut m, "r");
    assert_eq!(vm(&mut m).boxes.len(), 12);
}
