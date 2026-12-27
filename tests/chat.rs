//! `anyr chat` for scripts: `--json`, `--no-stream`, stdin, exit codes.

mod common;
use common::{run, serve};
use serde_json::Value;

const COMPLETION: &str = r#"{"id":"chatcmpl-1","model":"z-ai/glm-4.7-flash",
 "anyrouter_metadata":{"requestId":"req_abc"},
 "choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],
 "usage":{"prompt_tokens":5,"completion_tokens":1}}"#;

#[test]
fn json_sends_one_non_stream_request_and_prints_one_object() {
    let (base, rx) = serve(vec![(200, COMPLETION.into())]);
    let (code, out, err) = run(
        &base,
        &[
            "chat",
            "Reply with ok",
            "--model",
            "z-ai/glm-4.7-flash",
            "--json",
        ],
        None,
    );
    assert_eq!(code, 0, "{err}");
    let seen = rx.recv().unwrap();
    assert_eq!(seen.path, "/api/v1/chat/completions");
    let body: Value = serde_json::from_str(&seen.body).unwrap();
    assert_eq!(body["stream"], false);
    assert_eq!(body["messages"][0]["content"], "Reply with ok");
    let v: Value = common::data(&out);
    // WHY: `id` is what `anyr generation <id>` takes, so a script can chain them.
    assert_eq!(v["id"], "req_abc");
    assert_eq!(v["content"], "ok");
    assert_eq!(v["finish_reason"], "stop");
    assert_eq!(v["usage"]["completion_tokens"], 1);
    assert_eq!(v["model"], "z-ai/glm-4.7-flash");
    // WHY: scripts read latency from `timing`; a non-stream reply has no
    // first-token time to report, so the key must be absent, not zero.
    assert!(v["timing"]["total_ms"].is_u64(), "{v}");
    assert!(v["timing"].get("ttft_ms").is_none(), "{v}");
}

#[test]
fn no_stream_prints_only_the_answer() {
    let (base, rx) = serve(vec![(200, COMPLETION.into())]);
    let (code, out, _) = run(&base, &["chat", "hi", "--no-stream"], None);
    assert_eq!(code, 0);
    assert_eq!(out, "ok\n");
    let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert_eq!(body["stream"], false);
}

#[test]
fn a_dash_appends_piped_stdin_to_the_prompt() {
    let (base, rx) = serve(vec![(200, COMPLETION.into())]);
    let (code, _, err) = run(
        &base,
        &["chat", "Review this", "-", "--json"],
        Some("+ added line\n"),
    );
    assert_eq!(code, 0, "{err}");
    let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["content"], "Review this + added line");
}

#[test]
fn piped_stdin_alone_is_the_prompt() {
    let (base, rx) = serve(vec![(200, COMPLETION.into())]);
    let (code, _, err) = run(&base, &["chat", "--json"], Some("from stdin\n"));
    assert_eq!(code, 0, "{err}");
    let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert_eq!(body["messages"][0]["content"], "from stdin");
}

