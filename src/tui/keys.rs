//! Keymap for the interactive TUI.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Quit,
    Enter,
    Up,
    Down,
    Backspace,
    Esc,
    Char(char),
    Resize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub ctrl: bool,
    pub shift: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Char(char),
    Enter,
    Esc,
    Up,
    Down,
    Tab,
    /// Crossterm emits this for Shift-Tab on Linux; it is not Tab+SHIFT.
    BackTab,
    Backspace,
    Delete,
}

/// The picker's keymap: every printable key types into the search.
pub fn map_key(key: KeyEvent) -> Action {
    if key.ctrl {
        return match key.code {
            KeyCode::Char('c') | KeyCode::Char('d') => Action::Quit,
            KeyCode::Char('p') => Action::Up,
            KeyCode::Char('n') => Action::Down,
            // Unknown chords must not close the picker.
            _ => Action::Resize,
        };
    }
    match key.code {
        KeyCode::Enter => Action::Enter,
        KeyCode::Esc => Action::Esc,
        KeyCode::Up | KeyCode::BackTab => Action::Up,
        KeyCode::Down | KeyCode::Tab => Action::Down,
        KeyCode::Backspace | KeyCode::Delete => Action::Backspace,
        KeyCode::Char(c) => Action::Char(c),
    }
}

pub const HINT: &str = "type to search    ↑↓  move    ↵  select    esc  cancel";

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, ctrl: bool) -> KeyEvent {
        KeyEvent {
            code,
            ctrl,
            shift: false,
        }
    }

    #[test]
    fn picker_q_is_char() {
        assert_eq!(map_key(key(KeyCode::Char('q'), false)), Action::Char('q'));
    }

    #[test]
    fn ctrl_c_quits() {
        assert_eq!(map_key(key(KeyCode::Char('c'), true)), Action::Quit);
    }

    #[test]
    fn unknown_ctrl_does_not_quit() {
        let a = map_key(key(KeyCode::Char('w'), true));
        assert_ne!(a, Action::Quit);
        assert_ne!(a, Action::Esc);
    }
}
