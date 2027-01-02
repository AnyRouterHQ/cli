//! `anyr prompt <list|trending|search|get|vote|comment|review>`: the prompt
//! library at anyrouter.dev/prompts. Bare `anyr prompt` opens the picker
//! (`prompt_picker.rs`).
//!
//! Reading is public. A vote, a comment and a review take the login or API key,
//! or a management key with `write:prompts`.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::api::{context, encode, get, read_file_capped, read_stdin, rows, send, Ctx};
use crate::cmd::dispatch::hint;
use crate::cmd::view::{parse_limit, print_json, print_table, text};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::term;

pub(crate) const SUBCOMMANDS: &[&str] = &[
    "list", "trending", "search", "get", "vote", "comment", "review",
];

/// What `--sort` takes. The server ignores any other word and answers in the
/// newest order, so the CLI refuses it first.
pub(crate) const SORTS: &[&str] = &["trending", "newest", "top", "copied", "rated"];

/// What `--category` takes: `PROMPT_CATEGORIES` in the API's `config/schema.ts`.
pub(crate) const CATEGORIES: &[&str] = &[
    "anyrouter",
    "coding-agent",
    "great-results",
    "system-prompt",
    "skills",
    "design-md",
    "loop",
];

/// Text a server or another user wrote, safe to print in a table cell.
fn cell(v: &Value, key: &str) -> String {
    cell_of(&text(v.get(key)))
}

