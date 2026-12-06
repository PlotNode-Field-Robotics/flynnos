//! Fonts, the glyph atlas and procedural box-drawing.
//!
//! Glyphs are rasterised with swash into one R8 atlas. Box-drawing and block
//! characters are drawn as rectangles instead, so lines meet across cells
//! with no gaps whatever the line height (a font's `│` stops short of the
//! cell edges).

use std::collections::HashMap;

use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;
use swash::{CacheKey, FontRef};

/// IBM Plex Mono (SIL OFL 1.1, see assets/fonts/OFL.txt).
const PLEX_REGULAR: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf");
const PLEX_BOLD: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Bold.ttf");

/// System fonts tried, in order, for glyphs Plex lacks (⌘, ●, ▲ ...).
const FALLBACKS: &[&str] = &[
    "/System/Library/Fonts/Menlo.ttc",
    "/System/Library/Fonts/Apple Symbols.ttf",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
];

pub const ATLAS_SIZE: u32 = 2048;

struct Font {
    data: Vec<u8>,
    offset: u32,
    key: CacheKey,
}

impl Font {
    fn load(data: Vec<u8>) -> Option<Font> {
        let f = FontRef::from_index(&data, 0)?;
        let (offset, key) = (f.offset, f.key);
        Some(Font { data, offset, key })
    }

    fn as_ref(&self) -> FontRef<'_> {
        FontRef {
            data: &self.data,
            offset: self.offset,
            key: self.key,
        }
    }
}

/// Where a glyph sits in the atlas and how to place it in a cell.
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    /// Atlas pixel rect.
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// Offset from the cell's left edge and baseline (y down).
    pub left: i32,
    pub top: i32,
}

/// A pending atlas upload.
pub struct Upload {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

/// Cell size in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub w: f32,
    pub h: f32,
    /// Baseline, from the cell top.
    pub baseline: f32,
    /// Height of capitals above the baseline.
    pub cap: f32,
}

pub struct Glyphs {
    regular: Font,
    bold: Font,
    fallbacks: Vec<Font>,
    ctx: ScaleContext,
    px: f32,
    pub cell: CellMetrics,
    slots: HashMap<(char, bool), Option<Slot>>,
    // Shelf packer.
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    pub uploads: Vec<Upload>,
    /// Set when the atlas filled up and was cleared; the frame redraws.
    pub reset: bool,
}

impl Glyphs {
    pub fn new(px: f32) -> Glyphs {
        let (Some(regular), Some(bold)) = (
            Font::load(PLEX_REGULAR.to_vec()),
            Font::load(PLEX_BOLD.to_vec()),
        ) else {
            unreachable!("the embedded fonts parse");
        };
        let fallbacks = FALLBACKS
            .iter()
            .filter_map(|p| std::fs::read(p).ok())
            .filter_map(Font::load)
            .collect();
        let mut g = Glyphs {
            regular,
            bold,
            fallbacks,
            ctx: ScaleContext::new(),
            px: 0.0,
            cell: CellMetrics {
                w: 1.0,
                h: 1.0,
                baseline: 1.0,
                cap: 1.0,
            },
            slots: HashMap::new(),
            shelf_x: 0,
            shelf_y: 0,
            shelf_h: 0,
            uploads: Vec::new(),
            reset: false,
        };
        g.set_px(px);
        g
    }

    pub fn fallback_count(&self) -> usize {
        self.fallbacks.len()
    }

    /// Sets the font size in physical pixels; clears the atlas on change.
    pub fn set_px(&mut self, px: f32) {
        let px = px.max(4.0);
        if (px - self.px).abs() < f32::EPSILON {
            return;
        }
        self.px = px;
        let font = self.regular.as_ref();
        let m = font.metrics(&[]).scale(px);
        let gid = font.charmap().map('M');
        let adv = font.glyph_metrics(&[]).scale(px).advance_width(gid);
        // A little extra line height reads better and matches the mockups.
        let h = ((m.ascent + m.descent + m.leading) * 1.18).ceil();
        let pad = ((h - (m.ascent + m.descent)) / 2.0).floor();
        let cap = if m.cap_height > 0.0 {
            m.cap_height
        } else {
            m.ascent * 0.7
        };
        self.cell = CellMetrics {
            w: adv.round().max(1.0),
            h: h.max(1.0),
            baseline: (pad + m.ascent).round(),
            cap: cap.round().max(1.0),
        };
        self.clear();
    }

