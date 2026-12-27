//! `anyr prompt <search|get|vote|comment|review>`: the prompt library at
//! anyrouter.dev/prompts.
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

pub(crate) const SUBCOMMANDS: &[&str] = &["search", "get", "vote", "comment", "review"];

/// Text a server or another user wrote, safe to print in a table cell.
fn cell(v: &Value, key: &str) -> String {
    term::strip_ansi(&text(v.get(key)))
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
        [] => {
            print!("{}", crate::help::command_help("prompt").unwrap_or_default());
            Ok(0)
        }
        ["search", rest @ ..] if !rest.is_empty() => search(&ctx, parsed, &rest.join(" ")),
        ["get", slug] => show(&ctx, slug),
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
            "Usage: {bin} prompt search <words> | get <slug> | vote <slug> up|down | comment <slug> <text|-> | review <slug> --rating 1-5 <text|->",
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

fn search(ctx: &Ctx, parsed: &ParsedArgs, words: &str) -> Result<i32, String> {
    let limit = parse_limit(get_string_flag(&parsed.flags, "limit").as_deref(), 100)?;
    let page = match get_string_flag(&parsed.flags, "page") {
        None => 1,
        Some(p) => p
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| hint("--page must be a whole number from 1."))?,
    };
    let url = format!(
        "/v1/community-prompts?search={}&page={page}&limit={}",
        encode(words),
        limit.unwrap_or(20)
    );
    let found = get(&no_key(ctx), &url, false)?;
    if ctx.json {
        print_json(&found);
        return Ok(0);
    }
    let prompts = rows(&found);
    if prompts.is_empty() {
        eprintln!("No prompts found.");
        return Ok(0);
    }
    let table: Vec<Vec<String>> = prompts
        .iter()
        .map(|p| {
            ["id", "title", "category", "upvotes"]
                .map(|k| cell(p, k))
                .into()
        })
        .collect();
    print_table(&["slug", "title", "category", "votes"], &table);
    let total = found.get("total").and_then(Value::as_u64).unwrap_or(0);
    if total > u64::from(page) * u64::from(limit.unwrap_or(20)) {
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
fn printable(body: &str) -> String {
    term::strip_ansi(body)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// Only the prompt text on stdout, so it can be piped into an agent.
fn show(ctx: &Ctx, slug: &str) -> Result<i32, String> {
    let prompt = data(get(&no_key(ctx), &path(slug, ""), false)?);
    if ctx.json {
        print_json(&prompt);
        return Ok(0);
    }
    let body = prompt
        .get("body")
        .and_then(Value::as_str)
        .ok_or("The server sent a prompt with no text.")?;
    println!("{}", printable(body).trim_end_matches('\n'));
    Ok(0)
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