/// `cell`, for text already pulled out of the answer.
pub(crate) fn cell_of(raw: &str) -> String {
    term::strip_ansi(raw)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn path(slug: &str, tail: &str) -> String {
    // A slug is one path segment; `encode` keeps slashes.
    let slug = encode(slug).replace('/', "%2F");
    format!("/v1/community-prompts/{slug}{tail}")
}

pub(crate) fn run_prompt(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let words: Vec<&str> = parsed.passthrough.iter().map(String::as_str).collect();
    let ctx = writer(context(parsed, env)?);
    match words.as_slice() {
        #[cfg(feature = "native")]
        [] if !ctx.json && crate::cmd::prompt_picker::person_here() => {
            crate::cmd::prompt_picker::browse(&no_key(&ctx), parsed, env)
        }
        [] => {
            print!("{}", crate::help::command_help("prompt").unwrap_or_default());
            Ok(0)
        }
        ["list"] => browse(&ctx, parsed, None, None),
        ["trending"] => browse(&ctx, parsed, None, Some("trending")),
        ["search", rest @ ..] if !rest.is_empty() => {
            browse(&ctx, parsed, Some(&rest.join(" ")), None)
        }
        ["get", slug] => show(&ctx, parsed, env, slug),
        ["vote", slug, "up"] => vote(&ctx, slug, 1),
        ["vote", slug, "down"] => vote(&ctx, slug, -1),
        ["comment", slug, rest @ ..] => {
            let body = body(parsed, rest, "comment")?;
            let sent = json!({ "body": body, "source": "cli" });
            let data = post_comment(&ctx, slug, &sent)?;
            done(&ctx, &data, &format!("Commented on {slug}."))
        }
        ["review", slug, rest @ ..] => {
            let rating = get_string_flag(&parsed.flags, "rating")
                .and_then(|r| r.parse::<u8>().ok())
                .filter(|r| (1..=5).contains(r))
                .ok_or_else(|| hint("review needs --rating, a whole number from 1 to 5."))?;
            let body = body(parsed, rest, "review")?;
            let sent = json!({ "kind": "review", "rating": rating, "body": body, "source": "cli" });
            let data = post_comment(&ctx, slug, &sent)?;
            done(&ctx, &data, &format!("Reviewed {slug}: {rating}/5."))
        }
        _ => Err(hint(
            "Usage: {bin} prompt [list|trending] | search <words> | get <slug> | vote <slug> up|down | comment <slug> <text|-> | review <slug> --rating 1-5 <text|->",
        )),
    }
}

/// The comment text: the words, `--file <path>`, or stdin when the only word is `-`.
fn body(parsed: &ParsedArgs, words: &[&str], verb: &str) -> Result<String, String> {
    let raw = match (get_string_flag(&parsed.flags, "file"), words) {
        (Some(path), []) => read_file_capped(&path)?,
        (None, ["-"]) => read_stdin()?,
        (None, words) => words.join(" "),
        (Some(_), _) => return Err(hint("Pass the text or --file, not both.")),
    };
    let body = raw.trim();
    if body.is_empty() {
        return Err(hint(&format!(
            "Usage: {{bin}} prompt {verb} <slug> <text>, or --file <path>, or - to read stdin"
        )));
    }
    Ok(body.to_string())
}

fn done(ctx: &Ctx, data: &Value, line: &str) -> Result<i32, String> {
    if ctx.json {
        print_json(data);
    } else {
        println!("{line}");
    }
    Ok(0)
}

fn data(v: Value) -> Value {
    v.get("data").cloned().unwrap_or(v)
}

/// `--category` and `--sort` as the server takes them, or a message naming the
/// valid ones. `forced` is the sort a subcommand fixes (`trending`).
fn filters(
    parsed: &ParsedArgs,
    forced: Option<&'static str>,
) -> Result<(Option<String>, Option<String>), String> {
    let one_of = |what: &str, got: &str, valid: &[&str]| {
        hint(&format!(
            "Unknown {what} \"{got}\". Use one of: {}.",
            valid.join(", ")
        ))
    };
    let category = get_string_flag(&parsed.flags, "category");
    if let Some(c) = category.as_deref().filter(|c| !CATEGORIES.contains(c)) {
        return Err(one_of("category", c, CATEGORIES));
    }
    let sort = get_string_flag(&parsed.flags, "sort");
    if let (Some(fixed), Some(_)) = (forced, &sort) {
        return Err(hint(&format!(
            "{fixed} sets the sort. Use list --sort for another."
        )));
    }
    if let Some(s) = sort.as_deref().filter(|s| !SORTS.contains(s)) {
        return Err(one_of("sort", s, SORTS));
    }
    Ok((category, forced.map(str::to_string).or(sort)))
}

/// `list`, `trending` and `search`: one page of the library, as a table.
fn browse(
    ctx: &Ctx,
    parsed: &ParsedArgs,
    words: Option<&str>,
    forced: Option<&'static str>,
) -> Result<i32, String> {
    let limit = parse_limit(get_string_flag(&parsed.flags, "limit").as_deref(), 100)?.unwrap_or(20);
    let page = match get_string_flag(&parsed.flags, "page") {
        None => 1,
        Some(p) => p
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| hint("--page must be a whole number from 1."))?,
    };
    let (category, sort) = filters(parsed, forced)?;
    let mut query = Vec::new();
    if let Some(w) = words {
        query.push(format!("search={}", encode(w)));
    }
    if let Some(c) = &category {
        query.push(format!("category={c}"));
    }
    if let Some(s) = &sort {
        query.push(format!("sort={s}"));
    }
    query.push(format!("page={page}"));
    query.push(format!("limit={limit}"));
    let found = get(
        &no_key(ctx),
        &format!("/v1/community-prompts?{}", query.join("&")),
        false,
    )?;
    let prompts = rows(&found);
    let trending = sort.as_deref() == Some("trending");
    // An older server ignores `sort=trending` and answers newest first: no
    // ranking at all beats a false one.
    if trending
        && !prompts
            .iter()
            .all(|p| p.get("uses_week").is_some_and(Value::is_u64))
    {
        return Err(
            "This server does not count uses per week yet, so it cannot rank by trending. Use --sort top, copied or newest."
                .into(),
        );
    }
    if ctx.json {
        print_json(&found);
        return Ok(0);
    }
    if prompts.is_empty() {
        eprintln!("No prompts found.");
        return Ok(0);
    }
    let mut keys = vec!["id", "title", "category", "upvotes"];
    let mut heads = vec!["slug", "title", "category", "votes"];
    if trending {
        keys.push("uses_week");
        heads.push("week");
    }
    let table: Vec<Vec<String>> = prompts
        .iter()
        .map(|p| keys.iter().map(|k| cell(p, k)).collect())
        .collect();
    print_table(&heads, &table);
    let total = found.get("total").and_then(Value::as_u64).unwrap_or(0);
    if total > u64::from(page) * u64::from(limit) {
        eprintln!("{total} found. Next: --page {}", page + 1);
    }
    Ok(0)
}

/// Public reads send no key, so a bad or expired one cannot break them.
fn no_key(ctx: &Ctx) -> Ctx {
    Ctx {
        base: ctx.base.clone(),
        key: None,
        management_key: None,
        json: ctx.json,
    }
}