    fn clear(&mut self) {
        self.slots.clear();
        self.shelf_x = 0;
        self.shelf_y = 0;
        self.shelf_h = 0;
        self.uploads.clear();
        self.reset = true;
    }

    /// The atlas slot for a character, rasterising it on first use.
    pub fn slot(&mut self, ch: char, bold: bool) -> Option<Slot> {
        if let Some(s) = self.slots.get(&(ch, bold)) {
            return *s;
        }
        let was_reset = self.reset;
        self.reset = false;
        let s = self.rasterise(ch, bold);
        let full = self.reset;
        self.reset |= was_reset;
        // A full atlas was just cleared: do not remember this miss, the
        // glyph gets a slot when the frame is built again.
        if !full {
            self.slots.insert((ch, bold), s);
        }
        s
    }

    fn rasterise(&mut self, ch: char, bold: bool) -> Option<Slot> {
        let primary = if bold { &self.bold } else { &self.regular };
        let font = std::iter::once(primary)
            .chain(self.fallbacks.iter())
            .find(|f| f.as_ref().charmap().map(ch) != 0)?;
        let fref = font.as_ref();
        let gid = fref.charmap().map(ch);
        let mut scaler = self.ctx.builder(fref).size(self.px).hint(true).build();
        let img = Render::new(&[Source::Outline])
            .format(Format::Alpha)
            .render(&mut scaler, gid)?;
        let (w, h) = (img.placement.width, img.placement.height);
        if w == 0 || h == 0 {
            return None;
        }
        // Pack, with one pixel of padding.
        if self.shelf_x + w + 1 > ATLAS_SIZE {
            self.shelf_x = 0;
            self.shelf_y += self.shelf_h + 1;
            self.shelf_h = 0;
        }
        if self.shelf_y + h + 1 > ATLAS_SIZE {
            // Full: start over; the caller redraws next frame.
            self.clear();
            return None;
        }
        let (x, y) = (self.shelf_x, self.shelf_y);
        self.shelf_x += w + 1;
        self.shelf_h = self.shelf_h.max(h);
        self.uploads.push(Upload {
            x,
            y,
            w,
            h,
            data: img.data,
        });
        Some(Slot {
            x,
            y,
            w,
            h,
            left: img.placement.left,
            top: img.placement.top,
        })
    }
}

/// The viewfinder corners ⌜ ⌝ ⌞ ⌟ (U+231C–231F): two light strokes set
/// against the cap height (top corners) or the baseline (bottom corners),
/// so `⌜FLYNNOS⌟` brackets the capitals exactly.
fn viewfinder(ch: char, cell: &CellMetrics) -> Option<Vec<[f32; 4]>> {
    let (left, top) = match ch {
        '⌜' => (true, true),
        '⌝' => (false, true),
        '⌞' => (true, false),
        '⌟' => (false, false),
        _ => return None,
    };
    let cw = cell.w;
    let t = (cw / 9.0).round().max(1.0);
    let cap_top = (cell.baseline - cell.cap).round().max(0.0);
    let base = cell.baseline.min(cell.h);
    let inset = (cw * 0.3).round();
    let arm_h = (cw - inset).max(t);
    let arm_v = (cell.cap * 0.45).round().max(t);
    // The corner's x (left edge of the vertical stroke).
    let x = if left { inset } else { cw - inset - t };
    let hx = if left { x } else { x + t - arm_h };
    let (hy, vy) = if top {
        (cap_top, cap_top)
    } else {
        (base - t, base - arm_v)
    };
    Some(vec![[hx.max(0.0), hy, arm_h, t], [x, vy, t, arm_v]])
}

/// Is this a box-drawing character the renderer draws as lines?
pub fn is_box(ch: char) -> bool {
    box_arms(ch).is_some()
}

/// Does this box character have a horizontal arm (a border's top or
/// bottom run)?
pub fn is_horizontal_box(ch: char) -> bool {
    box_arms(ch).is_some_and(|[l, r, _, _]| l > 0 || r > 0)
}

/// A viewfinder corner used as a pane corner: the heavy box corner it
/// stands for, so it joins the border it sits on. `toward` is the symbol of
/// the neighbour its horizontal arm points at.
pub fn joined_corner(ch: char, toward: Option<char>) -> Option<char> {
    let corner = match ch {
        '⌜' => '┏',
        '⌝' => '┓',
        '⌞' => '┗',
        '⌟' => '┛',
        _ => return None,
    };
    toward.filter(|c| is_horizontal_box(*c)).map(|_| corner)
}

