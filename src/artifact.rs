//! `anyr artifact` — publish a page or folder and manage the result.
//!
//!   anyr artifact publish <file|dir> [--title T] [--visibility V] [--id ID] [--label L]
//!                         [--show-author|--no-show-author] [--owner-data|--no-owner-data]
//!   anyr artifact ls [--limit N] [--cursor C | --all] | rm <id> | visibility <id> [<v>] [--show-author|--no-show-author] [--owner-data|--no-owner-data]
//!
//! stdout carries the URL (or the server JSON with `--json`); progress and
//! errors go to stderr. Exit codes: 0 ok, 1 error, 2 usage or version
//! conflict, 3 not found, 4 auth.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::api::{confirm, context, exit_for, request, Ctx};
use crate::cmd::dispatch::{usage_exit, USAGE};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::term;

pub const FLAGS: &[&str] = &[
    "profile",
    "base-url",
    "config",
    "key",
    "json",
    "yes",
    "title",
    "visibility",
    "id",
    "label",
    "limit",
    "cursor",
    "all",
    "show-author",
    "no-show-author",
    "owner-data",
    "no-owner-data",
    "connection",
    "tool",
    "data-mode",
    "if-exists",
];

pub const VERBS: &[(&str, &str)] = &[
    ("publish", "Publish a file or folder, print its URL"),
    ("ls", "List your artifacts"),
    ("rm", "Delete an artifact"),
    (
        "visibility",
        "Set private, unlisted or public, and whether your name shows",
    ),
    (
        "data",
        "Change whose data a dashboard shows (owner, viewer, both)",
    ),
    (
        "connection",
        "Choose the MCP tools a connection lets artifacts call",
    ),
];

pub(crate) const DATA_MODES: [&str; 3] = ["owner", "viewer", "both"];

pub(crate) const VISIBILITIES: [&str; 3] = ["private", "unlisted", "public"];

/// The server's name for a visibility. `link` is the old name for `unlisted`
/// and stays accepted so existing scripts keep working.
fn canonical_visibility(v: &str) -> Option<&'static str> {
    match v {
        "link" => Some("unlisted"),
        _ => VISIBILITIES.iter().copied().find(|known| *known == v),
    }
}
/// A single file is sent inline in one JSON body, so it keeps the inline cap.
const MAX_INLINE_BYTES: u64 = 5 * 1024 * 1024;
/// Largest per-file cap of any plan (Pro 50 MB). The server enforces each
/// plan's own cap (Free 10 MB, Go 25 MB, Pro 50 MB) and the 5 MB page/source
/// cap, so the client only rejects what no plan can take.
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// An MP4 or WebM has one cap on every plan.
const MAX_VIDEO_BYTES: u64 = 100 * 1024 * 1024;
const MAX_FILES: usize = 200;
const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;

/// A request that did not succeed, carrying the exit code to return.
struct Fail {
    code: i32,
    message: String,
}

type Res<T> = Result<T, Fail>;

