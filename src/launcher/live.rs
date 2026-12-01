//! The fullscreen driver: paints the launcher's lines with ratatui on the
//! alternate screen. No mouse capture, so the config path and the login URL
//! stay selectable.

use std::collections::BTreeMap;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::view::{view, Frame};
use super::{feed, Host, Key, Launcher, Msg};
use crate::term::{Caps, ColorDepth, Driver, Hue, Layout, Tone};
use crate::tui::live::LiveTerminal;
use crate::tui::theme::color;

/// What the screen can show at this size. Once fullscreen, a window shrunk
/// below the line driver's size keeps the compact layout.
pub fn caps_at(env: &BTreeMap<String, String>, cols: usize, rows: usize) -> Caps {
    let mut caps = Caps::detect(env, true, cols, rows);
    caps.driver = Driver::Fullscreen;
    if caps.layout == Layout::Line {
        caps.layout = Layout::Compact;
    }
    caps
}

pub fn run(
    m: &mut Launcher,
    host: &mut dyn Host,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let mut live: Option<LiveTerminal> = None;
    loop {
        if live.is_none() {
            live = Some(LiveTerminal::start_plain()?);
        }
        let Some(term) = live.as_mut() else {
            continue;
        };
        let size = term.terminal.size().map_err(|e| e.to_string())?;
        let (cols, rows) = (usize::from(size.width), usize::from(size.height));
        let caps = caps_at(env, cols, rows);
        let frame = view(m, &caps, cols, rows);
        term.terminal
            .draw(|f| draw(f, &frame, caps.color))
            .map_err(|e| e.to_string())?;
        let msgs = if event::poll(Duration::from_millis(50)).map_err(|e| e.to_string())? {
            match event::read().map_err(|e| e.to_string())? {
                Event::Key(ev) => translate(ev).map(Msg::Key).into_iter().collect(),
                _ => Vec::new(),
            }
        } else {
            host.poll()
        };
        for msg in msgs {
            if let Some(code) = feed(m, host, msg, &mut || live = None)? {
                return Ok(code);
            }
        }
    }
}

fn translate(ev: crossterm::event::KeyEvent) -> Option<Key> {
    if ev.kind != KeyEventKind::Press {
        return None;
    }
    let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
    Some(match ev.code {
        KeyCode::Char(c) if ctrl => Key::Ctrl(c),
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Enter => Key::Enter,
        KeyCode::Esc => Key::Esc,
        KeyCode::Backspace => Key::Backspace,
        _ => return None,
    })
}

fn hue(tone: Tone) -> Hue {
    match tone {
        Tone::Normal => Hue::White,
        Tone::Good => Hue::Success,
        Tone::Model => Hue::Teal,
        Tone::Warn => Hue::Accent,
        Tone::Muted => Hue::Muted,
        Tone::Brand => Hue::Brand,
    }
}

/// With no color every cell keeps the terminal's own colors; the cursor row
/// is bold in every mode.
fn style(tone: Tone, depth: ColorDepth, selected: bool) -> Style {
    let mut s = match depth.palette() {
        Some(p) => {
            let s = Style::default().fg(color(p.hue(hue(tone))));
            match p.selected_bg.filter(|_| selected) {
                Some(bg) => s.bg(color(bg)),
                None => s,
            }
        }
        None => Style::default().fg(Color::Reset).bg(Color::Reset),
    };
    if selected {
        s = s.add_modifier(Modifier::BOLD);
    }
    s
}

pub fn draw(f: &mut ratatui::Frame, frame: &Frame, depth: ColorDepth) {
    let lines: Vec<Line> = frame
        .lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let selected = frame.selected == Some(i);
            Line::from(
                line.iter()
                    .map(|(text, tone)| Span::styled(text.clone(), style(*tone, depth, selected)))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    f.render_widget(Paragraph::new(lines), f.area());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::frames::fixture;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render(cols: u16, rows: u16, depth: ColorDepth) -> (ratatui::buffer::Buffer, Frame) {
        let m = fixture(true);
        let caps = caps_at(&BTreeMap::new(), cols.into(), rows.into());
        let frame = view(&m, &caps, cols.into(), rows.into());
        let mut term = Terminal::new(TestBackend::new(cols, rows)).unwrap();
        term.draw(|f| draw(f, &frame, depth)).unwrap();
        (term.backend().buffer().clone(), frame)
    }

    #[test]
    fn the_screen_shows_the_view_text_and_no_color_a_depth_cannot_show() {
        for (cols, rows) in [(40, 16), (80, 24), (120, 40)] {
            for depth in [
                ColorDepth::None,
                ColorDepth::C16,
                ColorDepth::C256,
                ColorDepth::True,
            ] {
                let (buf, frame) = render(cols, rows, depth);
                for (y, line) in frame.lines.iter().enumerate() {
                    let want: String = line.iter().map(|(t, _)| t.as_str()).collect();
                    let got: String = (0..cols)
                        .map(|x| buf[(x, y as u16)].symbol().to_string())
                        .collect();
                    assert_eq!(got.trim_end(), want.trim_end(), "{cols}x{rows} row {y}");
                }
                let cursor = frame.selected.expect("home has a cursor row") as u16;
                assert!(
                    buf[(2, cursor)].modifier.contains(Modifier::BOLD),
                    "{depth:?}: the cursor row must be bold"
                );
                for cell in buf.content() {
                    let colors = [cell.fg, cell.bg];
                    match depth {
                        ColorDepth::None => assert!(colors.iter().all(|c| *c == Color::Reset)),
                        ColorDepth::C16 => assert!(!colors
                            .iter()
                            .any(|c| matches!(c, Color::Rgb(..) | Color::Indexed(_)))),
                        ColorDepth::C256 => {
                            assert!(!colors.iter().any(|c| matches!(c, Color::Rgb(..))))
                        }
                        ColorDepth::True => {}
                    }
                }
            }
        }
    }
}
