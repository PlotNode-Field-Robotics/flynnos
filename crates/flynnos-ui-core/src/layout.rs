//! The panels/layout tree, in grid cells. The core resolves it into
//! rectangles so every shell draws panels, hints and focus at the same place.

/// A panel id. The main view's four panels are constants; lenses fill them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PanelId(pub &'static str);

impl PanelId {
    pub const SYSTEM: PanelId = PanelId("system");
    pub const CLAUDE: PanelId = PanelId("claude");
    pub const TICKETS: PanelId = PanelId("tickets");
    pub const LOGS: PanelId = PanelId("logs");

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

/// A rectangle of cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(self) -> u16 {
        self.x.saturating_add(self.width)
    }

    pub fn bottom(self) -> u16 {
        self.y.saturating_add(self.height)
    }

    pub fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn intersects(self, other: Rect) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    pub fn contains(self, other: Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    /// Shrinks by `n` cells on every side.
    pub fn inset(self, n: u16) -> Rect {
        let w = self.width.saturating_sub(n.saturating_mul(2));
        let h = self.height.saturating_sub(n.saturating_mul(2));
        Rect::new(
            self.x + n.min(self.width),
            self.y + n.min(self.height),
            w,
            h,
        )
    }
}

/// Split direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Children side by side, left to right.
    Row,
    /// Children stacked, top to bottom.
    Column,
}

/// How much of a split one child gets: a share by weight, never below `min`
/// cells while there is room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub weight: u16,
    pub min: u16,
}

impl Size {
    pub const fn weight(weight: u16) -> Self {
        Size { weight, min: 0 }
    }

    pub const fn min(self, min: u16) -> Self {
        Size {
            weight: self.weight,
            min,
        }
    }
}

/// The layout tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    Panel(PanelId),
    Split {
        dir: Dir,
        /// Cells between children (i3-style gaps).
        gap: u16,
        children: Vec<(Size, Layout)>,
    },
}

impl Layout {
    /// The main view (F-018): System · ARCADE on the left, Claude · Live and
    /// Tickets on top, Logs across the bottom.
    pub fn main_view() -> Layout {
        Layout::Split {
            dir: Dir::Row,
            gap: 1,
            children: vec![
                (Size::weight(23).min(28), Layout::Panel(PanelId::SYSTEM)),
                (
                    Size::weight(77),
                    Layout::Split {
                        dir: Dir::Column,
                        gap: 1,
                        children: vec![
                            (
                                Size::weight(60).min(8),
                                Layout::Split {
                                    dir: Dir::Row,
                                    gap: 1,
                                    children: vec![
                                        (Size::weight(66), Layout::Panel(PanelId::CLAUDE)),
                                        (Size::weight(34).min(30), Layout::Panel(PanelId::TICKETS)),
                                    ],
                                },
                            ),
                            (Size::weight(40).min(5), Layout::Panel(PanelId::LOGS)),
                        ],
                    },
                ),
            ],
        }
    }

    /// The main view's narrow form: the four panels stacked, Claude first,
    /// with the same one-cell gaps.
    pub fn stacked() -> Layout {
        Layout::Split {
            dir: Dir::Column,
            gap: 1,
            children: [
                PanelId::CLAUDE,
                PanelId::TICKETS,
                PanelId::SYSTEM,
                PanelId::LOGS,
            ]
            .into_iter()
            .map(|p| (Size::weight(1).min(3), Layout::Panel(p)))
            .collect(),
        }
    }

    /// Every panel in the tree, in tree order.
    pub fn panels(&self) -> Vec<PanelId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<PanelId>) {
        match self {
            Layout::Panel(p) => out.push(*p),
            Layout::Split { children, .. } => {
                for (_, c) in children {
                    c.collect(out);
                }
            }
        }
    }

    /// Resolves the tree into one rectangle per panel inside `area`.
    pub fn resolve(&self, area: Rect) -> Vec<(PanelId, Rect)> {
        let mut out = Vec::new();
        self.resolve_into(area, &mut out);
        out
    }

    fn resolve_into(&self, area: Rect, out: &mut Vec<(PanelId, Rect)>) {
        match self {
            Layout::Panel(p) => out.push((*p, area)),
            Layout::Split { dir, gap, children } => {
                if children.is_empty() {
                    return;
                }
                let along = match dir {
                    Dir::Row => area.width,
                    Dir::Column => area.height,
                };
                let gaps = gap.saturating_mul(children.len() as u16 - 1);
                let sizes: Vec<Size> = children.iter().map(|(s, _)| *s).collect();
                let lens = split_lengths(along.saturating_sub(gaps), &sizes);
                let mut pos = match dir {
                    Dir::Row => area.x,
                    Dir::Column => area.y,
                };
                for ((_, child), len) in children.iter().zip(lens) {
                    let r = match dir {
                        Dir::Row => Rect::new(pos, area.y, len, area.height),
                        Dir::Column => Rect::new(area.x, pos, area.width, len),
                    };
                    child.resolve_into(r, out);
                    pos = pos.saturating_add(len).saturating_add(*gap);
                }
            }
        }
    }
}