impl Fail {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// One file in a folder publish. Built once so the manifest and the upload
/// loop share the same hash and size.
struct Entry {
    rel: String,
    abs: PathBuf,
    size: u64,
    sha256: String,
}

pub fn run(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    usage_exit(run_inner(parsed, env))
}

fn run_inner(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let bin = crate::help::invoked_bin();
    let args: Vec<&str> = parsed.passthrough.iter().map(String::as_str).collect();
    let Some(verb) = args.first().copied() else {
        return Err(format!(
            "{USAGE}Usage: {bin} artifact <{}>",
            VERBS.iter().map(|(v, _)| *v).collect::<Vec<_>>().join("|")
        ));
    };
    let rest = &args[1..];
    let need = |what: &str| -> Result<&str, String> {
        rest.first()
            .copied()
            .ok_or_else(|| format!("{USAGE}Usage: {bin} artifact {verb} <{what}>"))
    };
    let ctx = context(parsed, env)?;
    let outcome = match verb {
        "publish" => publish(&ctx, parsed, need("file|dir")?),
        "ls" | "list" => list(&ctx, parsed),
        "rm" | "delete" => remove(&ctx, parsed, need("id")?),
        "visibility" => {
            let id = need("id")?;
            set_visibility(&ctx, parsed, id, rest.get(1).copied())
        }
        "data" => set_data(&ctx, parsed, need("id")?),
        "connection" => connection(&ctx, rest),
        other => {
            return Err(format!(
                "{USAGE}unknown artifact command \"{other}\"; use: {}",
                VERBS.iter().map(|(v, _)| *v).collect::<Vec<_>>().join(", ")
            ))
        }
    };
    match outcome {
        Ok(()) => Ok(0),
        Err(f) => {
            let code = crate::exit::refine(f.code, &f.message);
            crate::exit::print(code, &f.message);
            Ok(crate::exit::number(code))
        }
    }
}

fn publish(ctx: &Ctx, parsed: &ParsedArgs, path: &str) -> Res<()> {
    let visibility = visibility_flag(parsed)?;
    let show_author = show_author_flag(parsed)?;
    let owner_data = owner_data_flag(parsed)?;
    let data_mode = data_mode_flag(parsed)?;
    let source = McpSource::from_flags(parsed)?;
    let id = match get_string_flag(&parsed.flags, "id") {
        Some(id) => Some(checked_id(&id)?),
        None => None,
    };
    let src = Path::new(path);
    let meta = fs::metadata(src).map_err(|e| usage(format!("Cannot read {path}: {e}")))?;
    let entries = if meta.is_dir() {
        Some(scan_dir(src)?)
    } else if is_video(src) {
        Some(vec![video_entry(src, meta.len())?])
    } else {
        None
    };
    // Local checks first, so a bad path never costs a network call.
    if source.is_some() && entries.is_some() {
        return Err(usage(
            "--connection and --tool rewrite one dashboard JSON file; pass that file.",
        ));
    }
    let inline_files = match &entries {
        Some(_) => None,
        None => {
            let mut files = inline_file(src, meta.len())?;
            if let Some(s) = &source {
                s.apply(&mut files)?;
            }
            Some(files)
        }
    };
    ctx.key().map_err(|e| Fail::new(crate::exit::AUTH, e))?;
    if visibility.as_deref() == Some("public") {
        confirm_public(parsed, "Publish this artifact as public?")?;
    }

    let mut body = Map::new();
    if let Some(t) = get_string_flag(&parsed.flags, "title") {
        body.insert("title".into(), json!(t));
    }
    if let Some(v) = &visibility {
        body.insert("visibility".into(), json!(v));
    }
    if let Some(l) = get_string_flag(&parsed.flags, "label") {
        body.insert("label".into(), json!(l));
    }
    // Sent only when asked: servers without the field reject unknown keys.
    if let Some(s) = show_author {
        body.insert("show_author".into(), json!(s));
    }
    // Owner data is the `capabilities.owner_data` capability, so it rides in
    // the same map the server validates; sent only when asked.
    if let Some(caps) = capabilities(owner_data, data_mode.as_deref()) {
        body.insert("capabilities".into(), caps);
    }
    let versions_path = match &id {
        Some(id) => {
            let current = current_version(ctx, id)?;
            body.insert("base_version".into(), json!(current));
            format!("/v1/artifacts/{id}/versions")
        }
        None => "/v1/artifacts".to_string(),
    };

    let done = match (entries, inline_files) {
        (Some(entries), _) => {
            body.insert("manifest".into(), manifest(&entries));
            let (_, started) = call(ctx, "POST", &versions_path, Some(&Value::Object(body)))?;
            let upload = started
                .get("upload_id")
                .and_then(Value::as_str)
                .ok_or_else(|| Fail::new(1, "error: server returned no upload_id"))?;
            upload_missing(ctx, upload, &started, &entries)?;
            let commit = format!("/v1/artifacts/uploads/{upload}/commit");
            call(ctx, "POST", &commit, Some(&json!({})))?.1
        }
        (None, Some(files)) => {
            body.insert("files".into(), files);
            call(ctx, "POST", &versions_path, Some(&Value::Object(body)))?.1
        }
        (None, None) => unreachable!("a path is either a directory or a file"),
    };
    print_published(ctx, &done, owner_data, visibility.as_deref())
}

/// `{ "<name>": { "content": ..., "encoding": "utf8" } }` for one file.
fn inline_file(src: &Path, size: u64) -> Res<Value> {
    if size > MAX_INLINE_BYTES {
        return Err(usage(format!(
            "{} is {} bytes; the limit is {MAX_INLINE_BYTES} for a single file.",
            src.display(),
            size
        )));
    }
    let name = usable_name(src)?;
    let content = fs::read_to_string(src).map_err(|e| {
        usage(format!(
            "Cannot read {} as UTF-8 text ({e}). Put binary files in a folder and publish the folder.",
            src.display()
        ))
    })?;
    Ok(json!({ name: { "content": content, "encoding": "utf8" } }))
}

fn usable_name(src: &Path) -> Res<&str> {
    src.file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| usage(format!("{} has no usable file name.", src.display())))
}

fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4") || e.eq_ignore_ascii_case("webm"))
}

/// One video is binary and too big to send inline, so it uploads the way a
/// folder with that one file does.
fn video_entry(src: &Path, size: u64) -> Res<Entry> {
    check_file_size(src, size)?;
    Ok(Entry {
        rel: usable_name(src)?.to_string(),
        abs: src.to_path_buf(),
        size,
        sha256: hash_file(src)?,
    })
}

