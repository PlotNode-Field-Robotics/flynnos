//! The Codex backend against the REAL `flynnos-mcp` binary, the way PORTAL
//! runs it: `--human flynn --session mac-app --read-only false`. (Locally run
//! `cargo build -p flynnos-mcp` first.)

use flynnos_ui_core::codex::{CodexBackend, Draft};
use portal_live::codex_backend::McpCodex;
use portal_live::config::CommandSpec;

fn spec(name: &str) -> (CommandSpec, std::path::PathBuf) {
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
    let dir = std::env::temp_dir().join(format!("portal-codex-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let s = CommandSpec {
        program: bin.to_string_lossy().into_owned(),
        args: [
            "--data",
            &dir.join("disc.seg").to_string_lossy(),
            "--human",
            "flynn",
            "--session",
            "mac-app",
            "--read-only",
            "false",
        ]
        .map(String::from)
        .to_vec(),
    };
    (s, dir)
}

/// What the editor sends for a new article with only the basics typed:
/// every other field empty.
fn basic() -> Draft {
    Draft {
        title: "Pump notes".into(),
        kind: "note".into(),
        area: "water.pump".into(),
        why: "so the next repair is quicker".into(),
        ..Draft::default()
    }
}

#[test]
fn a_human_session_saves_edits_stars_and_rolls_back() {
    let (s, dir) = spec("human");
    let mut c = McpCodex::new(Some(s));
    let (id, v) = c.save(&basic()).expect("a new article saves");
    assert_eq!(id, "CDX-1");
    assert_eq!(c.article(&id).unwrap().why, "so the next repair is quicker");
    // the editor always sends every field, empty ones too
    let mut full = basic();
    full.title = "Pump notes v2".into();
    full.tags = vec!["solar".into()];
    full.body = "# Pump\n\nPrime it first.".into();
    full.links = vec![];
    let (_, v2) = c
        .save(&Draft {
            id: Some(id.clone()),
            version: Some(v),
            ..full
        })
        .expect("an edit saves");
    assert!(v2 > v);
    let a = c.article(&id).unwrap();
    assert_eq!(a.title, "Pump notes v2");
    assert!(a.version >= v2);
    c.set_flag(&id, "favorite", true, a.version).expect("star");
    assert!(c.article(&id).unwrap().favorite);
    // the history shows every version and a rollback is one more
    let h = c.history(&id).unwrap();
    assert!(h.len() >= 3, "{h:?}");
    let now = c.article(&id).unwrap().version;
    c.rollback(&id, 1, now).expect("rollback");
    assert_eq!(c.article(&id).unwrap().title, "Pump notes");
    // PORTAL is not the owner: pinning is refused with the rule's words
    let cur = c.article(&id).unwrap().version;
    let e = c.set_flag(&id, "pinned", true, cur).unwrap_err();
    assert!(
        e.to_string().contains("CDX-002") || e.code == "not_permitted",
        "{e}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_body_keeps_its_lines_through_a_read_and_a_title_only_save() {
    let (s, dir) = spec("lines");
    let mut c = McpCodex::new(Some(s));
    let body = "# Pump\n\nPrime it.\n\n- a\n- b\n";
    let notes = "seen twice\n\n\tbleed the line\n";
    let new = Draft {
        body: body.into(),
        notes: notes.into(),
        ..basic()
    };
    let (id, _) = c.save(&new).expect("a new article saves");
    let a = c.article(&id).unwrap();
    assert_eq!(a.body, body);
    assert_eq!(a.notes, notes);
    // what the editor sends when only the title was typed in: the texts as
    // read, less their trailing newline
    let edit = Draft {
        id: Some(id.clone()),
        version: Some(a.version),
        title: "Pump notes v2".into(),
        body: a.body.trim_end().into(),
        notes: a.notes.trim_end().into(),
        ..basic()
    };
    c.save(&edit).expect("a title edit saves");
    let b = c.article(&id).unwrap();
    assert_eq!(b.title, "Pump notes v2");
    assert_eq!(b.body, body);
    assert_eq!(b.notes, notes);
    // a text that was edited is still sent
    let edit = Draft {
        id: Some(id.clone()),
        version: Some(b.version),
        body: "# Pump\n\nReplaced.".into(),
        notes: b.notes.trim_end().into(),
        ..basic()
    };
    c.save(&edit).expect("a body edit saves");
    let z = c.article(&id).unwrap();
    assert_eq!(z.body, "# Pump\n\nReplaced.");
    assert_eq!(z.notes, notes);
    let _ = std::fs::remove_dir_all(dir);
}
