//! `anyr chat [prompt]` — minimal streaming chat over `POST /v1/chat/completions`.
//! One-shot with a prompt argument (or piped stdin); a REPL on a terminal.
//!
//! The REPL reads keys itself (see `line` and `repl`): word motion, word
//! deletion, Home/End, Ctrl-A/E/U/K/L and Up/Down history, without adding a
//! line-editor crate. Slash commands (`/help`, `/model`, `/login`, …) are
//! handled in `slash`.

mod agent;
mod line;
mod native;
mod repl;
mod slash;
mod tools;

use std::collections::BTreeMap;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cmd::dispatch::config_path;
use crate::cmd::models::LOCAL_MODEL_BUILD;
use crate::http::{http_post_stream_headers, join_api};
use crate::key::{
    load_config_if_present, mask_secrets, no_key_error, resolve_api_key, resolve_base_url,
};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::relay::foundation::{FmEvent, FmSession};
use crate::spawn::{catalog_model_id, REASONING_LEVELS};
use crate::term;

use agent::Agent;
use line::LineEditor;
use native::Transport;
use repl::Input;

/// What the gateway reported on one stream chunk. Fields the chunk did not
/// carry stay `None`; chunks are merged with `absorb`.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct ChunkMeta {
    model: Option<String>,
    /// `anyrouter_metadata.requestId`.
    request_id: Option<String>,
    /// The upstream `id` of the chunk (`gen-…`), the last resort for an id.
    chunk_id: Option<String>,
    usage: Option<(u64, u64)>,
    /// `completion_tokens_details.reasoning_tokens`, or the gateway's
    /// `anyrouter_metadata.usage.reasoningTokens`.
    reasoning_tokens: Option<u64>,
    cost: Option<f64>,
    /// The chunk carried a `finish_reason`: the reply is complete.
    finished: bool,
}

impl ChunkMeta {
    fn absorb(&mut self, other: ChunkMeta) {
        self.model = other.model.or(self.model.take());
        self.request_id = other.request_id.or(self.request_id.take());
        self.chunk_id = other.chunk_id.or(self.chunk_id.take());
        self.usage = other.usage.or(self.usage);
        self.reasoning_tokens = other.reasoning_tokens.or(self.reasoning_tokens);
        self.cost = other.cost.or(self.cost);
    }
}

/// One streamed fragment of a tool call (`delta.tool_calls[]`). Fragments of
/// the same `index` are joined: the name and id arrive once, the JSON
/// arguments in pieces.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct ToolDelta {
    index: usize,
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

/// A tool call the model finished asking for.
#[derive(Debug, Clone, PartialEq)]
struct ToolCall {
    id: String,
    name: String,
    arguments: String,
}

/// One decoded server-sent-event line.
#[derive(Debug, PartialEq)]
// One lives at a time, per line read, so its size does not matter.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Sse {
    Chunk {
        delta: Option<String>,
        /// `choices[0].delta.reasoning_content` — a thinking model's scratchpad.
        reasoning: Option<String>,
        tool_calls: Vec<ToolDelta>,
        meta: ChunkMeta,
    },
    Done,
    Skip,
}

pub(crate) fn parse_sse_line(line: &str) -> Sse {
    let Some(data) = line.strip_prefix("data:") else {
        return Sse::Skip;
    };
    let data = data.trim();
    if data == "[DONE]" {
        return Sse::Done;
    }
    let Ok(v) = serde_json::from_str::<Value>(data) else {
        return Sse::Skip;
    };
    let text = |p: &str| v.pointer(p).and_then(Value::as_str).map(str::to_string);
    let tokens = |p: &str| v.pointer(p).and_then(Value::as_u64);
    let delta = text("/choices/0/delta/content").filter(|t| !t.is_empty());
    // Some gateways spell it `reasoning`, or nest it under `delta.reasoning.text`.
    let reasoning = text("/choices/0/delta/reasoning_content")
        .or_else(|| text("/choices/0/delta/reasoning"))
        .filter(|t| !t.is_empty());
    let tool_calls = v
        .pointer("/choices/0/delta/tool_calls")
        .and_then(Value::as_array)
        .map(|calls| {
            calls
                .iter()
                .map(|c| ToolDelta {
                    index: c.get("index").and_then(Value::as_u64).unwrap_or(0) as usize,
                    id: c.get("id").and_then(Value::as_str).map(str::to_string),
                    name: c
                        .pointer("/function/name")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    arguments: c
                        .pointer("/function/arguments")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    let usage = match (
        tokens("/usage/prompt_tokens"),
        tokens("/usage/completion_tokens"),
    ) {
        (Some(p), Some(c)) => Some((p, c)),
        _ => match (
            tokens("/anyrouter_metadata/usage/inputTokens"),
            tokens("/anyrouter_metadata/usage/outputTokens"),
        ) {
            (Some(p), Some(c)) => Some((p, c)),
            _ => None,
        },
    };
    let reasoning_tokens = tokens("/usage/completion_tokens_details/reasoning_tokens")
        .or_else(|| tokens("/anyrouter_metadata/usage/reasoningTokens"));
    Sse::Chunk {
        delta,
        reasoning,
        tool_calls,
        meta: ChunkMeta {
            finished: text("/choices/0/finish_reason").is_some_and(|r| !r.is_empty()),
            model: text("/model"),
            request_id: text("/anyrouter_metadata/requestId"),
            chunk_id: text("/id"),
            usage,
            reasoning_tokens,
            cost: v.pointer("/usage/cost").and_then(Value::as_f64),
        },
    }
}

/// Something that happened on the wire, in order.
enum Event {
    Delta(String),
    /// A thinking model's reasoning stream, kept apart from the answer.
    Reasoning(String),
    ToolCall(ToolDelta),
    Meta(ChunkMeta),
    End,
    Failed(String),
}

/// `Stream interrupted: <reason>` for a failed read. EINVAL means the OS
/// refused the socket after the server reset the connection (macOS does this
/// from ureq's post-header `setsockopt`), which "Invalid argument (os error 22)"
/// does not say.
fn stream_error(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::InvalidInput {
        return "Stream interrupted: the server closed the connection before the reply arrived. Try again.".into();
    }
    format!("Stream interrupted: {e}")
}

/// Decode `reader` and hand each event to `on`. `on` returns `false` to stop.
fn read_events(reader: impl BufRead, mut on: impl FnMut(Event) -> bool) {
    // Kept until the first `data:` line: a gateway may ignore `stream: true`
    // and answer one JSON object.
    let mut plain = Some(String::new());
    // Set by a `finish_reason`; `[DONE]` ends the loop by itself. A body that
    // stops without either was cut off, which the reader cannot always tell.
    let mut finished = false;
    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(e) => {
                on(Event::Failed(stream_error(&e)));
                return;
            }
        };
        if line.starts_with("data:") {
            plain = None;
        } else if let Some(body) = &mut plain {
            body.push_str(&line);
            body.push('\n');
        }
        let keep_going = match parse_sse_line(&line) {
            Sse::Done => {
                on(Event::End);
                return;
            }
            chunk => {
                if let Sse::Chunk { meta, .. } = &chunk {
                    finished |= meta.finished;
                }
                emit(chunk, &mut on)
            }
        };
        if !keep_going {
            return;
        }
    }
    let object = plain
        .and_then(|body| serde_json::from_str::<Value>(&body).ok())
        .filter(Value::is_object);
    if let Some(object) = object {
        match completion_chunk(object) {
            Ok(chunk) => {
                emit(chunk, &mut on);
            }
            Err(e) => {
                on(Event::Failed(e));
                return;
            }
        }
    } else if !finished {
        on(Event::Failed(
            "Stream interrupted: the connection closed before the reply ended. Try again.".into(),
        ));
        return;
    }
    on(Event::End);
}

/// Hand one chunk's parts to `on`; `false` once it asks to stop.
fn emit(chunk: Sse, on: &mut impl FnMut(Event) -> bool) -> bool {
    let Sse::Chunk {
        delta,
        reasoning,
        tool_calls,
        meta,
    } = chunk
    else {
        return true;
    };
    reasoning.is_none_or(|t| on(Event::Reasoning(t)))
        && delta.is_none_or(|t| on(Event::Delta(t)))
        && tool_calls.into_iter().all(|t| on(Event::ToolCall(t)))
        && on(Event::Meta(meta))
}

/// A whole completion object read as one chunk: its `message` is the delta.
fn completion_chunk(mut v: Value) -> Result<Sse, String> {
    if let Some(mut message) = v.pointer_mut("/choices/0/message").map(Value::take) {
        // Without an `index` several calls would merge into one.
        if let Some(calls) = message.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for (i, call) in calls
                .iter_mut()
                .filter_map(Value::as_object_mut)
                .enumerate()
            {
                call.insert("index".into(), i.into());
            }
        }
        v["choices"][0]["delta"] = message;
    }
    let chunk = parse_sse_line(&format!("data: {v}"));
    match &chunk {
        Sse::Chunk {
            delta, tool_calls, ..
        } if delta.is_some() || !tool_calls.is_empty() => Ok(chunk),
        _ => Err(match v.pointer("/error/message").and_then(Value::as_str) {
            Some(message) => format!("The gateway answered with an error: {message}"),
            None => "The gateway answered with no reply text.".into(),
        }),
    }
}

/// Copy streamed text to `out` as it arrives and return the full reply.
#[cfg(test)]
fn stream_reply(reader: impl BufRead, out: &mut impl Write) -> Result<String, String> {
    stream_reply_usage(reader, out).map(|(reply, _)| reply)
}

/// Like `stream_reply`, also returning the `(prompt, completion)` token counts
/// when the server sent a usage chunk.
pub(crate) fn stream_reply_usage(
    reader: impl BufRead,
    out: &mut impl Write,
) -> Result<(String, Option<(u64, u64)>), String> {
    let mut reply = String::new();
    let mut meta = ChunkMeta::default();
    let mut failure = None;
    read_events(reader, |ev| {
        match ev {
            Event::Delta(t) => {
                reply.push_str(&t);
                let _ = write!(out, "{t}");
                let _ = out.flush();
            }
            Event::Reasoning(_) | Event::ToolCall(_) => {}
            Event::Meta(m) => meta.absorb(m),
            Event::End => {}
            Event::Failed(e) => failure = Some(e),
        }
        failure.is_none()
    });
    match failure {
        Some(e) => Err(e),
        None => Ok((reply, meta.usage)),
    }
}

/// Facts about the latest reply, filled from the stream. A field the server
/// did not send stays `None` and is left out of the footer.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct TurnStats {
    pub model: Option<String>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    /// The share of `completion_tokens` spent thinking, when the gateway says.
    pub reasoning_tokens: Option<u64>,
    /// Request sent to first text.
    pub ttft: Option<Duration>,
    pub total: Duration,
    /// USD, as the gateway reported it.
    pub cost: Option<f64>,
    pub request_id: Option<String>,
    /// Requests the prompt took; above 1 when tools ran.
    pub rounds: usize,
}

