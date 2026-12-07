//! Theme roles and themes as data. Shells read roles, never raw colours.

/// A 24-bit colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Parses `#RRGGBB`.
    pub fn hex(s: &str) -> Option<Rgb> {
        let h = s.strip_prefix('#')?;
        if h.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        Some(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }

    /// Linear-ish 0..1 components, for GPU shells.
    pub fn to_f32(self) -> [f32; 3] {
        [
            f32::from(self.0) / 255.0,
            f32::from(self.1) / 255.0,
            f32::from(self.2) / 255.0,
        ]
    }
}

/// The fixed set of colour roles. Every theme gives a colour for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    /// Window background.
    Bg,
    /// Load-screen background (deeper than `Bg`).
    BootBg,
    /// Panel fill.
    Pane,
    /// Hairlines: panel borders, separators.
    Line,
    /// Stronger lines: dotted leaders, inactive tabs.
    LineStrong,
    /// The focused panel's border.
    LineFocus,
    /// Body text.
    Text,
    /// Secondary body text.
    TextSoft,
    /// Labels and quiet values.
    TextDim,
    /// The quietest text: footnotes, placeholders.
    TextMuted,
    /// The main accent (cyan in Field Kit); also "ok" and "done".
    Accent,
    /// A brighter accent for hover and glow cores.
    AccentBright,
    /// Waiting, running, warnings (amber in Field Kit).
    Warn,
    /// Errors, failures, late.
    Danger,
    /// The faint background grid.
    Grid,
    /// Roadmap: a stage in design (blue).
    Design,
    /// Roadmap: a stage ready to build (teal).
    Ready,
    /// Roadmap: a finished stage (green).
    Done,
    /// Roadmap: a deferred stage (violet).
    Deferred,
    /// The accent at half strength: the low half of a pulse.
    AccentDim,
}

impl Role {
    pub const ALL: [Role; 20] = [
        Role::Bg,
        Role::BootBg,
        Role::Pane,
        Role::Line,
        Role::LineStrong,
        Role::LineFocus,
        Role::Text,
        Role::TextSoft,
        Role::TextDim,
        Role::TextMuted,
        Role::Accent,
        Role::AccentBright,
        Role::Warn,
        Role::Danger,
        Role::Grid,
        Role::Design,
        Role::Ready,
        Role::Done,
        Role::Deferred,
        Role::AccentDim,
    ];

    fn index(self) -> usize {
        self as usize
    }
}

/// A theme module's palette: one colour and one 16-colour fallback per role
/// (the fallback is for reduced shells such as a plain terminal over SSH).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub id: &'static str,
    pub name: &'static str,
    colors: [Rgb; Role::ALL.len()],
    ansi16: [u8; Role::ALL.len()],
}

impl Theme {
    /// Builds a theme from `(role, #hex, ansi16)` rows. Every role must be
    /// given exactly once.
    pub fn from_rows(
        id: &'static str,
        name: &'static str,
        rows: &[(Role, &str, u8)],
    ) -> Result<Theme, String> {
        let mut colors = [None; Role::ALL.len()];
        let mut ansi16 = [0u8; Role::ALL.len()];
        for (role, hex, a) in rows {
            let c = Rgb::hex(hex).ok_or_else(|| format!("{role:?}: bad colour {hex}"))?;
            if colors[role.index()].replace(c).is_some() {
                return Err(format!("{role:?} given twice"));
            }
            if *a > 15 {
                return Err(format!("{role:?}: ansi16 {a} out of range"));
            }
            ansi16[role.index()] = *a;
        }
        let mut out = [Rgb(0, 0, 0); Role::ALL.len()];
        for role in Role::ALL {
            out[role.index()] = colors[role.index()].ok_or_else(|| format!("{role:?} missing"))?;
        }
        Ok(Theme {
            id,
            name,
            colors: out,
            ansi16,
        })
    }

    pub fn color(&self, role: Role) -> Rgb {
        self.colors[role.index()]
    }

    pub fn ansi16(&self, role: Role) -> u8 {
        self.ansi16[role.index()]
    }

    /// FIELD KIT, the default (F-016): plotnode.io carried into the terminal.
    pub fn field_kit() -> Theme {
        // Colours from docs/design/ui.md §4 and the approved main-view mockups.
        let rows = [
            (Role::Bg, "#07090C", 0),
            (Role::BootBg, "#020406", 0),
            (Role::Pane, "#0B1015", 0),
            (Role::Line, "#1B232B", 8),
            (Role::LineStrong, "#2A343D", 8),
            (Role::LineFocus, "#39E6F0", 14),
            (Role::Text, "#E8E4D8", 15),
            (Role::TextSoft, "#D1CCBE", 7),
            (Role::TextDim, "#7E8A94", 7),
            (Role::TextMuted, "#5E6A74", 8),
            (Role::Accent, "#39E6F0", 14),
            (Role::AccentBright, "#8FF3F8", 14),
            (Role::Warn, "#FFC247", 11),
            (Role::Danger, "#FF4D4D", 9),
            (Role::Grid, "#13202A", 0),
            (Role::Design, "#5B9BFF", 12),
            (Role::Ready, "#3FD0C9", 6),
            (Role::Done, "#7FE3A0", 10),
            (Role::Deferred, "#9A8CFF", 13),
            (Role::AccentDim, "#23A4AD", 6),
        ];
        match Theme::from_rows("field-kit", "Field Kit", &rows) {
            Ok(t) => t,
            Err(e) => unreachable!("field kit rows are complete: {e}"),
        }
    }
}

