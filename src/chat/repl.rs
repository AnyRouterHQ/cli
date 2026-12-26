//! Reading one line at the `anyr chat` prompt.
//!
//! On a real terminal this drives a small line editor over `crossterm` events
//! in raw mode, with an RAII guard that always restores the terminal. Off a
//! terminal (a pipe, `TERM=dumb`, or a failed `enable_raw_mode`) it falls back
//! to `BufRead::read_line`, which is all a script needs.

use std::io::{BufRead, Write};

use crate::term;

use super::line::LineEditor;

/// What the prompt produced.
pub(crate) enum Input {
    /// A submitted line (may be empty: the caller decides what that means).
    Line(String),
    /// EOF: Ctrl-D on an empty line, or the input stream ended.
    Eof,
    /// Ctrl-C on an empty line. The REPL exits on a second one in a row.
    Interrupt,
}

/// Prompt prefix. Kept narrow so the cursor math is simple.
pub(crate) const PROMPT: &str = "> ";

/// Can the line editor take over? A pipe or `TERM=dumb` says no, and neither
/// does a machine-output run.
pub(crate) fn can_use_editor(
    parsed: &crate::parse::ParsedArgs,
    env: &std::collections::BTreeMap<String, String>,
) -> bool {
    term::is_interactive() && !term::dumb_terminal() && !term::machine_output(parsed, env)
}

/// Read one submitted line from a pipe (or a dumb terminal).
pub(crate) fn read_plain(stdin: &mut dyn BufRead, sink: &mut dyn Write) -> Input {
    let _ = write!(sink, "{PROMPT}");
    let _ = sink.flush();
    let mut line = String::new();
    match stdin.read_line(&mut line) {
        Ok(0) => Input::Eof,
        Ok(_) => Input::Line(line.trim_end_matches(['\r', '\n']).to_string()),
        Err(_) => Input::Eof,
    }
}

/// Read one submitted line from the terminal, with editing and history.
///
/// `editor` carries the history between calls; `out` receives the prompt and
/// every redraw (stderr, so a reply on stdout stays parseable).
pub(crate) fn read_with_editor(
    editor: &mut LineEditor,
    out: &mut impl Write,
) -> Result<Input, String> {
    #[cfg(feature = "native")]
    {
        input::read(editor, out)
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = (editor, out);
        Err("The interactive prompt is only available in the native build.".into())
    }
}

#[cfg(feature = "native")]
mod input {
    use std::io::Write;

    use crossterm::event::{self, Event, KeyEventKind};
    use crossterm::terminal::{self, Clear, ClearType};
    use crossterm::{cursor, execute, queue};

    use super::super::line::{map_key, Action, LineEditor};
    use super::super::Input;
    use super::PROMPT;

    /// Restores the terminal however this function is left: normal end,
    /// error, EOF, or a panic (the drop still runs on unwind).
    struct Restore;

    impl Restore {
        fn enter() -> Result<Self, String> {
            crate::term::enter_raw_mode().map_err(|e| format!("Could not enable raw mode: {e}"))?;
            Ok(Restore)
        }
    }

    impl Drop for Restore {
        fn drop(&mut self) {
            let mut out = std::io::stderr();
            let _ = execute!(out, cursor::Show);
            let _ = terminal::disable_raw_mode();
        }
    }

    /// Columns the terminal has; 80 when it cannot say.
    fn cols() -> usize {
        terminal::size()
            .ok()
            .map(|(c, _)| usize::from(c))
            .filter(|c| *c > 0)
            .unwrap_or(80)
    }