impl TurnStats {
    fn new(
        headers: &[(String, String)],
        meta: ChunkMeta,
        ttft: Option<Duration>,
        total: Duration,
    ) -> Self {
        let header = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };
        TurnStats {
            model: meta.model.or_else(|| header("x-anyrouter-model")),
            prompt_tokens: meta.usage.map(|u| u.0),
            completion_tokens: meta.usage.map(|u| u.1),
            reasoning_tokens: meta.reasoning_tokens,
            ttft,
            total,
            cost: meta.cost,
            request_id: header("x-anyrouter-generation-id")
                .or(meta.request_id)
                .or_else(|| header("x-request-id"))
                .or(meta.chunk_id),
            rounds: 1,
        }
    }

    /// The one dim line shown under the newest reply.
    pub fn footer(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        parts.extend(self.model.clone());
        if self.rounds > 1 {
            parts.push(format!("{} turns", self.rounds));
        }
        if let (Some(p), Some(c)) = (self.prompt_tokens, self.completion_tokens) {
            parts.push(match self.reasoning_tokens.filter(|r| *r > 0) {
                Some(r) => format!("{p}→{c} tokens ({r} reasoning)"),
                None => format!("{p}→{c} tokens"),
            });
        }
        if let Some(t) = self.ttft {
            parts.push(format!("first token {}", fmt_dur(t)));
        }
        parts.push(fmt_dur(self.total));
        let generating = self.total.saturating_sub(self.ttft.unwrap_or_default());
        if let Some(c) = self.completion_tokens.filter(|c| *c > 0) {
            if generating >= Duration::from_millis(50) {
                parts.push(format!("{:.0} tok/s", c as f64 / generating.as_secs_f64()));
            }
        }
        if let Some(cost) = self.cost {
            parts.push(if cost > 0.0 {
                crate::http::format_usd(cost)
            } else {
                "free".to_string()
            });
        }
        if let Some(id) = &self.request_id {
            parts.push(id.chars().take(12).collect());
        }
        parts.join(" · ")
    }

    /// `timing` for the `--json` object. Only what was measured.
    fn timing_json(&self) -> Value {
        let mut t = serde_json::Map::new();
        if let Some(d) = self.ttft {
            t.insert("ttft_ms".into(), json!(d.as_millis() as u64));
        }
        t.insert("total_ms".into(), json!(self.total.as_millis() as u64));
        Value::Object(t)
    }
}

fn fmt_dur(d: Duration) -> String {
    if d < Duration::from_secs(1) {
        format!("{}ms", d.as_millis())
    } else {
        format!("{:.1}s", d.as_secs_f64())
    }
}

static CANCEL: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sigint(_: libc::c_int) {
    CANCEL.store(true, Ordering::SeqCst);
}

/// While alive, Ctrl-C sets `CANCEL` instead of killing the process, so a
/// reply can be stopped and the session kept. Dropping puts back whatever
/// handler was there before (a shell that started us with SIGINT ignored
/// keeps it ignored).
struct CancelOnCtrlC {
    /// `None` when installing the handler failed, so there is nothing to undo.
    prev: Option<libc::sighandler_t>,
}

impl CancelOnCtrlC {
    fn arm() -> Self {
        CANCEL.store(false, Ordering::SeqCst);
        let prev =
            unsafe { libc::signal(libc::SIGINT, on_sigint as *const () as libc::sighandler_t) };
        CancelOnCtrlC {
            // SIG_ERR is all ones; its libc type differs between unix and windows.
            prev: (prev != libc::sighandler_t::MAX).then_some(prev),
        }
    }
}

impl Drop for CancelOnCtrlC {
    fn drop(&mut self) {
        if let Some(prev) = self.prev {
            unsafe { libc::signal(libc::SIGINT, prev) };
        }
    }
}

