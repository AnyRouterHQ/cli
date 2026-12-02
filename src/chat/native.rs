//! Chat turns on the Apple system model, run in this process: no API key, no
//! network. `transport` is the one place that decides a turn goes there.
//!
//! The model emits the same frames `anyr relay` serves: a head, then OpenAI
//! stream or completion text, then done. `FrameReader` hands that text to the
//! live renderer as if it were an HTTP body.

use std::io::{self, Cursor, Read};
use std::sync::mpsc;

use serde_json::Value;

use crate::cmd::models::{apple_model_available, APPLE_MODEL_ID, LOCAL_MODEL_BUILD};
use crate::relay::foundation::{self, FmEvent, FmSession};

use super::TurnStats;

/// Where one chat turn runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Transport {
    /// The Apple system model, in this process.
    Native,
    /// The gateway over HTTP.
    Gateway,
}

/// Whether this machine runs `model` itself. Only the system model's own id
/// asks the helper, so a turn on any other model never loads it.
pub(super) fn can_run_here(model: &str) -> bool {
    LOCAL_MODEL_BUILD && model == APPLE_MODEL_ID && apple_model_available()
}

/// Only the Apple model runs in process, and only where `available` says this
/// machine can. Everything else, including that id on a machine that cannot
/// run it (a pool device may serve it), goes to the gateway.
pub(super) fn transport(model: &str, available: bool) -> Transport {
    if LOCAL_MODEL_BUILD && available && model == APPLE_MODEL_ID {
        Transport::Native
    } else {
        Transport::Gateway
    }
}

/// What a finished turn on the system model reports: it cost nothing, and the
/// chunk id the model stamps on its frames is not a gateway request id, so
/// the footer must not show it as one.
pub(super) fn settle(stats: &mut TurnStats) {
    stats.cost = Some(0.0);
    stats.request_id = None;
}

/// The stats line under a reply from the system model.
pub(super) fn footer(stats: &TurnStats) -> String {
    format!("{} · on-device", stats.footer())
}

/// Run the system model for `fm`, sending what it emits to `tx`. Ctrl-C
/// stops it through the same flag that stops an HTTP reply.
pub(super) fn system_run(mut fm: FmSession, tx: mpsc::Sender<FmEvent>) {
    foundation::run_foundation_model(&mut fm, &super::CANCEL, move |event| {
        let _ = tx.send(event);
    });
}

/// The model's wire text, one piece at a time. A refusal or failure is an
/// `Err` naming what the model said, never an empty reply.
struct Frames {
    rx: mpsc::Receiver<FmEvent>,
    /// The error body, while the head says the request failed.
    refused: Option<String>,
}

impl Frames {
    fn next(&mut self) -> Result<Option<String>, String> {
        loop {
            match self.rx.recv() {
                Ok(FmEvent::Head { status, .. }) => {
                    self.refused = (status >= 400).then(String::new);
                }
                Ok(FmEvent::Chunk(text)) => match &mut self.refused {
                    Some(body) => body.push_str(&text),
                    None => return Ok(Some(text)),
                },
                Ok(FmEvent::Error(message)) => return Err(message),
                Ok(FmEvent::Done) | Err(_) => {
                    return match self.refused.take() {
                        Some(body) => Err(refusal(&body)),
                        None => Ok(None),
                    }
                }
            }
        }
    }
}

/// `error.message` from an OpenAI-style error body, else the body.
fn refusal(body: &str) -> String {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message")?.as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string());
    format!("The Apple system model could not answer: {message}")
}

/// Start `run` on its own thread for the chat `body`.
fn start(
    body: &Value,
    run: impl FnOnce(FmSession, mpsc::Sender<FmEvent>) + Send + 'static,
) -> Result<Frames, String> {
    let fm = FmSession::from_chat_body("chat", &body.to_string())?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || run(fm, tx));
    Ok(Frames { rx, refused: None })
}