/// A stranger wrote the prompt: keep its lines and tabs, drop codes a terminal would obey.
pub(crate) fn printable(body: &str) -> String {
    term::strip_ansi(body)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// Only the prompt text on stdout, so it can be piped into an agent.
fn show(
    ctx: &Ctx,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    slug: &str,
) -> Result<i32, String> {
    let prompt = data(get(&no_key(ctx), &path(slug, ""), false)?);
    if ctx.json {
        print_json(&prompt);
        return Ok(0);
    }
    let body = prompt
        .get("body")
        .and_then(Value::as_str)
        .ok_or("The server sent a prompt with no text.")?;
    emit(body);
    #[cfg(feature = "native")]
    used(&ctx.base, parsed, env, slug);
    #[cfg(not(feature = "native"))]
    let _ = (parsed, env);
    Ok(0)
}

/// The prompt text and one newline, flushed before anything else happens.
pub(crate) fn emit(body: &str) {
    use std::io::Write;
    println!("{}", printable(body).trim_end_matches('\n'));
    let _ = std::io::stdout().flush();
}

/// Count one use of the prompt, after its text is out. The server counts it
/// with the same anonymous beacon as the copy button on the web page.
///
/// Best effort, and it must cost the command nothing: a detached `anyr
/// __prompt-used` child makes the request, with no key, its output closed,
/// and its own process group. The parent only starts it, about a
/// millisecond, and exits on its own schedule. Off with the telemetry
/// opt-outs: `ANYR_TELEMETRY=0`, `ANYR_NO_TELEMETRY=1`, `DO_NOT_TRACK=1`, or
/// `telemetry: false` in the config.
#[cfg(feature = "native")]
pub(crate) fn used(base: &str, parsed: &ParsedArgs, env: &BTreeMap<String, String>, id: &str) {
    if opted_out(parsed, env) {
        return;
    }
    use std::process::{Command, Stdio};
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = Command::new(exe);
    cmd.args([BEACON_COMMAND, base, id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0000_0208);
    }
    let _ = cmd.spawn();
}

/// The hidden command `used` starts.
#[cfg(feature = "native")]
pub(crate) const BEACON_COMMAND: &str = "__prompt-used";

/// Body of the detached child: one POST with no key and no body, one attempt,
/// the answer ignored.
#[cfg(feature = "native")]
pub(crate) fn send_beacon(base: &str, id: &str) {
    let url = crate::http::join_api(base, &path(id, "/copy"));
    let _ = crate::http::builder_for(&url)
        .timeout(std::time::Duration::from_secs(3))
        .build()
        .post(&url)
        .call();
}

#[cfg(feature = "native")]
fn opted_out(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> bool {
    use crate::autoupdate::env_flag;
    let on = |k: &str| env_flag(env, k) == Some(true);
    let config = crate::key::load_config_if_present(&crate::config::resolve_config_path(
        get_string_flag(&parsed.flags, "config").as_deref(),
        env,
    ));
    env_flag(env, "ANYR_TELEMETRY") == Some(false)
        || on("ANYR_NO_TELEMETRY")
        || on("DO_NOT_TRACK")
        || config.and_then(|c| c.telemetry) == Some(false)
}

fn vote(ctx: &Ctx, slug: &str, vote: i8) -> Result<i32, String> {
    let sent = json!({ "vote": vote, "source": "cli" });
    let got = post(ctx, &path(slug, "/vote"), &sent)?;
    let n = |k: &str| got.get(k).and_then(Value::as_i64).unwrap_or(0);
    let counts = got.get("counted").and_then(Value::as_bool) != Some(false);
    let note = match counts {
        true => "",
        false => {
            "\nYour vote is saved. It counts after your first request or top-up; then vote again."
        }
    };
    let line = format!(
        "Voted {} {slug}: {} up, {} down.{note}",
        if vote > 0 { "up" } else { "down" },
        n("upvotes"),
        n("downvotes")
    );
    done(ctx, &got, &line)
}

fn post_comment(ctx: &Ctx, slug: &str, sent: &Value) -> Result<Value, String> {
    post(ctx, &path(slug, "/comments"), sent).map(data)
}

/// The key every write sends: the login or API key, else the management key.
fn writer(ctx: Ctx) -> Ctx {
    Ctx {
        key: ctx.key.or(ctx.management_key),
        management_key: None,
        ..ctx
    }
}

fn post(ctx: &Ctx, path: &str, sent: &Value) -> Result<Value, String> {
    send(ctx, "POST", path, Some(&sent.to_string()), true).map_err(|e| {
        // The server says why it refused. The generic 403 hint names a key
        // scope after the URL path, which is wrong here.
        match crate::exit::classify(&e).0 == crate::exit::AUTH && e.contains("HTTP 403") {
            true => e.lines().next().unwrap_or_default().to_string(),
            false => e,
        }
    })
}
