//! The fullscreen driver: paints the launcher's lines with ratatui on the
//! alternate screen. No mouse capture, so the config path and the login URL
//! stay selectable.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::time::Duration;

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

/// A pipe's two ends, `[read, write]`, both non-blocking and closed on exec.
#[cfg(unix)]
type Pipe = [libc::c_int; 2];

#[cfg(unix)]
fn make_pipe() -> Option<Pipe> {
    let mut fds: Pipe = [-1; 2];
    // SAFETY: `fds` has room for the two descriptors pipe writes.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    for fd in fds {
        // SAFETY: `fd` is a descriptor this function just made.
        let set = unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) == 0
                && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
        };
        if !set {
            // SAFETY: both descriptors are ours and used nowhere yet.
            unsafe {
                libc::close(fds[0]);
                libc::close(fds[1]);
            }
            return None;
        }
    }
    Some(fds)
}

/// The pipe a worker writes a byte to when it reports. None when the system
/// would not make one.
#[cfg(unix)]
fn wake_pipe() -> Option<Pipe> {
    static PIPE: std::sync::OnceLock<Option<Pipe>> = std::sync::OnceLock::new();
    *PIPE.get_or_init(make_pipe)
}

/// The way a worker thread ends the loop's sleep: a byte down a pipe the loop
/// waits on beside the keyboard. WHY not a signal: crossterm turns SIGWINCH
/// into a resize event, but when a signal and a key reach its poll in one
/// batch it returns the resize and drops the key's readiness, which is not
/// reported again, so an Enter pressed as a lookup answered never landed.
/// Where there is no pipe the wake is not armed, and the host's `wait` says to
/// look often while a reply is due. The host gets it before it starts any
/// worker.
pub(crate) fn wake() -> Wake {
    #[cfg(unix)]
    if let Some([_, write]) = wake_pipe() {
        return Wake::new(move || {
            // SAFETY: `write` stays open for the life of the process. A full
            // pipe (EAGAIN) already holds a wake, so the result is ignored.
            unsafe { libc::write(write, [1u8].as_ptr().cast(), 1) };
        });
    }
    Wake::default()
}

/// What ended a wait: bytes on the keyboard, a ring of the wake, or both.
#[cfg(unix)]
#[derive(Debug, PartialEq)]
struct Ready {
    input: bool,
    ring: bool,
}

/// Sleep until `input` has bytes, `wake` has been rung, or `timeout` ends.
/// A ring is emptied here. A signal ends the wait with neither set. The two
/// are told apart, so a ring never hides a key that came with it.
#[cfg(unix)]
fn wait_fds(input: libc::c_int, wake: libc::c_int, timeout: Duration) -> std::io::Result<Ready> {
    let mut fds = [input, wake].map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    let ms = timeout.as_millis().min(libc::c_int::MAX as u128) as libc::c_int;
    // SAFETY: `fds` is two valid pollfd entries.
    let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, ms) };
    if n < 0 {
        let err = std::io::Error::last_os_error();
        return if err.kind() == std::io::ErrorKind::Interrupted {
            Ok(Ready {
                input: false,
                ring: false,
            })
        } else {
            Err(err)
        };
    }
    let ring = fds[1].revents != 0;
    if ring {
        let mut sink = [0u8; 64];
        // SAFETY: `sink` is valid for its length; the pipe is non-blocking,
        // so this stops at EAGAIN once it is empty.
        while unsafe { libc::read(wake, sink.as_mut_ptr().cast(), sink.len()) } > 0 {}
    }
    Ok(Ready {
        input: fds[0].revents != 0,
        ring,
    })
}

/// Whether the terminal has an event for `event::read`, waiting up to
/// `timeout`. A worker's ring ends the wait with false, and the loop then
/// asks the host for the report.
#[cfg(unix)]
fn event_ready(timeout: Duration) -> Result<bool, String> {
    let poll = |t| event::poll(t).map_err(|e| e.to_string());
    let Some([wake, _]) = wake_pipe() else {
        return poll(timeout);
    };
    // Events crossterm already parsed, such as the rest of a held key's
    // repeats read in one go, leave stdin empty, so look before sleeping.
    if poll(Duration::ZERO)? {
        return Ok(true);
    }
    let ready = wait_fds(libc::STDIN_FILENO, wake, timeout).map_err(|e| e.to_string())?;
    if ready.input {
        if poll(Duration::ZERO)? {
            return Ok(true);
        }
        if !ready.ring {
            // Bytes crossterm will not report (its poll is edge-triggered, and
            // a resize that came with a key can swallow the key's edge). Sleep
            // in its poll, not this one, which would return at once forever;
            // the next key reads the stuck bytes with it.
            return poll(timeout);
        }
    }
    if ready.ring {
        return Ok(false);
    }
    // The wait timed out or a signal cut it short, a resize among them.
    poll(Duration::ZERO)
}