/// How one streamed reply ended.
struct Streamed {
    reply: String,
    /// The reasoning stream (thinking models), assembled separately.
    reasoning: String,
    tool_calls: Vec<ToolCall>,
    meta: ChunkMeta,
    ttft: Option<Duration>,
    cancelled: bool,
}

/// Print deltas as they arrive. The wire is read on a helper thread so the
/// caller can notice `cancel` between chunks; a cancelled read thread exits
/// (and drops the connection) when its next send finds nobody listening.
///
/// `show_reasoning` renders `reasoning_content` in a dim `Thought` box before
/// the answer; it is off for pipes, where only the answer may appear.
fn stream_live(
    reader: impl BufRead + Send + 'static,
    out: &mut impl Write,
    start: Instant,
    cancel: &AtomicBool,
    show_reasoning: bool,
) -> Result<Streamed, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || read_events(reader, |ev| tx.send(ev).is_ok()));
    let mut s = Streamed {
        reply: String::new(),
        reasoning: String::new(),
        tool_calls: Vec::new(),
        meta: ChunkMeta::default(),
        ttft: None,
        cancelled: false,
    };
    let mut pending: BTreeMap<usize, ToolCall> = BTreeMap::new();
    let mut thought = Thought::default();
    loop {
        if cancel.load(Ordering::SeqCst) {
            s.cancelled = true;
            thought.close(out);
            return Ok(s);
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Event::Reasoning(t)) => {
                s.ttft.get_or_insert_with(|| start.elapsed());
                s.reasoning.push_str(&t);
                if show_reasoning {
                    thought.write(out, &t);
                }
            }
            Ok(Event::Delta(t)) => {
                s.ttft.get_or_insert_with(|| start.elapsed());
                thought.close(out);
                s.reply.push_str(&t);
                let _ = write!(out, "{t}");
                let _ = out.flush();
            }
            Ok(Event::ToolCall(d)) => {
                s.ttft.get_or_insert_with(|| start.elapsed());
                let call = pending.entry(d.index).or_insert_with(|| ToolCall {
                    id: String::new(),
                    name: String::new(),
                    arguments: String::new(),
                });
                call.id.push_str(d.id.as_deref().unwrap_or_default());
                call.name.push_str(d.name.as_deref().unwrap_or_default());
                call.arguments.push_str(&d.arguments);
            }
            Ok(Event::Meta(m)) => s.meta.absorb(m),
            Ok(Event::Failed(e)) => {
                thought.close(out);
                return Err(e);
            }
            Ok(Event::End) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                thought.close(out);
                s.tool_calls = pending
                    .into_iter()
                    .map(|(i, mut c)| {
                        if c.id.is_empty() {
                            c.id = format!("call_{i}");
                        }
                        c
                    })
                    .collect();
                return Ok(s);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Dim italic, for a thinking model's reasoning stream.
fn thinking(text: &str) -> String {
    let dim = term::dim(text);
    if dim == text {
        dim
    } else {
        format!("\x1b[3m{dim}")
    }
}

/// The dim box a thinking model's reasoning streams into, closed when the
/// answer (or a tool call) starts:
///
/// ```text
/// ╭─ Thought ─────
/// │ the reasoning, one `│` per line
/// ╰─ 1.2s
/// ```
#[derive(Default)]
struct Thought {
    /// When the first reasoning text arrived; `None` while the box is shut.
    opened: Option<Instant>,
    /// The last text written has not ended its line yet.
    mid_line: bool,
}

impl Thought {
    fn write(&mut self, out: &mut impl Write, text: &str) {
        let dim = thinking;
        if self.opened.is_none() {
            self.opened = Some(Instant::now());
            let _ = writeln!(out, "{}", dim("╭─ Thought ─────"));
        }
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 {
                let _ = writeln!(out);
                self.mid_line = false;
            }
            if part.is_empty() {
                continue;
            }
            if !self.mid_line {
                let _ = write!(out, "{}", dim("│ "));
                self.mid_line = true;
            }
            let _ = write!(out, "{}", dim(part));
        }
        let _ = out.flush();
    }

    fn close(&mut self, out: &mut impl Write) {
        let Some(since) = self.opened.take() else {
            return;
        };
        if self.mid_line {
            let _ = writeln!(out);
            self.mid_line = false;
        }
        let _ = writeln!(
            out,
            "{}",
            thinking(&format!("╰─ {}", fmt_dur(since.elapsed())))
        );
        let _ = out.flush();
    }
}

const CHAT_USAGE: &str = "Usage: {bin} chat [\"<prompt>\"|-] [--model <id>] [--system <text>] \
[--effort <level>] [--footer ephemeral|persistent|off] [--yolo|--auto-approve] [--no-tools] [--max-turns <n>] \
[--json|--no-stream]\n\
  With no prompt on a terminal, opens an editing REPL: arrows, Alt/Ctrl+word \
motion and deletion, Ctrl-A/E/U/K/L, Up/Down history, and /help for commands.";

/// The prompt from the words after `chat`. A lone `-` stands for stdin, so
/// `git diff | anyr chat "review this" -` sends both. `None`: no words.
fn read_prompt(words: &[String], stdin: &mut dyn BufRead) -> Result<Option<String>, String> {
    if words.is_empty() {
        return Ok(None);
    }
    let mut parts = Vec::with_capacity(words.len());
    for w in words {
        if w == "-" {
            let mut piped = String::new();
            stdin
                .read_to_string(&mut piped)
                .map_err(|e| format!("Could not read stdin: {e}"))?;
            parts.push(piped.trim_end().to_string());
        } else {
            parts.push(w.clone());
        }
    }
    Ok(Some(parts.join(" ")))
}

/// `--json` output for one non-streamed reply. `id` is the generation id
/// `anyr generation <id>` takes.
pub(crate) fn reply_json(
    headers: &[(String, String)],
    body: &Value,
    fallback_model: &str,
) -> Value {
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let id = header("x-anyrouter-generation-id")
        .or_else(|| {
            body.pointer("/anyrouter_metadata/requestId")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| body.get("id").and_then(Value::as_str).map(str::to_string));
    json!({
        "id": id,
        "model": body.get("model").and_then(Value::as_str).unwrap_or(fallback_model),
        "content": body.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or_default(),
        "finish_reason": body.pointer("/choices/0/finish_reason").cloned().unwrap_or(Value::Null),
        "usage": body.get("usage").cloned().unwrap_or(Value::Null),
    })
}

/// What to do with the dim stats line under each reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FooterMode {
    /// Erase the previous turn's line when the next prompt is submitted.
    Ephemeral,
    /// Leave each line in the scrollback above its reply.
    Persistent,
    /// Print no line at all.
    Off,
}

impl FooterMode {
    pub(crate) fn parse(raw: &str) -> Result<FooterMode, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ephemeral" | "default" => Ok(FooterMode::Ephemeral),
            "persistent" | "sticky" | "on" => Ok(FooterMode::Persistent),
            "off" | "none" | "hidden" => Ok(FooterMode::Off),
            other => Err(format!(
                "Unknown footer mode \"{other}\". Use: ephemeral | persistent | off."
            )),
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            FooterMode::Ephemeral => "ephemeral",
            FooterMode::Persistent => "persistent",
            FooterMode::Off => "off",
        }
    }
}