/// APCA lightness contrast (Lc, APCA-W3 0.0.98G-4g) of `text` on `bg`.
/// Light text on a dark background gives a negative value; compare the
/// absolute value with the thresholds (body text needs 75 or more).
pub fn apca_lc(text: Rgb, bg: Rgb) -> f64 {
    fn y(c: Rgb) -> f64 {
        let lin = |v: u8| (f64::from(v) / 255.0).powf(2.4);
        let y = 0.2126729 * lin(c.0) + 0.7151522 * lin(c.1) + 0.0721750 * lin(c.2);
        if y < 0.022 {
            y + (0.022 - y).powf(1.414)
        } else {
            y
        }
    }
    let (yt, yb) = (y(text), y(bg));
    if (yb - yt).abs() < 0.0005 {
        return 0.0;
    }
    let out = if yb > yt {
        let s = (yb.powf(0.56) - yt.powf(0.57)) * 1.14;
        if s < 0.1 { 0.0 } else { s - 0.027 }
    } else {
        let s = (yb.powf(0.65) - yt.powf(0.62)) * 1.14;
        if s > -0.1 { 0.0 } else { s + 0.027 }
    };
    out * 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apca_matches_reference_points() {
        // Reference values from the APCA documentation.
        let black = Rgb(0, 0, 0);
        let white = Rgb(255, 255, 255);
        assert!((apca_lc(black, white) - 106.04).abs() < 0.1);
        assert!((apca_lc(white, black) + 107.88).abs() < 0.1);
        let lc = apca_lc(Rgb::hex("#888888").unwrap(), white);
        assert!((lc - 63.06).abs() < 0.1, "{lc}");
    }

    #[test]
    fn field_kit_body_text_reaches_lc_75() {
        // ui.md §4: body text Lc 75 or more. Both body roles, on the window,
        // the panes and the load screen.
        let t = Theme::field_kit();
        for text in [Role::Text, Role::TextSoft] {
            for bg in [Role::Bg, Role::Pane, Role::BootBg] {
                let lc = apca_lc(t.color(text), t.color(bg)).abs();
                assert!(lc >= 75.0, "{text:?} on {bg:?}: Lc {lc:.1}");
            }
        }
    }

    /// The other text roles are not body text. Each has a floor just under
    /// its current Field Kit value (lowest of the three backgrounds, which
    /// is the pane), so a palette edit cannot quietly make it harder to read:
    ///
    /// | role         | colour  | Lc (min) | floor | used for                     |
    /// |--------------|---------|---------:|------:|------------------------------|
    /// | Accent       | #39E6F0 |     78.8 |    75 | titles, keys, ok             |
    /// | AccentBright | #8FF3F8 |     89.4 |    85 | hover, glow cores            |
    /// | Warn         | #FFC247 |     75.4 |    75 | waiting, warnings            |
    /// | Danger       | #FF4D4D |     42.6 |    40 | errors (always with a glyph) |
    /// | TextDim      | #7E8A94 |     38.4 |    35 | labels, quiet values         |
    /// | TextMuted    | #5E6A74 |     23.7 |    20 | placeholders, footnotes      |
    #[test]
    fn field_kit_other_text_roles_keep_their_floors() {
        let t = Theme::field_kit();
        let floors = [
            (Role::Accent, 75.0),
            (Role::AccentBright, 85.0),
            (Role::Warn, 75.0),
            (Role::Danger, 40.0),
            (Role::TextDim, 35.0),
            (Role::TextMuted, 20.0),
            // the roadmap's status colours: borders and short labels
            (Role::Design, 45.0),
            (Role::Ready, 60.0),
            (Role::Done, 70.0),
            (Role::Deferred, 45.0),
            (Role::AccentDim, 45.0),
        ];
        for (role, floor) in floors {
            for bg in [Role::Bg, Role::Pane, Role::BootBg] {
                let lc = apca_lc(t.color(role), t.color(bg)).abs();
                assert!(lc >= floor, "{role:?} on {bg:?}: Lc {lc:.1} < {floor}");
            }
        }
    }

    #[test]
    fn themes_need_every_role_once() {
        assert!(Theme::from_rows("x", "x", &[(Role::Bg, "#000000", 0)]).is_err());
        let mut rows: Vec<(Role, &str, u8)> =
            Role::ALL.iter().map(|r| (*r, "#000000", 0)).collect();
        assert!(Theme::from_rows("x", "x", &rows).is_ok());
        rows.push((Role::Bg, "#000000", 0));
        assert!(Theme::from_rows("x", "x", &rows).is_err());
        assert!(Rgb::hex("#12345").is_none());
    }
}