fn check_file_size(path: &Path, size: u64) -> Res<()> {
    let limit = if is_video(path) {
        MAX_VIDEO_BYTES
    } else {
        MAX_FILE_BYTES
    };
    if size <= limit {
        return Ok(());
    }
    Err(usage(format!(
        "{} is {size} bytes; the limit is {limit} per file.",
        path.display()
    )))
}

fn manifest(entries: &[Entry]) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|e| json!({ "path": e.rel, "size": e.size, "sha256": e.sha256 }))
            .collect(),
    )
}

fn upload_missing(ctx: &Ctx, upload: &str, started: &Value, entries: &[Entry]) -> Res<()> {
    let missing: Vec<&str> = started
        .get("missing")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|m| m.get("sha256").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let key = ctx.key().map_err(|e| Fail::new(crate::exit::AUTH, e))?;
    let mut pending: Vec<&Entry> = Vec::new();
    for entry in entries {
        // Identical files share one blob; upload each hash once.
        if missing.contains(&entry.sha256.as_str())
            && !pending.iter().any(|p| p.sha256 == entry.sha256)
        {
            pending.push(entry);
        }
    }
    for (i, entry) in pending.iter().enumerate() {
        eprintln!(
            "{}",
            term::dim(&format!(
                "uploading {}/{} {}",
                i + 1,
                pending.len(),
                entry.rel
            ))
        );
        // The manifest already promised this hash and size; a file edited
        // since would be rejected by the server, so stop before sending it.
        verify_unchanged(entry)?;
        let path = format!("/v1/artifacts/uploads/{upload}/files/{}", entry.sha256);
        let url = crate::http::join_api(&ctx.base, &path);
        let (status, text) =
            crate::http::http_put_file(&url, Some(key), &entry.abs).map_err(|e| Fail::new(1, e))?;
        if let Err(f) = check(ctx.key.as_deref(), status, &text) {
            // A rejected blob may mean the file changed mid-upload; say so.
            verify_unchanged(entry)?;
            return Err(f);
        }
    }
    Ok(())
}

/// Re-hash a file against its manifest entry. A mismatch means it changed
/// after the manifest was built, so the publish fails and nothing is
/// committed.
fn verify_unchanged(entry: &Entry) -> Res<()> {
    let size = fs::metadata(&entry.abs).map(|m| m.len()).ok();
    if size == Some(entry.size) && hash_file(&entry.abs)? == entry.sha256 {
        return Ok(());
    }
    Err(Fail::new(
        1,
        format!(
            "{} {} changed while publishing; nothing was committed. Run the command again.",
            term::err("error:"),
            entry.rel
        ),
    ))
}

fn print_published(
    ctx: &Ctx,
    done: &Value,
    owner_data: Option<bool>,
    requested_visibility: Option<&str>,
) -> Res<()> {
    if ctx.json {
        crate::cmd::view::print_json(done);
        return Ok(());
    }
    let url = done
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| Fail::new(1, "error: server returned no url"))?;
    println!("{url}");
    if let Some(v) = done.get("version").and_then(Value::as_u64) {
        eprintln!("{} published version {v}", term::ok("✓"));
    }
    if let Some(hint) = private_hint(done) {
        eprintln!("{hint}");
    }
    if let Some(warning) = owner_data_warning(done, owner_data, requested_visibility) {
        eprintln!("{warning}");
    }
    Ok(())
}

/// Owner data on an unlisted or public page shows the owner’s usage to
/// everyone who can open the link, so say that before the user shares it.
fn owner_data_warning(
    done: &Value,
    requested: Option<bool>,
    requested_visibility: Option<&str>,
) -> Option<String> {
    let on = requested == Some(true)
        || done
            .pointer("/capabilities/owner_data")
            .and_then(Value::as_bool)
            == Some(true);
    if !on {
        return None;
    }
    let v = done
        .get("visibility")
        .and_then(Value::as_str)
        .or(requested_visibility)?;
    if v != "unlisted" && v != "public" {
        return None;
    }
    Some(format!(
        "{} owner data is on: anyone with the link sees your usage on this page. Use --no-owner-data to hide it.",
        term::warn("warn:")
    ))
}

/// A private link opens a sign-in page for everyone but the owner, so say so
/// and give the one command that makes it shareable.
fn private_hint(done: &Value) -> Option<String> {
    if done.get("visibility").and_then(Value::as_str) != Some("private") {
        return None;
    }
    let id = done.get("id").and_then(Value::as_str)?;
    let bin = crate::help::invoked_bin();
    Some(format!(
        "Private: only you can open this link. To share it, run: {bin} artifact visibility {id} unlisted\n(or publish with --visibility unlisted)"
    ))
}

/// Hard stop for `ls --all`, so a server that keeps handing back cursors
/// cannot loop the CLI forever.
const MAX_PAGES: usize = 1000;