/// Running totals for `/usage`, summed from the per-turn `TurnStats`.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Usage {
    pub turns: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub reasoning_tokens: u64,
    pub cost: f64,
}

impl Usage {
    fn add(&mut self, stats: &TurnStats) {
        self.turns += 1;
        self.prompt_tokens += stats.prompt_tokens.unwrap_or(0);
        self.completion_tokens += stats.completion_tokens.unwrap_or(0);
        self.reasoning_tokens += stats.reasoning_tokens.unwrap_or(0);
        self.cost += stats.cost.unwrap_or(0.0);
    }

    /// One paragraph for `/usage`.
    pub(crate) fn report(&self) -> String {
        if self.turns == 0 {
            return "No completed turns yet.".to_string();
        }
        let mut parts = vec![format!(
            "{} turn{}: {}→{} tokens",
            self.turns,
            if self.turns == 1 { "" } else { "s" },
            self.prompt_tokens,
            self.completion_tokens
        )];
        if self.reasoning_tokens > 0 {
            parts.push(format!("{} reasoning", self.reasoning_tokens));
        }
        if self.cost > 0.0 {
            parts.push(crate::http::format_usd(self.cost));
        }
        parts.join(" · ")
    }
}

/// A chat session: connection, conversation, and the knobs slash commands
/// change while it runs.
pub(crate) struct Session {
    url: String,
    pub key: Option<String>,
    profile: Option<String>,
    pub model: String,
    pub messages: Vec<Value>,
    /// System prompt set with `--system` or `/system`, kept across `/clear`.
    pub system: Option<String>,
    pub reasoning_effort: Option<String>,
    pub footer: FooterMode,
    pub usage: Usage,
    last_reply: Option<String>,
    /// Tool use; `None` is plain chat.
    agent: Option<Agent>,
    /// Ctrl-C stops the reply and keeps the session (the REPL).
    cancellable: bool,
}

impl Session {
    fn request_body(&self, stream: bool, transport: Transport) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": self.messages,
        });
        if stream {
            body["stream"] = json!(true);
            body["stream_options"] = json!({"include_usage": true});
            // The system model takes no tools.
            if self.agent.is_some() && transport == Transport::Gateway {
                body["tools"] = tools::definitions();
            }
        } else {
            body["stream"] = json!(false);
        }
        if let Some(effort) = &self.reasoning_effort {
            // Anthropic-style thinking takes a budget; OpenAI-compatible models
            // take a named effort. Send both spellings so either server kind
            // understands it.
            body["reasoning_effort"] = json!(effort);
            body["thinking"] = json!({"type": "enabled", "budget_tokens": effort_budget(effort)});
        }
        body
    }

    /// One non-streamed turn; returns the `reply_json` shape plus `timing`.
    fn ask(&mut self, user: &str) -> Result<Value, String> {
        self.ask_with(user, native::can_run_here(&self.model), native::system_run)
    }

    /// `ask` with the system model's availability and runner given, so tests
    /// run it on any machine.
    fn ask_with<R>(&mut self, user: &str, available: bool, run: R) -> Result<Value, String>
    where
        R: FnOnce(FmSession, mpsc::Sender<FmEvent>) + Copy + Send + 'static,
    {
        let transport = native::transport(&self.model, available);
        let key = match transport {
            Transport::Gateway => self.require_key()?,
            Transport::Native => String::new(),
        };
        self.messages.push(json!({"role": "user", "content": user}));
        let body = self.request_body(false, transport);
        let start = Instant::now();
        let (headers, value) = match transport {
            Transport::Gateway => {
                let (status, headers, text) =
                    crate::http::http_post_json_headers(&self.url, &key, &body.to_string())?;
                if !(200..300).contains(&status) {
                    self.messages.pop();
                    return Err(crate::http::status_error(status, &text));
                }
                let value: Value = serde_json::from_str(&text)
                    .map_err(|e| format!("Invalid chat response: {e}"))?;
                (headers, value)
            }
            Transport::Native => match native::complete(&body, run) {
                // The model's frame id is not a generation id.
                Ok(mut value) => {
                    value["id"] = Value::Null;
                    (Vec::new(), value)
                }
                Err(e) => {
                    self.messages.pop();
                    return Err(e);
                }
            },
        };
        let total = start.elapsed();
        let mut reply = reply_json(&headers, &value, &self.model);
        reply["timing"] = TurnStats {
            total,
            ..TurnStats::default()
        }
        .timing_json();
        if let Some(content) = reply["content"].as_str() {
            self.messages
                .push(json!({"role": "assistant", "content": content}));
            self.last_reply = Some(content.to_string());
        }
        Ok(reply)
    }

    /// Send one user turn, stream the answer to stdout, remember both sides.
    /// With tools on, a reply that asks for tools runs them and asks again, up
    /// to `--max-turns` times (`agent::DEFAULT_MAX_ROUNDS` unless set). `Ok(Some(mark))` when a footer was
    /// printed under the reply and can be erased later (see `erase_rows`).
    fn turn(&mut self, user: &str) -> Result<Option<FooterMark>, String> {
        self.turn_with(user, native::can_run_here(&self.model), native::system_run)
    }

    /// `turn` with the system model's availability and runner given, so tests
    /// run it on any machine.
    fn turn_with<R>(
        &mut self,
        user: &str,
        available: bool,
        run: R,
    ) -> Result<Option<FooterMark>, String>
    where
        R: FnOnce(FmSession, mpsc::Sender<FmEvent>) + Copy + Send + 'static,
    {
        let transport = native::transport(&self.model, available);
        let key = match transport {
            Transport::Gateway => self.require_key()?,
            Transport::Native => String::new(),
        };
        let checkpoint = self.messages.len();
        self.messages.push(json!({"role": "user", "content": user}));
        let _guard = self.cancellable.then(CancelOnCtrlC::arm);
        let start = Instant::now();
        let mut rounds = 0;
        let mut spent = ChunkMeta::default();
        let mut first_token = None;
        let (headers, streamed) = loop {
            rounds += 1;
            let body = self.request_body(true, transport);
            let round = Instant::now();
            let show_reasoning = self.prints_to_terminal();
            let (headers, streamed) = match transport {
                Transport::Gateway => {
                    let (status, headers, mut reader) =
                        match http_post_stream_headers(&self.url, &key, &body.to_string()) {
                            Ok(r) => r,
                            Err(e) => {
                                self.messages.truncate(checkpoint);
                                return Err(e);
                            }
                        };
                    if !(200..300).contains(&status) {
                        self.messages.truncate(checkpoint);
                        let mut text = String::new();
                        let _ = reader.read_to_string(&mut text);
                        return Err(crate::http::status_error(status, &text));
                    }
                    let reader = io::BufReader::new(reader);
                    let streamed = stream_live(
                        reader,
                        &mut crate::out::Stdout,
                        round,
                        &CANCEL,
                        show_reasoning,
                    );
                    (headers, streamed)
                }
                Transport::Native => match native::stream(&body, run) {
                    Ok(reader) => {
                        let streamed = stream_live(
                            reader,
                            &mut crate::out::Stdout,
                            round,
                            &CANCEL,
                            show_reasoning,
                        );
                        (Vec::new(), streamed)
                    }
                    Err(e) => {
                        self.messages.truncate(checkpoint);
                        return Err(e);
                    }
                },
            };
            let mut streamed = match streamed {
                Ok(s) => s,
                Err(e) => {
                    println!();
                    self.messages.truncate(checkpoint);
                    return Err(e);
                }
            };
            println!();
            if streamed.cancelled {
                self.messages.truncate(checkpoint);
                println!("{}", term::dim("(stopped)"));
                return Ok(None);
            }
            if first_token.is_none() {
                first_token = streamed.ttft.map(|t| round.duration_since(start) + t);
            }
            // Tokens and cost add up over the rounds; the rest is the last round's.
            let meta = std::mem::take(&mut streamed.meta);
            spent.usage = match (spent.usage, meta.usage) {
                (Some(a), Some(b)) => Some((a.0 + b.0, a.1 + b.1)),
                (a, b) => b.or(a),
            };
            spent.reasoning_tokens = sum_opt(spent.reasoning_tokens, meta.reasoning_tokens);
            spent.cost = match (spent.cost, meta.cost) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => b.or(a),
            };
            spent.model = meta.model.or(spent.model.take());
            spent.request_id = meta.request_id.or(spent.request_id.take());
            spent.chunk_id = meta.chunk_id.or(spent.chunk_id.take());

            if streamed.tool_calls.is_empty() || self.agent.is_none() {
                break (headers, streamed);
            }
            let max_rounds = self.agent.as_ref().map_or(0, |a| a.max_rounds);
            if rounds >= max_rounds {
                self.messages.truncate(checkpoint);
                return Err(format!(
                    "Stopped after {max_rounds} rounds of tool calls without a final answer. \
Raise --max-turns to allow more."
                ));
            }
            self.messages.push(Agent::assistant_message(
                &streamed.reply,
                &streamed.tool_calls,
            ));
            let agent = self.agent.as_mut().expect("checked above");
            let results = agent.run_calls(
                &streamed.tool_calls,
                &mut crate::out::stdin_lines(),
                &mut crate::out::Stdout,
            );
            self.messages.extend(results);
        };
        self.messages
            .push(json!({"role": "assistant", "content": streamed.reply}));
        self.last_reply = Some(streamed.reply.clone());
        let mut stats = TurnStats::new(&headers, spent, first_token, start.elapsed());
        stats.rounds = rounds;
        if transport == Transport::Native {
            native::settle(&mut stats);
        }
        self.usage.add(&stats);
        if self.footer == FooterMode::Off {
            return Ok(None);
        }
        let footer = match transport {
            Transport::Gateway => stats.footer(),
            Transport::Native => native::footer(&stats),
        };
        Ok(print_footer(&footer))
    }

    /// A turn is impossible without a key; `/login` sets one.
    fn require_key(&self) -> Result<String, String> {
        self.key
            .clone()
            .ok_or_else(|| "No API key configured. Type /login to sign in, or /help.".to_string())
    }

    /// Reasoning is shown only to a person: never into a pipe.
    fn prints_to_terminal(&self) -> bool {
        io::stdout().is_terminal()
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Session {
            url: String::new(),
            key: Some("sk-ar-v1-testkey0123456789".into()),
            profile: None,
            model: "anyrouter/auto".into(),
            messages: Vec::new(),
            system: None,
            reasoning_effort: None,
            footer: FooterMode::Ephemeral,
            usage: Usage::default(),
            last_reply: None,
            agent: None,
            cancellable: false,
        }
    }
}

