//! The line driver, for `TERM=dumb`, `ANYR_TUI=0`, tiny windows and builds
//! without a terminal crate. It prints the screen as numbered lines and reads
//! one typed line per step: `3` is row 3 then Enter, `m3` is row 3 then `m`.

use std::io::{BufRead, Write};

use super::view::view;
use super::{feed, Host, InputField, Key, Launcher, Login, Modal, Msg, Remote, Screen};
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
    let mut first = true;
    loop {
        for msg in host.poll() {
            if let Some(code) = feed(m, host, msg, &mut || {})? {
                return Ok(code);
            }
        }
        // The first screen names the account and its credits, which arrive
        // from a worker; a typed line cannot redraw them in later, so wait a
        // moment before the first print rather than show a half-filled header.
        if std::mem::take(&mut first) {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while m.facts.signed_in
                && m.credits == Remote::Loading
                && std::time::Instant::now() < until
            {
                std::thread::sleep(std::time::Duration::from_millis(25));
                for msg in host.poll() {
                    if let Some(code) = feed(m, host, msg, &mut || {})? {
                        return Ok(code);
                    }
                }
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
        Some(Modal::Help { .. }) => return vec![Key::Esc],
        Some(Modal::Pick { options, at }) => {
            // A typed line names the row to take; anything else leaves.
            return match line.parse::<usize>() {
                Ok(n) if (1..=options.len()).contains(&n) => {
                    *at = n - 1;
                    vec![Key::Enter]
                }
                _ => vec![Key::Esc],
            };
        }
        None => {}
    }
    // WHY: a typed line has no Enter key; an empty line is the Enter of the
    // sign-in screen, whose "try again" has no row number to type.
    if line.is_empty() {
        return if m.screen == Screen::Login {
            vec![Key::Enter]
        } else {
            Vec::new()
        };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::frames::fixture;
    use crate::launcher::{Effect, Flow};

    /// Reports credits on its second poll, like a lookup that takes a moment.
    struct Slow(usize);

    impl Host for Slow {
        fn run(&mut self, _: Effect) -> Result<Flow, String> {
            Ok(Flow::Continue(Vec::new()))
        }

        fn poll(&mut self) -> Vec<Msg> {
            self.0 += 1;
            if self.0 == 3 {
                vec![Msg::Credits(Remote::Ready("$5.00".into()))]
            } else {
                Vec::new()
            }
        }
    }

    fn run_typed(input: &str) -> String {
        let mut m = fixture(true);
        m.credits = Remote::Loading;
        let caps = Caps::detect(&Default::default(), true, 80, 24);
        let mut out = Vec::new();
        let code = run(
            &mut m,
            &mut Slow(0),
            caps,
            80,
            &mut input.as_bytes(),
            &mut out,
        )
        .unwrap();
        assert_eq!(code, 0);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn the_first_screen_waits_a_moment_for_the_credits() {
        // WHY: a typed line cannot redraw, so a header printed before the
        // lookup ends would stay "..." until the user typed something.
        let out = run_typed("q\n");
        let first = out.split("> ").next().unwrap();
        assert!(first.contains("$5.00 credits"), "{first}");
    }

    #[test]
    fn a_typed_row_number_acts_on_the_row_printed_with_it() {
        // WHY: the numbers skip the dividers; typing one must reach the row
        // printed next to it, or "6" would launch a hidden agent.
        let out = run_typed("");
        let toggle = out
            .lines()
            .find(|l| l.contains("not installed"))
            .and_then(|l| l.split_whitespace().next())
            .unwrap()
            .to_string();
        let out = run_typed(&format!("{toggle}\nq\n"));
        let second = out.split("\n> \n").nth(1).unwrap();
        assert!(second.contains("hide not installed"), "{second}");
        assert!(second.contains("kilo"), "{second}");
    }

    #[test]
    fn an_empty_line_is_enter_on_the_sign_in_screen_and_its_footer_says_so() {
        // WHY: after a failed device start the footer said "number try again",
        // "1" was refused and an empty line did nothing, so no typed line
        // could try again.
        let mut m = fixture(false);
        m.screen = Screen::Login;
        m.login = Login::Failed("The gateway answered 500.".into());
        assert_eq!(keys_for(&mut m, ""), vec![Key::Enter]);
        let caps = Caps::detect(&Default::default(), true, 80, 24);
        let caps = Caps {
            layout: Layout::Line,
            ..caps
        };
        let shown = view(&m, &caps, 80, usize::MAX).plain();
        assert!(shown.contains("enter try again"), "{shown}");
        assert!(!shown.contains("number try again"), "{shown}");
        let mut home = fixture(true);
        assert_eq!(
            keys_for(&mut home, ""),
            Vec::<Key>::new(),
            "Home ignores it"
        );
    }

    #[test]
    fn the_default_agent_picker_takes_a_row_number_in_a_typed_line() {
        let mut m = fixture(true);
        m.modal = Some(Modal::Pick {
            options: vec![None, Some("claude".into()), Some("opencode".into())],
            at: 0,
        });
        assert_eq!(keys_for(&mut m, "3"), vec![Key::Enter]);
        assert!(matches!(m.modal, Some(Modal::Pick { at: 2, .. })));
        assert_eq!(keys_for(&mut m, "9"), vec![Key::Esc]);
    }

    #[test]
    fn the_key_overlay_of_a_typed_line_names_no_arrow_keys() {
        let out = run_typed("?\n\nq\n");
        assert!(out.contains("keys"), "{out}");
        assert!(!out.contains("move"), "a typed line has no arrows:\n{out}");
    }
}