fn list(ctx: &Ctx, parsed: &ParsedArgs) -> Res<()> {
    let limit = match get_string_flag(&parsed.flags, "limit") {
        Some(n) => Some(
            n.trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=100).contains(n))
                .ok_or_else(|| usage("--limit must be a whole number from 1 to 100."))?,
        ),
        None => None,
    };
    let cursor = get_string_flag(&parsed.flags, "cursor");
    let all = parsed.flag_true("all");
    if all && cursor.is_some() {
        return Err(usage("--all and --cursor cannot be used together."));
    }
    let page_path = |cursor: Option<&str>| {
        let mut q = Vec::new();
        if let Some(n) = limit {
            q.push(format!("limit={n}"));
        }
        if let Some(c) = cursor {
            q.push(format!("cursor={}", crate::api::encode(c)));
        }
        if q.is_empty() {
            "/v1/artifacts".to_string()
        } else {
            format!("/v1/artifacts?{}", q.join("&"))
        }
    };
    let (_, mut v) = call(ctx, "GET", &page_path(cursor.as_deref()), None)?;
    if all {
        let mut rows = crate::api::rows(&v);
        let mut seen: Vec<String> = Vec::new();
        let mut pages = 1;
        while let Some(next) = next_cursor(&v) {
            if seen.contains(&next) || pages >= MAX_PAGES {
                return Err(Fail::new(
                    1,
                    format!(
                        "{} the server kept returning cursors (stopped after {pages} pages); use --cursor to continue by hand.",
                        term::err("error:")
                    ),
                ));
            }
            seen.push(next.clone());
            let (_, page) = call(ctx, "GET", &page_path(Some(&next)), None)?;
            rows.extend(crate::api::rows(&page));
            v = page;
            pages += 1;
        }
        v = json!({ "data": rows, "next_cursor": null });
    } else if let Some(next) = next_cursor(&v) {
        eprintln!(
            "{}",
            term::dim(&format!(
                "more artifacts exist; run with --cursor {next}, or use --all."
            ))
        );
    }
    crate::api::list(
        ctx,
        v,
        &["id", "title", "visibility", "current_version", "url"],
    )
    .map(|_| ())
    .map_err(|e| Fail::new(1, e))
}

fn next_cursor(page: &Value) -> Option<String> {
    page.get("next_cursor")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .map(str::to_string)
}

fn remove(ctx: &Ctx, parsed: &ParsedArgs, id: &str) -> Res<()> {
    let id = checked_id(id)?;
    ctx.key().map_err(|e| Fail::new(crate::exit::AUTH, e))?;
    confirm(
        parsed,
        &format!("Delete artifact {id}? Its URL stops working."),
    )
    .map_err(|e| confirm_fail(&e))?;
    if let Err(f) = call(ctx, "DELETE", &format!("/v1/artifacts/{id}"), None) {
        let tagged = crate::exit::tag(f.code, &f.message);
        if crate::api::absent_ok(parsed, &tagged, "id", &id) {
            return Ok(());
        }
        return Err(f);
    }
    if ctx.json {
        crate::cmd::view::print_json(&json!({ "id": id, "deleted": true }));
    } else {
        eprintln!("{} deleted {id}", term::ok("✓"));
    }
    Ok(())
}

fn set_visibility(ctx: &Ctx, parsed: &ParsedArgs, id: &str, v: Option<&str>) -> Res<()> {
    let id = checked_id(id)?;
    let show_author = show_author_flag(parsed)?;
    let owner_data = owner_data_flag(parsed)?;
    let v = match v {
        Some(v) => Some(canonical_visibility(v).ok_or_else(|| {
            usage(format!(
                "unknown visibility \"{v}\"; use private, unlisted or public."
            ))
        })?),
        None if show_author.is_some() || owner_data.is_some() => None,
        None => {
            let bin = crate::help::invoked_bin();
            return Err(usage(format!(
                "Usage: {bin} artifact visibility <id> <v> [--show-author|--no-show-author] [--owner-data|--no-owner-data]"
            )));
        }
    };
    ctx.key().map_err(|e| Fail::new(crate::exit::AUTH, e))?;
    if v == Some("public") {
        confirm_public(parsed, "Make this artifact public?")?;
    }
    let mut body = Map::new();
    if let Some(v) = v {
        body.insert("visibility".into(), json!(v));
    }
    if let Some(s) = show_author {
        body.insert("show_author".into(), json!(s));
    }
    if owner_data.is_some() {
        body.insert(
            "capabilities".into(),
            merged_capabilities(ctx, &id, owner_data, None)?,
        );
    }
    let (_, out) = call(
        ctx,
        "PATCH",
        &format!("/v1/artifacts/{id}"),
        Some(&Value::Object(body)),
    )?;
    if ctx.json {
        crate::cmd::view::print_json(&out);
    } else {
        if let Some(v) = v {
            eprintln!("{} {id} is now {v}", term::ok("✓"));
        }
        match show_author {
            Some(true) => eprintln!("{} {id} shows your name", term::ok("✓")),
            Some(false) => eprintln!("{} {id} hides your name", term::ok("✓")),
            None => {}
        }
        match owner_data {
            Some(true) => eprintln!("{} {id} shows your usage", term::ok("✓")),
            Some(false) => eprintln!("{} {id} hides your usage", term::ok("✓")),
            None => {}
        }
    }
    Ok(())
}