fn sum_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    }
}

/// Rough token budget for an Anthropic-style `thinking` block. The gateway
/// maps `reasoning_effort` itself; this keeps the `thinking` spelling sane.
fn effort_budget(effort: &str) -> u64 {
    match effort {
        "minimal" => 1024,
        "low" => 2048,
        "medium" => 4096,
        "high" => 8192,
        "xhigh" => 16384,
        _ => 32768, // max
    }
}

/// Terminal size (columns, rows) when a footer was printed.
type FooterMark = (u16, u16);

fn terminal_size() -> Option<FooterMark> {
    crossterm::terminal::size().ok().filter(|(c, _)| *c > 0)
}

/// Display width of `c`; anything outside ASCII (bar the two footer
/// separators) counts double, so a line is never cut too late.
fn char_width(c: char) -> usize {
    if c.is_ascii() || matches!(c, '→' | '·') {
        1
    } else {
        2
    }
}

/// `line` without control characters, cut to at most `cols - 1` columns so it
/// can never wrap onto a second row.
fn fit_to_width(line: &str, cols: usize) -> String {
    let max = cols.saturating_sub(1);
    let mut used = 0;
    let mut out = String::new();
    for c in line.chars().filter(|c| !c.is_control()) {
        used += char_width(c);
        if used > max {
            break;
        }
        out.push(c);
    }
    out
}

/// Print the dim footer line. Returns the terminal size to erase it by, or
/// `None` when the size is unknown (the line is then left alone for good).
fn print_footer(footer: &str) -> Option<FooterMark> {
    let size = terminal_size();
    let line = match size {
        Some((cols, _)) => fit_to_width(footer, usize::from(cols)),
        None => footer.chars().filter(|c| !c.is_control()).collect(),
    };
    println!("{}", term::dim(&line));
    size
}

/// True when stdin already holds input (or cannot be asked). That input was
/// typed while the reply streamed and its echo is already on screen, so the
/// screen no longer matches what the erase assumes. Never flushes it.
#[cfg(unix)]
fn stdin_has_pending() -> bool {
    let mut fd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    unsafe { libc::poll(&mut fd, 1, 0) != 0 }
}

#[cfg(not(unix))]
fn stdin_has_pending() -> bool {
    true
}

/// How many input rows to step over to erase the footer above the prompt the
/// user just submitted, or `None` when erasing is not certain. A stale dim
/// line is fine; deleting reply text or typing never is.
fn erase_rows(
    mark: FooterMark,
    now: Option<FooterMark>,
    submitted: &str,
    pending: bool,
) -> Option<usize> {
    let printable = submitted.bytes().all(|b| (0x20..0x7f).contains(&b));
    if pending || now != Some(mark) || !printable {
        return None;
    }
    // "> " prompt plus the echoed input, wrapped at the terminal width.
    Some((2 + submitted.len()).div_ceil(usize::from(mark.0)).max(1))
}

/// The cursor sits below the echoed input (`rows` lines); the footer is the
/// line right above that.
fn erase_footer(rows: usize) {
    print!("\x1b[{}A\r\x1b[M\x1b[{}B", rows + 1, rows);
    let _ = crate::out::Stdout.flush();
}

