//! The fullscreen driver: paints the launcher's lines with ratatui on the
//! alternate screen. No mouse capture, so the config path and the login URL
//! stay selectable.

use std::collections::BTreeMap;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::view::{view, Frame};
use super::{feed, Host, Key, Launcher, Msg, Wake};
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

/// Whether the screen needs painting again. Painting runs the whole view, so
/// an idle launcher does not: only a report, a key, or a new size does.
#[derive(Debug, Default)]
struct Redraw {
    dirty: bool,
    size: Option<(usize, usize)>,
}

impl Redraw {
    fn needed(&mut self, size: (usize, usize)) -> bool {
        let needed = self.dirty || self.size != Some(size);
        self.dirty = false;
        self.size = Some(size);
        needed
    }

    fn touch(&mut self) {
        self.dirty = true;
    }
}

/// The way a worker thread ends the loop's sleep. crossterm turns SIGWINCH
/// into a resize event that ends `event::poll`, so a worker sends one to its
/// own process. The extra resize repaints nothing new and the loop then asks
/// `Host::poll` for the report. Where there is no such signal the wake is
/// not armed, and the host's `wait` says to look often while a reply is due.
/// The host gets it before it starts any worker.
pub(crate) fn wake() -> Wake {
    #[cfg(unix)]
    return Wake::new(|| {
        // SAFETY: kill and getpid have no preconditions; a process with no
        // SIGWINCH handler ignores the signal.
        unsafe { libc::kill(libc::getpid(), libc::SIGWINCH) };
    });
    #[cfg(not(unix))]
    Wake::default()
}

pub fn run(
    m: &mut Launcher,
    host: &mut dyn Host,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let mut live: Option<LiveTerminal> = None;
    let mut redraw = Redraw::default();
    loop {
        if live.is_none() {
            live = Some(LiveTerminal::start_plain()?);
            // A fresh screen is blank.
            redraw = Redraw::default();
        }
        let Some(term) = live.as_mut() else {
            continue;
        };
        let size = term.terminal.size().map_err(|e| e.to_string())?;
        let (cols, rows) = (usize::from(size.width), usize::from(size.height));
        if redraw.needed((cols, rows)) {
            let caps = caps_at(env, cols, rows);
            let frame = view(m, &caps, cols, rows);
            term.terminal
                .draw(|f| draw(f, &frame, caps.color))
                .map_err(|e| e.to_string())?;
        }
        let mut msgs: Vec<Msg> = if event::poll(host.wait()).map_err(|e| e.to_string())? {
            match event::read().map_err(|e| e.to_string())? {
                Event::Key(ev) => {
                    let key = translate(ev);
                    // Test hook, like `ANYR_TEST_PANIC`: a dev build panics
                    // on Ctrl-P with the screen up, to see the crash message.
                    #[cfg(debug_assertions)]
                    if key == Some(Key::Ctrl('p')) && env.contains_key("ANYR_TEST_PANIC_ON_KEY") {
                        panic!("test panic: launcher key");
                    }
                    key.map(Msg::Key).into_iter().collect()
                }
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        // WHY: reports were read only on a pass with no key, so a held key
        // starved them and credits never showed while it repeated.
        msgs.extend(host.poll());
        // Any message can change the screen, and a key that maps to no
        // message (an unknown one) changes nothing.
        if !msgs.is_empty() {
            redraw.touch();
        }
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
    // WHY: Alt+q is a window-manager or terminal chord, not the q key. Windows
    // reports AltGr as Ctrl+Alt, and that types a character ("@", "{").
    let alt_gr = ev
        .modifiers
        .contains(KeyModifiers::ALT | KeyModifiers::CONTROL);
    if ev.modifiers.contains(KeyModifiers::ALT) && !alt_gr {
        return None;
    }
    let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL) && !alt_gr;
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
            let mut spans: Vec<Span> = line
                .iter()
                .map(|(text, tone)| Span::styled(text.clone(), style(*tone, depth, selected)))
                .collect();
            if selected {
                // The bar runs to the edge, not just to the end of the text.
                let used: usize = line.iter().map(|(t, _)| crate::term::text_width(t)).sum();
                let fill = usize::from(f.area().width).saturating_sub(used);
                spans.push(Span::styled(
                    " ".repeat(fill),
                    style(Tone::Normal, depth, true),
                ));
            }
            Line::from(spans)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), f.area());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_screen_is_not_painted_again_until_something_changes() {
        // WHY: the loop wakes on every poll; painting each time burned a few
        // percent of a core on a screen nobody touched.
        let mut redraw = Redraw::default();
        assert!(redraw.needed((80, 24)), "the first frame paints");
        assert!(!redraw.needed((80, 24)), "an idle wake paints nothing");
        assert!(!redraw.needed((80, 24)));
        redraw.touch();
        assert!(redraw.needed((80, 24)), "a message repaints");
        assert!(!redraw.needed((80, 24)));
        assert!(redraw.needed((100, 30)), "a resize repaints");
    }

    #[test]
    fn an_alt_chord_is_not_the_key_under_it() {
        // WHY: Alt+q quit the launcher, though Alt chords belong to the
        // terminal and the window manager.
        use crossterm::event::KeyEvent;
        let alt_q = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT);
        assert_eq!(translate(alt_q), None);
        let plain = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(translate(plain), Some(Key::Char('q')));
        let ctrl = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(translate(ctrl), Some(Key::Ctrl('c')));
    }

    #[test]
    fn alt_gr_types_its_character_on_windows() {
        // WHY: Windows reports AltGr as Ctrl+Alt, so "@" and "{" on a German or
        // French keyboard were dropped, in a key paste and an account name.
        use crossterm::event::KeyEvent;
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let at = KeyEvent::new(KeyCode::Char('@'), alt_gr);
        assert_eq!(translate(at), Some(Key::Char('@')));
    }

    #[test]
    fn the_cursor_bar_runs_to_the_edge_of_the_window() {
        // WHY: the bar ended where the text ended, so it looked ragged.
        let (buf, frame) = render(100, 30, ColorDepth::True);
        let row = frame.selected.expect("home has a cursor row") as u16;
        let bg = buf[(2, row)].bg;
        assert_ne!(bg, Color::Reset, "the bar has a color");
        assert_eq!(buf[(99, row)].bg, bg, "the last column is on the bar");
        assert_ne!(buf[(99, row + 1)].bg, bg, "the next row is not");
    }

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
