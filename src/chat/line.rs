//! A minimal line editor for the `anyr chat` REPL: a char buffer, a cursor,
//! prompt history and the key chords that move between them. No external
//! line-editor crate; crossterm is already linked for the native build.

use unicode_width::UnicodeWidthChar;

/// One editing action, independent of how the terminal spelled it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Insert(char),
    Backspace,
    Delete,
    Left,
    Right,
    WordLeft,
    WordRight,
    DeleteWordBack,
    DeleteWordForward,
    Home,
    End,
    KillToStart,
    KillToEnd,
    HistoryPrev,
    HistoryNext,
    Submit,
    /// Ctrl-C: clear the buffer; on an empty line the caller decides.
    Interrupt,
    /// Ctrl-D: EOF on an empty line, delete-under-cursor otherwise.
    Eof,
    /// Ctrl-L: clear the screen and redraw.
    ClearScreen,
    /// Ctrl-Z: suspend, where the platform has the notion.
    Suspend,
    Ignore,
}

/// The editable state of one prompt: `chars` is the text, `cursor` a char
/// index in `0..=chars.len()`.
#[derive(Debug, Default)]
pub(crate) struct LineBuffer {
    chars: Vec<char>,
    cursor: usize,
}

impl LineBuffer {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.chars.len()
    }

    pub(crate) fn set_text(&mut self, text: &str) {
        self.chars = text.chars().collect();
        self.cursor = self.chars.len();
    }

    pub(crate) fn clear(&mut self) {
        self.chars.clear();
        self.cursor = 0;
    }

    pub(crate) fn insert(&mut self, c: char) {
        self.chars.insert(self.cursor, c);
        self.cursor += 1;
    }

    pub(crate) fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
    }

    pub(crate) fn delete(&mut self) {
        if self.cursor < self.chars.len() {
            self.chars.remove(self.cursor);
        }
    }

    pub(crate) fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub(crate) fn right(&mut self) {
        if self.cursor < self.chars.len() {
            self.cursor += 1;
        }
    }

    pub(crate) fn home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn end(&mut self) {
        self.cursor = self.chars.len();
    }

    fn is_word_char(c: char) -> bool {
        c.is_alphanumeric() || c == '_'
    }

    /// Index of the start of the word before the cursor, skipping the run of
    /// separators first (readline's `backward-word`).
    fn word_left_index(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && !Self::is_word_char(self.chars[i - 1]) {
            i -= 1;
        }
        while i > 0 && Self::is_word_char(self.chars[i - 1]) {
            i -= 1;
        }
        i
    }

    /// Index just past the word after the cursor, skipping separators first.
    fn word_right_index(&self) -> usize {
        let mut i = self.cursor;
        let n = self.chars.len();
        while i < n && !Self::is_word_char(self.chars[i]) {
            i += 1;
        }
        while i < n && Self::is_word_char(self.chars[i]) {
            i += 1;
        }
        i
    }

    pub(crate) fn word_left(&mut self) {
        self.cursor = self.word_left_index();
    }

    pub(crate) fn word_right(&mut self) {
        self.cursor = self.word_right_index();
    }

    pub(crate) fn delete_word_back(&mut self) {
        let start = self.word_left_index();
        self.chars.drain(start..self.cursor);
        self.cursor = start;
    }

    pub(crate) fn delete_word_forward(&mut self) {
        let end = self.word_right_index();
        self.chars.drain(self.cursor..end);
    }

    pub(crate) fn kill_to_start(&mut self) {
        self.chars.drain(..self.cursor);
        self.cursor = 0;
    }

    pub(crate) fn kill_to_end(&mut self) {
        self.chars.truncate(self.cursor);
    }

    /// Display columns from the start of the line to the cursor. A tab is
    /// counted as one column; the prompt itself is added by the caller.
    pub(crate) fn cursor_columns(&self) -> usize {
        self.chars[..self.cursor]
            .iter()
            .map(|c| UnicodeWidthChar::width(*c).unwrap_or(0))
            .sum()
    }
}