    fn char_width(c: char) -> usize {
        unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)
    }

    /// `(row, column)` for `columns` display cells, wrapped at the terminal.
    fn at(columns: usize) -> (usize, usize) {
        let cols = cols();
        (columns / cols, columns % cols)
    }

    /// Redraw the prompt and buffer, leaving the caret at the cursor position.
    /// `caret_row` is the row the caret was left on by the previous draw,
    /// counted from the prompt's first row, so it can climb back there before
    /// clearing; on return it holds the new caret row.
    fn redraw(
        editor: &LineEditor,
        out: &mut impl Write,
        caret_row: &mut usize,
    ) -> std::io::Result<()> {
        let text_width: usize = editor.buf.text().chars().map(char_width).sum();
        let total = PROMPT.len() + text_width;
        let (end_row, end_col) = at(total);
        let (new_caret_row, caret_col) = at(PROMPT.len() + editor.buf.cursor_columns());

        // Back to the first row of the previous draw, then clear downward.
        queue!(out, cursor::MoveToColumn(0))?;
        if *caret_row > 0 {
            queue!(out, cursor::MoveUp(*caret_row as u16))?;
        }
        queue!(out, Clear(ClearType::FromCursorDown))?;
        write!(out, "{PROMPT}{}", editor.buf.text())?;
        // Text that ends exactly at the last column leaves the terminal's
        // cursor on that row, waiting to wrap. Force the wrap so the cursor
        // is on `end_row`, where the row arithmetic below puts it.
        if end_col == 0 {
            write!(out, " \r")?;
        }

        // Walk from the last written row to the caret row.
        queue!(out, cursor::MoveToColumn(0))?;
        if end_row > new_caret_row {
            queue!(out, cursor::MoveUp((end_row - new_caret_row) as u16))?;
        }
        queue!(out, cursor::MoveToColumn(caret_col as u16))?;
        *caret_row = new_caret_row;
        out.flush()
    }

    /// Leave the prompt: drop to the row after the buffer's last row so the
    /// submitted line stays in the scrollback, then start a fresh line.
    /// `caret_row` is where the last draw left the caret.
    fn finish_line(
        editor: &LineEditor,
        out: &mut impl Write,
        caret_row: usize,
    ) -> std::io::Result<()> {
        let text_width: usize = editor.buf.text().chars().map(char_width).sum();
        let (end_row, end_col) = at(PROMPT.len() + text_width);
        queue!(out, cursor::MoveToColumn(0))?;
        if end_row > caret_row {
            queue!(out, cursor::MoveDown((end_row - caret_row) as u16))?;
        }
        // A line that filled its last row already has the next row under it.
        write!(out, "{}", if end_col == 0 { "\r" } else { "\r\n" })?;
        out.flush()
    }

    pub(super) fn read(editor: &mut LineEditor, out: &mut impl Write) -> Result<Input, String> {
        // Each prompt starts empty; history is what carries over.
        editor.buf.clear();
        let _restore = Restore::enter()?;
        let _ = execute!(out, cursor::Show);

        let mut caret_row = 0usize;
        redraw(editor, out, &mut caret_row).map_err(|e| e.to_string())?;
        loop {
            let ev = match event::read() {
                Ok(ev) => ev,
                Err(e) => return Err(format!("Could not read a key: {e}")),
            };
            let Event::Key(key) = ev else {
                if matches!(ev, Event::Resize(_, _)) {
                    caret_row = 0;
                    redraw(editor, out, &mut caret_row).map_err(|e| e.to_string())?;
                }
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            match map_key(key.code, key.modifiers, editor.buf.is_empty()) {
                Action::Submit => {
                    finish_line(editor, out, caret_row).map_err(|e| e.to_string())?;
                    return Ok(Input::Line(editor.buf.text()));
                }
                Action::Eof => {
                    finish_line(editor, out, caret_row).map_err(|e| e.to_string())?;
                    return Ok(Input::Eof);
                }
                Action::Interrupt => {
                    if editor.buf.is_empty() {
                        write!(out, "^C\r\n").map_err(|e| e.to_string())?;
                        out.flush().map_err(|e| e.to_string())?;
                        return Ok(Input::Interrupt);
                    }
                    editor.buf.clear();
                    redraw(editor, out, &mut caret_row).map_err(|e| e.to_string())?;
                }
                Action::ClearScreen => {
                    queue!(out, Clear(ClearType::All), cursor::MoveTo(0, 0))
                        .map_err(|e| e.to_string())?;
                    caret_row = 0;
                    redraw(editor, out, &mut caret_row).map_err(|e| e.to_string())?;
                }
                action => {
                    editor.apply(action);
                    redraw(editor, out, &mut caret_row).map_err(|e| e.to_string())?;
                }
            }
        }
    }
}