/// `anyr artifact data <id> --data-mode owner|viewer|both [--owner-data|--no-owner-data]`.
fn set_data(ctx: &Ctx, parsed: &ParsedArgs, id: &str) -> Res<()> {
    let id = checked_id(id)?;
    let owner_data = owner_data_flag(parsed)?;
    let data_mode = data_mode_flag(parsed)?;
    if owner_data.is_none() && data_mode.is_none() {
        let bin = crate::help::invoked_bin();
        return Err(usage(format!(
            "Usage: {bin} artifact data <id> --data-mode owner|viewer|both [--owner-data|--no-owner-data]"
        )));
    }
    ctx.key().map_err(|e| Fail::new(crate::exit::AUTH, e))?;
    let caps = merged_capabilities(ctx, &id, owner_data, data_mode.as_deref())?;
    let (_, out) = call(
        ctx,
        "PATCH",
        &format!("/v1/artifacts/{id}"),
        Some(&json!({ "capabilities": caps })),
    )?;
    if ctx.json {
        crate::cmd::view::print_json(&out);
    } else {
        if let Some(m) = data_mode {
            eprintln!("{} {id} data mode is {m}", term::ok("✓"));
        }
        match owner_data {
            Some(true) => eprintln!("{} {id} shows your usage", term::ok("✓")),
            Some(false) => eprintln!("{} {id} hides your usage", term::ok("✓")),
            None => {}
        }
    }
    Ok(())
}

/// `anyr artifact connection tools <connection-id> <tool>...`: the tools of
/// one MCP Gateway connection that an artifact source may call.
fn connection(ctx: &Ctx, rest: &[&str]) -> Res<()> {
    let bin = crate::help::invoked_bin();
    let tools_usage = || {
        usage(format!(
            "Usage: {bin} artifact connection tools <mcpconn_…> <tool>..."
        ))
    };
    if rest.first().copied() != Some("tools") {
        return Err(tools_usage());
    }
    let id = rest.get(1).copied().ok_or_else(tools_usage)?;
    let id = checked_connection_id(id)?;
    let tools = &rest[2..];
    if tools.is_empty() {
        return Err(tools_usage());
    }
    for t in tools {
        checked_tool(t)?;
    }
    ctx.key().map_err(|e| Fail::new(crate::exit::AUTH, e))?;
    let (_, out) = call(
        ctx,
        "PUT",
        &format!("/v1/artifacts/connections/{id}/tools"),
        Some(&json!({ "tools": tools })),
    )?;
    if ctx.json {
        crate::cmd::view::print_json(&out);
    } else {
        eprintln!(
            "{} {id} allows {} for artifacts",
            term::ok("✓"),
            tools.join(", ")
        );
    }
    Ok(())
}

fn confirm_public(parsed: &ParsedArgs, question: &str) -> Res<()> {
    confirm(parsed, question).map_err(|e| confirm_fail(&e))
}

/// A refused confirmation keeps its exit code (6 off a terminal); a "no" at
/// the prompt exits 2, as before.
fn confirm_fail(e: &str) -> Fail {
    match crate::exit::classify(e) {
        (crate::exit::ERROR, message) => Fail::new(2, message),
        (code, message) => Fail::new(code, message),
    }
}

fn current_version(ctx: &Ctx, id: &str) -> Res<u64> {
    let (_, v) = call(ctx, "GET", &format!("/v1/artifacts/{id}"), None)?;
    v.get("current_version")
        .or_else(|| v.pointer("/artifact/current_version"))
        .and_then(Value::as_u64)
        .ok_or_else(|| Fail::new(1, format!("error: artifact {id} has no current_version")))
}

/// One authenticated call. Non-2xx becomes a `Fail` with the mapped exit
/// code; 409 reports the current version and exits 2.
fn call(ctx: &Ctx, method: &str, path: &str, body: Option<&Value>) -> Res<(u16, Value)> {
    let key = ctx.key().map_err(|e| Fail::new(crate::exit::AUTH, e))?;
    let body = body.map(Value::to_string);
    let (status, text) =
        request(ctx, method, path, body.as_deref(), Some(key)).map_err(|e| Fail::new(1, e))?;
    check(ctx.key.as_deref(), status, &text)?;
    let value = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok((status, value))
}

/// Server error text must never echo the caller's key back to a terminal or log.
fn redact_key(text: &str, key: Option<&str>) -> String {
    match key {
        Some(k) if k.len() >= 4 => text.replace(k, "[redacted]"),
        _ => text.to_string(),
    }
}

