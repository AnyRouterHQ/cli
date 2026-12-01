//! The line driver, for `TERM=dumb`, `ANYR_TUI=0`, tiny windows and builds
//! without a terminal crate. It prints the screen as numbered lines and reads
//! one typed line per step: `3` is row 3 then Enter, `m3` is row 3 then `m`.

use std::io::{BufRead, Write};

use super::view::view;
use super::{feed, Host, InputField, Key, Launcher, Login, Modal, Msg, Screen};
use crate::term::{Caps, Layout};

pub fn run(
    m: &mut Launcher,
    host: &mut dyn Host,
    caps: Caps,
    cols: usize,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let caps = Caps {
        layout: Layout::Line,
        ..caps
    };
    let io = |e: std::io::Error| format!("Could not use the terminal: {e}");
    loop {
        for msg in host.poll() {
            if let Some(code) = feed(m, host, msg, &mut || {})? {
                return Ok(code);
            }
        }
        // A device login reports its code from a worker; wait a little for
        // it, since a typed line cannot redraw when it arrives.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while m.screen == Screen::Login
            && m.login == Login::Starting
            && std::time::Instant::now() < until
        {
            std::thread::sleep(std::time::Duration::from_millis(100));
            for msg in host.poll() {
                if let Some(code) = feed(m, host, msg, &mut || {})? {
                    return Ok(code);
                }
            }
        }
        let prompt = match &m.modal {
            Some(Modal::Confirm { .. }) => "y/n> ",
            Some(Modal::Input {
                field: InputField::Key,
                ..
            }) => "key> ",
            _ => "> ",
        };
        write!(out, "{}", view(m, &caps, cols, usize::MAX).plain()).map_err(io)?;
        let line = if prompt == "key> " {
            // A pasted key is read with echo off, so it never reaches the screen.
            crate::term::prompt_secret(prompt)?
        } else {
            write!(out, "{prompt}").map_err(io)?;
            out.flush().map_err(io)?;
            let mut line = String::new();
            if input.read_line(&mut line).map_err(io)? == 0 {
                return Ok(0);
            }
            line
        };
        writeln!(out).map_err(io)?;
        for key in keys_for(m, line.trim()) {
            if let Some(code) = feed(m, host, Msg::Key(key), &mut || {})? {
                return Ok(code);
            }
        }
    }
}

/// One typed line as the keys it stands for. A row number moves the cursor
/// first, since a typed line has no arrow keys.
fn keys_for(m: &mut Launcher, line: &str) -> Vec<Key> {
    match &mut m.modal {
        Some(Modal::Input { text, .. }) => {
            *text = line.to_string();
            return vec![Key::Enter];
        }
        Some(Modal::Confirm { .. }) => {
            let yes = line.eq_ignore_ascii_case("y") || line.eq_ignore_ascii_case("yes");
            return vec![if yes { Key::Char('y') } else { Key::Esc }];
        }
        Some(Modal::Help) => return vec![Key::Esc],
        None => {}
    }
    if line.is_empty() {
        return Vec::new();
    }
    if line == "esc" {
        return vec![Key::Esc];
    }
    let split = line
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(line.len());
    let (word, number) = line.split_at(split);
    let row = number
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=m.len()).contains(n));
    let mut chars = word.chars();
    match (chars.next(), chars.next(), number.is_empty(), row) {
        (None, _, false, Some(n)) => {
            m.cursor = n - 1;
            vec![Key::Enter]
        }
        (Some(c), None, false, Some(n)) => {
            m.cursor = n - 1;
            vec![Key::Char(c)]
        }
        (Some(c), None, true, _) => vec![Key::Char(c)],
        _ => {
            m.notice = Some(format!(
                "\"{line}\" is not a row number or a key on this screen."
            ));
            Vec::new()
        }
    }
}