#[test]
fn failures_map_to_exit_codes_and_json_errors() {
    for (status, code, name) in [
        (401, 3, "not_signed_in"),
        (404, 1, "not_found"),
        (429, 6, "rate_limited"),
    ] {
        let (base, _rx) = serve(vec![(status, r#"{"error":{"message":"nope"}}"#.into())]);
        let (got, out, err) = run(&base, &["chat", "hi", "--json"], None);
        assert_eq!(got, code, "HTTP {status}: {err}");
        let v: Value = common::failure(&out);
        assert_eq!(v["error"]["code"], name);
        assert_eq!(v["error"]["exit"], code);
        assert!(v["error"]["message"].as_str().unwrap().contains("nope"));
    }
}

#[test]
fn empty_input_is_a_usage_error_and_sends_nothing() {
    let (base, rx) = serve(vec![(200, COMPLETION.into())]);
    let (code, _, err) = run(&base, &["chat", "--json"], None);
    assert_eq!(code, 2, "{err}");
    assert!(rx
        .recv_timeout(std::time::Duration::from_millis(300))
        .is_err());
}

#[test]
fn a_server_error_that_echoes_the_key_is_masked() {
    // WHY: gateways echo the rejected Authorization value back; stderr lands in
    // CI logs and screenshots, so the raw key must never reach it.
    let key = "sk-ar-v1-abcdefghijklmnop1234567890";
    let body = format!(r#"{{"error":{{"message":"Invalid key {key} for request"}}}}"#);
    let (base, _rx) = serve(vec![(401, body)]);
    let (_, out, err) = run(&base, &["chat", "hi", "--no-stream"], None);
    assert!(!err.contains("abcdefghijklmnop1234567890"), "{err}");
    assert!(!out.contains("abcdefghijklmnop1234567890"), "{out}");
}

mod stream {
    use super::common::KEY;
    use super::{serve, COMPLETION};
    use serde_json::Value;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    const CHUNK_A: &str =
        r#"data: {"id":"gen-1","model":"cohere/x","choices":[{"delta":{"content":"AAA"}}]}"#;
    const CHUNK_B: &str =
        r#"data: {"id":"gen-1","model":"cohere/x","choices":[{"delta":{"content":"BBB"}}]}"#;
    /// A streamed reply that says "ok" (the `COMPLETION` body above is not SSE, so
    /// streaming it yields an empty answer).
    const SSE_OK: &str =
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
    const USAGE: &str = r#"data: {"id":"gen-1","model":"cohere/x","choices":[{"delta":{"content":""},"finish_reason":"stop"}],"usage":{"prompt_tokens":7,"completion_tokens":11,"cost":0.0005}}"#;
    const META: &str = r#"data: {"id":"req_abcdef0123456789","model":"cohere/x","choices":[],"anyrouter_metadata":{"requestId":"req_abcdef0123456789"}}"#;

    /// Serves one SSE reply: sends the first chunk, then waits for `release`
    /// before sending the rest. The request body goes out on `seen`.
    fn serve_sse() -> (String, mpsc::Sender<()>, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (seen_tx, seen_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0u8; len];
            r.read_exact(&mut body).unwrap();
            seen_tx.send(String::from_utf8(body).unwrap()).unwrap();
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nx-request-id: req_hdr\r\nConnection: close\r\n\r\n";
            s.write_all(head.as_bytes()).unwrap();
            s.write_all(format!("{CHUNK_A}\n\n").as_bytes()).unwrap();
            s.flush().unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
            let rest = format!("{CHUNK_B}\n\n{USAGE}\n\n{META}\n\ndata: [DONE]\n\n");
            let _ = s.write_all(rest.as_bytes());
        });
        (base, release_tx, seen_rx)
    }

    fn spawn(base: &str, stdout: Stdio, stderr: Stdio, extra: &[&str]) -> Child {
        Command::new(env!("CARGO_BIN_EXE_anyr"))
            .env("ANYR_NO_UPDATE", "1")
            .env("NO_COLOR", "1")
            .env("ANYROUTER_API_KEY", KEY)
            .env(
                "ANYROUTER_HOME",
                std::env::temp_dir().join("anyr-common-test-empty"),
            )
            .args(["chat", "hi", "--model", "z-ai/glm-4.7-flash"])
            .args(extra)
            .args(["--base-url", base])
            .stdout(stdout)
            .stderr(stderr)
            .stdin(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn deltas_reach_a_pipe_before_the_stream_ends_and_no_footer_is_added() {
        let (base, release, seen) = serve_sse();
        let mut child = spawn(&base, Stdio::piped(), Stdio::piped(), &[]);
        let body: Value = serde_json::from_str(&seen.recv().unwrap()).unwrap();
        // WHY: usage only arrives on a stream when the request asks for it.
        assert_eq!(body["stream_options"]["include_usage"], true);
        let mut out = child.stdout.take().unwrap();
        let mut first = [0u8; 3];
        // The server is still holding the rest back, so this only returns if
        // the CLI flushed the first delta on its own.
        out.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"AAA");
        release.send(()).unwrap();
        let mut rest = String::new();
        out.read_to_string(&mut rest).unwrap();
        // WHY: a pipe is a script; extra lines would corrupt what it parses.
        assert_eq!(rest, "BBB\n");
        let mut err = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .unwrap();
        assert!(child.wait().unwrap().success(), "{err}");
        assert!(!err.contains("tokens"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_terminal_gets_one_footer_from_the_final_usage_chunk() {
        let (base, release, _seen) = serve_sse();
        release.send(()).unwrap();
        let (master, slave) = pty();
        // The footer needs both stdout and stderr on the terminal.
        let mut child = spawn(
            &base,
            Stdio::from(slave.try_clone().unwrap()),
            Stdio::from(slave),
            &[],
        );
        let mut text = String::new();
        let mut f = std::fs::File::from(master);
        let _ = f.read_to_string(&mut text);
        assert!(child.wait().unwrap().success());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "AAABBB", "{text:?}");
        let footer = lines[1];
        for want in [
            "cohere/x",
            "7→11 tokens",
            "first token",
            "$0.0005",
            "req_abcdef01",
        ] {
            assert!(footer.contains(want), "{want} missing in {footer:?}");
        }
        assert_eq!(lines.len(), 2, "{text:?}");
    }

    #[cfg(unix)]
    #[test]
    fn quiet_on_a_terminal_prints_no_footer() {
        let (base, release, _seen) = serve_sse();
        release.send(()).unwrap();
        let (master, slave) = pty();
        let mut child = spawn(&base, Stdio::from(slave), Stdio::piped(), &["--quiet"]);
        let mut text = String::new();
        let _ = std::fs::File::from(master).read_to_string(&mut text);
        assert!(child.wait().unwrap().success());
        assert_eq!(text.trim_end(), "AAABBB");
    }

    #[cfg(unix)]
    #[test]
    fn a_narrow_terminal_gets_a_footer_that_fits_one_row() {
        let (base, release, _seen) = serve_sse();
        release.send(()).unwrap();
        let (master, slave) = pty();
        resize(&master, 30);
        let mut child = spawn(
            &base,
            Stdio::from(slave.try_clone().unwrap()),
            Stdio::from(slave),
            &[],
        );
        let mut text = String::new();
        let _ = std::fs::File::from(master).read_to_string(&mut text);
        assert!(child.wait().unwrap().success());
        let lines: Vec<&str> = text.lines().collect();
        // WHY: a wrapped footer would take two rows, and the erase removes one.
        assert_eq!(lines.len(), 2, "{text:?}");
        assert!(lines[1].chars().count() <= 29, "{:?}", lines[1]);
        assert!(lines[1].starts_with("cohere/x"), "{:?}", lines[1]);
    }

    #[cfg(unix)]
    #[test]
    fn stdout_on_a_terminal_with_stderr_redirected_gets_no_footer() {
        let (base, release, _seen) = serve_sse();
        release.send(()).unwrap();
        let (master, slave) = pty();
        let mut child = spawn(&base, Stdio::from(slave), Stdio::piped(), &[]);
        let mut text = String::new();
        let _ = std::fs::File::from(master).read_to_string(&mut text);
        assert!(child.wait().unwrap().success());
        assert_eq!(text.trim_end(), "AAABBB");
    }

    /// An interactive session on one pty: stdin, stdout and stderr are the
    /// terminal. Everything the child writes is collected for inspection.
    #[cfg(unix)]
    struct Repl {
        child: Child,
        input: std::fs::File,
        output: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        drained: mpsc::Receiver<()>,
    }

    #[cfg(unix)]
    impl Repl {
        fn start(base: &str) -> Repl {
            Repl::start_with(base, 120, &[], &[])
        }

        /// A REPL on a `cols`-wide pty. `envs` replace the defaults, so a test
        /// can give it a home with a config file or no API key at all; `args`
        /// follow `chat --model z-ai/glm-4.7-flash`.
        fn start_with(base: &str, cols: u16, args: &[&str], envs: &[(&str, &str)]) -> Repl {
            let (master, slave) = pty();
            resize(&master, cols);
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
            cmd.env("ANYR_NO_UPDATE", "1")
                .env("NO_COLOR", "1")
                .env("ANYROUTER_API_KEY", KEY)
                .env(
                    "ANYROUTER_HOME",
                    std::env::temp_dir().join("anyr-common-test-empty"),
                );
            for (k, v) in envs {
                if v.is_empty() {
                    cmd.env_remove(k);
                } else {
                    cmd.env(k, v);
                }
            }
            let child = cmd
                .args(["chat", "--model", "z-ai/glm-4.7-flash"])
                .args(args)
                .args(["--base-url", base])
                .stdin(Stdio::from(slave.try_clone().unwrap()))
                .stdout(Stdio::from(slave.try_clone().unwrap()))
                .stderr(Stdio::from(slave))
                .spawn()
                .unwrap();
            let input = std::fs::File::from(master);
            let mut reader = input.try_clone().unwrap();
            let output = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink = output.clone();
            let (drained_tx, drained) = mpsc::channel();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n @ 1..) = reader.read(&mut buf) {
                    sink.lock().unwrap().extend_from_slice(&buf[..n]);
                }
                let _ = drained_tx.send(());
            });
            Repl {
                child,
                input,
                output,
                drained,
            }
        }

        /// Wait for the child to exit, then for the reader to drain the pty.
        /// The child's last writes can still sit in the pty buffer after it
        /// exits, so reading the text before EOF can miss the footer.
        fn finish(&mut self) -> std::process::ExitStatus {
            let status = self.child.wait().unwrap();
            if self.drained.recv_timeout(Duration::from_secs(10)).is_err() {
                panic!("pty never reached EOF: {:?}", self.text());
            }
            status
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
        }

        /// What a terminal `cols` wide would show of everything written so far.
        fn screen(&self, cols: u16) -> String {
            let mut parser = vt100::Parser::new(40, cols, 0);
            parser.process(&self.output.lock().unwrap());
            parser.screen().contents()
        }

        fn send(&mut self, s: &str) {
            self.input.write_all(s.as_bytes()).unwrap();
        }

        /// Wait until `needle` shows up after byte `from`; returns the index
        /// just past it.
        fn wait_for(&self, needle: &str, from: usize) -> usize {
            for _ in 0..200 {
                let t = self.text();
                if let Some(i) = t.get(from..).and_then(|rest| rest.find(needle)) {
                    return from + i + needle.len();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("never saw {needle:?} in {:?}", self.text());
        }
    }

    #[cfg(unix)]
    const ERASE_LINE: &str = "\x1b[M";

    #[cfg(unix)]
    #[test]
    fn typing_ahead_during_a_reply_keeps_the_footer_instead_of_erasing() {
        let (base, release, _seen) = serve_sse();
        let mut repl = Repl::start(&base);
        let at = repl.wait_for("> ", 0);
        repl.send("hi\n");
        let at = repl.wait_for("AAA", at);
        // Typed while the reply is still streaming; its echo is on screen.
        repl.send("next\n/exit\n");
        repl.wait_for("next\r\n/exit\r\n", at);
        release.send(()).unwrap();
        assert!(repl.finish().success());
        let text = repl.text();
        // The echo of the typed lines lands inside the reply, untouched.
        assert!(text.contains("AAAnext\r\n/exit\r\nBBB"), "{text:?}");
        assert!(text.contains("req_abcdef01"), "{text:?}");
        // WHY: erasing now would delete a line of the reply or the typed text.
        assert!(!text.contains(ERASE_LINE), "{text:?}");
    }

    #[cfg(unix)]
    #[test]
    fn the_footer_is_erased_when_the_next_prompt_is_typed_after_the_reply() {
        let (base, release, _seen) = serve_sse();
        release.send(()).unwrap();
        let mut repl = Repl::start(&base);
        let at = repl.wait_for("> ", 0);
        repl.send("hi\n");
        let at = repl.wait_for("req_abcdef01", at);
        // Only type once the next prompt is up, so nothing is queued.
        let at = repl.wait_for("> ", at);
        let _ = at;
        repl.send("/exit\n");
        assert!(repl.finish().success());
        assert!(repl.text().contains(ERASE_LINE), "{:?}", repl.text());
    }

    /// A REPL that talks to a server which answers every turn the same way,
    /// so slash-command and editing tests need no SSE choreography.
    #[cfg(unix)]
    fn repl_answering(base: &str) -> Repl {
        let repl = Repl::start(base);
        repl.wait_for("> ", 0);
        repl
    }

    #[cfg(unix)]
    #[test]
    fn the_prompt_accepts_editing_keys_and_submits_the_edited_line() {
        let (base, _rx) = serve(vec![(200, COMPLETION.into()), (200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        // Type "hxllo", jump to the start, step past `h`, delete the `x`,
        // then type `e` -> "hello".
        repl.send("hxllo");
        repl.wait_for("hxllo", 0);
        repl.send("\x01"); // Ctrl-A -> Home
        repl.send("\x1b[C"); // Right, now between `h` and `x`
        repl.send("\x1b[3~"); // Delete removes `x`
        repl.send("e");
        repl.wait_for("hello", 0);
        repl.send("\n");
        // The server saw exactly the edited text.
        let seen = _rx.recv().unwrap();
        let body: Value = serde_json::from_str(&seen.body).unwrap();
        assert_eq!(body["messages"][0]["content"], "hello", "{body}");
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    /// Esc is its own key when nothing follows it in that read. The next letter
    /// is typed, and a later Left still moves. Swallowing the next byte would
    /// drop the letter or paint the arrow as text.
    #[cfg(unix)]
    #[test]
    fn esc_then_a_letter_is_typed_and_left_still_moves() {
        let (base, rx) = serve(vec![(200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        repl.send("hi");
        let at = repl.wait_for("> hi", 0);
        // A second write, after the first Esc has been read on its own. One
        // write of Esc plus "!" is Alt-!, which both builds ignore.
        repl.send("\x1b");
        std::thread::sleep(Duration::from_millis(200));
        repl.send("!");
        let at = repl.wait_for("> hi!", at);
        repl.send("\x1b[D");
        // The redraw after Left writes the same letters again. The next
        // character must land before the bang, not after it and not as "[D".
        let at = repl.wait_for("> hi!", at);
        repl.send("X");
        repl.wait_for("> hiX!", at);
        repl.send("\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["messages"][0]["content"], "hiX!", "{body}");
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn ctrl_a_ctrl_e_and_word_chords_edit_the_prompt() {
        let (base, rx) = serve(vec![(200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        // "hello world", Ctrl-A to start, Alt-F twice to jump past both
        // words, then insert a marker at the end.
        repl.send("hello world");
        repl.wait_for("hello world", 0);
        repl.send("\x01"); // Ctrl-A -> Home
        repl.send("\x1bf"); // Alt-F -> forward a word
        repl.send("\x1bf"); // Alt-F -> forward a word (now at the end)
        repl.send("!");
        repl.wait_for("hello world!", 0);
        // Ctrl-W deletes the `world!` word, leaving "hello " (trimmed on send).
        repl.send("\x17");
        repl.wait_for("hello", 0);
        repl.send("\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["messages"][0]["content"], "hello", "{body}");
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn a_wrapped_prompt_redraws_in_place_and_leaves_the_text_above_alone() {
        let (base, rx) = serve(vec![(200, COMPLETION.into())]);
        let mut repl = Repl::start_with(&base, 20, &[], &[]);
        repl.wait_for("> ", 0);
        let typed = "abcdefghij klmnopqrst uvwxyz";
        repl.send(typed);
        repl.wait_for("uvwxyz", 0);
        // Ctrl-A puts the caret back on the first row of a two-row prompt; the
        // next redraw must start from there, not from the last row.
        repl.send("\x01");
        repl.send("X");
        repl.wait_for("Xabc", 0);
        repl.send("\x05"); // Ctrl-E
        repl.send("Y");
        repl.wait_for("xyzY", 0);
        repl.send("\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["messages"][0]["content"], format!("X{typed}Y"));
        // The reply, then the next prompt: the turn is over.
        let replied = repl.wait_for("ok\r\n", 0);
        repl.wait_for("> ", replied);
        let screen = repl.screen(20);
        assert!(
            screen.starts_with("z-ai/glm-4.7-flash"),
            "the banner above the prompt survived: {screen:?}"
        );
        assert!(
            screen.replace('\n', "").contains("Ctrl-D to quit)"),
            "the last row of the banner survived: {screen:?}"
        );
        assert_eq!(
            screen.replace('\n', "").matches("Xabcdefghij").count(),
            1,
            "the submitted line is on screen once: {screen:?}"
        );
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn up_and_down_recall_previous_prompts() {
        let (base, rx) = serve(vec![(200, COMPLETION.into()), (200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        repl.send("first prompt\n");
        let at = repl.wait_for("first prompt", 0);
        let _ = at;
        let _ = rx.recv().unwrap();
        let at = repl.wait_for("> ", 0);
        // Up recalls "first prompt"; Enter sends it again.
        repl.send("\x1b[A");
        repl.wait_for("first prompt", at);
        repl.send("\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["messages"][0]["content"], "first prompt");
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn slash_help_lists_commands_without_talking_to_the_model() {
        let (base, rx) = serve(vec![]);
        let mut repl = repl_answering(&base);
        repl.send("/help\n");
        let at = repl.wait_for("Commands:", 0);
        for name in [
            "/model",
            "/reasoning",
            "/login",
            "/footer",
            "/usage",
            "/exit",
        ] {
            repl.wait_for(name, at);
        }
        // Nothing reached the server.
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "a slash command must not call the model"
        );
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn the_bare_words_exit_and_quit_still_leave() {
        let (base, rx) = serve(vec![]);
        for word in ["exit", "quit"] {
            let mut repl = repl_answering(&base);
            repl.send(&format!("{word}\n"));
            assert!(repl.finish().success());
        }
        assert!(
            rx.try_recv().is_err(),
            "the words are not sent to the model"
        );
    }

    #[cfg(unix)]
    #[test]
    fn slash_model_switches_without_dropping_the_conversation() {
        let (base, rx) = serve(vec![(200, COMPLETION.into()), (200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        repl.send("hi\n");
        let _ = rx.recv().unwrap();
        let at = repl.wait_for("> ", 0);
        repl.send("/model some/other-model\n");
        repl.wait_for("Switched model to some/other-model", at);
        let at = repl.text().len();
        repl.send("second\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["model"], "some/other-model");
        // The first user turn is still in the history.
        assert_eq!(body["messages"][0]["content"], "hi", "{body}");
        assert_eq!(body["messages"].as_array().unwrap().len(), 3, "{body}");
        let _ = at;
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn slash_usage_and_footer_are_answered_locally() {
        let (base, rx) = serve(vec![(200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        repl.send("hi\n");
        let _ = rx.recv().unwrap();
        let at = repl.wait_for("> ", 0);
        repl.send("/usage\n");
        let at = repl.wait_for("1 turn", at);
        repl.send("/footer persistent\n");
        let at = repl.wait_for("Footer set to persistent", at);
        repl.send("/footer\n");
        repl.wait_for("Footer: persistent", at);
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "local commands must not call the model"
        );
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn ctrl_c_clears_the_line_and_a_second_one_on_an_empty_prompt_exits() {
        let (base, rx) = serve(vec![(200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        repl.send("draft");
        repl.wait_for("draft", 0);
        repl.send("\x03"); // clears the draft, keeps the session
        repl.send("kept\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["messages"][0]["content"], "kept", "{body}");
        let at = repl.wait_for("req_", 0);
        let at = repl.wait_for("> ", at);
        repl.send("\x03");
        let at = repl.wait_for("press Ctrl-C again", at);
        repl.send("\x03");
        repl.wait_for("^C", at);
        assert!(repl.finish().success());
    }

    /// WHY: with `nohup`, or on a terminal that is not the controlling one, a
    /// closed terminal sends no SIGHUP. The prompt then read end-of-input in a
    /// loop, and an orphan `anyr chat` kept a CPU core busy for good.
    #[cfg(unix)]
    #[test]
    fn a_terminal_that_goes_away_without_a_hangup_signal_ends_the_chat() {
        let (master, slave) = pty();
        let mut child = Command::new(env!("CARGO_BIN_EXE_anyr"))
            .env("ANYR_NO_UPDATE", "1")
            .env("NO_COLOR", "1")
            .env("ANYROUTER_API_KEY", KEY)
            .env(
                "ANYROUTER_HOME",
                std::env::temp_dir().join("anyr-common-test-empty"),
            )
            .args(["chat", "--model", "z-ai/glm-4.7-flash"])
            .args(["--base-url", "http://127.0.0.1:9"])
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .spawn()
            .unwrap();
        let mut terminal = std::fs::File::from(master);
        let (mut seen, mut buf) = (Vec::new(), [0u8; 4096]);
        while !String::from_utf8_lossy(&seen).contains("> ") {
            let n = terminal.read(&mut buf).unwrap();
            seen.extend_from_slice(&buf[..n]);
        }
        // An echoed key means the prompt is reading, not still starting up.
        terminal.write_all(b"x").unwrap();
        while !String::from_utf8_lossy(&seen).contains("> x") {
            let n = terminal.read(&mut buf).unwrap();
            seen.extend_from_slice(&buf[..n]);
        }
        drop(terminal);
        for _ in 0..100 {
            if child.try_wait().unwrap().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        panic!("anyr chat still runs 10 s after its terminal closed");
    }

    #[cfg(unix)]
    #[test]
    fn a_line_typed_between_two_ctrl_cs_resets_the_exit_warning() {
        let (base, rx) = serve(vec![(200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        repl.send("\x03");
        let at = repl.wait_for("press Ctrl-C again", 0);
        repl.send("again\n");
        let _ = rx.recv().unwrap();
        let at = repl.wait_for("req_", at);
        let at = repl.wait_for("> ", at);
        repl.send("\x03");
        repl.wait_for("press Ctrl-C again", at);
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    fn config_home(key: Option<&str>) -> (super::common::TempDir, std::path::PathBuf) {
        let home = super::common::unique_temp_dir("anyr-chat-home");
        let cfg = home.join("config.yaml");
        let stored = key.map_or(String::new(), |k| format!("    api_key: {k}\n"));
        std::fs::write(
            &cfg,
            format!("active_profile: default\nprofiles:\n  default:\n{stored}    default_model: stored/model\n"),
        )
        .unwrap();
        (home, cfg)
    }

    #[cfg(unix)]
    #[test]
    fn slash_whoami_masks_the_key_and_logout_forgets_it_until_login() {
        let base = super::common::serve_routes(vec![(
            "/api/v1/me",
            200,
            r#"{"id":"u1","email":"me@example.com","balance":133.83}"#.into(),
        )]);
        let key = "sk-ar-v1-abcdefghijklmnopqrstuvwxyz0123";
        let (home, cfg) = config_home(Some(key));
        let mut repl = Repl::start_with(
            &base,
            120,
            &[],
            &[
                ("ANYROUTER_API_KEY", ""),
                ("ANYROUTER_HOME", home.to_str().unwrap()),
            ],
        );
        repl.wait_for("> ", 0);
        repl.send("/whoami\n");
        let at = repl.wait_for("Balance", 0);
        let shown = repl.text();
        assert!(shown.contains("sk-ar-v1-abcde"), "{shown}");
        assert!(!shown.contains(key), "the key is printed in full: {shown}");
        repl.send("/logout\n");
        let at = repl.wait_for("Signed out", at);
        let saved = std::fs::read_to_string(&cfg).unwrap();
        assert!(!saved.contains(key), "{saved}");
        assert!(
            saved.contains("stored/model"),
            "only the keys are cleared: {saved}"
        );
        repl.send("hello\n");
        repl.wait_for("No API key configured", at);
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn chat_opens_without_a_key_and_slash_login_signs_in_without_restarting() {
        const START: &str = r#"{"device_code":"dc_1","user_code":"ABCD-EFGH","verification_uri":"https://anyrouter.dev/cli/device","interval":1,"expires_in":600}"#;
        let key = "sk-ar-v1-loginloginloginloginlogin9999";
        let base = super::common::serve_routes(vec![
            ("/api/v1/auth/cli/device/start", 200, START.into()),
            (
                "/api/v1/auth/cli/device/token",
                200,
                format!(r#"{{"key":"{key}"}}"#),
            ),
            ("/api/v1/credits", 200, r#"{"balance":1.5}"#.into()),
            ("/api/v1/chat/completions", 200, SSE_OK.into()),
        ]);
        let (home, cfg) = config_home(None);
        // CI=1 keeps the login from opening a browser on the machine running the test.
        let mut repl = Repl::start_with(
            &base,
            120,
            &[],
            &[
                ("ANYROUTER_API_KEY", ""),
                ("ANYROUTER_HOME", home.to_str().unwrap()),
                ("CI", "1"),
            ],
        );
        let at = repl.wait_for("No API key configured. Type /login", 0);
        repl.send("hi\n");
        let at = repl.wait_for("error: No API key configured", at);
        repl.send("/login\n");
        let at = repl.wait_for("Ready to chat", at);
        let at = repl.wait_for("> ", at);
        assert!(
            std::fs::read_to_string(&cfg).unwrap().contains(key),
            "the key is saved for the next run"
        );
        assert!(!repl.text().contains(key), "the key is masked on screen");
        // The same session now answers: it holds the new key.
        repl.send("hello\n");
        repl.wait_for("ok", at);
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn slash_reasoning_and_system_shape_the_next_request_and_off_takes_them_back() {
        let (base, rx) = serve(vec![(200, COMPLETION.into()), (200, COMPLETION.into())]);
        let mut repl = repl_answering(&base);
        repl.send("/reasoning high\n");
        let at = repl.wait_for("Reasoning effort set to high", 0);
        repl.send("/system be brief\n");
        let at = repl.wait_for("System prompt set", at);
        repl.send("hi\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["reasoning_effort"], "high", "{body}");
        assert_eq!(body["thinking"]["type"], "enabled", "{body}");
        assert_eq!(body["messages"][0]["role"], "system", "{body}");
        assert_eq!(body["messages"][0]["content"], "be brief", "{body}");
        let at = repl.wait_for("req_", at);
        let at = repl.wait_for("> ", at);
        repl.send("/reasoning off\n");
        let at = repl.wait_for("Reasoning effort disabled", at);
        repl.send("/reasoning loud\n");
        repl.wait_for("Invalid reasoning effort", at);
        repl.send("again\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert!(body.get("reasoning_effort").is_none(), "{body}");
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn slash_clear_save_and_usage_work_on_the_conversation() {
        let (base, rx) = serve(vec![(200, SSE_OK.into()), (200, SSE_OK.into())]);
        let dir = super::common::unique_temp_dir("anyr-chat-save");
        let mut repl = repl_answering(&base);
        repl.send("hi\n");
        let _ = rx.recv().unwrap();
        let at = repl.wait_for("> ", 0);
        let md = dir.join("t.md");
        repl.send(&format!("/save {}\n", md.display()));
        let at = repl.wait_for("Saved to", at);
        let text = std::fs::read_to_string(&md).unwrap();
        assert!(
            text.contains("## You\n\nhi") && text.contains("## Assistant\n\nok"),
            "{text}"
        );
        let js = dir.join("t.json");
        repl.send(&format!("/save {}\n", js.display()));
        let at = repl.wait_for("Saved to", at);
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&js).unwrap()).unwrap();
        assert_eq!(saved["messages"].as_array().unwrap().len(), 2, "{saved}");
        repl.send("/clear\n");
        let at = repl.wait_for("Conversation cleared", at);
        repl.send("again\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(
            body["messages"].as_array().unwrap().len(),
            1,
            "history was dropped: {body}"
        );
        let at = repl.wait_for("> ", at);
        repl.send("/usage\n");
        repl.wait_for("2 turns", at);
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn slash_models_lists_the_catalog_and_a_model_id_after_it_switches() {
        let (base, rx) = serve(vec![(200, COMPLETION.into())]);
        let mut repl = Repl::start_with(
            &base,
            120,
            &[],
            &[("ANYR_NO_CATALOG", "1"), ("ANYR_TUI_DUMP", "1")],
        );
        repl.wait_for("> ", 0);
        repl.send("/model\n");
        let at = repl.wait_for("Provider: z-ai", 0);
        repl.send("/models\n");
        let at = repl.wait_for("anyrouter/auto", at);
        repl.send("/models acme/small\n");
        let at = repl.wait_for("Switched model to acme/small", at);
        let _ = at;
        repl.send("go\n");
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        assert_eq!(body["model"], "acme/small");
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn on_a_terminal_a_mutating_tool_waits_for_a_yes_and_a_no_tells_the_model() {
        let call = |cmd: &str| {
            let args = serde_json::json!({ "command": cmd }).to_string();
            let tc = serde_json::json!({"index":0,"id":"c1","function":{"name":"bash","arguments":args}});
            format!(
                "data: {}\n\ndata: [DONE]\n\n",
                serde_json::json!({"choices":[{"delta":{"tool_calls":[tc]}}]})
            )
        };
        let done = "data: {\"choices\":[{\"delta\":{\"content\":\"fin\"}}]}\n\ndata: [DONE]\n\n";
        let (base, rx) = serve(vec![
            (200, call("echo first-run")),
            (200, done.into()),
            (200, call("echo second-run")),
            (200, done.into()),
        ]);
        let mut repl = repl_answering(&base);
        repl.send("do it\n");
        let at = repl.wait_for("Run it? [y/N/always/skip]", 0);
        let _ = rx.recv().unwrap();
        repl.send("n\n");
        let at = repl.wait_for("fin", at);
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        let tool = &body["messages"][2];
        assert_eq!(tool["role"], "tool", "{body}");
        assert_eq!(tool["content"], "Command aborted by user", "{body}");
        assert!(
            !repl.text().contains("│ first-run"),
            "a refused command never runs"
        );
        let at = repl.wait_for("> ", at);
        repl.send("again\n");
        let at = repl.wait_for("Run it? [y/N/always/skip]", at);
        let _ = rx.recv().unwrap();
        repl.send("y\n");
        repl.wait_for("fin", at);
        let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
        let tool = body["messages"].as_array().unwrap().last().unwrap().clone();
        assert!(
            tool["content"].as_str().unwrap().contains("second-run"),
            "{body}"
        );
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn a_thinking_model_streams_its_reasoning_in_a_box_and_the_footer_counts_it() {
        let sse = concat!(
            "data: {\"model\":\"r/x\",\"choices\":[{\"delta\":{\"reasoning_content\":\"weigh the options\"}}]}\n\n",
            "data: {\"model\":\"r/x\",\"choices\":[{\"delta\":{\"content\":\"forty-two\"}}]}\n\n",
            "data: {\"model\":\"r/x\",\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":40,\"completion_tokens_details\":{\"reasoning_tokens\":32}}}\n\n",
            "data: [DONE]\n\n"
        );
        let (base, _rx) = serve(vec![(200, sse.into())]);
        let mut repl = repl_answering(&base);
        repl.send("meaning?\n");
        let at = repl.wait_for("forty-two", 0);
        repl.wait_for("5→40 tokens (32 reasoning)", at);
        let screen = repl.screen(120);
        let thought = screen.find("╭─ Thought").expect("the box opens");
        let said = screen
            .find("│ weigh the options")
            .expect("the reasoning is boxed");
        let closed = screen.find("╰─").expect("the box closes");
        let answer = screen.find("forty-two").unwrap();
        assert!(
            thought < said && said < closed && closed < answer,
            "{screen}"
        );
        repl.send("/exit\n");
        assert!(repl.finish().success());
    }

    #[cfg(unix)]
    #[test]
    fn a_persistent_footer_is_not_erased_on_the_next_prompt() {
        let (base, release, _seen) = serve_sse();
        release.send(()).unwrap();
        let (master, slave) = pty();
        resize(&master, 120);
        let child = Command::new(env!("CARGO_BIN_EXE_anyr"))
            .env("ANYR_NO_UPDATE", "1")
            .env("NO_COLOR", "1")
            .env("ANYROUTER_API_KEY", KEY)
            .env(
                "ANYROUTER_HOME",
                std::env::temp_dir().join("anyr-common-test-empty"),
            )
            .args([
                "chat",
                "--model",
                "z-ai/glm-4.7-flash",
                "--footer",
                "persistent",
            ])
            .args(["--base-url", &base])
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .spawn()
            .unwrap();
        let input = std::fs::File::from(master);
        let mut reader = input.try_clone().unwrap();
        let output = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = output.clone();
        let (drained_tx, drained) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
            let _ = drained_tx.send(());
        });
        let mut repl = Repl {
            child,
            input,
            output,
            drained,
        };
        let at = repl.wait_for("> ", 0);
        repl.send("hi\n");
        let at = repl.wait_for("req_abcdef01", at);
        repl.wait_for("> ", at);
        repl.send("/exit\n");
        assert!(repl.finish().success());
        // Persistent keeps the footer in scrollback: no erase sequence.
        assert!(!repl.text().contains(ERASE_LINE), "{:?}", repl.text());
    }

    #[cfg(unix)]
    fn resize(master: &std::os::fd::OwnedFd, cols: u16) {
        use std::os::fd::AsRawFd;
        let ws = libc::winsize {
            ws_row: 24,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
        assert_eq!(rc, 0);
    }

    #[cfg(unix)]
    fn pty() -> (std::os::fd::OwnedFd, std::os::fd::OwnedFd) {
        use std::os::fd::FromRawFd;
        // Open both ends close-on-exec at open time (#223). openpty has no
        // such flag, and a parallel test could spawn a child in the window
        // between openpty and the fcntl fixup, leaking the pty past EOF.
        let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
        assert_ne!(master, -1, "posix_openpt");
        assert_eq!(unsafe { libc::grantpt(master) }, 0, "grantpt");
        assert_eq!(unsafe { libc::unlockpt(master) }, 0, "unlockpt");
        let name = unsafe { libc::ptsname(master) };
        assert!(!name.is_null(), "ptsname");
        let slave_name = unsafe { std::ffi::CStr::from_ptr(name) }.to_owned();
        let slave = unsafe {
            libc::open(
                slave_name.as_ptr(),
                libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
            )
        };
        assert_ne!(slave, -1, "open slave");
        let (m, s) = (master, slave);
        unsafe {
            (
                std::os::fd::OwnedFd::from_raw_fd(m),
                std::os::fd::OwnedFd::from_raw_fd(s),
            )
        }
    }
}

#[test]
fn yolo_runs_a_streamed_tool_call_and_sends_its_result_back() {
    let dir = common::unique_temp_dir("anyr-chat-tool");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("note.txt");
    std::fs::write(&file, "alpha\nbeta\n").unwrap();
    let args = serde_json::json!({"path": file}).to_string();
    // The call arrives in pieces, as a real stream sends it: id and name once,
    // the JSON arguments split across chunks.
    let (a, b) = args.split_at(args.len() / 2);
    let chunk = |tc: Value| {
        format!(
            "data: {}\n\n",
            serde_json::json!({"choices":[{"delta":{"tool_calls":[tc]}}]})
        )
    };
    let first = [
        chunk(serde_json::json!({"index":0,"id":"call_9","function":{"name":"read_file","arguments":a}})),
        chunk(serde_json::json!({"index":0,"function":{"arguments":b}})),
        "data: [DONE]\n\n".to_string(),
    ]
    .concat();
    let second = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"it says alpha\"}}]}\n\n",
        "data: [DONE]\n\n"
    );
    let (base, rx) = serve(vec![(200, first), (200, second.into())]);
    let (code, out, err) = run(&base, &["chat", "read the note", "--yolo"], None);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("read_file") && out.contains("it says alpha"),
        "{out}"
    );

    let one: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert_eq!(one["tools"].as_array().unwrap().len(), 5, "{one}");
    let two: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let msgs = two["messages"].as_array().unwrap();
    assert_eq!(msgs[1]["tool_calls"][0]["id"], "call_9");
    assert_eq!(msgs[2]["role"], "tool");
    assert_eq!(msgs[2]["tool_call_id"], "call_9");
    assert_eq!(msgs[2]["content"], "1 | alpha\n2 | beta");
}

#[test]
fn without_yolo_or_a_terminal_chat_offers_no_tools() {
    let (base, rx) = serve(vec![(200, "data: [DONE]\n\n".into())]);
    let (code, _, err) = run(&base, &["chat", "hi"], None);
    assert_eq!(code, 0, "{err}");
    let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert!(body.get("tools").is_none(), "{body}");
}

fn tool_call_stream(id: &str, name: &str, args: &str) -> String {
    let tc = serde_json::json!({"index":0,"id":id,"function":{"name":name,"arguments":args}});
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({"choices":[{"delta":{"tool_calls":[tc]}}]})
    )
}

const FINAL: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\ndata: [DONE]\n\n";

#[test]
fn no_tools_keeps_plain_chat_even_with_yolo() {
    let (base, rx) = serve(vec![(200, FINAL.into())]);
    let (code, _, err) = run(&base, &["chat", "hi", "--yolo", "--no-tools"], None);
    assert_eq!(code, 0, "{err}");
    let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert!(body.get("tools").is_none(), "{body}");
}

#[test]
fn a_failing_tool_goes_back_to_the_model_as_an_error_and_the_loop_goes_on() {
    let args = serde_json::json!({"path": "/no/such/file/anyr"}).to_string();
    let (base, rx) = serve(vec![
        (200, tool_call_stream("c1", "read_file", &args)),
        (200, FINAL.into()),
    ]);
    let (code, out, err) = run(&base, &["chat", "go", "--yolo"], None);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("done"), "{out}");
    let _first = rx.recv().unwrap();
    let two: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    let tool = &two["messages"][2];
    assert_eq!(tool["role"], "tool");
    assert!(
        tool["content"]
            .as_str()
            .unwrap()
            .starts_with("Error: Could not read"),
        "{tool}"
    );
}

#[test]
fn broken_tool_arguments_are_reported_to_the_model_not_a_crash() {
    let (base, rx) = serve(vec![
        (200, tool_call_stream("c1", "bash", "{not json")),
        (200, FINAL.into()),
    ]);
    let (code, _, err) = run(&base, &["chat", "go", "--yolo"], None);
    assert_eq!(code, 0, "{err}");
    let _first = rx.recv().unwrap();
    let two: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert!(two["messages"][2]["content"]
        .as_str()
        .unwrap()
        .contains("not valid JSON"));
}

#[test]
fn a_model_that_never_stops_calling_tools_is_cut_off_with_an_error() {
    let args = serde_json::json!({"command": "true"}).to_string();
    let replies = (0..30)
        .map(|_| (200, tool_call_stream("c", "bash", &args)))
        .collect();
    let (base, _rx) = serve(replies);
    let (code, _, err) = run(&base, &["chat", "loop", "--yolo"], None);
    assert_ne!(code, 0);
    assert!(err.contains("Stopped after 25 rounds"), "{err}");
}

#[test]
fn max_turns_sets_how_many_rounds_a_prompt_may_take_and_rejects_nonsense() {
    let args = serde_json::json!({"command": "true"}).to_string();
    let replies = (0..5)
        .map(|_| (200, tool_call_stream("c", "bash", &args)))
        .collect();
    let (base, rx) = serve(replies);
    let (code, _, err) = run(&base, &["chat", "loop", "--yolo", "--max-turns", "3"], None);
    assert_ne!(code, 0);
    assert!(err.contains("Stopped after 3 rounds"), "{err}");
    assert_eq!(rx.try_iter().count(), 3, "exactly three requests were made");
    for bad in ["0", "many", "-1"] {
        let (code, _, err) = run(&base, &["chat", "x", "--yolo", "--max-turns", bad], None);
        assert_eq!(code, 2, "{bad}: {err}");
        assert!(err.contains("--max-turns"), "{err}");
    }
}

#[test]
fn a_tool_that_writes_runs_under_yolo_and_the_file_is_there() {
    let dir = common::unique_temp_dir("anyr-chat-write");
    let path = dir.join("out/new.txt");
    let args = serde_json::json!({"path": path, "content": "hello"}).to_string();
    let (base, _rx) = serve(vec![
        (200, tool_call_stream("w1", "write_file", &args)),
        (200, FINAL.into()),
    ]);
    let (code, _, err) = run(&base, &["chat", "write it", "--yolo"], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
}

#[cfg(unix)]
#[test]
fn an_edited_file_stays_the_same_file_with_its_mode_and_links() {
    // WHY: a script the agent edits must still run, and a linked file must
    // still be the user's own file behind the link.
    use std::os::unix::fs::PermissionsExt;
    let dir = common::unique_temp_dir("anyr-chat-edit");
    std::fs::create_dir_all(&dir).unwrap();
    let real = dir.join("run.sh");
    std::fs::write(&real, "#!/bin/sh\necho old\n").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
    let link = dir.join("link.sh");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let args = serde_json::json!({"path": link, "target": "old", "replacement": "new"}).to_string();
    let (base, _rx) = serve(vec![
        (200, tool_call_stream("e1", "edit_file", &args)),
        (200, FINAL.into()),
    ]);
    let (code, _, err) = run(&base, &["chat", "edit it", "--yolo"], None);
    assert_eq!(code, 0, "{err}");
    assert!(link.is_symlink(), "the link was replaced by a file");
    assert_eq!(
        std::fs::read_to_string(&real).unwrap(),
        "#!/bin/sh\necho new\n"
    );
    let mode = std::fs::metadata(&real).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
}

/// A gateway may ignore `stream: true` and answer one JSON object. That used to
/// print an empty reply and exit 0.
#[test]
fn a_plain_json_reply_to_a_stream_request_is_printed() {
    let (base, rx) = serve(vec![(200, COMPLETION.into())]);
    let (code, out, err) = run(&base, &["chat", "hi"], None);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, "ok\n");
    let body: Value = serde_json::from_str(&rx.recv().unwrap().body).unwrap();
    assert_eq!(body["stream"], true);
}

#[test]
fn a_json_reply_with_no_answer_is_an_error() {
    for (body, want) in [
        (r#"{"error":{"message":"upstream gone"}}"#, "upstream gone"),
        (r#"{"choices":[]}"#, "no reply"),
    ] {
        let (base, _rx) = serve(vec![(200, body.into())]);
        let (code, out, err) = run(&base, &["chat", "hi"], None);
        assert_eq!(code, 1, "{out}{err}");
        assert!(err.contains(want), "{err}");
    }
}