fn check(key: Option<&str>, status: u16, text: &str) -> Res<()> {
    let redacted = redact_key(text, key);
    let text = redacted.as_str();
    if (200..300).contains(&status) {
        return Ok(());
    }
    let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let message = value
        .pointer("/error/message")
        .or_else(|| value.get("error"))
        .or_else(|| value.get("message"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            let peek: String = text
                .split_whitespace()
                .take(30)
                .collect::<Vec<_>>()
                .join(" ");
            if peek.is_empty() {
                "no response body".into()
            } else {
                peek
            }
        });
    if status == 409 {
        let current = value
            .pointer("/error/current_version")
            .or_else(|| value.get("current_version"))
            .and_then(Value::as_u64);
        let mut out = format!("{} version conflict: {message}", term::err("error:"));
        if let Some(n) = current {
            let _ = write!(
                out,
                "\ncurrent version is {n}; publish again with --id to build on it."
            );
        }
        return Err(Fail::new(2, out));
    }
    let mut out = format!("{} HTTP {status}: {message}", term::err("error:"));
    let err_code = value
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("");
    // Owner data needs a signed-in session or an ak_ management key, so an
    // inference key gets a 403 naming the exact code; show it and point at
    // the dashboard artifact settings instead of the generic sign-in hint.
    if matches!(
        err_code,
        "owner_data_requires_owner_session" | "owner_data_visibility_requires_owner_session"
    ) {
        out = format!(
            "{} HTTP {status} ({err_code}): {message}",
            term::err("error:")
        );
        let _ = write!(
            out,
            "\nhint: turn it on from the artifact settings in the dashboard with a signed-in session or an ak_ management key."
        );
    } else if status == 401 || status == 403 {
        // A quota refusal names the plan, the limit and current usage; show it
        // as the server wrote it instead of calling it an auth failure.
        if err_code != "quota_exceeded" {
            let _ = write!(
                out,
                "\n{} sign in again: {} login",
                term::dim("hint:"),
                crate::help::invoked_bin()
            );
        }
    }
    let exit = if err_code == "quota_exceeded" && status == 403 {
        crate::exit::ERROR
    } else {
        exit_for(status)
    };
    Err(Fail::new(exit, out))
}

fn visibility_flag(parsed: &ParsedArgs) -> Res<Option<String>> {
    match get_string_flag(&parsed.flags, "visibility") {
        None => Ok(None),
        Some(v) => match canonical_visibility(&v) {
            Some(known) => Ok(Some(known.to_string())),
            None => Err(usage(format!(
                "unknown visibility \"{v}\"; use private, unlisted or public."
            ))),
        },
    }
}

/// `--show-author` / `--no-show-author`; None when neither is given.
fn show_author_flag(parsed: &ParsedArgs) -> Res<Option<bool>> {
    match (
        parsed.flag_true("show-author"),
        parsed.flag_true("no-show-author"),
    ) {
        (true, true) => Err(usage(
            "--show-author and --no-show-author cannot be used together.",
        )),
        (true, false) => Ok(Some(true)),
        (false, true) => Ok(Some(false)),
        (false, false) => Ok(None),
    }
}

/// `--owner-data` / `--no-owner-data`; None when neither is given. Sends
/// `capabilities.owner_data` on publish and on the visibility PATCH.
fn owner_data_flag(parsed: &ParsedArgs) -> Res<Option<bool>> {
    match (
        parsed.flag_true("owner-data"),
        parsed.flag_true("no-owner-data"),
    ) {
        (true, true) => Err(usage(
            "--owner-data and --no-owner-data cannot be used together.",
        )),
        (true, false) => Ok(Some(true)),
        (false, true) => Ok(Some(false)),
        (false, false) => Ok(None),
    }
}

/// `--data-mode owner|viewer|both`; None when absent.
fn data_mode_flag(parsed: &ParsedArgs) -> Res<Option<String>> {
    match get_string_flag(&parsed.flags, "data-mode") {
        None => Ok(None),
        Some(m) if DATA_MODES.contains(&m.as_str()) => Ok(Some(m)),
        Some(m) => Err(usage(format!(
            "unknown data mode \"{m}\"; use owner, viewer or both."
        ))),
    }
}

/// The `capabilities` object to send on publish; None when neither flag is given.
fn capabilities(owner_data: Option<bool>, data_mode: Option<&str>) -> Option<Value> {
    let mut caps = Map::new();
    if let Some(o) = owner_data {
        caps.insert("owner_data".into(), json!(o));
    }
    if let Some(m) = data_mode {
        caps.insert("data_mode".into(), json!(m));
    }
    (!caps.is_empty()).then_some(Value::Object(caps))
}