/// Cursor and history state around a `LineBuffer`. Kept separate so history
/// recall can restore the half-typed line the way a shell does.
#[derive(Debug, Default)]
pub(crate) struct LineEditor {
    pub(crate) buf: LineBuffer,
    history: Vec<String>,
    /// `Some(i)` while browsing: `i` indexes `history`. The newest entry is
    /// `history.len() - 1`.
    recall: Option<usize>,
    /// The line that was being typed when browsing began.
    draft: String,
}

impl LineEditor {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn history(&self) -> &[String] {
        &self.history
    }

    /// Record a submitted line. Consecutive duplicates and blank lines are
    /// dropped, as in every shell.
    pub(crate) fn remember(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() || self.history.last().is_some_and(|l| l == line) {
            return;
        }
        self.history.push(line.to_string());
        self.recall = None;
        self.draft.clear();
    }

    fn up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next = match self.recall {
            None => {
                self.draft = self.buf.text();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.recall = Some(next);
        self.buf.set_text(&self.history[next]);
    }

    fn down(&mut self) {
        let Some(i) = self.recall else {
            return;
        };
        if i + 1 < self.history.len() {
            self.recall = Some(i + 1);
            let text = self.history[i + 1].clone();
            self.buf.set_text(&text);
        } else {
            self.recall = None;
            let draft = std::mem::take(&mut self.draft);
            self.buf.set_text(&draft);
        }
    }

    /// Apply one action to the buffer. `Submit` and `Interrupt` do not mutate;
    /// the caller owns what they mean.
    pub(crate) fn apply(&mut self, action: Action) {
        match action {
            Action::Insert(c) => {
                self.buf.insert(c);
                self.recall = None;
            }
            Action::Backspace => self.buf.backspace(),
            Action::Delete => self.buf.delete(),
            Action::Left => self.buf.left(),
            Action::Right => self.buf.right(),
            Action::WordLeft => self.buf.word_left(),
            Action::WordRight => self.buf.word_right(),
            Action::DeleteWordBack => self.buf.delete_word_back(),
            Action::DeleteWordForward => self.buf.delete_word_forward(),
            Action::Home => self.buf.home(),
            Action::End => self.buf.end(),
            Action::KillToStart => self.buf.kill_to_start(),
            Action::KillToEnd => self.buf.kill_to_end(),
            Action::HistoryPrev => self.up(),
            Action::HistoryNext => self.down(),
            Action::Submit
            | Action::Interrupt
            | Action::Eof
            | Action::ClearScreen
            | Action::Suspend
            | Action::Ignore => {}
        }
    }
}

/// Map a terminal key press to an editing action. `buffer_empty` decides what
/// Ctrl-D means (EOF at the prompt, delete-under-cursor otherwise).
#[cfg(feature = "native")]
pub(crate) fn map_key(
    code: crossterm::event::KeyCode,
    mods: crossterm::event::KeyModifiers,
    buffer_empty: bool,
) -> Action {
    use crossterm::event::{KeyCode, KeyModifiers};

    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    let word_mod = ctrl || alt;

    match code {
        KeyCode::Enter => Action::Submit,
        KeyCode::Tab => Action::Insert('\t'),
        KeyCode::Backspace if word_mod => Action::DeleteWordBack,
        KeyCode::Backspace => Action::Backspace,
        KeyCode::Delete if word_mod => Action::DeleteWordForward,
        KeyCode::Delete => Action::Delete,
        KeyCode::Home => Action::Home,
        KeyCode::End => Action::End,
        KeyCode::Left if word_mod => Action::WordLeft,
        KeyCode::Left => Action::Left,
        KeyCode::Right if word_mod => Action::WordRight,
        KeyCode::Right => Action::Right,
        KeyCode::Up => Action::HistoryPrev,
        KeyCode::Down => Action::HistoryNext,
        KeyCode::Char('a') if ctrl => Action::Home,
        KeyCode::Char('e') if ctrl => Action::End,
        KeyCode::Char('b') if ctrl => Action::Left,
        KeyCode::Char('f') if ctrl => Action::Right,
        KeyCode::Char('h') if ctrl => Action::Backspace,
        KeyCode::Char('d') if ctrl && buffer_empty => Action::Eof,
        KeyCode::Char('d') if ctrl => Action::Delete,
        KeyCode::Char('w') if ctrl => Action::DeleteWordBack,
        KeyCode::Char('u') if ctrl => Action::KillToStart,
        KeyCode::Char('k') if ctrl => Action::KillToEnd,
        KeyCode::Char('l') if ctrl => Action::ClearScreen,
        KeyCode::Char('c') if ctrl => Action::Interrupt,
        KeyCode::Char('z') if ctrl => Action::Suspend,
        KeyCode::Char('j') if ctrl => Action::Submit,
        KeyCode::Char('b') if alt => Action::WordLeft,
        KeyCode::Char('f') if alt => Action::WordRight,
        KeyCode::Char('d') if alt => Action::DeleteWordForward,
        KeyCode::Char(c) if !ctrl && !alt => Action::Insert(c),
        _ => Action::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> LineBuffer {
        let mut b = LineBuffer::new();
        b.set_text(text);
        b
    }

    #[test]
    fn insert_delete_and_move_at_the_edges() {
        let mut b = typed("ac");
        b.left();
        b.insert('b');
        assert_eq!(b.text(), "abc");
        b.home();
        b.left(); // already at 0; a no-op
        assert_eq!(b.cursor(), 0);
        b.end();
        b.right(); // already at the end; a no-op
        assert_eq!(b.cursor(), 3);
        b.backspace();
        assert_eq!(b.text(), "ab");
        b.home();
        b.delete();
        assert_eq!(b.text(), "b");
        // Backspace at 0 and Delete at the end change nothing.
        b.home();
        b.backspace();
        assert_eq!((b.text(), b.cursor()), ("b".to_string(), 0));
        b.delete();
        assert_eq!(b.text(), "");
    }

    #[test]
    fn word_motion_and_deletion_skip_separators() {
        let mut b = typed("git commit -m hello");
        b.end();
        b.word_left();
        assert_eq!(b.cursor(), 14, "start of `hello`");
        b.word_left();
        assert_eq!(b.cursor(), 12, "the `m` of `-m`; separators are skipped");
        b.word_left();
        assert_eq!(b.cursor(), 4, "start of `commit`");
        b.word_right();
        assert_eq!(b.cursor(), 10, "just past `commit`");
        b.end();
        b.delete_word_back();
        assert_eq!(b.text(), "git commit -m ");
        b.home();
        b.delete_word_forward();
        assert_eq!(b.text(), " commit -m ");
    }

    #[test]
    fn punctuation_splits_words_but_underscores_do_not() {
        let mut b = typed("foo_bar(baz)");
        b.end();
        b.word_left();
        assert_eq!(b.cursor(), 8, "before `baz`");
        // The `(` is a separator, so the next step crosses it and lands at 0:
        // `foo_bar` is one word and nothing word-like sits between.
        b.word_left();
        assert_eq!(b.cursor(), 0, "`foo_bar` is one word");
    }

    #[test]
    fn kill_to_start_and_end_follow_the_cursor() {
        let mut b = typed("hello world");
        b.home();
        for _ in 0..5 {
            b.right();
        }
        b.kill_to_end();
        assert_eq!(b.text(), "hello");
        b.end();
        b.kill_to_start();
        assert_eq!((b.text(), b.cursor()), (String::new(), 0));
    }

    #[test]
    fn multibyte_and_wide_characters_use_their_width() {
        let mut b = typed("日本語a");
        assert_eq!(b.len(), 4, "one char per code point");
        b.home();
        assert_eq!(b.cursor_columns(), 0);
        b.right();
        assert_eq!(b.cursor_columns(), 2, "wide characters take two columns");
        b.end();
        assert_eq!(b.cursor_columns(), 7);
        b.backspace();
        assert_eq!(b.text(), "日本語");
        b.word_left();
        assert_eq!(b.cursor(), 0);
    }

    #[test]
    fn history_recalls_previous_lines_and_restores_the_draft() {
        let mut e = LineEditor::new();
        e.remember("first");
        e.remember("second");
        e.remember("second"); // consecutive duplicate is not stored
        assert_eq!(e.history(), ["first", "second"]);

        e.buf.set_text("half typed");
        e.apply(Action::HistoryPrev);
        assert_eq!(e.buf.text(), "second");
        e.apply(Action::HistoryPrev);
        assert_eq!(e.buf.text(), "first");
        e.apply(Action::HistoryPrev); // clamp at the oldest
        assert_eq!(e.buf.text(), "first");
        e.apply(Action::HistoryNext);
        assert_eq!(e.buf.text(), "second");
        e.apply(Action::HistoryNext);
        assert_eq!(e.buf.text(), "half typed", "the draft comes back");
        e.apply(Action::HistoryNext); // nothing beyond the draft
        assert_eq!(e.buf.text(), "half typed");
    }

    #[test]
    fn editing_after_recall_drops_the_history_cursor() {
        let mut e = LineEditor::new();
        e.remember("alpha");
        e.apply(Action::HistoryPrev);
        e.apply(Action::Insert('!'));
        e.apply(Action::HistoryPrev);
        // The recall cursor was reset, so Up starts from the newest again.
        assert_eq!(e.buf.text(), "alpha");
    }

    #[test]
    fn inserting_utf8_at_the_cursor_keeps_indices_on_chars() {
        let mut e = LineEditor::new();
        e.buf.set_text("héllo");
        e.buf.home();
        e.buf.right();
        e.buf.right();
        e.apply(Action::Insert('→'));
        assert_eq!(e.buf.text(), "hé→llo");
        assert_eq!(e.buf.cursor(), 3);
    }

    #[cfg(feature = "native")]
    mod keys {
        use super::super::{map_key, Action};
        use crossterm::event::{KeyCode, KeyModifiers};

        fn key(code: KeyCode, mods: KeyModifiers) -> Action {
            map_key(code, mods, false)
        }

        const NONE: KeyModifiers = KeyModifiers::NONE;
        const CTRL: KeyModifiers = KeyModifiers::CONTROL;
        const ALT: KeyModifiers = KeyModifiers::ALT;

        #[test]
        fn word_chords_map_the_same_from_every_terminal_spelling() {
            for mods in [ALT, CTRL] {
                assert_eq!(key(KeyCode::Left, mods), Action::WordLeft);
                assert_eq!(key(KeyCode::Right, mods), Action::WordRight);
                assert_eq!(key(KeyCode::Backspace, mods), Action::DeleteWordBack);
            }
            assert_eq!(key(KeyCode::Char('b'), ALT), Action::WordLeft);
            assert_eq!(key(KeyCode::Char('f'), ALT), Action::WordRight);
            assert_eq!(key(KeyCode::Char('d'), ALT), Action::DeleteWordForward);
            assert_eq!(key(KeyCode::Delete, ALT), Action::DeleteWordForward);
            assert_eq!(key(KeyCode::Char('w'), CTRL), Action::DeleteWordBack);
        }

        #[test]
        fn line_editing_and_line_kill_chords() {
            assert_eq!(key(KeyCode::Home, NONE), Action::Home);
            assert_eq!(key(KeyCode::End, NONE), Action::End);
            assert_eq!(key(KeyCode::Char('a'), CTRL), Action::Home);
            assert_eq!(key(KeyCode::Char('e'), CTRL), Action::End);
            assert_eq!(key(KeyCode::Char('u'), CTRL), Action::KillToStart);
            assert_eq!(key(KeyCode::Char('k'), CTRL), Action::KillToEnd);
            assert_eq!(key(KeyCode::Char('l'), CTRL), Action::ClearScreen);
        }

        #[test]
        fn ctrl_d_is_eof_only_on_an_empty_line() {
            assert_eq!(map_key(KeyCode::Char('d'), CTRL, true), Action::Eof);
            assert_eq!(map_key(KeyCode::Char('d'), CTRL, false), Action::Delete);
        }

        #[test]
        fn arrows_enter_and_history() {
            assert_eq!(key(KeyCode::Left, NONE), Action::Left);
            assert_eq!(key(KeyCode::Right, NONE), Action::Right);
            assert_eq!(key(KeyCode::Up, NONE), Action::HistoryPrev);
            assert_eq!(key(KeyCode::Down, NONE), Action::HistoryNext);
            assert_eq!(key(KeyCode::Enter, NONE), Action::Submit);
            assert_eq!(key(KeyCode::Char('c'), CTRL), Action::Interrupt);
            assert_eq!(key(KeyCode::Char('x'), NONE), Action::Insert('x'));
        }
    }
}
