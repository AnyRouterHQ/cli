//! GrokNight palette as ratatui Styles. Colors come from `term::Palette`
//! at the depth of this terminal.

use crate::term::{self, ColorDepth, Hue, Palette};
use ratatui::style::{Color, Modifier, Style};

/// The palette of this terminal. `None` under `NO_COLOR` or `TERM=dumb`:
/// styles keep bold and the selection, drop color.
fn palette() -> Option<&'static Palette> {
    static DEPTH: std::sync::OnceLock<ColorDepth> = std::sync::OnceLock::new();
    DEPTH.get_or_init(term::terminal_color_depth).palette()
}

pub(crate) fn color(c: term::Color) -> Color {
    match c {
        term::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
        term::Color::Indexed(n) => Color::Indexed(n),
        term::Color::Ansi(n) => ansi(n),
    }
}

fn ansi(n: u8) -> Color {
    match n {
        0 => Color::Black,
        1 => Color::Red,
        2 => Color::Green,
        3 => Color::Yellow,
        4 => Color::Blue,
        5 => Color::Magenta,
        6 => Color::Cyan,
        7 => Color::Gray,
        8 => Color::DarkGray,
        9 => Color::LightRed,
        10 => Color::LightGreen,
        11 => Color::LightYellow,
        12 => Color::LightBlue,
        13 => Color::LightMagenta,
        14 => Color::LightCyan,
        _ => Color::White,
    }
}

fn fg(hue: Hue) -> Style {
    match palette() {
        Some(p) => Style::default().fg(color(p.hue(hue))),
        None => Style::default(),
    }
}

pub fn brand() -> Style {
    fg(Hue::Brand).add_modifier(Modifier::BOLD)
}

pub fn accent() -> Style {
    fg(Hue::Accent).add_modifier(Modifier::BOLD)
}

pub fn muted() -> Style {
    fg(Hue::Muted)
}

pub fn success() -> Style {
    fg(Hue::Success).add_modifier(Modifier::BOLD)
}

pub fn model() -> Style {
    fg(Hue::Teal)
}

pub fn white() -> Style {
    fg(Hue::White)
}

pub fn selected() -> Style {
    on_selected(fg(Hue::White)).add_modifier(Modifier::BOLD)
}

/// The selected row's background under a cell's own color.
pub fn on_selected(style: Style) -> Style {
    match palette().and_then(|p| p.selected_bg) {
        Some(bg) => style.bg(color(bg)),
        None => style,
    }
}

pub fn warn() -> Style {
    fg(Hue::Accent)
}

pub fn title() -> Style {
    fg(Hue::White).add_modifier(Modifier::BOLD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::{PALETTE_16, PALETTE_256, PALETTE_TRUECOLOR};

    #[test]
    fn a_depth_never_yields_a_ratatui_color_it_cannot_show() {
        for hue in Hue::ALL {
            let c16 = color(PALETTE_16.hue(hue));
            assert!(
                !matches!(c16, Color::Rgb(..) | Color::Indexed(_)),
                "{hue:?}: {c16:?}"
            );
            let c256 = color(PALETTE_256.hue(hue));
            assert!(matches!(c256, Color::Indexed(_)), "{hue:?}: {c256:?}");
            let rgb = color(PALETTE_TRUECOLOR.hue(hue));
            assert!(matches!(rgb, Color::Rgb(..)), "{hue:?}: {rgb:?}");
        }
    }

    #[test]
    fn every_named_color_maps_to_its_own_ratatui_color() {
        let all: Vec<Color> = (0..16).map(ansi).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| a != b), "{a:?} repeats");
        }
    }
}