/// Arms of a box-drawing character: left, right, up, down. 0 none,
/// 1 light, 2 heavy, 3 double.
fn box_arms(ch: char) -> Option<[u8; 4]> {
    Some(match ch {
        '─' => [1, 1, 0, 0],
        '━' => [2, 2, 0, 0],
        '│' => [0, 0, 1, 1],
        '┃' => [0, 0, 2, 2],
        '┌' => [0, 1, 0, 1],
        '┐' => [1, 0, 0, 1],
        '└' => [0, 1, 1, 0],
        '┘' => [1, 0, 1, 0],
        '┏' => [0, 2, 0, 2],
        '┓' => [2, 0, 0, 2],
        '┗' => [0, 2, 2, 0],
        '┛' => [2, 0, 2, 0],
        '├' => [0, 1, 1, 1],
        '┤' => [1, 0, 1, 1],
        '┬' => [1, 1, 0, 1],
        '┴' => [1, 1, 1, 0],
        '┼' => [1, 1, 1, 1],
        '═' => [3, 3, 0, 0],
        '║' => [0, 0, 3, 3],
        '╔' => [0, 3, 0, 3],
        '╗' => [3, 0, 0, 3],
        '╚' => [0, 3, 3, 0],
        '╝' => [3, 0, 3, 0],
        _ => return None,
    })
}

