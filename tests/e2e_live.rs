//! Live end-to-end tests against production (https://anyrouter.dev).
//!
//! They need `ANYROUTER_E2E_API_KEY` (an sk-ar-v1 inference key). Without it
//! each test prints why it skipped and passes, unless `ANYR_E2E_REQUIRED=1`
//! (set in CI for main and release PRs), where a missing key is a failure so
//! the job can never go green without having run.
//!
//! Run locally: `ANYROUTER_E2E_API_KEY=… cargo test --test e2e_live -- --test-threads=1`
//!
//! Everything here is free: only free-catalog models, a turn cap on every
//! agent and a deadline on every child. The coding-agent test reads
//! `ANYR_E2E_AGENTS` (installed agents), `ANYR_E2E_SKIPPED` (agents CI could
//! not install, with the reason), `ANYR_E2E_REPORT` (a JSON file for the
//! scheduled workflow's issue) and `GITHUB_STEP_SUMMARY`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use serde_json::{json, Value};

fn key() -> Option<String> {
    let key = std::env::var("ANYROUTER_E2E_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty());
    if key.is_none() {
        assert!(
            std::env::var("ANYR_E2E_REQUIRED").as_deref() != Ok("1"),
            "ANYR_E2E_REQUIRED=1 but ANYROUTER_E2E_API_KEY is not set"
        );
        eprintln!("skipped: ANYROUTER_E2E_API_KEY is not set");
    }
    key
}

fn temp_home(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("anyr-live-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run `anyr` against prod with the key in the environment (never argv).
fn anyr(home: &Path, key: &str, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env("ANYROUTER_HOME", home)
        .env("ANYROUTER_API_KEY", key)
        .env_remove("ANYROUTER_MANAGEMENT_KEY")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn anyr");
    let scrub = |b: &[u8]| String::from_utf8_lossy(b).replace(key, "<key>");
    (
        out.status.code().unwrap_or(-1),
        scrub(&out.stdout),
        scrub(&out.stderr),
    )
}

/// A gateway answer that clears in seconds: a 5xx, or the database blip
/// (`HTTP 503: The database is briefly unavailable`) seen on prod.
fn is_transient(text: &str) -> bool {
    [
        "briefly unavailable",
        "HTTP 500",
        "HTTP 502",
        "HTTP 503",
        "HTTP 504",
    ]
    .iter()
    .any(|m| text.contains(m))
}

/// `anyr`, retried while the gateway answers with a transient error: a blip
/// must not read as a regression, a longer outage still fails.
fn anyr_retrying(home: &Path, key: &str, args: &[&str]) -> (i32, String, String) {
    let mut last = anyr(home, key, args);
    for _ in 0..3 {
        if last.0 == 0 || !is_transient(&(last.1.clone() + &last.2)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(15));
        last = anyr(home, key, args);
    }
    last
}

/// The `data` of a `--json` success envelope `{"ok":true,"data":…}`; a
/// failure envelope or any other document panics with the text.
fn json(text: &str) -> Value {
    let v: Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}):\n{text}"));
    assert_eq!(v["ok"], true, "not a success envelope:\n{text}");
    v["data"].clone()
}

/// Free models worth asking, from the live catalog and never a fixed id: a
/// model can leave the free tier or its upstream (poolside/laguna-s-2.1 went
/// BYOK-only, cohere/north-mini-code lost its upstream). The catalog also
/// lists embedding models and ids with no route, so keep only text models
/// that route and are not gated off the free tier. Models that advertise
/// function calling come first; `tools_only` drops the rest.
fn free_candidates(home: &Path, key: &str, tools_only: bool) -> Vec<String> {
    let (_, listed, _) = anyr(home, key, &["models", "--free", "--json"]);
    let calls_tools = |m: &Value| {
        m["capabilities"]
            .as_array()
            .is_some_and(|c| c.iter().any(|x| x == "function-calling"))
    };
    let mut models: Vec<(bool, String)> = serde_json::from_str::<Value>(&listed)
        .ok()
        .filter(|v| v["ok"] == true)
        .map(|v| {
            v["data"]["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["can_route"].as_bool() != Some(false))
                .filter(|m| matches!(m["category"].as_str(), None | Some("text" | "multimodal")))
                .filter(|m| {
                    m["access"]
                        .as_array()
                        .is_none_or(|a| a.is_empty() || a.iter().any(|x| x == "free"))
                })
                .filter(|m| !tools_only || calls_tools(m))
                .filter_map(|m| Some((calls_tools(m), m["id"].as_str()?.to_string())))
                .filter(|(_, id)| !id.starts_with("anyrouter/") && !id.starts_with("apple/"))
                .filter(|(_, id)| !id.starts_with('@'))
                .collect()
        })
        .unwrap_or_default();
    // Stable: the catalog's own order holds within each group.
    models.sort_by_key(|(tools, _)| !tools);
    models.into_iter().map(|(_, id)| id).collect()
}

/// The first `want` free models that answer a plain chat right now. A model
/// the catalog lists can still fail upstream, and the agents below must not
/// inherit that.
fn answering_free_models(home: &Path, key: &str, want: usize) -> Vec<String> {
    let mut found = Vec::new();
    for model in free_candidates(home, key, false).into_iter().take(8) {
        let (code, out, _) = anyr(
            home,
            key,
            &[
                "chat",
                "Reply with the single word: pong",
                "--model",
                &model,
            ],
        );
        if code == 0 && !out.trim().is_empty() {
            found.push(model);
            if found.len() == want {
                break;
            }
        }
    }
    found
}

#[test]
fn live_whoami_and_usage_accept_the_key() {
    let Some(key) = key() else { return };
    let home = temp_home("whoami");
    let (code, out, err) = anyr(&home, &key, &["usage", "--json"]);
    assert_eq!(code, 0, "usage failed: {out}{err}");
    assert!(json(&out).is_object(), "{out}");
}

#[test]
fn live_models_lists_the_catalog() {
    let Some(key) = key() else { return };
    let home = temp_home("models");
    let (code, out, err) = anyr(&home, &key, &["models", "--json"]);
    assert_eq!(code, 0, "{err}");
    let ids: Vec<String> = json(&out)["models"]
        .as_array()
        .expect("models array")
        .iter()
        .filter_map(|m| m["id"].as_str().map(String::from))
        .collect();
    assert!(ids.len() > 20, "catalog too small: {}", ids.len());
    assert!(
        ids.iter().any(|i| i == "anyrouter/auto"),
        "anyrouter/auto missing"
    );

    let (code, out, err) = anyr(&home, &key, &["models", "--free", "--json"]);
    assert_eq!(code, 0, "{err}");
    let free = json(&out)["data"].as_array().expect("data array").len();
    assert!(free > 0, "no free models listed");
}

#[test]
fn live_chat_answers_on_a_free_model() {
    let Some(key) = key() else { return };
    let home = temp_home("chat");
    // Free pools can be saturated for a moment: try the free router, then a
    // few listed free models, and pass on the first answer.
    let mut candidates = vec!["anyrouter/free".to_string()];
    candidates.extend(free_candidates(&home, &key, false).into_iter().take(3));
    let mut failures = Vec::new();
    for model in &candidates {
        let (code, out, err) = anyr_retrying(
            &home,
            &key,
            &["chat", "Reply with the single word: pong", "--model", model],
        );
        if code == 0 && !out.trim().is_empty() {
            return;
        }
        failures.push(format!("{model}: exit {code}: {}", err.trim()));
    }
    panic!("no free model answered:\n{}", failures.join("\n"));
}

/// Deletes the artifact even when an assertion fails.
struct ArtifactGuard<'a> {
    home: &'a Path,
    key: &'a str,
    id: String,
}

impl Drop for ArtifactGuard<'_> {
    fn drop(&mut self) {
        let _ = anyr(self.home, self.key, &["artifact", "rm", &self.id, "--yes"]);
    }
}

