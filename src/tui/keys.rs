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

/// The keys line, longest first. Every picker says the same keys the same way:
/// the key, then its verb, three spaces between.
const HINTS: [&str; 3] = [
    "type to search   ↑↓ move   ↵ select   esc cancel",
    "↑↓ move   ↵ select   esc cancel",
    "↵ select   esc cancel",
];

/// The same lines for a terminal that shows only ASCII.
const HINTS_ASCII: [&str; 3] = [
    "type to search   up/down move   enter select   esc cancel",
    "up/down move   enter select   esc cancel",
    "enter select   esc cancel",
];

/// The longest keys line that fits `width`; the way out is the last to go.
pub fn hint(width: usize) -> &'static str {
    hint_in(width, crate::term::GlyphSet::Unicode)
}

/// `hint`, in the glyphs this terminal can show.
pub fn hint_in(width: usize, set: crate::term::GlyphSet) -> &'static str {
    let lines = match set {
        crate::term::GlyphSet::Unicode => &HINTS,
        crate::term::GlyphSet::Ascii => &HINTS_ASCII,
    };
    lines
        .iter()
        .copied()
        .find(|h| crate::term::text_width(h) <= width)
        .unwrap_or("esc cancel")
}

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
    fn the_keys_line_shortens_before_the_way_out_goes() {
        // WHY: at 40 columns the line was cut to "↵ conf…" and "esc cancel"
        // was gone, so a user could not see how to leave.
        assert_eq!(
            hint(120),
            "type to search   ↑↓ move   ↵ select   esc cancel"
        );
        assert_eq!(hint(40), "↑↓ move   ↵ select   esc cancel");
        assert_eq!(hint(24), "↵ select   esc cancel");
        assert_eq!(hint(12), "esc cancel");
        for width in 10..120 {
            let line = hint(width);
            assert!(crate::term::text_width(line) <= width, "{width}: {line}");
            assert!(line.ends_with("esc cancel"), "{width}: {line}");
        }
    }

    #[test]
    fn j_and_k_type_into_the_search_and_no_hint_says_otherwise() {
        // WHY: a search box that also moved on j and k could not find "jan".
        assert_eq!(map_key(key(KeyCode::Char('j'), false)), Action::Char('j'));
        assert_eq!(map_key(key(KeyCode::Char('k'), false)), Action::Char('k'));
        for width in [10, 30, 60, 120] {
            let line = hint(width);
            assert!(!line.contains("j/k") && !line.contains(" j "), "{line}");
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