pub(crate) fn run_chat(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let path = config_path(parsed, env);
    let existing = load_config_if_present(&path);
    let profile = existing
        .as_ref()
        .and_then(|c| c.profiles.get(&c.active_profile));
    let profile_name = existing.as_ref().map(|c| c.active_profile.clone());
    let base = resolve_base_url(&parsed.flags, profile)?;
    // `anyr chat` without a key still opens the REPL: `/login` is one command
    // away. A non-interactive run has nowhere to type it, so it stays an error.
    let key = resolve_api_key(&parsed.flags, env, profile);
    let interactive = term::is_interactive();
    let model = get_string_flag(&parsed.flags, "model")
        .or_else(|| profile.map(|p| p.default_model().to_string()))
        .unwrap_or_else(|| crate::config::DEFAULT_MODEL.to_string());
    // The system model runs here and needs no key.
    let on_device = LOCAL_MODEL_BUILD && native::can_run_here(&catalog_model_id(&model));
    if key.is_none() && !interactive && !on_device {
        return Err(no_key_error());
    }
    let machine = term::machine_output(parsed, env);

    // A footer needs the whole run on a terminal, and only when the user did
    // not ask for machine output.
    let on_terminal = io::stdout().is_terminal() && io::stderr().is_terminal() && !machine;
    let footer = match get_string_flag(&parsed.flags, "footer") {
        Some(mode) => FooterMode::parse(&mode)?,
        None if on_terminal => FooterMode::Ephemeral,
        None => FooterMode::Off,
    };

    let yolo = parsed.flag_true("yolo") || parsed.flag_true("auto-approve");
    let max_rounds = match get_string_flag(&parsed.flags, "max-turns") {
        None => agent::DEFAULT_MAX_ROUNDS,
        Some(n) => n.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| {
            format!(
                "{}Invalid --max-turns \"{n}\". Expected a positive number.",
                crate::cmd::dispatch::USAGE
            )
        })?,
    };
    let buffered_early = parsed.flag_true("json") || parsed.flag_true("no-stream");
    let mut session = Session {
        url: join_api(&base, "/v1/chat/completions"),
        key,
        profile: profile_name,
        model: catalog_model_id(&model),
        messages: Vec::new(),
        system: get_string_flag(&parsed.flags, "system"),
        reasoning_effort: get_string_flag(&parsed.flags, "effort"),
        footer,
        usage: Usage::default(),
        last_reply: None,
        // Tools need someone to approve them (a terminal) or `--yolo`; machine
        // output and `--no-tools` keep plain chat.
        agent: (!buffered_early && !parsed.flag_true("no-tools") && (interactive || yolo))
            .then(|| Agent::new(yolo, max_rounds)),
        cancellable: false,
    };
    if let Some(effort) = session.reasoning_effort.clone() {
        if !REASONING_LEVELS.contains(&effort.as_str()) {
            return Err(format!(
                "Invalid --effort \"{effort}\". Expected one of: {}.",
                REASONING_LEVELS.join(", ")
            ));
        }
    }
    if let Some(system) = &session.system {
        session
            .messages
            .push(json!({"role": "system", "content": system}));
    }

    let json_out = parsed.flag_true("json");
    let buffered = json_out || parsed.flag_true("no-stream");
    // Bind first: the stdin lock must drop before the arm below reads stdin.
    let words = read_prompt(&parsed.passthrough, &mut crate::out::stdin_lines())?;
    let prompt = match words {
        Some(p) => Some(p),
        None if !interactive => {
            let mut piped = String::new();
            crate::out::WaitingStdin
                .read_to_string(&mut piped)
                .map_err(|e| format!("Could not read stdin: {e}"))?;
            Some(piped)
        }
        None => None,
    };
    if let Some(prompt) = prompt {
        let prompt = prompt.trim();
        if prompt.is_empty() {
            return Err(crate::cmd::dispatch::hint(CHAT_USAGE));
        }
        if !buffered {
            session.turn(prompt)?;
            return Ok(0);
        }
        let reply = session.ask(prompt)?;
        if json_out {
            crate::exit::print_data(&reply);
        } else {
            println!("{}", reply["content"].as_str().unwrap_or_default());
        }
        return Ok(0);
    }
    if buffered {
        return Err(crate::cmd::dispatch::hint(CHAT_USAGE));
    }
    run_repl(&mut session, parsed, env, &path, &base)
}