#[cfg(not(unix))]
fn event_ready(timeout: std::time::Duration) -> Result<bool, String> {
    event::poll(timeout).map_err(|e| e.to_string())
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
        // A picker drew on this screen: start from a blank one.
        if crate::tui::live::take_painted_over() {
            term.terminal.clear().map_err(|e| e.to_string())?;
            redraw = Redraw::default();
        }
        let size = term.terminal.size().map_err(|e| e.to_string())?;
        let (cols, rows) = (usize::from(size.width), usize::from(size.height));
        if redraw.needed((cols, rows)) {
            let caps = caps_at(env, cols, rows);
            let frame = view(m, &caps, cols, rows);
            term.terminal
                .draw(|f| draw(f, &frame, caps.color))
                .map_err(|e| e.to_string())?;
        }
        let mut msgs: Vec<Msg> = if event_ready(host.wait())? {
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
    // reports AltGr as Ctrl+Alt, and that types a character ("@", "{"). Unix
    // terminals send AltGr's character itself, so there Ctrl+Alt+q is a chord.
    let alt_gr = cfg!(windows)
        && ev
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

    #[cfg(unix)]
    fn put(fd: libc::c_int) {
        // SAFETY: `fd` is the write end of a pipe the test owns.
        assert_eq!(unsafe { libc::write(fd, [1u8].as_ptr().cast(), 1) }, 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_ring_that_comes_with_a_key_does_not_hide_it() {
        // WHY: the wake was a SIGWINCH, and crossterm answered a signal and a
        // key that reached it together with the resize alone, so the Enter
        // pressed as a lookup answered was lost for good.
        let (keys, rings) = (make_pipe().unwrap(), make_pipe().unwrap());
        put(keys[1]);
        put(rings[1]);
        let both = wait_fds(keys[0], rings[0], Duration::from_secs(5)).unwrap();
        assert_eq!(
            both,
            Ready {
                input: true,
                ring: true
            }
        );
        // The ring is spent; the key waits to be read.
        let again = wait_fds(keys[0], rings[0], Duration::from_millis(10)).unwrap();
        assert_eq!(
            again,
            Ready {
                input: true,
                ring: false
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_ring_ends_the_wait_at_once_and_idle_waits_it_out() {
        // WHY: a lookup's answer must show without a key, and an idle wait
        // must not return early, which would be polling.
        let (keys, rings) = (make_pipe().unwrap(), make_pipe().unwrap());
        put(rings[1]);
        let start = std::time::Instant::now();
        let rung = wait_fds(keys[0], rings[0], Duration::from_secs(30)).unwrap();
        assert_eq!(
            rung,
            Ready {
                input: false,
                ring: true
            }
        );
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
        let start = std::time::Instant::now();
        let idle = wait_fds(keys[0], rings[0], Duration::from_millis(120)).unwrap();
        assert_eq!(
            idle,
            Ready {
                input: false,
                ring: false
            }
        );
        assert!(
            start.elapsed() >= Duration::from_millis(100),
            "{:?}",
            start.elapsed()
        );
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

    #[cfg(not(windows))]
    #[test]
    fn ctrl_alt_letter_does_nothing_off_windows() {
        // WHY: the AltGr rule made Ctrl+Alt+q quit on Linux and macOS, where
        // it is a terminal chord and AltGr arrives as the character itself.
        use crossterm::event::KeyEvent;
        let chord = KeyModifiers::CONTROL | KeyModifiers::ALT;
        for c in ['q', 'c'] {
            assert_eq!(translate(KeyEvent::new(KeyCode::Char(c), chord)), None);
        }
    }

    #[cfg(windows)]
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