#[test]
fn live_artifact_publish_private_then_delete() {
    let Some(key) = key() else { return };
    let home = temp_home("artifact");
    let marker = format!(
        "anyr-e2e-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let file = home.join("index.html");
    std::fs::write(
        &file,
        format!("<!doctype html><title>anyr e2e</title><p>{marker}</p>"),
    )
    .unwrap();

    let (code, out, err) = anyr_retrying(
        &home,
        &key,
        &[
            "artifact",
            "publish",
            file.to_str().unwrap(),
            "--title",
            "anyr e2e (deleted by the test)",
            "--json",
        ],
    );
    assert_eq!(code, 0, "publish failed: {out}{err}");
    let published = json(&out);
    let id = published["id"].as_str().expect("id").to_string();
    let guard = ArtifactGuard {
        home: &home,
        key: &key,
        id: id.clone(),
    };
    assert_eq!(
        published["visibility"], "private",
        "default must be private"
    );
    assert!(published["url"].as_str().unwrap_or("").contains(&id));

    // It shows up in ls.
    let (code, out, err) = anyr(&home, &key, &["artifact", "ls", "--all", "--json"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains(&id), "published artifact missing from ls");

    // Delete, then it is gone.
    let (code, out, err) = anyr(&home, &key, &["artifact", "rm", &id, "--yes", "--json"]);
    assert_eq!(code, 0, "rm failed: {out}{err}");
    assert_eq!(json(&out)["deleted"], true);
    let (code, out, _) = anyr(&home, &key, &["artifact", "rm", &id, "--yes", "--json"]);
    assert_eq!(
        code, 1,
        "a deleted artifact must be not found (exit 1): {out}"
    );
    assert!(
        out.contains("\"code\":\"not_found\""),
        "not_found envelope: {out}"
    );
    std::mem::forget(guard);
}

/// Real coding agents, launched by `anyr`, answering through prod. The fakes
/// in tests/e2e.rs pin what anyr writes; this catches an agent release that
/// reads it differently (#173 Pi, #174 grok, #175 OpenCode).
///
/// `ANYR_E2E_AGENTS` lists `label=tool=path` entries separated by `;`, e.g.
/// `pi-old=pi=/opt/pi073/bin/pi;opencode=opencode=/usr/bin/opencode`. Unset
/// means skip; CI installs the agents and sets it.
#[test]
fn live_real_agents_answer_through_anyr() {
    let Some(key) = key() else { return };
    let Ok(list) = std::env::var("ANYR_E2E_AGENTS") else {
        eprintln!("skipped: ANYR_E2E_AGENTS is not set");
        return;
    };
    let prompt = "Reply with exactly the single word: pong";
    // Chosen from the live free list and checked with a plain chat, never a
    // fixed id: a model can move to BYOK-only or lose its upstream and fail
    // every agent at once.
    let free = answering_free_models(&temp_home("agent-models"), &key, 2);
    assert!(!free.is_empty(), "no free model answered a plain chat");
    let mut failures = Vec::new();
    for entry in list.split(';').map(str::trim).filter(|e| !e.is_empty()) {
        let mut parts = entry.splitn(3, '=');
        let (label, tool, path) = match (parts.next(), parts.next(), parts.next()) {
            (Some(l), Some(t), Some(p)) => (l, t, p),
            _ => panic!("bad ANYR_E2E_AGENTS entry: {entry}"),
        };
        let tail: Vec<&str> = match tool {
            "pi" | "claude" | "grok" => vec!["--", "-p", prompt],
            "opencode" => vec!["--", "run", prompt],
            // anyr's portable one-shot flag maps to each agent's own.
            "qwen" | "crush" | "kilo" | "aider" | "fx" => vec!["--print", prompt],
            "goose" => vec!["--", "run", "--text", prompt],
            other => panic!("no non-interactive form for {other}"),
        };
        let home = temp_home(&format!("agent-{label}"));
        let mut last = String::new();
        let mut ok = false;
        // One retry on the next free model: a free upstream can drop a request.
        for model in free.iter().cycle().take(2) {
            let started = std::time::Instant::now();
            let out = run_with_deadline(
                agent_command(&home, &key, tool, path)
                    .args(["--yes", "--model", model])
                    .args(&tail),
                std::time::Duration::from_secs(180),
            );
            eprintln!("{label}: {:?}", started.elapsed());
            let text = format!(
                "model {model}\nexit {:?}\nstdout: {}\nstderr: {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
            .replace(&key, "<key>");
            if out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .to_ascii_lowercase()
                    .contains("pong")
            {
                ok = true;
                break;
            }
            last = text;
        }
        if ok {
            eprintln!("{label}: answered");
        } else {
            failures.push(format!("{label} ({tool} at {path}):\n{last}"));
        }
    }
    assert!(
        failures.is_empty(),
        "agents failed:\n{}",
        failures.join("\n\n")
    );
}

/// A command that launches `anyr <tool>` with a fresh HOME per agent: no
/// saved logins or state from another version can change what it sends.
fn agent_command(home: &Path, key: &str, tool: &str, path: &str) -> Command {
    let path_env = anyr_cli::agents::agent(tool)
        .unwrap_or_else(|| panic!("{tool} is not an anyr agent"))
        .path_env;
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_STATE_HOME", home.join(".local/state"))
        .env("ANYROUTER_HOME", home)
        .env("ANYROUTER_API_KEY", key)
        .env(path_env, path)
        // Agents that commit (aider) need an identity in a fresh HOME.
        .env("GIT_AUTHOR_NAME", "anyr e2e")
        .env("GIT_AUTHOR_EMAIL", "e2e@example.invalid")
        .env("GIT_COMMITTER_NAME", "anyr e2e")
        .env("GIT_COMMITTER_EMAIL", "e2e@example.invalid")
        .env_remove("ANYROUTER_MANAGEMENT_KEY")
        .arg(tool);
    cmd
}

/// Run `cmd` with stdin closed; kill it and everything it started if it runs
/// past `limit`, so a hung agent fails the test instead of the CI job timing
/// out. Output goes to files, not pipes: an agent's own children (a node
/// process, a background service) can hold a pipe open after `anyr` is gone.
fn run_with_deadline(cmd: &mut Command, limit: std::time::Duration) -> std::process::Output {
    run_with_deadline_flagged(cmd, limit).0
}

/// As `run_with_deadline`, and whether the deadline killed it.
fn run_with_deadline_flagged(
    cmd: &mut Command,
    limit: std::time::Duration,
) -> (std::process::Output, bool) {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let stem = std::env::temp_dir().join(format!(
        "anyr-live-out-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let (out_path, err_path) = (stem.with_extension("out"), stem.with_extension("err"));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group, so the kill below reaches the whole tree.
        cmd.process_group(0);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out_path).expect("stdout file"))
        .stderr(std::fs::File::create(&err_path).expect("stderr file"))
        .spawn()
        .expect("spawn anyr");
    let deadline = std::time::Instant::now() + limit;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        if std::time::Instant::now() > deadline {
            timed_out = true;
            kill_tree(&mut child);
            break child.wait().expect("reap");
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    // Anything the agent left running (a background server) goes too.
    kill_tree(&mut child);
    let read = |p: &Path| {
        let bytes = std::fs::read(p).unwrap_or_default();
        let _ = std::fs::remove_file(p);
        bytes
    };
    let out = std::process::Output {
        status,
        stdout: read(&out_path),
        stderr: read(&err_path),
    };
    (out, timed_out)
}

fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// The last `n` chars of `text`, with the key and any anyrouter token gone:
/// the tail lands in a public issue.
fn tail_of(text: &str, key: &str, n: usize) -> String {
    let clean = redact_tokens(&text.replace(key, "<key>"));
    let chars: Vec<char> = clean.chars().collect();
    let start = chars.len().saturating_sub(n);
    chars[start..].iter().collect()
}

/// Blank out anything shaped like an AnyRouter key (sk-ar-…) or relay token (rk_…).
fn redact_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let hit = ["sk-ar-", "rk_"].iter().filter_map(|p| rest.find(p)).min();
        let Some(at) = hit else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..at]);
        let token = &rest[at..];
        let len = token
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(token.len());
        out.push_str("<token>");
        rest = &token[len..];
    }
    out
}