/// The interactive loop. Owns footer erasure, history and slash commands.
fn run_repl(
    session: &mut Session,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    config_path: &std::path::Path,
    base: &str,
) -> Result<i32, String> {
    let use_editor = repl::can_use_editor(parsed, env);
    if session.key.is_none() && !native::can_run_here(&session.model) {
        eprintln!(
            "{}",
            term::warn("No API key configured. Type /login to sign in, or /help.")
        );
    }
    eprintln!(
        "{}",
        term::dim(&format!(
            "{}  (type /help for commands, /exit or Ctrl-D to quit)",
            session.model
        ))
    );
    session.cancellable = true;

    let ctx = slash::Env {
        parsed,
        env,
        config_path: config_path.to_path_buf(),
        base: base.to_string(),
        profile: session.profile.clone(),
    };

    let mut editor = LineEditor::new();
    let mut footer_up: Option<FooterMark> = None;
    // Ctrl-C on an empty line asks again before it quits.
    let mut interrupted = false;
    loop {
        // Input typed while the reply streamed was echoed by the tty before
        // the next prompt drew, so the screen no longer matches the footer's
        // assumed position. Check before the read consumes it.
        let pending = footer_up.is_some() && stdin_has_pending();
        let input = if use_editor {
            repl::read_with_editor(&mut editor, &mut io::stderr())
        } else {
            // The fallback treats Ctrl-C as an empty line, which the REPL
            // ignores.
            Ok(repl::read_plain(
                &mut crate::out::stdin_lines(),
                &mut io::stderr(),
            ))
        }?;
        let line = match input {
            Input::Eof => {
                eprintln!();
                return Ok(0);
            }
            Input::Interrupt => {
                if interrupted {
                    return Ok(0);
                }
                interrupted = true;
                eprintln!("{}", term::dim("(press Ctrl-C again, or Ctrl-D, to exit)"));
                continue;
            }
            Input::Line(line) => line,
        };
        interrupted = false;
        if let Some(mark) = footer_up.take() {
            if session.footer == FooterMode::Ephemeral {
                if let Some(rows) = erase_rows(mark, terminal_size(), &line, pending) {
                    erase_footer(rows);
                }
            }
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // The words alone also leave, as they did before slash commands.
        if matches!(line, "exit" | "quit") {
            return Ok(0);
        }
        if slash::is_slash(line) {
            match slash::parse(line) {
                Ok(command) => {
                    if command.name != "exit" {
                        editor.remember(line);
                    }
                    match slash::run(session, &command, &ctx, &mut io::stderr()) {
                        Ok(slash::Outcome::Exit) => return Ok(0),
                        Ok(slash::Outcome::Continue | slash::Outcome::NotACommand) => {}
                        Err(e) => {
                            eprintln!("{} {}", term::err("error:"), term::dim(&shown(&e)))
                        }
                    }
                }
                Err(_) => eprintln!(
                    "{} A lone \"/\" is not a command. Type /help.",
                    term::err("error:")
                ),
            }
            continue;
        }
        editor.remember(line);
        // A failed turn must not end the session.
        match session.turn(line) {
            Ok(mark) => footer_up = mark,
            Err(e) => eprintln!("{} {}", term::err("error:"), term::dim(&shown(&e))),
        }
    }
}

/// An error as the REPL prints it: no exit-code tag, no secrets.
fn shown(error: &str) -> String {
    mask_secrets(&crate::exit::classify(error).1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader whose every read fails, as ureq's body does when macOS refuses
    /// its post-header setsockopt on a reset socket.
    struct Refused(io::Error);
    impl Read for Refused {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(self.0.kind(), self.0.to_string()))
        }
    }

    #[test]
    fn a_reset_socket_reads_as_a_closed_connection_not_os_error_22() {
        let refused = Refused(io::Error::from(io::ErrorKind::InvalidInput));
        let err = stream_reply(io::BufReader::new(refused), &mut Vec::new()).unwrap_err();
        assert!(err.contains("server closed the connection"), "{err}");
        assert!(!err.contains("os error"), "{err}");
    }

    #[test]
    fn other_read_errors_keep_their_own_reason() {
        let refused = Refused(io::Error::new(io::ErrorKind::TimedOut, "timed out reading"));
        let err = stream_reply(io::BufReader::new(refused), &mut Vec::new()).unwrap_err();
        assert!(err.starts_with("Stream interrupted: timed out"), "{err}");
    }

    #[test]
    fn a_dash_word_reads_stdin_so_a_prompt_and_piped_text_combine() {
        let mut stdin = "diff --git a b\n+x\n".as_bytes();
        let words = vec!["review this".to_string(), "-".to_string()];
        let got = read_prompt(&words, &mut stdin).unwrap();
        assert_eq!(got.as_deref(), Some("review this diff --git a b\n+x"));
        // No words: the caller decides (stdin or REPL); stdin is untouched.
        let mut untouched = "keep".as_bytes();
        assert_eq!(read_prompt(&[], &mut untouched).unwrap(), None);
        assert_eq!(untouched, b"keep");
    }

    #[test]
    fn reply_json_prefers_the_generation_header_then_request_id() {
        let body = json!({
            "id": "chatcmpl-1",
            "model": "z-ai/glm",
            "anyrouter_metadata": {"requestId": "req_9"},
            "choices": [{"message": {"content": "ok"}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 3, "completion_tokens": 1}
        });
        let with_header = vec![("x-anyrouter-generation-id".to_string(), "gen_7".to_string())];
        assert_eq!(reply_json(&with_header, &body, "auto")["id"], "gen_7");
        let v = reply_json(&[], &body, "auto");
        assert_eq!(v["id"], "req_9");
        assert_eq!(v["content"], "ok");
        assert_eq!(v["finish_reason"], "stop");
        assert_eq!(v["model"], "z-ai/glm");
        assert_eq!(v["usage"]["completion_tokens"], 1);
    }

    #[test]
    fn sse_lines_decode_deltas_done_and_noise() {
        let Sse::Chunk {
            delta,
            reasoning,
            meta,
            ..
        } = parse_sse_line(
            r#"data: {"id":"g1","model":"m","choices":[{"delta":{"content":"Hi"}}]}"#,
        )
        else {
            panic!("expected a chunk");
        };
        assert_eq!(delta.as_deref(), Some("Hi"));
        assert_eq!(reasoning, None);
        assert_eq!(meta.model.as_deref(), Some("m"));
        assert_eq!(meta.chunk_id.as_deref(), Some("g1"));
        assert_eq!(parse_sse_line("data: [DONE]"), Sse::Done);
        assert_eq!(parse_sse_line(": keep-alive"), Sse::Skip);
        let Sse::Chunk { delta, .. } =
            parse_sse_line(r#"data: {"choices":[{"delta":{"role":"assistant"}}]}"#)
        else {
            panic!("expected a chunk");
        };
        assert_eq!(delta, None);
    }

    #[test]
    fn tool_calls_of_a_whole_completion_stay_apart() {
        // WHY: they carry no `index`, and calls sharing one are joined into one.
        let body = r#"{"choices":[{"message":{"content":null,"tool_calls":[
          {"id":"a","function":{"name":"bash","arguments":"{}"}},
          {"id":"b","function":{"name":"bash","arguments":"{}"}}]}}]}"#;
        let mut calls = Vec::new();
        read_events(body.as_bytes(), |ev| {
            if let Event::ToolCall(c) = ev {
                calls.push((c.index, c.id));
            }
            true
        });
        assert_eq!(calls, [(0, Some("a".into())), (1, Some("b".into()))]);
    }

    #[test]
    fn tool_call_fragments_parse_with_their_index() {
        let Sse::Chunk { tool_calls, .. } = parse_sse_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"id":"c","function":{"name":"bash","arguments":"{\"co"}}]}}]}"#,
        ) else {
            panic!("not a chunk")
        };
        assert_eq!(
            tool_calls,
            vec![ToolDelta {
                index: 1,
                id: Some("c".into()),
                name: Some("bash".into()),
                arguments: "{\"co".into()
            }]
        );
    }

    #[test]
    fn reasoning_content_streams_apart_from_the_answer() {
        let Sse::Chunk {
            delta,
            reasoning,
            meta,
            ..
        } = parse_sse_line(r#"data: {"choices":[{"delta":{"reasoning_content":"think"}}]}"#)
        else {
            panic!("expected a chunk");
        };
        assert_eq!(delta, None);
        assert_eq!(reasoning.as_deref(), Some("think"));
        assert_eq!(meta.reasoning_tokens, None);
        // `reasoning` is the other spelling some gateways use.
        let Sse::Chunk { reasoning, .. } =
            parse_sse_line(r#"data: {"choices":[{"delta":{"reasoning":"hmm"}}]}"#)
        else {
            panic!("expected a chunk");
        };
        assert_eq!(reasoning.as_deref(), Some("hmm"));
    }

    #[test]
    fn reasoning_tokens_come_from_usage_or_the_gateway_metadata() {
        let Sse::Chunk { meta, .. } = parse_sse_line(
            r#"data: {"usage":{"prompt_tokens":3,"completion_tokens":40,"completion_tokens_details":{"reasoning_tokens":32}}}"#,
        ) else {
            panic!("chunk")
        };
        assert_eq!(meta.usage, Some((3, 40)));
        assert_eq!(meta.reasoning_tokens, Some(32));
        let Sse::Chunk { meta, .. } = parse_sse_line(
            r#"data: {"anyrouter_metadata":{"usage":{"inputTokens":1,"outputTokens":9,"reasoningTokens":7}}}"#,
        ) else {
            panic!("chunk")
        };
        assert_eq!(meta.usage, Some((1, 9)));
        assert_eq!(meta.reasoning_tokens, Some(7));
    }

    const FINAL: &str = r#"data: {"id":"gen-1","model":"cohere/x","choices":[{"delta":{"content":""}}],"usage":{"prompt_tokens":2,"completion_tokens":36,"cost":0.0012}}"#;
    const META: &str = r#"data: {"id":"req_9725c9bdc61c4a74","model":"cohere/x","choices":[],"anyrouter_metadata":{"requestId":"req_9725c9bdc61c4a74"}}"#;

    #[test]
    fn stats_come_from_the_final_usage_and_metadata_chunks() {
        let mut meta = ChunkMeta::default();
        for l in [FINAL, META] {
            let Sse::Chunk { meta: m, .. } = parse_sse_line(l) else {
                panic!("chunk")
            };
            meta.absorb(m);
        }
        let stats = TurnStats::new(
            &[],
            meta,
            Some(Duration::from_millis(250)),
            Duration::from_millis(1400),
        );
        assert_eq!(
            stats.footer(),
            "cohere/x · 2→36 tokens · first token 250ms · 1.4s · 31 tok/s · $0.0012 · req_9725c9bd"
        );
    }

    #[test]
    fn a_reasoning_share_shows_inside_the_token_count() {
        let stats = TurnStats {
            prompt_tokens: Some(128),
            completion_tokens: Some(512),
            reasoning_tokens: Some(384),
            total: Duration::from_secs(1),
            ..TurnStats::default()
        };
        assert!(
            stats
                .footer()
                .starts_with("128→512 tokens (384 reasoning) · 1.0s"),
            "{}",
            stats.footer()
        );
        // Zero reasoning is not worth showing.
        let none = TurnStats {
            prompt_tokens: Some(1),
            completion_tokens: Some(2),
            reasoning_tokens: Some(0),
            total: Duration::from_secs(1),
            ..TurnStats::default()
        };
        assert!(
            none.footer().starts_with("1→2 tokens · 1.0s"),
            "{}",
            none.footer()
        );
        assert!(!none.footer().contains("reasoning"));
    }

    #[test]
    fn footer_leaves_out_what_the_server_did_not_send() {
        let stats = TurnStats {
            total: Duration::from_millis(800),
            ..TurnStats::default()
        };
        assert_eq!(stats.footer(), "800ms");
        let free = TurnStats {
            cost: Some(0.0),
            total: Duration::from_millis(800),
            ..TurnStats::default()
        };
        assert_eq!(free.footer(), "800ms · free");
    }

    #[test]
    fn the_generation_header_wins_the_request_id() {
        let headers = vec![
            ("x-request-id".to_string(), "req_h".to_string()),
            ("x-anyrouter-generation-id".to_string(), "gen_h".to_string()),
        ];
        let meta = ChunkMeta {
            request_id: Some("req_m".into()),
            ..ChunkMeta::default()
        };
        let s = TurnStats::new(&headers, meta, None, Duration::ZERO);
        assert_eq!(s.request_id.as_deref(), Some("gen_h"));
    }

    /// A reader that yields one SSE line per `read` call, so the stream is
    /// consumed in separate steps like a real socket.
    struct Trickle(std::collections::VecDeque<Vec<u8>>);
    impl Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(chunk) = self.0.pop_front() else {
                return Ok(0);
            };
            buf[..chunk.len()].copy_from_slice(&chunk);
            Ok(chunk.len())
        }
    }

    /// Records the size of every `write` call.
    #[derive(Default)]
    struct Writes(Vec<usize>);
    impl Write for Writes {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.push(b.len());
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn trickle(lines: &[&str]) -> io::BufReader<Trickle> {
        let parts = lines.iter().map(|l| format!("{l}\n\n").into_bytes());
        io::BufReader::new(Trickle(parts.collect()))
    }

    #[test]
    fn live_stream_writes_each_delta_separately_and_reports_ttft() {
        let lines = [
            r#"data: {"choices":[{"delta":{"content":"a"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"bc"}}]}"#,
            FINAL,
            "data: [DONE]",
        ];
        let mut out = Writes::default();
        let s = stream_live(
            trickle(&lines),
            &mut out,
            Instant::now(),
            &AtomicBool::new(false),
            false,
        )
        .unwrap();
        assert_eq!(s.reply, "abc");
        assert_eq!(
            out.0,
            vec![1, 2],
            "one write per delta, before the stream ended"
        );
        assert!(s.ttft.is_some());
        assert_eq!(s.meta.usage, Some((2, 36)));
        assert!(!s.cancelled);
    }

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for e in chars.by_ref() {
                    if e == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn reasoning_streams_into_a_thought_box_that_closes_before_the_answer() {
        let lines = [
            r#"data: {"choices":[{"delta":{"reasoning_content":"first line\nsec"}}]}"#,
            r#"data: {"choices":[{"delta":{"reasoning_content":"ond"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"done"}}]}"#,
            "data: [DONE]",
        ];
        let run = |show: bool| {
            let mut out = Vec::new();
            let s = stream_live(
                trickle(&lines),
                &mut out,
                Instant::now(),
                &AtomicBool::new(false),
                show,
            )
            .unwrap();
            (s, strip_ansi(&String::from_utf8(out).unwrap()))
        };
        let (s, text) = run(true);
        assert_eq!(s.reasoning, "first line\nsecond");
        assert_eq!(s.reply, "done");
        let rows: Vec<&str> = text.lines().collect();
        assert_eq!(&rows[..3], ["╭─ Thought ─────", "│ first line", "│ second"]);
        assert!(rows[3].starts_with("╰─ "), "{rows:?}");
        assert_eq!(rows[4], "done");
        // A pipe gets the answer alone.
        let (_, text) = run(false);
        assert_eq!(text, "done");
    }

    #[test]
    fn the_footer_is_cut_to_one_row_and_stripped_of_control_chars() {
        let cut = fit_to_width("cohere/x · 7→11 tokens · 1.4s", 12);
        assert_eq!(cut, "cohere/x · ");
        assert!(cut.chars().count() < 12, "leave the last column free");
        // WHY: a model name comes from the server; an escape must not run.
        assert_eq!(fit_to_width("a\x1b[2Jb", 80), "a[2Jb");
        // Wide characters count double, so the line stops early, never late.
        assert_eq!(fit_to_width("日本語日本語", 8), "日本語");
    }

    #[test]
    fn erase_only_when_the_screen_is_the_one_we_drew() {
        let mark = (80, 24);
        fn ok(now: Option<FooterMark>, line: &str, pending: bool) -> Option<usize> {
            erase_rows((80, 24), now, line, pending)
        }
        assert_eq!(ok(Some(mark), "hello", false), Some(1));
        // 2 + 100 columns of echo wrap onto a second row.
        assert_eq!(ok(Some(mark), &"a".repeat(100), false), Some(2));
        // Typed ahead: its echo is already on screen.
        assert_eq!(ok(Some(mark), "hello", true), None);
        // Resized (reflow moved the footer) or size unknown.
        assert_eq!(ok(Some((60, 24)), "hello", false), None);
        assert_eq!(ok(Some((80, 30)), "hello", false), None);
        assert_eq!(ok(None, "hello", false), None);
        // Non-ASCII or control input may wrap unpredictably.
        assert_eq!(ok(Some(mark), "héllo", false), None);
        assert_eq!(ok(Some(mark), "a\tb", false), None);
    }

    #[cfg(unix)]
    #[test]
    fn ctrl_c_handler_is_put_back_as_it_was() {
        let sig = |h| unsafe { libc::signal(libc::SIGINT, h) };
        // A parent that ignores SIGINT must still be ignoring it afterwards.
        sig(libc::SIG_IGN);
        drop(CancelOnCtrlC::arm());
        assert_eq!(sig(libc::SIG_DFL), libc::SIG_IGN);
        // And a default disposition comes back as the default.
        drop(CancelOnCtrlC::arm());
        assert_eq!(sig(libc::SIG_DFL), libc::SIG_DFL);
    }

    #[test]
    fn a_set_cancel_flag_stops_the_reply_without_an_error() {
        struct Hang;
        impl Read for Hang {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                std::thread::sleep(Duration::from_secs(5));
                Ok(0)
            }
        }
        let cancel = AtomicBool::new(true);
        let t = Instant::now();
        let s = stream_live(
            io::BufReader::new(Hang),
            &mut Writes::default(),
            t,
            &cancel,
            false,
        )
        .unwrap();
        assert!(s.cancelled);
        assert!(
            t.elapsed() < Duration::from_secs(2),
            "must not wait on the socket"
        );
    }

    #[test]
    fn stream_reply_writes_each_delta_and_stops_at_done() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n\
                   data: [DONE]\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n";
        let mut out = Vec::new();
        let reply = stream_reply(sse.as_bytes(), &mut out).unwrap();
        assert_eq!(reply, "Hello");
        assert_eq!(String::from_utf8(out).unwrap(), "Hello");
    }
}
