use ratatui::layout::{Constraint, Layout, Rect};

/// Narrowest and widest the left column gets, in columns.
const LEFT_COLUMN_MIN: u16 = 30;
const LEFT_COLUMN_MAX: u16 = 60;

/// Share of the terminal width the left column takes before clamping.
const LEFT_COLUMN_PERCENT: u16 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Areas {
    pub commits: Rect,
    pub files: Rect,
    pub diff: Rect,
    pub status: Rect,
}

impl Areas {
    pub fn compute(size: Rect) -> Self {
        let [body, status] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(size);
        let left_width = (size.width * LEFT_COLUMN_PERCENT / 100)
            .clamp(LEFT_COLUMN_MIN, LEFT_COLUMN_MAX)
            .min(size.width);
        let [left, diff] =
            Layout::horizontal([Constraint::Length(left_width), Constraint::Min(0)]).areas(body);
        let [commits, files] = Layout::vertical([Constraint::Ratio(1, 2); 2]).areas(left);
        Self {
            commits,
            files,
            diff,
            status,
        }
    }
}

/// The area inside a bordered block.
pub fn inner(area: Rect) -> Rect {
    Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_left_column_is_clamped_to_its_bounds() {
        // arrange
        let narrow = Rect::new(0, 0, 80, 30);
        let wide = Rect::new(0, 0, 300, 30);
        let expected_narrow = 30;
        let expected_wide = 60;

        // act
        let narrow_areas = Areas::compute(narrow);
        let wide_areas = Areas::compute(wide);

        // assert
        assert_eq!(narrow_areas.commits.width, expected_narrow);
        assert_eq!(wide_areas.commits.width, expected_wide);
    }

    #[test]
    fn the_status_bar_is_the_last_row_and_the_panes_share_the_rest() {
        // arrange
        let size = Rect::new(0, 0, 100, 30);

        // act
        let areas = Areas::compute(size);

        // assert
        assert_eq!(areas.status, Rect::new(0, 29, 100, 1));
        assert_eq!(areas.commits.height + areas.files.height, 29);
        assert_eq!(areas.diff.height, 29);
        assert_eq!(areas.diff.x, areas.commits.width);
    }
}