/// PATCH replaces `capabilities` whole, so read the current object and
/// change only what was asked; otherwise setting one key would drop the other.
fn merged_capabilities(
    ctx: &Ctx,
    id: &str,
    owner_data: Option<bool>,
    data_mode: Option<&str>,
) -> Res<Value> {
    let (_, current) = call(ctx, "GET", &format!("/v1/artifacts/{id}"), None)?;
    let mut caps = current
        .get("capabilities")
        .or_else(|| current.pointer("/artifact/capabilities"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(o) = owner_data {
        caps.insert("owner_data".into(), json!(o));
    }
    if let Some(m) = data_mode {
        caps.insert("data_mode".into(), json!(m));
    }
    Ok(Value::Object(caps))
}

/// `--connection` / `--tool` rewrite the one `mcp` source of a dashboard
/// manifest before it is sent, so one file publishes under any owner's connection.
struct McpSource {
    connection: Option<String>,
    tool: Option<String>,
}

impl McpSource {
    fn from_flags(parsed: &ParsedArgs) -> Res<Option<Self>> {
        let connection = get_string_flag(&parsed.flags, "connection");
        let tool = get_string_flag(&parsed.flags, "tool");
        if let Some(c) = &connection {
            checked_connection_id(c)?;
        }
        if let Some(t) = &tool {
            checked_tool(t)?;
        }
        if connection.is_none() && tool.is_none() {
            return Ok(None);
        }
        Ok(Some(Self { connection, tool }))
    }

    /// Edit the manifest inside the single inlined file in place.
    fn apply(&self, files: &mut Value) -> Res<()> {
        let (name, entry) = files
            .as_object_mut()
            .and_then(|m| m.iter_mut().next())
            .ok_or_else(|| usage("nothing to publish."))?;
        let name = name.clone();
        let text = entry.get("content").and_then(Value::as_str).unwrap_or("");
        let mut manifest: Value = serde_json::from_str(text).map_err(|_| {
            usage(format!(
                "{name} is not a dashboard JSON file; --connection and --tool rewrite its mcp source."
            ))
        })?;
        let mcp: Vec<&mut Value> = manifest
            .get_mut("sources")
            .and_then(Value::as_array_mut)
            .map(|s| {
                s.iter_mut()
                    .filter(|s| s.get("type").and_then(Value::as_str) == Some("mcp"))
                    .collect()
            })
            .unwrap_or_default();
        let [source] = mcp.try_into().map_err(|v: Vec<&mut Value>| {
            usage(format!(
                "{name} has {} mcp sources; --connection and --tool need exactly one.",
                v.len()
            ))
        })?;
        if let Some(c) = &self.connection {
            source["connection"] = json!(c);
        }
        if let Some(t) = &self.tool {
            source["tool"] = json!(t);
        }
        entry["content"] = json!(serde_json::to_string_pretty(&manifest).unwrap_or_default());
        Ok(())
    }
}

/// `mcpconn_` plus the id the server mints; ids go into URL paths.
fn checked_connection_id(id: &str) -> Res<String> {
    let body = id.strip_prefix("mcpconn_").unwrap_or("");
    let ok = (8..=64).contains(&body.len()) && body.bytes().all(|b| b.is_ascii_alphanumeric());
    if ok {
        Ok(id.to_string())
    } else {
        Err(usage(format!(
            "\"{id}\" is not an MCP connection id (mcpconn_…); find it in MCP Gateway."
        )))
    }
}

/// An MCP tool name as the dashboard manifest accepts it.
fn checked_tool(tool: &str) -> Res<()> {
    let ok = (1..=128).contains(&tool.len())
        && tool
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'/'));
    if ok {
        Ok(())
    } else {
        Err(usage(format!("\"{tool}\" is not a valid MCP tool name.")))
    }
}

/// Ids go into URL paths, so only the characters the server mints are allowed.
fn checked_id(id: &str) -> Res<String> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(id.to_string())
    } else {
        Err(usage(format!("\"{id}\" is not a valid artifact id.")))
    }
}

fn usage(message: impl Into<String>) -> Fail {
    Fail::new(2, format!("{} {}", term::err("error:"), message.into()))
}

