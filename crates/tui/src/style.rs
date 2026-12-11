use ratatui::style::{Color, Modifier, Style};
use review_core::commits::Progress;

pub const ADDED_BACKGROUND: Color = Color::Rgb(0x1f, 0x3a, 0x24);
pub const REMOVED_BACKGROUND: Color = Color::Rgb(0x3f, 0x1f, 0x22);
pub const VISUAL_BACKGROUND: Color = Color::Rgb(0x2a, 0x3a, 0x5a);
pub const SELECTED_RANGE_BACKGROUND: Color = Color::Rgb(0x32, 0x30, 0x2f);
pub const ACCENT: Color = Color::Rgb(0x83, 0xa5, 0x98);
pub const DIM: Color = Color::Rgb(0x92, 0x83, 0x74);
pub const WARNING: Color = Color::Rgb(0xfa, 0xbd, 0x2f);
pub const ERROR: Color = Color::Rgb(0xfb, 0x49, 0x34);
pub const SUCCESS: Color = Color::Rgb(0xb8, 0xbb, 0x26);

pub fn border(focused: bool) -> Style {
    if focused {
        Style::new().fg(ACCENT)
    } else {
        Style::new().fg(DIM)
    }
}

pub fn dim() -> Style {
    Style::new().fg(DIM)
}

pub fn cursor() -> Style {
    Style::new().add_modifier(Modifier::REVERSED)
}

/// `✓` complete, `◐` partial, `○` none, `·` not counted yet.
pub fn progress_glyph(progress: Option<Progress>) -> char {
    match progress {
        None => '·',
        Some(progress) if progress.is_complete() => '✓',
        Some(Progress { reviewed: 0, .. }) => '○',
        Some(_) => '◐',
    }
}

pub fn progress_style(progress: Option<Progress>) -> Style {
    match progress {
        Some(progress) if progress.is_complete() => Style::new().fg(SUCCESS),
        Some(Progress { reviewed: 0, .. }) | None => dim(),
        Some(_) => Style::new().fg(WARNING),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs_distinguish_the_four_progress_states() {
        // arrange
        let none = Progress {
            reviewed: 0,
            total: 3,
        };
        let partial = Progress {
            reviewed: 1,
            total: 3,
        };
        let complete = Progress {
            reviewed: 3,
            total: 3,
        };
        let empty = Progress {
            reviewed: 0,
            total: 0,
        };
        let expected = ['·', '○', '◐', '✓', '✓'];

        // act
        let glyphs = [
            progress_glyph(None),
            progress_glyph(Some(none)),
            progress_glyph(Some(partial)),
            progress_glyph(Some(complete)),
            progress_glyph(Some(empty)),
        ];

        // assert
        assert_eq!(glyphs, expected);
    }
}