/// Free models that call a tool through the gateway right now: each one read
/// a file in a temp dir by name and put its random contents in the answer.
/// Probed once per run and shared by the tool-call and coding tests, so an
/// agent never starts on a model that cannot call tools.
fn tool_models(key: &str) -> &'static (Vec<String>, Vec<String>) {
    static FOUND: OnceLock<(Vec<String>, Vec<String>)> = OnceLock::new();
    FOUND.get_or_init(|| {
        let home = temp_home("tool-models");
        // Free models that advertise function calling, then the free router.
        let mut candidates: Vec<String> = free_candidates(&home, key, true)
            .into_iter()
            .take(6)
            .collect();
        candidates.push("anyrouter/free".to_string());
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        // A gateway blip fails every model at once: wait it out twice
        // before calling it a regression.
        for round in 0..3 {
            failures.clear();
            for model in &candidates {
                match chat_reads_a_file(&home, key, model) {
                    Ok(()) => {
                        found.push(model.clone());
                        if found.len() == 3 {
                            break;
                        }
                    }
                    Err(why) => failures.push(format!("{model}: {why}")),
                }
            }
            let blip = failures.iter().all(|f| is_transient(f));
            if !found.is_empty() || !blip || round == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
        (found, failures)
    })
}

/// One `anyr chat` turn that must use read_file: the marker is random, so the
/// answer can only come from the file.
fn chat_reads_a_file(home: &Path, key: &str, model: &str) -> Result<(), String> {
    let dir = home.join(format!("chat-{}", model.replace('/', "_")));
    std::fs::create_dir_all(&dir).unwrap();
    let marker = format!("anyr-marker-{:x}", nanos());
    std::fs::write(dir.join("notes.txt"), format!("{marker}\n")).unwrap();
    let (out, timed_out) = run_with_deadline_flagged(
        Command::new(env!("CARGO_BIN_EXE_anyr"))
            .env("ANYR_NO_UPDATE", "1")
            .env("NO_COLOR", "1")
            .env("ANYROUTER_HOME", home)
            .env("ANYROUTER_API_KEY", key)
            .env_remove("ANYROUTER_MANAGEMENT_KEY")
            .current_dir(&dir)
            .args([
                "chat",
                "Use the read_file tool to read notes.txt, then reply with its exact content and nothing else.",
                "--model",
                model,
                "--yolo",
                "--max-turns",
                "6",
            ]),
        std::time::Duration::from_secs(90),
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.success()
        && stdout.contains(&marker)
        && format!("{stdout}{stderr}").contains("read_file")
    {
        return Ok(());
    }
    let why = if timed_out {
        "timed out after 90s".to_string()
    } else {
        format!("exit {:?}", out.status.code())
    };
    Err(tail_of(&format!("{why}: {stdout}{stderr}"), key, 300))
}

fn nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// anyr chat with tools: the model calls read_file on a file only this test
/// wrote, and the answer carries its random contents.
#[test]
fn live_chat_tool_call_reads_a_file_through_the_gateway() {
    let Some(key) = key() else { return };
    let (found, failures) = tool_models(&key);
    assert!(
        !found.is_empty(),
        "no free model called read_file through the gateway:\n{}",
        failures.join("\n")
    );
    eprintln!("tool-calling free models: {found:?}");
}

/// The account the key belongs to, and its credits, as scripts see them.
#[test]
fn live_account_whoami_json_has_account_and_numeric_credits() {
    let Some(key) = key() else { return };
    let home = temp_home("whoami-json");
    let (code, out, err) = anyr(&home, &key, &["whoami", "--json"]);
    assert_eq!(code, 0, "whoami failed: {out}{err}");
    let who = json(&out);
    assert!(
        who["account"].as_str().is_some_and(|a| !a.is_empty()),
        "no account: {out}"
    );
    assert_eq!(who["signed_in"], true, "{out}");
    assert!(
        who["user"]["email"]
            .as_str()
            .is_some_and(|e| e.contains('@')),
        "no user email: {out}"
    );
    assert!(
        who["credits"].as_f64().is_some_and(|c| c.is_finite()),
        "credits is not a number: {out}"
    );
}

#[test]
fn live_account_credits_json_has_a_numeric_balance() {
    let Some(key) = key() else { return };
    let home = temp_home("credits");
    let (code, out, err) = anyr(&home, &key, &["credits", "--json"]);
    assert_eq!(code, 0, "credits failed: {out}{err}");
    assert!(json(&out)["balance"].is_number(), "no balance: {out}");
}

/// `anyr menu` off a terminal prints the account and one line per agent.
#[test]
fn live_launcher_menu_piped_lists_every_agent() {
    let Some(key) = key() else { return };
    let home = temp_home("menu");
    let (code, out, err) = anyr(&home, &key, &["menu"]);
    assert_eq!(code, 0, "menu failed: {out}{err}");
    assert!(out.starts_with("account"), "no account line:\n{out}");
    for id in anyr_cli::agents::IDS {
        assert!(
            out.lines().any(|l| l.split_whitespace().next() == Some(id)),
            "{id} missing from the menu:\n{out}"
        );
    }
}

/// The fullscreen launcher's frame, dumped as text: version and every agent
/// (listed or folded). It renders before any lookup, so it says nothing about identity
/// or credits; whoami and credits above cover those.
#[test]
fn live_launcher_menu_dump_tui_draws_the_home_screen() {
    let Some(key) = key() else { return };
    let home = temp_home("menu-dump");
    let (code, out, err) = anyr(&home, &key, &["menu", "--dump-tui"]);
    assert_eq!(code, 0, "menu --dump-tui failed: {out}{err}");
    assert!(out.contains("anyr 0."), "no version in the header:\n{out}");
    // Home lists the installed agents and folds the rest into one
    // "not installed" row that carries their count; together they are
    // every agent. Read the count, not the wording, so a copy change in
    // the row cannot break this live check.
    let rows = out
        .lines()
        .filter_map(|l| l.trim_start_matches(['❯', ' ']).split_whitespace().next())
        .filter(|w| anyr_cli::agents::IDS.contains(w))
        .count();
    let folded: usize = out
        .lines()
        .find(|l| l.contains("not installed") && l.trim_start().starts_with('+'))
        .and_then(|l| {
            l.chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        })
        .unwrap_or(0);
    assert_eq!(
        rows + folded,
        anyr_cli::agents::IDS.len(),
        "Home must account for every agent:\n{out}"
    );
}

#[test]
fn live_launcher_config_path_is_under_the_home() {
    let Some(key) = key() else { return };
    let home = temp_home("config-path");
    let (code, out, err) = anyr(&home, &key, &["config", "path"]);
    assert_eq!(code, 0, "config path failed: {out}{err}");
    assert_eq!(Path::new(out.trim()), home.join("config.yaml"), "{out}");
}

/// The task every agent gets: plain words, no shell syntax to mangle.
const CODING_TASK: &str = "Create a file named add.py in the current directory that defines a function add(a, b) returning a + b. Also create test_add.py that tests add with assert statements. Then run test_add.py with python3 to check it passes, and stop.";

/// How one agent is told to do the task without a terminal. Anyr's portable
/// flags carry it where the agent has one (--yolo, --print, --max-turns), so
/// this also proves anyr maps them to the right agent flag; goose has no
/// prompt flag and gets its own subcommand after `--`.
fn coding_args(tool: &str) -> Vec<String> {
    let task = CODING_TASK.to_string();
    let words: &[&str] = match tool {
        // goose takes --max-turns only after `run`; before it, it rejects it.
        "goose" => &["--yolo", "--", "run", "--max-turns", "15", "--text"],
        _ => &["--yolo", "--max-turns", "15", "--print"],
    };
    words.iter().map(|w| w.to_string()).chain([task]).collect()
}

struct AgentRow {
    label: String,
    tool: String,
    model: String,
    status: &'static str,
    secs: u64,
    /// Why it passed, failed or was skipped.
    note: String,
    /// The end of its output, redacted; empty on a pass.
    tail: String,
}

/// One attempt: a fresh git repo, the agent run through anyr with a deadline,
/// then the checks a person would make by hand.
fn code_with_agent(
    key: &str,
    label: &str,
    tool: &str,
    path: &str,
    model: &str,
    attempt: usize,
) -> Result<String, (String, String)> {
    let home = temp_home(&format!("code-{label}-{attempt}"));
    let repo = home.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status();
    assert!(
        git.is_ok_and(|s| s.success()),
        "git init failed in {repo:?}"
    );
    let (out, timed_out) = run_with_deadline_flagged(
        agent_command(&home, key, tool, path)
            .args(["--yes", "--model", model])
            .args(coding_args(tool))
            .current_dir(&repo)
            // current_dir leaves $PWD at the parent's directory, and some
            // agents (opencode, kilo) trust it over getcwd.
            .env("PWD", &repo),
        std::time::Duration::from_secs(360),
    );
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let fail = |why: String| Err((why, tail_of(&log, key, 1500)));
    if timed_out {
        return fail("killed after the 360s deadline".to_string());
    }
    if !repo.join("add.py").is_file() {
        return fail(format!(
            "exit {:?}: add.py was not created",
            out.status.code()
        ));
    }
    let check = run_with_deadline(
        Command::new("python3")
            .args(["-c", "from add import add; assert add(2,3)==5"])
            .current_dir(&repo),
        std::time::Duration::from_secs(20),
    );
    if !check.status.success() {
        let why = String::from_utf8_lossy(&check.stderr);
        return fail(format!("add.py does not work: {}", tail_of(&why, key, 300)));
    }
    let has_test = std::fs::read_dir(&repo).unwrap().flatten().any(|e| {
        e.file_name().to_string_lossy().contains("test")
            && e.path().extension().is_some_and(|x| x == "py")
    });
    Ok(if has_test {
        "add.py works, test file written".into()
    } else {
        "add.py works, no test file".into()
    })
}

/// Write the pass/fail table where people look: stderr, the job summary, and
/// (as JSON) the file the scheduled workflow turns into an issue.
fn publish_rows(rows: &[AgentRow]) {
    let mut md = String::from("### Live coding smoke (free models, through anyr)\n\n| agent | tool | model | result | secs | note |\n|---|---|---|---|---|---|\n");
    for r in rows {
        let note = r.note.lines().next().unwrap_or("").replace('|', "/");
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            r.label, r.tool, r.model, r.status, r.secs, note
        ));
    }
    eprintln!("{md}");
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
        {
            let _ = writeln!(f, "{md}");
        }
    }
    if let Some(path) = std::env::var_os("ANYR_E2E_REPORT") {
        let report: Vec<Value> = rows
            .iter()
            .map(|r| {
                json!({
                    "agent": r.label, "tool": r.tool, "model": r.model, "status": r.status,
                    "secs": r.secs, "note": r.note, "tail": r.tail,
                })
            })
            .collect();
        std::fs::write(path, serde_json::to_string_pretty(&report).unwrap()).expect("write report");
    }
}

