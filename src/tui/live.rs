//! Live terminal loop: ratatui + crossterm raw mode / alternate screen.

use std::io::{self, stdout};
use std::time::Duration;

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode as CtKeyCode, KeyEventKind,
    KeyModifiers, MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::Terminal;

use super::keys::{map_key, Action, KeyCode, KeyEvent};
use super::state::{Outcome, PickerState};
use super::view::{hit_picker, plain_picker_frame, render_picker};

pub fn is_interactive() -> bool {
    use std::io::IsTerminal;
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

pub(crate) fn translate_key(ev: crossterm::event::KeyEvent) -> Option<KeyEvent> {
    if ev.kind != KeyEventKind::Press {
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
        ctrl: ev.modifiers.contains(KeyModifiers::CONTROL),
        shift: ev.modifiers.contains(KeyModifiers::SHIFT),
    })
}

pub(crate) struct LiveTerminal {
    pub(crate) terminal: Terminal<CrosstermBackend<crate::term::Sgr16<io::Stdout>>>,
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
    fn start() -> Result<Self, String> {
        Self::start_with(true)
    }

    /// Without mouse capture, so the terminal still selects text.
    pub(crate) fn start_plain() -> Result<Self, String> {
        Self::start_with(false)
    }

    fn start_with(mouse: bool) -> Result<Self, String> {
        #[cfg(unix)]
        super::restore::save_terminal();
        enable_raw_mode().map_err(|e| e.to_string())?;
        drain_pending_events();
        let mut out = stdout();
        execute!(out, EnterAlternateScreen).map_err(|e| e.to_string())?;
        if mouse {
            execute!(out, EnableMouseCapture).map_err(|e| e.to_string())?;
        }
        drain_pending_events();
        #[cfg(unix)]
        super::restore::arm();
        // Named colors reach a 16-color terminal as the 16-color escapes it reads.
        let sixteen = crate::term::terminal_color_depth() == crate::term::ColorDepth::C16;
        let backend = CrosstermBackend::new(crate::term::Sgr16::new(stdout(), sixteen));
        let terminal = Terminal::new(backend).map_err(|e| e.to_string())?;
        Ok(Self { terminal })
    }
}

fn term_area(live: &LiveTerminal) -> Result<Rect, String> {
    let size = live.terminal.size().map_err(|e| e.to_string())?;
    Ok(Rect::new(0, 0, size.width, size.height))
}

fn scroll_action(kind: MouseEventKind) -> Option<Action> {
    match kind {
        MouseEventKind::ScrollUp => Some(Action::Up),
        MouseEventKind::ScrollDown => Some(Action::Down),
        _ => None,
    }
}

fn left_click(kind: MouseEventKind) -> bool {
    matches!(kind, MouseEventKind::Down(MouseButton::Left))
}

impl Drop for LiveTerminal {
    fn drop(&mut self) {
        let _ = execute!(
            self.terminal.backend_mut(),
            DisableMouseCapture,
            LeaveAlternateScreen
        );
        let _ = disable_raw_mode();
        let _ = self.terminal.show_cursor();
        #[cfg(unix)]
        super::restore::disarm();
    }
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
    let mut live = LiveTerminal::start()?;
    let mut dirty = true;
    loop {
        dirty |= tick(state);
        if dirty {
            live.terminal
                .draw(|f| render_picker(f, state))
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
            Event::Mouse(m) => {
                if let Some(action) = scroll_action(m.kind) {
                    state.apply(action);
                    continue;
                }
                if left_click(m.kind) {
                    let area = term_area(&live)?;
                    if let Some(i) = hit_picker(area, state, m.column, m.row) {
                        if state.cursor == i {
                            let outcome = state.apply(Action::Enter);
                            if outcome != Outcome::Continue {
                                return Ok(outcome);
                            }
                        } else {
                            state.cursor = i;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn dump_picker(state: &PickerState, cols: usize) -> String {
    plain_picker_frame(state, cols)
}
