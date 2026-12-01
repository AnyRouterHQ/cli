//! Reading one line at the `anyr chat` prompt.

use std::io::{BufRead, Write};

/// What the prompt produced.
pub(crate) enum Input {
    /// A submitted line (may be empty: the caller decides what that means).
    Line(String),
    /// EOF: Ctrl-D, or the input stream ended.
    Eof,
}

/// Prompt prefix.
pub(crate) const PROMPT: &str = "> ";

/// Read one submitted line from the terminal or a pipe.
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