/// Real coding agents, launched by `anyr`, doing coding work through prod: in a
/// fresh git repo each writes add.py and a test, runs it, and the test checks
/// the result itself. An agent CI could not install is listed as skipped with
/// its reason (`ANYR_E2E_SKIPPED`, `label: reason;…`), never silently dropped.
#[test]
fn live_real_agents_write_and_run_code_through_anyr() {
    let Some(key) = key() else { return };
    let Ok(list) = std::env::var("ANYR_E2E_AGENTS") else {
        eprintln!("skipped: ANYR_E2E_AGENTS is not set");
        return;
    };
    let (models, failures) = tool_models(&key);
    assert!(
        !models.is_empty(),
        "no free model called a tool, so no agent can code:\n{}",
        failures.join("\n")
    );
    let required = std::env::var("ANYR_E2E_REQUIRED").as_deref() == Ok("1");
    let mut rows = Vec::new();
    for skipped in std::env::var("ANYR_E2E_SKIPPED")
        .unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (label, why) = skipped
            .split_once(':')
            .unwrap_or((skipped, "not installed"));
        eprintln!("SKIPPED {label}: {}", why.trim());
        rows.push(AgentRow {
            label: label.trim().into(),
            tool: label.trim().into(),
            model: "-".into(),
            status: "skip",
            secs: 0,
            note: why.trim().into(),
            tail: String::new(),
        });
    }
    for entry in list.split(';').map(str::trim).filter(|e| !e.is_empty()) {
        let mut parts = entry.splitn(3, '=');
        let (label, tool, path) = match (parts.next(), parts.next(), parts.next()) {
            (Some(l), Some(t), Some(p)) => (l, t, p),
            _ => panic!("bad ANYR_E2E_AGENTS entry: {entry}"),
        };
        let started = std::time::Instant::now();
        let mut row = AgentRow {
            label: label.into(),
            tool: tool.into(),
            model: String::new(),
            status: "FAIL",
            secs: 0,
            note: String::new(),
            tail: String::new(),
        };
        if !Path::new(path).exists() {
            row.note = format!("binary not found at {path}");
        } else {
            // A free upstream can drop a request, and a model that calls
            // tools for one agent can mangle another's schema: each retry
            // uses the next tool-calling model, within a time budget.
            let mut notes = Vec::new();
            for (attempt, model) in models.iter().enumerate() {
                if started.elapsed() > std::time::Duration::from_secs(600) {
                    notes.push("out of time for another model".to_string());
                    break;
                }
                row.model = model.clone();
                match code_with_agent(&key, label, tool, path, model, attempt) {
                    Ok(note) => {
                        row.status = "pass";
                        row.note = note;
                        row.tail.clear();
                        break;
                    }
                    Err((why, tail)) => {
                        notes.push(format!("{model}: {why}"));
                        row.note = notes.join(" | ");
                        row.tail = tail;
                    }
                }
            }
        }
        row.secs = started.elapsed().as_secs();
        eprintln!("{label}: {} in {}s: {}", row.status, row.secs, row.note);
        rows.push(row);
    }
    publish_rows(&rows);
    let failed: Vec<String> = rows
        .iter()
        .filter(|r| r.status == "FAIL")
        .map(|r| format!("{} ({}): {}\n{}", r.label, r.model, r.note, r.tail))
        .collect();
    assert!(failed.is_empty(), "agents failed:\n{}", failed.join("\n\n"));
    let passed = rows.iter().filter(|r| r.status == "pass").count();
    assert!(
        passed > 0 || !required,
        "ANYR_E2E_REQUIRED=1 but no agent ran"
    );
}
