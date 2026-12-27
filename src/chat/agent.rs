//! The tool-calling half of a chat turn: show each call, ask permission for
//! the ones that change things, run it, show a folded result, and build the
//! `tool` messages that go back to the model.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use super::{tools, ToolCall};
use crate::term;

/// How many request rounds one prompt may take before the loop stops
/// (`--max-turns` changes it).
pub(super) const DEFAULT_MAX_ROUNDS: usize = 25;
/// Tool output longer than this is folded in the terminal (the model still
/// gets all of it).
const FOLD_LINES: usize = 15;

/// Tool use for one session.
pub(super) struct Agent {
    /// `--yolo` / `--auto-approve`: never ask.
    pub yolo: bool,
    /// The user answered `always`.
    always: bool,
    /// Request rounds one prompt may take; `--max-turns`.
    pub max_rounds: usize,
}

#[derive(Debug, PartialEq)]
enum Answer {
    Yes,
    No,
    Always,
    Skip,
}

fn parse_answer(line: &str) -> Answer {
    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Answer::Yes,
        "a" | "always" => Answer::Always,
        "s" | "skip" => Answer::Skip,
        _ => Answer::No,
    }
}

impl Agent {
    pub(super) fn new(yolo: bool, max_rounds: usize) -> Self {
        Agent {
            yolo,
            always: false,
            max_rounds,
        }
    }

    /// The assistant message that carries `calls`, as the API expects it.
    pub(super) fn assistant_message(reply: &str, calls: &[ToolCall]) -> Value {
        json!({
            "role": "assistant",
            "content": if reply.is_empty() { Value::Null } else { json!(reply) },
            "tool_calls": calls.iter().map(|c| json!({
                "type": "function",
                "id": c.id,
                "function": {"name": c.name, "arguments": c.arguments},
            })).collect::<Vec<_>>(),
        })
    }

    /// Run every call and return one `tool` message per call, in order.
    pub(super) fn run_calls(
        &mut self,
        calls: &[ToolCall],
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Vec<Value> {
        calls
            .iter()
            .map(|call| {
                let content = self.run_one(call, input, out);
                json!({"role": "tool", "tool_call_id": call.id, "content": content})
            })
            .collect()
    }

    fn run_one(&mut self, call: &ToolCall, input: &mut dyn BufRead, out: &mut dyn Write) -> String {
        let raw = if call.arguments.trim().is_empty() {
            "{}"
        } else {
            call.arguments.as_str()
        };
        let args: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(
                    out,
                    "{} {}",
                    term::err("⚡"),
                    term::dim(&format!("{}: invalid arguments", call.name))
                );
                return format!(
                    "Error: the arguments of {} are not valid JSON: {e}",
                    call.name
                );
            }
        };
        let _ = writeln!(
            out,
            "⚡ {}: {}",
            call.name,
            tools::summary(&call.name, &args)
        );
        if call.name == "edit_file" {
            if let Some(diff) = tools::diff_preview(&args) {
                for l in diff.lines() {
                    let _ = writeln!(out, "   {}", colour_diff(l));
                }
            }
        }
        if tools::is_mutating(&call.name) && !self.yolo && !self.always {
            let _ = write!(out, "   Run it? [y/N/always/skip]: ");
            let _ = out.flush();
            let mut line = String::new();
            let answer = match input.read_line(&mut line) {
                Ok(n) if n > 0 => parse_answer(&line),
                _ => Answer::No,
            };
            match answer {
                Answer::Yes => {}
                Answer::Always => self.always = true,
                Answer::No => {
                    let _ = writeln!(out, "   {}", term::dim("aborted"));
                    return "Command aborted by user".into();
                }
                Answer::Skip => {
                    let _ = writeln!(out, "   {}", term::dim("skipped"));
                    return "Tool call skipped by user".into();
                }
            }
        }
        match tools::run(&call.name, &args) {
            Ok(text) => {
                show_result(out, &call.name, &text);
                text
            }
            Err(e) => {
                let _ = writeln!(
                    out,
                    "   {} {}",
                    term::err("error:"),
                    term::dim(&crate::exit::visible(&e))
                );
                format!("Error: {e}")
            }
        }
    }
}

fn colour_diff(line: &str) -> String {
    match line.chars().next() {
        Some('-') => term::err(line),
        Some('+') => term::ok(line),
        _ => term::dim(line),
    }
}

