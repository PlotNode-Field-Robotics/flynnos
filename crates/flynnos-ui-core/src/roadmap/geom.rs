//! Where the chart's boxes sit, in cells. The lens uses it to move the
//! selection by geometry and to scroll; the shell uses the same numbers to
//! draw, so the two always agree.

/// A stage box is this many cells wide and tall.
pub const BOX_W: u16 = 26;
pub const BOX_H: u16 = 5;
/// The gap between boxes: across (room for an arrow) and down (room for the
/// lines between rows).
pub const GAP_X: u16 = 5;
pub const GAP_Y: u16 = 3;
/// Rows above the chart: the project name, the subtitle, a blank row.
pub const HEAD_ROWS: u16 = 3;
/// Rows below the chart: the two legend lines and the keys line.
pub const FOOT_ROWS: u16 = 3;

/// Boxes in one row of the grid for a text area `width` cells wide.
pub fn per_row(width: u16) -> usize {
    usize::from(((width + GAP_X) / (BOX_W + GAP_X)).max(1))
}

/// Grid rows that fit in a text area `height` cells tall.
pub fn visible_rows(height: u16) -> usize {
    let chart = height.saturating_sub(HEAD_ROWS + FOOT_ROWS);
    usize::from(((chart + GAP_Y) / (BOX_H + GAP_Y)).max(1))
}

/// `(grid row, grid column)` of stage `i` with `per_row` boxes to a row.
pub fn cell(i: usize, per_row: usize) -> (usize, usize) {
    (i / per_row.max(1), i % per_row.max(1))
}

/// The top-left cell of the box at grid `(row, col)`, relative to the chart's
/// top-left, with `first_row` as the top of the screen.
pub fn origin(row: usize, col: usize, first_row: usize) -> (u16, u16) {
    let x = (col as u16).saturating_mul(BOX_W + GAP_X);
    let y = (row.saturating_sub(first_row) as u16).saturating_mul(BOX_H + GAP_Y);
    (x, y)
}

/// The first grid row to show so that the selected stage's row is on screen.
pub fn first_row_for(selected: usize, per_row: usize, visible: usize, current: usize) -> usize {
    let row = selected / per_row.max(1);
    if row < current {
        row
    } else if row >= current + visible {
        row + 1 - visible
    } else {
        current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_has_at_least_one_box_a_row() {
        assert_eq!(per_row(0), 1);
        assert_eq!(per_row(26), 1);
        assert_eq!(per_row(57), 2);
        assert_eq!(per_row(150), 5);
        assert!(visible_rows(0) >= 1);
        assert_eq!(visible_rows(40), 4);
    }

    #[test]
    fn the_view_scrolls_to_keep_the_selection_in_sight() {
        assert_eq!(first_row_for(0, 4, 2, 0), 0);
        assert_eq!(first_row_for(9, 4, 2, 0), 1);
        assert_eq!(first_row_for(0, 4, 2, 1), 0);
        assert_eq!(first_row_for(5, 4, 2, 1), 1);
    }
}