/// The streamed reply for `body`, read like an HTTP body.
pub(super) fn stream(
    body: &Value,
    run: impl FnOnce(FmSession, mpsc::Sender<FmEvent>) + Send + 'static,
) -> Result<io::BufReader<FrameReader>, String> {
    Ok(io::BufReader::new(FrameReader {
        frames: start(body, run)?,
        buf: Cursor::new(Vec::new()),
        done: false,
    }))
}

/// The whole reply for a non-streamed `body`, as the completion JSON.
pub(super) fn complete(
    body: &Value,
    run: impl FnOnce(FmSession, mpsc::Sender<FmEvent>) + Send + 'static,
) -> Result<Value, String> {
    let mut frames = start(body, run)?;
    let mut text = String::new();
    while let Some(piece) = frames.next()? {
        text.push_str(&piece);
    }
    serde_json::from_str(&text)
        .map_err(|e| format!("The Apple system model sent a reply that is not JSON: {e}"))
}

pub(super) struct FrameReader {
    frames: Frames,
    buf: Cursor<Vec<u8>>,
    done: bool,
}

impl Read for FrameReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.buf.read(out)?;
            if n > 0 || self.done {
                return Ok(n);
            }
            match self.frames.next() {
                Ok(Some(text)) => self.buf = Cursor::new(text.into_bytes()),
                Ok(None) => self.done = true,
                Err(message) => return Err(io::Error::other(message)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::chat::agent::Agent;
    use crate::chat::{FooterMode, Session};

    /// A fake system model: streams three cumulative snapshots of one answer.
    fn answers(mut fm: FmSession, tx: mpsc::Sender<FmEvent>) {
        for snapshot in ["Hel", "Hello", "Hello there"] {
            for event in fm.push_snapshot(snapshot) {
                tx.send(event).unwrap();
            }
        }
        for event in fm.finish() {
            tx.send(event).unwrap();
        }
    }

    /// A fake system model that refuses, as the real one does on a guardrail.
    fn refuses(mut fm: FmSession, tx: mpsc::Sender<FmEvent>) {
        for event in fm.fail("guardrail violation") {
            tx.send(event).unwrap();
        }
    }

    /// A fake system model that must never run.
    fn never(_: FmSession, _: mpsc::Sender<FmEvent>) {
        panic!("the system model ran");
    }

    /// A session on the Apple model with no key and a URL nothing listens on.
    fn offline_session() -> Session {
        let mut session = Session::for_test();
        session.key = None;
        session.model = APPLE_MODEL_ID.into();
        session.footer = FooterMode::Off;
        session
    }

    #[test]
    fn only_the_apple_model_runs_here_and_only_where_it_can() {
        assert_eq!(transport(APPLE_MODEL_ID, true), Transport::Native);
        assert_eq!(transport(APPLE_MODEL_ID, false), Transport::Gateway);
        assert_eq!(transport("openai/gpt-4o", true), Transport::Gateway);
        assert_eq!(transport("anyrouter/auto", false), Transport::Gateway);
    }

    #[test]
    fn a_turn_on_the_system_model_needs_no_key_and_no_network() {
        let mut session = offline_session();
        session.turn_with("hi", true, answers).unwrap();
        let last = session.messages.last().unwrap();
        assert_eq!(last["content"], "Hello there");
        assert_eq!(session.messages.len(), 2);
        assert_eq!(session.last_reply.as_deref(), Some("Hello there"));
        assert_eq!((session.usage.turns, session.usage.cost), (1, 0.0));
    }

    #[test]
    fn the_system_model_sees_the_system_prompt_and_the_whole_conversation() {
        fn echoes(mut fm: FmSession, tx: mpsc::Sender<FmEvent>) {
            let seen = format!("{} | {}", fm.instructions(), fm.prompt());
            for event in fm.push_snapshot(&seen).into_iter().chain(fm.finish()) {
                tx.send(event).unwrap();
            }
        }
        let mut session = offline_session();
        session
            .messages
            .push(json!({"role": "system", "content": "Be brief."}));
        session.turn_with("one", true, answers).unwrap();
        session.turn_with("two", true, echoes).unwrap();
        assert_eq!(
            session.last_reply.as_deref(),
            Some("Be brief. | User: one\n\nAssistant: Hello there\n\nUser: two")
        );
    }

    #[test]
    fn a_failure_of_the_system_model_is_an_error_and_leaves_no_half_turn() {
        let mut session = offline_session();
        let err = session.turn_with("hi", true, refuses).unwrap_err();
        assert!(err.contains("guardrail violation"), "{err}");
        assert!(session.messages.is_empty(), "{:?}", session.messages);
        assert_eq!(session.usage.turns, 0);
    }

    #[test]
    fn a_json_turn_on_the_system_model_needs_no_key_either() {
        let mut session = offline_session();
        let reply = session.ask_with("hi", true, answers).unwrap();
        assert_eq!(reply["content"], "Hello there");
        assert_eq!(reply["model"], APPLE_MODEL_ID);
        assert_eq!(session.messages.len(), 2);

        let mut session = offline_session();
        let err = session.ask_with("hi", true, refuses).unwrap_err();
        assert!(err.contains("guardrail violation"), "{err}");
        assert!(session.messages.is_empty());
    }

    #[test]
    fn where_the_model_cannot_run_the_gateway_path_is_unchanged() {
        // Not available here: the turn wants the key it always wanted, and
        // the system model is never started.
        let mut session = offline_session();
        let err = session.turn_with("hi", false, never).unwrap_err();
        assert!(err.contains("No API key"), "{err}");
        let err = session.ask_with("hi", false, never).unwrap_err();
        assert!(err.contains("No API key"), "{err}");
        assert!(session.messages.is_empty());

        // Another model goes to the gateway even on a machine that has the
        // system model.
        session.model = "openai/gpt-4o".into();
        let err = session.turn_with("hi", true, never).unwrap_err();
        assert!(err.contains("No API key"), "{err}");
    }

    #[test]
    fn the_system_model_is_sent_no_tools() {
        let mut session = offline_session();
        session.agent = Some(Agent::new(false, 5));
        let tools = |transport| session.request_body(true, transport).get("tools").cloned();
        assert_eq!(tools(Transport::Native), None);
        assert!(tools(Transport::Gateway).is_some());
    }

    #[test]
    fn the_footer_says_free_and_on_device_and_shows_no_frame_id_as_a_request_id() {
        // Stats built from what the model really streams, which stamps its
        // frames with a `chatcmpl-…` id that no gateway ever issued.
        let body = json!({"model": APPLE_MODEL_ID, "messages": [{"role": "user", "content": "hi"}], "stream": true});
        let streamed = crate::chat::stream_live(
            stream(&body, answers).unwrap(),
            &mut Vec::new(),
            std::time::Instant::now(),
            &std::sync::atomic::AtomicBool::new(false),
            false,
        )
        .unwrap();
        assert_eq!(streamed.reply, "Hello there");
        let mut stats = TurnStats::new(&[], streamed.meta, None, Duration::from_millis(500));
        assert!(
            stats.request_id.is_some(),
            "the frame id is where the leak starts"
        );
        settle(&mut stats);
        assert_eq!(
            footer(&stats),
            "apple/foundation-model · 500ms · free · on-device"
        );
    }

    #[test]
    fn a_json_reply_has_no_generation_id_to_look_up() {
        let mut session = offline_session();
        let reply = session.ask_with("hi", true, answers).unwrap();
        assert!(reply["id"].is_null(), "{reply}");
    }

    #[test]
    fn only_the_system_models_own_id_loads_the_helper() {
        // Never asks the helper about a gateway model: on a Mac this would
        // otherwise run the probe before every `anyr chat`.
        assert!(!can_run_here("openai/gpt-4o"));
        assert!(!can_run_here("anyrouter/auto"));
    }
}