/// Splits `total` cells by weight, honouring minimums while they fit. The
/// lengths always add up to `total`.
pub fn split_lengths(total: u16, sizes: &[Size]) -> Vec<u16> {
    let n = sizes.len();
    if n == 0 {
        return Vec::new();
    }
    let min_sum: u32 = sizes.iter().map(|s| u32::from(s.min)).sum();
    let honour_mins = min_sum <= u32::from(total);
    let mut fixed: Vec<Option<u16>> = vec![None; n];
    // Pin children whose share would fall below their minimum, then share
    // what is left among the rest; repeat until stable.
    loop {
        let free: u32 =
            u32::from(total) - fixed.iter().map(|f| u32::from(f.unwrap_or(0))).sum::<u32>();
        let weight: u32 = sizes
            .iter()
            .zip(&fixed)
            .filter(|(_, f)| f.is_none())
            .map(|(s, _)| u32::from(s.weight.max(1)))
            .sum();
        let mut changed = false;
        if honour_mins {
            for (i, s) in sizes.iter().enumerate() {
                if fixed[i].is_none() && weight > 0 {
                    let share = free * u32::from(s.weight.max(1)) / weight;
                    if share < u32::from(s.min) {
                        fixed[i] = Some(s.min);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            let mut out = vec![0u16; n];
            let mut used = 0u32;
            let mut last_free = None;
            for (i, s) in sizes.iter().enumerate() {
                out[i] = match fixed[i] {
                    Some(v) => v,
                    None => {
                        last_free = Some(i);
                        (free * u32::from(s.weight.max(1)))
                            .checked_div(weight)
                            .unwrap_or(0) as u16
                    }
                };
                used += u32::from(out[i]);
            }
            // Rounding remainder goes to the last flexible child.
            let rest = u32::from(total).saturating_sub(used) as u16;
            let target = last_free.unwrap_or(n - 1);
            out[target] = out[target].saturating_add(rest);
            return out;
        }
    }
}

/// A focus move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// The panel to move focus to from `from` in `dir`, chosen by geometry: the
/// nearest panel on that side, preferring the one that overlaps `from` the
/// most across the move.
pub fn neighbour(rects: &[(PanelId, Rect)], from: PanelId, dir: Direction) -> Option<PanelId> {
    let cur = rects.iter().find(|(p, _)| *p == from)?.1;
    let overlap = |a0: u16, a1: u16, b0: u16, b1: u16| -> i32 {
        i32::from(a1.min(b1)) - i32::from(a0.max(b0))
    };
    rects
        .iter()
        .filter(|(p, r)| *p != from && !r.is_empty())
        .filter_map(|(p, r)| {
            let (gap, ov) = match dir {
                Direction::Left if r.right() <= cur.x => (
                    cur.x - r.right(),
                    overlap(cur.y, cur.bottom(), r.y, r.bottom()),
                ),
                Direction::Right if r.x >= cur.right() => (
                    r.x - cur.right(),
                    overlap(cur.y, cur.bottom(), r.y, r.bottom()),
                ),
                Direction::Up if r.bottom() <= cur.y => (
                    cur.y - r.bottom(),
                    overlap(cur.x, cur.right(), r.x, r.right()),
                ),
                Direction::Down if r.y >= cur.bottom() => (
                    r.y - cur.bottom(),
                    overlap(cur.x, cur.right(), r.x, r.right()),
                ),
                _ => return None,
            };
            (ov > 0).then_some((gap, -ov, *p))
        })
        .min_by_key(|(gap, ov, p)| (*gap, *ov, *p))
        .map(|(_, _, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_adds_up_and_honours_minimums() {
        let sizes = [Size::weight(23).min(28), Size::weight(77)];
        for total in [0u16, 10, 28, 60, 100, 199, 400] {
            let l = split_lengths(total, &sizes);
            assert_eq!(
                l.iter().map(|v| u32::from(*v)).sum::<u32>(),
                u32::from(total)
            );
            if total >= 28 {
                assert!(l[0] >= 28, "{total}: {l:?}");
            }
        }
        assert_eq!(
            split_lengths(100, &[Size::weight(1), Size::weight(1)]),
            vec![50, 50]
        );
    }
}