fn show_result(out: &mut dyn Write, name: &str, text: &str) {
    let lines = text.lines().count();
    match name {
        "read_file" => {
            let _ = writeln!(out, "   ↳ read {lines} lines");
        }
        "write_file" | "edit_file" => {
            let _ = writeln!(out, "   ↳ {text}");
        }
        _ => {
            let (shown, folded) = tools::fold(text, FOLD_LINES);
            let title = match text.lines().next().and_then(|l| l.strip_prefix("exit: ")) {
                Some(code) => format!("Output (exit: {code}, {lines} lines)"),
                None => format!("Output ({lines} lines)"),
            };
            let _ = writeln!(out, "   ┌── {title} ──");
            for l in shown.lines() {
                let _ = writeln!(out, "   │ {l}");
            }
            let tail = if folded > 0 {
                format!(
                    "(folded {folded} lines; captured {})",
                    human_bytes(text.len())
                )
            } else {
                String::new()
            };
            let _ = writeln!(out, "   └── {tail}");
        }
    }
}

fn human_bytes(n: usize) -> String {
    if n >= 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: &str) -> ToolCall {
        ToolCall {
            id: "c1".into(),
            name: name.into(),
            arguments: args.into(),
        }
    }

    fn run(agent: &mut Agent, c: ToolCall, answer: &str) -> (String, String) {
        let mut out = Vec::new();
        let msgs = agent.run_calls(&[c], &mut answer.as_bytes(), &mut out);
        assert_eq!(msgs[0]["tool_call_id"], "c1");
        (
            msgs[0]["content"].as_str().unwrap().to_string(),
            String::from_utf8(out).unwrap(),
        )
    }

    #[test]
    fn a_mutating_call_the_user_refuses_never_runs_and_the_model_is_told() {
        let dir = crate::test_dir::TestDir::new("anyr-agent-no");
        let path = dir.join("f.txt");
        let args = json!({"path": path, "content": "x"}).to_string();
        let (content, _) = run(
            &mut Agent::new(false, DEFAULT_MAX_ROUNDS),
            call("write_file", &args),
            "n\n",
        );
        assert_eq!(content, "Command aborted by user");
        assert!(!path.exists());
        let (content, _) = run(
            &mut Agent::new(false, DEFAULT_MAX_ROUNDS),
            call("write_file", &args),
            "",
        );
        assert_eq!(
            content, "Command aborted by user",
            "EOF at the prompt refuses"
        );
    }

    #[test]
    fn skip_and_always_are_different_answers() {
        let (content, _) = run(
            &mut Agent::new(false, DEFAULT_MAX_ROUNDS),
            call("bash", r#"{"command":"true"}"#),
            "skip\n",
        );
        assert_eq!(content, "Tool call skipped by user");
        let mut agent = Agent::new(false, DEFAULT_MAX_ROUNDS);
        let (content, _) = run(
            &mut agent,
            call("bash", r#"{"command":"echo hi"}"#),
            "always\n",
        );
        assert!(content.contains("hi"));
        // Approved for the session: the next call needs no answer at all.
        let (content, _) = run(&mut agent, call("bash", r#"{"command":"echo again"}"#), "");
        assert!(content.contains("again"));
    }

    #[test]
    fn read_only_tools_and_yolo_never_prompt() {
        let (content, out) = run(
            &mut Agent::new(false, DEFAULT_MAX_ROUNDS),
            call("list_dir", r#"{"path":"src/chat"}"#),
            "",
        );
        assert!(content.contains("agent.rs") && !out.contains("[y/N"));
        let (content, out) = run(
            &mut Agent::new(true, DEFAULT_MAX_ROUNDS),
            call("bash", r#"{"command":"echo go"}"#),
            "",
        );
        assert!(content.contains("go") && !out.contains("[y/N"));
    }

    #[test]
    fn bad_arguments_come_back_as_a_tool_error_not_a_crash() {
        let (content, _) = run(
            &mut Agent::new(true, DEFAULT_MAX_ROUNDS),
            call("bash", "{not json"),
            "",
        );
        assert!(content.starts_with("Error: the arguments of bash are not valid JSON"));
    }

    #[test]
    fn long_output_is_folded_on_screen_but_whole_for_the_model() {
        let (content, out) = run(
            &mut Agent::new(true, DEFAULT_MAX_ROUNDS),
            call("bash", r#"{"command":"seq 1 100"}"#),
            "",
        );
        assert!(content.contains("\n100"));
        assert!(
            out.contains("lines folded") && !out.contains("│ 50\n"),
            "{out}"
        );
    }

    #[test]
    fn the_assistant_message_carries_the_calls_with_null_content() {
        let m = Agent::assistant_message("", &[call("bash", "{}")]);
        assert!(m["content"].is_null());
        assert_eq!(m["tool_calls"][0]["function"]["name"], "bash");
        assert_eq!(m["tool_calls"][0]["id"], "c1");
    }
}
