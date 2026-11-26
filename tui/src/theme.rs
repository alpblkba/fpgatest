use ratatui::style::{Color, Style};

pub const BG: Color = Color::Rgb(16, 46, 45);
pub const PANEL: Color = Color::Rgb(22, 56, 54);
pub const SELECT: Color = Color::Rgb(35, 70, 67);
pub const BORDER: Color = Color::Rgb(66, 98, 94);
pub const FG: Color = Color::Rgb(217, 234, 227);
pub const MUTED: Color = Color::Rgb(127, 167, 160);
pub const ACCENT: Color = Color::Rgb(136, 201, 187);
pub const GOOD: Color = Color::Rgb(163, 214, 162);
pub const WARN: Color = Color::Rgb(231, 197, 138);
pub const BAD: Color = Color::Rgb(235, 147, 136);

pub fn base() -> Style {
    Style::default().fg(FG).bg(BG)
}