/// Walk a folder in sorted order, skipping dotfiles, `node_modules` and
/// symlinks, and enforce the publish caps before any request is made.
fn scan_dir(root: &Path) -> Res<Vec<Entry>> {
    let mut found = Vec::new();
    walk(root, root, &mut found)?;
    crate::sort::sort_by(&mut found, |a, b| a.rel.cmp(&b.rel));
    if found.is_empty() {
        return Err(usage(format!(
            "{} has no files to publish.",
            root.display()
        )));
    }
    if found.len() > MAX_FILES {
        return Err(usage(format!(
            "{} files found; the limit is {MAX_FILES} per publish.",
            found.len()
        )));
    }
    let total: u64 = found.iter().map(|e| e.size).sum();
    if total > MAX_TOTAL_BYTES {
        return Err(usage(format!(
            "{total} bytes found; the limit is {MAX_TOTAL_BYTES} per publish."
        )));
    }
    // Hash only once the count and size caps pass.
    for entry in &mut found {
        entry.sha256 = hash_file(&entry.abs)?;
    }
    Ok(found)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<Entry>) -> Res<()> {
    let read =
        fs::read_dir(dir).map_err(|e| usage(format!("Cannot read {}: {e}", dir.display())))?;
    for item in read {
        let item = item.map_err(|e| usage(format!("Cannot read {}: {e}", dir.display())))?;
        let Some(name) = item.file_name().to_str().map(str::to_string) else {
            return Err(usage(format!(
                "{} has a file name that is not valid UTF-8; rename it before publishing.",
                item.path().display()
            )));
        };
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let kind = item
            .file_type()
            .map_err(|e| usage(format!("Cannot stat {name}: {e}")))?;
        let abs = item.path();
        if kind.is_dir() {
            walk(root, &abs, out)?;
        } else if kind.is_file() {
            let size = item
                .metadata()
                .map_err(|e| usage(format!("Cannot stat {name}: {e}")))?
                .len();
            check_file_size(&abs, size)?;
            let rel = abs
                .strip_prefix(root)
                .unwrap_or(&abs)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join("/");
            out.push(Entry {
                rel,
                abs,
                size,
                sha256: String::new(),
            });
        }
    }
    Ok(())
}

fn hash_file(path: &Path) -> Res<String> {
    let mut file =
        fs::File::open(path).map_err(|e| usage(format!("Cannot read {}: {e}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| usage(format!("Cannot read {}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_cannot_escape_the_url_path() {
        // WHY: the id is spliced into /v1/artifacts/<id>; "../" must never reach it.
        assert!(checked_id("k3Jd9sQw1xYz0AbC").is_ok());
        assert!(checked_id("../keys").is_err());
        assert!(checked_id("a/b").is_err());
        assert!(checked_id("").is_err());
    }

    #[test]
    fn conflict_reports_current_version_and_exits_2() {
        let f = check(
            None,
            409,
            r#"{"error":{"code":"version_conflict","message":"stale","current_version":4}}"#,
        )
        .err()
        .unwrap();
        assert_eq!(f.code, 2);
        assert!(f.message.contains("current version is 4"), "{}", f.message);
    }

    #[test]
    fn statuses_map_to_exit_codes() {
        assert_eq!(check(None, 401, "{}").err().unwrap().code, 3);
        assert_eq!(
            check(None, 404, "{}").err().unwrap().code,
            crate::exit::NOT_FOUND
        );
        assert_eq!(check(None, 500, "{}").err().unwrap().code, 1);
        assert!(check(None, 201, "{}").is_ok());
    }

    #[test]
    fn owner_data_403_names_the_code_and_points_at_the_dashboard() {
        // WHY: with an inference key the server refuses to switch owner data
        // on; the user needs to know the dashboard is the only way.
        let f = check(
            None,
            403,
            r#"{"error":{"code":"owner_data_requires_owner_session","message":"needs a signed-in session"}}"#,
        )
        .err()
        .unwrap();
        assert_eq!(f.code, 3);
        assert!(
            f.message.contains("owner_data_requires_owner_session"),
            "{}",
            f.message
        );
        assert!(f.message.contains("artifact settings"), "{}", f.message);
        assert!(!f.message.contains("login"), "{}", f.message);
    }

    #[test]
    fn owner_data_warning_only_fires_when_on_and_shared() {
        let shared = json!({"visibility": "unlisted", "capabilities": {"owner_data": true}});
        assert!(owner_data_warning(&shared, None, None).is_some());
        // Off on a shared page: nothing to warn about.
        let off = json!({"visibility": "unlisted"});
        assert!(owner_data_warning(&off, Some(false), None).is_none());
        // On but private: only the owner can open it.
        let priv_ = json!({"visibility": "private", "capabilities": {"owner_data": true}});
        assert!(owner_data_warning(&priv_, None, None).is_none());
        // Requested on and requested shared, but the server did not say.
        let no_vis = json!({"id": "x"});
        assert!(owner_data_warning(&no_vis, Some(true), Some("public")).is_some());
        // Requested on, response silent, requested private: no warn.
        assert!(owner_data_warning(&no_vis, Some(true), Some("private")).is_none());
    }

    #[test]
    fn quota_exceeded_shows_the_server_message_as_is() {
        // WHY #250: per-plan refusals name the plan and limit; the sign-in hint
        // would bury them and read as an auth failure.
        let f = check(
            None,
            403,
            r#"{"error":{"code":"quota_exceeded","message":"Free plan is stored at 100 MB"}}"#,
        )
        .err()
        .unwrap();
        assert_eq!(f.code, 1);
        assert!(
            f.message.contains("Free plan is stored at 100 MB"),
            "{}",
            f.message
        );
        assert!(!f.message.contains("sign in"), "{}", f.message);
    }
}