/// Rectangles (x, y, w, h in pixels, relative to the cell) that draw `ch`,
/// or `None` when the font should draw it.
pub fn procedural(ch: char, cell: &CellMetrics) -> Option<Vec<[f32; 4]>> {
    let (cw, chh) = (cell.w, cell.h);
    let full = |x0: f32, y0: f32, x1: f32, y1: f32| [x0, y0, x1 - x0, y1 - y0];
    if let Some(r) = viewfinder(ch, cell) {
        return Some(r);
    }
    match ch {
        '█' => return Some(vec![full(0.0, 0.0, cw, chh)]),
        '▀' => return Some(vec![full(0.0, 0.0, cw, (chh / 2.0).round())]),
        '▄' => return Some(vec![full(0.0, (chh / 2.0).round(), cw, chh)]),
        '▌' => return Some(vec![full(0.0, 0.0, (cw / 2.0).round(), chh)]),
        '▐' => return Some(vec![full((cw / 2.0).round(), 0.0, cw, chh)]),
        '▏' => return Some(vec![full(0.0, 0.0, (cw / 8.0).max(1.0).round(), chh)]),
        _ => {}
    }
    let arms = box_arms(ch)?;
    let light = (cw / 9.0).round().max(1.0);
    let heavy = (light * 2.0).max(2.0);
    let cx = (cw / 2.0).floor();
    let cy = (chh / 2.0).floor();
    let mut out = Vec::new();
    let [l, r, u, d] = arms;
    if arms.contains(&3) {
        // Double lines: two light strokes `off` either side of the centre.
        let t = light;
        let off = (t * 1.5).round().max(2.0);
        let has_h = l == 3 || r == 3;
        let has_v = u == 3 || d == 3;
        if has_h && !has_v {
            for y in [cy - off, cy + off] {
                out.push(full(0.0, y - t / 2.0, cw, y + t / 2.0));
            }
        } else if has_v && !has_h {
            for x in [cx - off, cx + off] {
                out.push(full(x - t / 2.0, 0.0, x + t / 2.0, chh));
            }
        } else {
            // A corner: arms go towards (sx, sy).
            let sx = if r == 3 { 1.0 } else { -1.0 };
            let sy = if d == 3 { 1.0 } else { -1.0 };
            let edge_x = if sx > 0.0 { cw } else { 0.0 };
            let edge_y = if sy > 0.0 { chh } else { 0.0 };
            for k in [-1.0f32, 1.0] {
                // k = -1: the outer stroke, k = 1: the inner one.
                let hy = cy + k * sy * off;
                let vx = cx + k * sx * off;
                let hx0 = vx - sx * t / 2.0;
                out.push(full(
                    hx0.min(edge_x),
                    hy - t / 2.0,
                    hx0.max(edge_x),
                    hy + t / 2.0,
                ));
                let vy0 = hy - sy * t / 2.0;
                out.push(full(
                    vx - t / 2.0,
                    vy0.min(edge_y),
                    vx + t / 2.0,
                    vy0.max(edge_y),
                ));
            }
        }
        return Some(out);
    }
    let w = |a: u8| if a == 2 { heavy } else { light };
    let thick_h = w(l.max(r));
    let thick_v = w(u.max(d));
    if l > 0 {
        out.push(full(
            0.0,
            cy - w(l) / 2.0,
            cx + thick_v / 2.0,
            cy + w(l) / 2.0,
        ));
    }
    if r > 0 {
        out.push(full(
            cx - thick_v / 2.0,
            cy - w(r) / 2.0,
            cw,
            cy + w(r) / 2.0,
        ));
    }
    if u > 0 {
        out.push(full(
            cx - w(u) / 2.0,
            0.0,
            cx + w(u) / 2.0,
            cy + thick_h / 2.0,
        ));
    }
    if d > 0 {
        out.push(full(
            cx - w(d) / 2.0,
            cy - thick_h / 2.0,
            cx + w(d) / 2.0,
            chh,
        ));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_fonts_rasterise_and_cells_are_sane() {
        let mut g = Glyphs::new(28.0);
        assert!(g.cell.w > 10.0 && g.cell.h > g.cell.w);
        assert!(g.cell.baseline < g.cell.h);
        assert!(g.slot('F', false).is_some());
        assert!(g.slot('F', true).is_some());
        assert!(g.slot(' ', false).is_none(), "space has no ink");
        assert!(!g.uploads.is_empty());
    }

    #[test]
    fn box_lines_reach_the_cell_edges() {
        let (cw, ch) = (17.0, 36.0);
        let cell = CellMetrics {
            w: cw,
            h: ch,
            baseline: 27.0,
            cap: 19.0,
        };
        for c in ['─', '━', '═'] {
            let rects = procedural(c, &cell).unwrap();
            let x0 = rects.iter().map(|r| r[0]).fold(f32::MAX, f32::min);
            let x1 = rects.iter().map(|r| r[0] + r[2]).fold(0.0, f32::max);
            assert_eq!((x0, x1), (0.0, cw), "{c}");
        }
        for c in ['│', '┃', '║'] {
            let rects = procedural(c, &cell).unwrap();
            let y0 = rects.iter().map(|r| r[1]).fold(f32::MAX, f32::min);
            let y1 = rects.iter().map(|r| r[1] + r[3]).fold(0.0, f32::max);
            assert_eq!((y0, y1), (0.0, ch), "{c}");
        }
        for c in "┌┐└┘┏┓┗┛╔╗╚╝█▀▄▌▐⌜⌝⌞⌟".chars() {
            let rects = procedural(c, &cell).unwrap();
            assert!(
                rects.iter().all(|r| r[2] > 0.0 && r[3] > 0.0),
                "{c}: {rects:?}"
            );
            assert!(
                rects
                    .iter()
                    .all(|r| r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= cw && r[1] + r[3] <= ch),
                "{c} stays in its cell"
            );
        }
        assert!(procedural('a', &cell).is_none());
    }

    #[test]
    fn viewfinder_corners_sit_on_cap_height_and_baseline() {
        let g = Glyphs::new(28.0);
        let cell = g.cell;
        let top = (cell.baseline - cell.cap).round();
        for (c, left, upper) in [
            ('⌜', true, true),
            ('⌝', false, true),
            ('⌞', true, false),
            ('⌟', false, false),
        ] {
            let rects = procedural(c, &cell).unwrap();
            assert_eq!(rects.len(), 2, "{c}: two strokes");
            let y0 = rects.iter().map(|r| r[1]).fold(f32::MAX, f32::min);
            let y1 = rects.iter().map(|r| r[1] + r[3]).fold(0.0, f32::max);
            let x0 = rects.iter().map(|r| r[0]).fold(f32::MAX, f32::min);
            let x1 = rects.iter().map(|r| r[0] + r[2]).fold(0.0, f32::max);
            if upper {
                assert_eq!(y0, top, "{c} starts at cap height");
                assert!(y1 < cell.baseline, "{c} stays above the baseline");
            } else {
                assert_eq!(y1, cell.baseline, "{c} ends on the baseline");
                assert!(y0 > top, "{c} stays below cap height");
            }
            // The open side reaches the cell edge towards the text.
            if left {
                assert_eq!(x1, cell.w, "{c}");
                assert!(x0 > 0.0);
            } else {
                assert_eq!(x0, 0.0, "{c}");
                assert!(x1 < cell.w);
            }
        }
        // The real font's capitals line up with the corner: F's top is the
        // cap height.
        let mut g = Glyphs::new(28.0);
        let f = g.slot('F', true).unwrap();
        let f_top = cell.baseline - f.top as f32;
        assert!(
            (f_top - top).abs() <= 1.0,
            "F top {f_top} vs cap line {top}"
        );
    }
}
