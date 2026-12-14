//! Live terminal loop: ratatui + crossterm raw mode / alternate screen.

use std::collections::BTreeMap;
use std::io::{self, stdout, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode as CtKeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use super::keys::{map_key, KeyCode, KeyEvent};
use super::state::{Outcome, PickerState};
use super::view::{asciify, numbered_lines, plain_picker_frame, render_picker_in};
use crate::term::{Caps, Driver, GlyphSet};

pub fn is_interactive() -> bool {
    use std::io::IsTerminal;
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

pub(crate) fn translate_key(ev: crossterm::event::KeyEvent) -> Option<KeyEvent> {
    translate_key_on(ev, cfg!(windows))
}

/// `translate_key` for Windows or not. Windows reports AltGr as Ctrl+Alt, and
/// that types a character ("@", "{"). Anywhere else an Alt chord belongs to
/// the terminal or the window manager and types nothing.
fn translate_key_on(ev: crossterm::event::KeyEvent, windows: bool) -> Option<KeyEvent> {
    if ev.kind != KeyEventKind::Press {
        return None;
    }
    let alt_gr = windows
        && ev
            .modifiers
            .contains(KeyModifiers::ALT | KeyModifiers::CONTROL);
    if ev.modifiers.contains(KeyModifiers::ALT) && !alt_gr {
        return None;
    }
    let code = match ev.code {
        CtKeyCode::Enter => KeyCode::Enter,
        CtKeyCode::Esc => KeyCode::Esc,
        CtKeyCode::Up => KeyCode::Up,
        CtKeyCode::Down => KeyCode::Down,
        CtKeyCode::Tab => KeyCode::Tab,
        CtKeyCode::BackTab => KeyCode::BackTab,
        CtKeyCode::Backspace => KeyCode::Backspace,
        CtKeyCode::Delete => KeyCode::Delete,
        CtKeyCode::Char(c) => KeyCode::Char(c),
        _ => return None,
    };
    Some(KeyEvent {
        code,
        ctrl: ev.modifiers.contains(KeyModifiers::CONTROL) && !alt_gr,
        shift: ev.modifiers.contains(KeyModifiers::SHIFT),
    })
}

/// A screen holds raw mode and the alternate screen.
static HELD: AtomicBool = AtomicBool::new(false);
/// A picker drew over the screen another one holds, so its owner paints in full.
static PAINTED_OVER: AtomicBool = AtomicBool::new(false);

/// Whether a picker drew over the held screen since the last call. The owner
/// clears its own picture then: ratatui would paint only the cells that
/// changed since its last frame, over the picker's.
pub(crate) fn take_painted_over() -> bool {
    PAINTED_OVER.swap(false, Ordering::SeqCst)
}

pub(crate) struct LiveTerminal {
    pub(crate) terminal: Terminal<CrosstermBackend<crate::term::Sgr16<io::Stdout>>>,
    /// The screen was already held: this one draws on it and leaves it as it found it.
    borrowed: bool,
}

/// Drop any key still in the queue (the Enter that closed the previous
/// screen, key-repeat, Release). Without this, the next picker can
/// immediately confirm the current row — looks like switch did nothing.
fn drain_pending_events() {
    while event::poll(Duration::from_millis(0)).unwrap_or(false) {
        let _ = event::read();
    }
}

impl LiveTerminal {
    /// Raw mode and the alternate screen, with no mouse capture so the
    /// terminal still selects text. When a screen already holds them (the
    /// launcher, opening a picker), this one draws on that screen: leaving
    /// and entering again would flash the shell.
    pub(crate) fn start_plain() -> Result<Self, String> {
        let borrowed = HELD.swap(true, Ordering::SeqCst);
        Self::start_with(borrowed).inspect_err(|_| {
            if !borrowed {
                HELD.store(false, Ordering::SeqCst);
            }
        })
    }

    fn start_with(borrowed: bool) -> Result<Self, String> {
        if !borrowed {
            #[cfg(unix)]
            super::restore::save_terminal();
            enable_raw_mode().map_err(|e| e.to_string())?;
        }
        drain_pending_events();
        if !borrowed {
            execute!(stdout(), EnterAlternateScreen).map_err(|e| e.to_string())?;
            drain_pending_events();
            #[cfg(unix)]
            super::restore::arm();
        }
        // Named colors reach a 16-color terminal as the 16-color escapes it reads.
        let sixteen = crate::term::terminal_color_depth() == crate::term::ColorDepth::C16;
        let backend = CrosstermBackend::new(crate::term::Sgr16::new(stdout(), sixteen));
        let mut terminal = Terminal::new(backend).map_err(|e| e.to_string())?;
        if borrowed {
            terminal.clear().map_err(|e| e.to_string())?;
        }
        Ok(Self { terminal, borrowed })
    }
}

impl Drop for LiveTerminal {
    fn drop(&mut self) {
        if self.borrowed {
            PAINTED_OVER.store(true, Ordering::SeqCst);
            return;
        }
        let _ = self.terminal.backend_mut().flush();
        // On Unix the one guard that leaves the screen: a panic hook that ran
        // first already did, and leaving twice moves the cursor back to
        // where the alternate screen saved it, over the crash message.
        #[cfg(unix)]
        super::restore::give_back();
        #[cfg(not(unix))]
        let _ = execute!(
            self.terminal.backend_mut(),
            crossterm::terminal::LeaveAlternateScreen
        );
        let _ = disable_raw_mode();
        let _ = self.terminal.show_cursor();
        #[cfg(unix)]
        super::restore::disarm();
        HELD.store(false, Ordering::SeqCst);
    }
}

/// What the pickers draw with. Only the environment decides, never the
/// window: a small window still gets the picker, as before.
pub(crate) fn picker_caps() -> Caps {
    let env: BTreeMap<String, String> = crate::sort::map(std::env::vars());
    Caps::detect(&env, true, 80, 24)
}

pub fn run_picker_live(mut state: PickerState) -> Result<Outcome, String> {
    run_picker_ticking(&mut state, &mut |_| false)
}

/// How often a picker whose list fills in while it is open looks for news.
const TICK: Duration = Duration::from_millis(50);

/// `run_picker_live` over a state the caller keeps. `tick` runs about every
/// 50 ms and returns true when it changed the state, so the screen is drawn
/// again. A key, Esc included, is read the moment it arrives.
pub fn run_picker_ticking(
    state: &mut PickerState,
    tick: &mut dyn FnMut(&mut PickerState) -> bool,
) -> Result<Outcome, String> {
    let caps = picker_caps();
    if caps.driver == Driver::Line {
        let stdin = io::stdin();
        return run_numbered(
            state,
            tick,
            caps.glyphs,
            &mut stdin.lock(),
            &mut io::stderr(),
        );
    }
    let set = caps.glyphs;
    let mut live = LiveTerminal::start_plain()?;
    let mut dirty = true;
    loop {
        dirty |= tick(state);
        if dirty {
            live.terminal
                .draw(|f| {
                    render_picker_in(f, state, set);
                    if set == GlyphSet::Ascii {
                        asciify(f.buffer_mut());
                    }
                })
                .map_err(|e| e.to_string())?;
            dirty = false;
        }
        if !event::poll(TICK).map_err(|e| e.to_string())? {
            continue;
        }
        dirty = true;
        match event::read().map_err(|e| e.to_string())? {
            Event::Resize(_, _) => {
                state.apply(super::keys::Action::Resize);
            }
            Event::Key(ev) => {
                let Some(key) = translate_key(ev) else {
                    continue;
                };
                let outcome = state.apply(map_key(key));
                if outcome != Outcome::Continue {
                    return Ok(outcome);
                }
            }
            _ => {}
        }
    }
}

/// How long a numbered picker waits for a list that is still filling in.
const NUMBERED_WAIT: Duration = Duration::from_secs(3);

/// The picker as numbered lines on `out`, answered by typing a line on
/// `input`: a number takes that row, text narrows the list, Enter takes the
/// marked row, `q` cancels. No cursor moves, no mouse, no alternate screen.
fn run_numbered(
    state: &mut PickerState,
    tick: &mut dyn FnMut(&mut PickerState) -> bool,
    set: GlyphSet,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<Outcome, String> {
    let io = |e: io::Error| format!("Could not use the terminal: {e}");
    let started = std::time::Instant::now();
    while !tick(state) && started.elapsed() < NUMBERED_WAIT && !state.header.is_empty() {
        std::thread::sleep(TICK);
    }
    loop {
        for line in numbered_lines(state, set, 80) {
            writeln!(out, "{line}").map_err(io)?;
        }
        write!(
            out,
            "Pick 1-{}, type to search, q to cancel: ",
            state.filtered().len()
        )
        .map_err(io)?;
        out.flush().map_err(io)?;
        let mut line = String::new();
        if input.read_line(&mut line).map_err(io)? == 0 {
            return Ok(Outcome::Cancelled);
        }
        let answer = line.trim();
        if answer.eq_ignore_ascii_case("q") {
            return Ok(Outcome::Cancelled);
        }
        if answer.is_empty() {
            match state.apply(super::keys::Action::Enter) {
                Outcome::Continue => continue,
                outcome => return Ok(outcome),
            }
        }
        let shown = state.filtered().len().min(super::view::NUMBERED_ROWS);
        if let Some(n) = answer
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=shown).contains(n))
        {
            state.cursor = n - 1;
            return Ok(state.apply(super::keys::Action::Enter));
        }
        state.query = answer.to_string();
        state.cursor = 0;
        tick(state);
    }
}

pub fn dump_picker(state: &PickerState, cols: usize) -> String {
    plain_picker_frame(state, cols)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent as CtKey;

    fn press(code: CtKeyCode, mods: KeyModifiers) -> CtKey {
        CtKey::new(code, mods)
    }

    #[test]
    fn alt_gr_types_its_character_in_the_search_on_windows_only() {
        // WHY: Windows reports AltGr as Ctrl+Alt, so "@" and "{" on a German
        // or French keyboard were read as a chord and never reached the search.
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let at = press(CtKeyCode::Char('@'), alt_gr);
        let typed = translate_key_on(at, true).expect("AltGr types on Windows");
        assert_eq!((typed.code, typed.ctrl), (KeyCode::Char('@'), false));
        assert_eq!(map_key(typed), super::super::keys::Action::Char('@'));
        // Elsewhere Ctrl+Alt+q is a chord for the terminal, not a quit key.
        assert_eq!(
            translate_key_on(press(CtKeyCode::Char('q'), alt_gr), false),
            None
        );
        let alt_q = press(CtKeyCode::Char('q'), KeyModifiers::ALT);
        assert_eq!(translate_key_on(alt_q, true), None);
        assert_eq!(translate_key_on(alt_q, false), None);
        let plain = press(CtKeyCode::Char('q'), KeyModifiers::NONE);
        assert!(translate_key_on(plain, false).is_some());
    }

    fn numbered(answers: &str, set: GlyphSet) -> (Outcome, Vec<u8>) {
        let mut state = PickerState::new(
            "Account for claude",
            vec![
                "default · me@example.com".into(),
                "work · w@example.com".into(),
            ],
            Some(0),
        );
        let mut out = Vec::new();
        let outcome = run_numbered(
            &mut state,
            &mut |_| false,
            set,
            &mut answers.as_bytes(),
            &mut out,
        )
        .unwrap();
        (outcome, out)
    }

    #[test]
    fn the_numbered_picker_takes_a_number_a_search_or_a_cancel() {
        // WHY: on a dumb terminal the picker is the numbered list and a typed line.
        assert_eq!(numbered("2\n", GlyphSet::Ascii).0, Outcome::Selected(1));
        assert_eq!(numbered("\n", GlyphSet::Ascii).0, Outcome::Selected(0));
        assert_eq!(numbered("q\n", GlyphSet::Ascii).0, Outcome::Cancelled);
        assert_eq!(numbered("", GlyphSet::Ascii).0, Outcome::Cancelled);
        // "wor" narrows to one row; 1 then takes it, as the original row 2.
        assert_eq!(
            numbered("wor\n1\n", GlyphSet::Ascii).0,
            Outcome::Selected(1)
        );
        // A number past the list asks again.
        assert_eq!(numbered("9\nq\n", GlyphSet::Ascii).0, Outcome::Cancelled);
    }

    #[test]
    fn the_numbered_picker_writes_plain_ascii_without_cursor_moves() {
        let (_, bytes) = numbered("2\n", GlyphSet::Ascii);
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(bytes.is_ascii(), "{text}");
        assert!(!text.contains('\u{1b}'), "{text}");
        assert!(text.contains("  1. default - me@example.com"), "{text}");
        assert!(text.contains("Pick 1-2"), "{text}");
    }
}
