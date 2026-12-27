//! Stand-in coding agent for the integration tests.
//!
//! One binary, copied under whatever name the test needs (`claude`, `claude.exe`).
//! A sibling file `<exe>.spec` picks the behaviour. With no spec it exits 0.
//! It talks only to 127.0.0.1 and localhost. It is not part of anyr.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn main() {
    let spec = load_spec();
    let mode = spec
        .lines()
        .find_map(|line| line.strip_prefix("mode "))
        .unwrap_or("")
        .trim();
    match mode {
        "more" => more(),
        "mcp" => mcp(),
        "e2e" => e2e(),
        "opencode" => opencode(),
        "model-team" => model_team(),
        "codex-team" => codex_team(),
        "opencode-team" => opencode_team(),
        "hosted" => hosted(),
        "help-search" => help_search(),
        "help-fail" => help_fail(),
        "skills" => skills(),
        _ => basic(&spec),
    }
}

fn load_spec() -> String {
    let Ok(exe) = std::env::current_exe() else {
        return String::new();
    };
    let mut name = exe.into_os_string();
    name.push(".spec");
    std::fs::read_to_string(PathBuf::from(name)).unwrap_or_default()
}

fn args() -> Vec<String> {
    std::env::args().skip(1).collect()
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn die(message: &str) -> ! {
    eprintln!("pretend: {message}");
    std::process::exit(1);
}

fn basic(spec: &str) {
    let args = args();
    let lines: Vec<&str> = spec
        .lines()
        .filter(|line| {
            !line.trim().is_empty() && !line.starts_with('#') && !line.starts_with("mode ")
        })
        .collect();
    for line in &lines {
        if let Some(text) = line.strip_prefix("version ") {
            if args == ["--version"] {
                println!("{text}");
                std::process::exit(0);
            }
        }
    }
    let mut code = 0i32;
    for line in &lines {
        if line.starts_with("version ") {
            continue;
        } else if let Some(text) = strip_cmd(line, "stdout") {
            println!("{text}");
        } else if let Some(text) = strip_cmd(line, "stderr") {
            eprintln!("{text}");
        } else if let Some(text) = strip_cmd(line, "exit") {
            code = text.parse().unwrap_or_else(|_| die("bad exit"));
        } else if let Some(text) = strip_cmd(line, "sleep-ms") {
            let ms: u64 = text.parse().unwrap_or_else(|_| die("bad sleep"));
            std::thread::sleep(Duration::from_millis(ms));
        } else if let Some(text) = strip_cmd(line, "line-args") {
            println!("{text}{}", args.join(" "));
        } else if let Some(text) = line.strip_prefix("line-envs ") {
            let (prefix, names) = text.split_once('\t').unwrap_or((text, ""));
            let values: String = names
                .split(',')
                .filter(|n| !n.is_empty())
                .map(env)
                .collect();
            println!("{prefix}{values}");
        } else if let Some(text) = strip_cmd(line, "env-prefix") {
            let mut rows: Vec<String> = std::env::vars()
                .filter(|(k, _)| k.starts_with(text))
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            rows.sort();
            for row in rows {
                println!("{row}");
            }
        } else if let Some(text) = line.strip_prefix("write-env ") {
            let (path, var) = text
                .split_once('\t')
                .unwrap_or_else(|| die("write-env needs a tab"));
            std::fs::write(path, format!("{}\n", env(var))).unwrap_or_else(|e| die(&e.to_string()));
        } else if let Some(path) = strip_cmd(line, "write-args") {
            write_args(Path::new(path), &args, false);
        } else if let Some(path) = strip_cmd(line, "append-args") {
            write_args(Path::new(path), &args, true);
        } else if let Some(text) = line.strip_prefix("append-line ") {
            let (path, line) = text.split_once('\t').unwrap_or((text, ""));
            append(Path::new(path), &format!("{line}\n"));
        } else if let Some(path) = strip_cmd(line, "save-stdin") {
            let mut buf = Vec::new();
            std::io::stdin().read_to_end(&mut buf).ok();
            std::fs::write(path, buf).unwrap_or_else(|e| die(&e.to_string()));
        } else if let Some(path) = strip_cmd(line, "trace") {
            // The diff harness compares this file. It replaces the shell
            // stand-in, which cannot run on Windows.
            write_diff_trace(Path::new(if path.is_empty() { "agent-trace.txt" } else { path }));
            finish_fake_mode();
        } else {
            die(&format!("unknown spec line: {line}"));
        }
    }
    std::process::exit(code);
}

/// What the parent passed in: argv, stdin, the environment, and any file an
/// absolute argument or env value pointed at. Written next to a temp name and
/// renamed, so a reader never sees a half-written trace.
fn write_diff_trace(path: &Path) {
    let mut stdin = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut stdin);
    let args: Vec<String> = std::env::args().collect();
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };
    let mut out = String::new();
    out.push_str("argv0 ");
    out.push_str(args.first().map(String::as_str).unwrap_or(""));
    out.push('\n');
    out.push_str(&format!("argc {}\n", rest.len()));
    for (i, arg) in rest.iter().enumerate() {
        out.push_str(&format!("arg {}={arg}\n", i + 1));
        if let Some(file) = arg_file(arg) {
            push_file(&mut out, file);
        }
    }
    out.push_str("stdin:\n");
    out.push_str(&String::from_utf8_lossy(&stdin));
    out.push_str("env:\n");
    let mut rows: Vec<String> = std::env::vars()
        .filter(|(key, _)| !matches!(key.as_str(), "_" | "SHLVL" | "PWD" | "OLDPWD"))
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    rows.sort();
    for row in &rows {
        out.push_str(row);
        out.push('\n');
    }
    out.push_str("files:\n");
    for row in &rows {
        let value = row.split_once('=').map(|(_, v)| v).unwrap_or("");
        if is_abs_path(value) {
            push_file(&mut out, value);
        }
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, out.as_bytes()).unwrap_or_else(|e| die(&e.to_string()));
    let _ = std::fs::remove_file(path);
    std::fs::rename(&tmp, path).unwrap_or_else(|e| die(&e.to_string()));
}

fn is_abs_path(text: &str) -> bool {
    if text.starts_with('/') || text.starts_with('\\') {
        return true;
    }
    let b = text.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// An absolute path passed as an argument, or as `--flag=/abs/path`.
fn arg_file(arg: &str) -> Option<&str> {
    if let Some((_, rest)) = arg.split_once('=') {
        if is_abs_path(rest) {
            return Some(rest);
        }
    }
    if is_abs_path(arg) { Some(arg) } else { None }
}

fn push_file(out: &mut String, text: &str) {
    let path = Path::new(text);
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if !meta.is_file() {
        return;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    out.push_str("file ");
    out.push_str(text);
    out.push('\n');
    out.push_str(&String::from_utf8_lossy(&bytes));
    // The shell stand-in ran `echo` after `cat`, so a file always ended with a newline.
    out.push('\n');
}

fn finish_fake_mode() -> ! {
    let mode = env("ANYR_FAKE_MODE");
    if let Some(text) = mode.strip_prefix("exit:") {
        let code: i32 = text.parse().unwrap_or_else(|_| die("bad exit"));
        std::process::exit(code);
    }
    if let Some(name) = mode.strip_prefix("signal:") {
        raise_signal(name);
    }
    std::process::exit(0);
}

fn raise_signal(name: &str) -> ! {
    #[cfg(unix)]
    {
        // Same as the shell stand-in: the parent sees a signal, not an exit code.
        let _ = std::process::Command::new("/bin/kill")
            .args(["-s", name, &std::process::id().to_string()])
            .status();
        std::process::exit(1);
    }
    #[cfg(windows)]
    {
        // No POSIX signals here. Both builds see this same exit.
        let n: i32 = match name {
            "HUP" | "SIGHUP" => 1,
            "INT" | "SIGINT" => 2,
            "KILL" | "SIGKILL" => 9,
            "TERM" | "SIGTERM" => 15,
            _ => 1,
        };
        std::process::exit(128 + n);
    }
}

fn strip_cmd<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    if line == name {
        Some("")
    } else {
        line.strip_prefix(&format!("{name} "))
    }
}

fn write_args(path: &Path, args: &[String], append_mode: bool) {
    let mut text = String::new();
    for arg in args {
        text.push_str(arg);
        text.push('\n');
    }
    if append_mode {
        append(path, &text);
    } else {
        std::fs::write(path, text).unwrap_or_else(|e| die(&e.to_string()));
    }
}

fn append(path: &Path, text: &str) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap_or_else(|e| die(&e.to_string()));
    file.write_all(text.as_bytes())
        .unwrap_or_else(|e| die(&e.to_string()));
}

fn hosted() {
    let args = args();
    println!(
        "pid={} args={} model={} token={} claude={} codex={} omit={}",
        std::process::id(),
        args.join(" "),
        env("ANTHROPIC_MODEL"),
        env("ANTHROPIC_AUTH_TOKEN"),
        env("CLAUDE_CODE_EXECUTABLE"),
        env("CODEX_CONFIG"),
        env("npm_config_omit"),
    );
    std::process::exit(5);
}

fn help_search() {
    for arg in args() {
        if arg == "--help" {
            println!("  --search  Web search");
            std::process::exit(0);
        }
        if arg == "--serch" {
            eprintln!("Error: Unknown option: {arg}");
            std::process::exit(2);
        }
    }
}

fn help_fail() {
    if args().iter().any(|arg| arg == "--help") {
        println!("  --search  Web search");
        std::process::exit(0);
    }
    std::process::exit(1);
}

fn opencode_team() {
    let args = args();
    if args.first().map(String::as_str) == Some("--version") {
        println!("1.19.6");
        return;
    }
    println!("{}", args.join(" "));
    println!(
        "{}{}",
        env("OPENCODE_CONFIG_CONTENT"),
        env("KILO_CONFIG_CONTENT")
    );
}

fn model_team() {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let args = args();
    write_args(&dir.join("argv"), &args, false);
    let slots = format!(
        "{} {} {}",
        env("ANTHROPIC_DEFAULT_OPUS_MODEL"),
        env("ANTHROPIC_DEFAULT_SONNET_MODEL"),
        env("ANTHROPIC_DEFAULT_HAIKU_MODEL")
    );
    std::fs::write(dir.join("slots"), format!("{slots}\n")).unwrap_or_else(|e| die(&e.to_string()));
    for arg in &args {
        if let Some(path) = arg.strip_prefix("--plugin-dir=") {
            copy_dir(Path::new(path), &dir.join("plugin-seen"));
        }
    }
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap_or_else(|e| die(&e.to_string()));
    let entries =
        std::fs::read_dir(src).unwrap_or_else(|e| die(&format!("copy {}: {e}", src.display())));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| die(&e.to_string()));
        let to = dst.join(entry.file_name());
        let kind = entry.file_type().unwrap_or_else(|e| die(&e.to_string()));
        if kind.is_dir() {
            copy_dir(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), &to).unwrap_or_else(|e| die(&e.to_string()));
        }
    }
}

fn codex_team() {
    let args = args();
    if args.first().map(String::as_str) == Some("--version") {
        println!("1.0.0");
        return;
    }
    for arg in &args {
        println!("{arg}");
    }
    for arg in &args {
        if let Some(path) = config_file_arg(arg) {
            print!("{}", read_lossy(&path));
        }
    }
    if let Ok(home) = std::env::var("GROK_HOME") {
        if !home.is_empty() {
            print!("{}", read_lossy(&Path::new(&home).join("config.toml")));
            let agents = Path::new(&home).join("agents");
            if let Ok(entries) = std::fs::read_dir(&agents) {
                let mut files: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("md"))
                    .collect();
                files.sort();
                for file in files {
                    print!("{}", read_lossy(&file));
                }
            }
        }
    }
    if let Ok(home) = std::env::var("CRUSH_GLOBAL_CONFIG") {
        if !home.is_empty() {
            print!("{}", read_lossy(&Path::new(&home).join("crush.json")));
        }
    }
}

fn config_file_arg(arg: &str) -> Option<PathBuf> {
    let rest = arg.split(".config_file=").nth(1)?;
    let rest = rest.trim_matches('"');
    if rest.is_empty() {
        None
    } else {
        Some(PathBuf::from(rest))
    }
}

fn read_lossy(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn opencode() {
    let args = args();
    if args.first().map(String::as_str) == Some("--version") {
        println!("{}", env("FAKE_OC_VERSION"));
        return;
    }
    let mut standalone = false;
    let mut model_pos = -1i32;
    let mut run_pos = -1i32;
    for (i, arg) in args.iter().enumerate() {
        if arg == "--standalone" {
            standalone = true;
        }
        if arg == "--model" {
            model_pos = i as i32;
        }
        if arg == "run" {
            run_pos = i as i32;
        }
    }
    let version = env("FAKE_OC_VERSION");
    if version.contains("v2.") {
        if !standalone {
            eprintln!("Error: This API key has expired. Create a new API key in OpenCode Console");
            std::process::exit(3);
        }
        if model_pos >= 0 && run_pos >= 0 && model_pos <= run_pos {
            eprintln!("ERROR: --model must come after run, found model={model_pos} run={run_pos}");
            std::process::exit(4);
        }
        if model_pos >= 0 && run_pos < 0 {
            eprintln!("Unrecognized flag: --model in command opencode");
            std::process::exit(5);
        }
    } else if standalone {
        eprintln!("Unrecognized flag: --standalone");
        std::process::exit(2);
    }
    let config = env("OPENCODE_CONFIG_CONTENT");
    let base = base_url(&config);
    let url = format!("{base}/chat/completions");
    let auth = format!("Bearer {}", env("OPENAI_API_KEY"));
    match http_post(
        &url,
        &[
            ("Authorization", &auth),
            ("content-type", "application/json"),
        ],
        "{}",
    ) {
        Ok(_) => {}
        Err(err) => die(&err),
    }
}

fn base_url(config: &str) -> String {
    let key = "\"baseURL\":\"";
    let Some(start) = config.find(key) else {
        die("no baseURL in OPENCODE_CONFIG_CONTENT");
    };
    let rest = &config[start + key.len()..];
    let end = rest.find('"').unwrap_or(rest.len());
    rest[..end].to_string()
}

fn skills() {
    let args = args();
    if args == ["--version"] {
        println!("{}", env("FAKE_VERSION"));
        return;
    }
    let agent = env("FAKE");
    let mut found: Vec<String> = Vec::new();
    if agent == "claude" {
        for arg in &args {
            if let Some(dir) = arg.strip_prefix("--plugin-dir=") {
                found.push(child(dir, "skills"));
            }
        }
    } else if agent == "pi" {
        let mut i = 0;
        while i < args.len() {
            if args[i] == "--skill" && i + 1 < args.len() {
                found.push(args[i + 1].clone());
                i += 2;
            } else {
                i += 1;
            }
        }
    } else if agent == "opencode" || agent == "kilo" {
        let dir_key = format!("{}_CONFIG_DIR", agent.to_ascii_uppercase());
        if let Ok(dir) = std::env::var(&dir_key) {
            if !dir.is_empty() {
                found.push(child(&dir, "skills"));
            }
        }
        let content = env(&format!("{}_CONFIG_CONTENT", agent.to_ascii_uppercase()));
        if !content.is_empty() {
            if let Ok(value) = parse_json(&content) {
                if let Some(paths) = value
                    .get("skills")
                    .and_then(|v| v.get("paths"))
                    .and_then(V::as_array)
                {
                    for path in paths {
                        if let Some(text) = path.as_str() {
                            found.push(text.to_string());
                        }
                    }
                }
            }
        }
    } else if agent == "crush" {
        let path = PathBuf::from(env("CRUSH_GLOBAL_CONFIG")).join("crush.json");
        let value = parse_json(&read_lossy(&path)).unwrap_or_else(|e| die(&e));
        if let Some(paths) = value
            .get("options")
            .and_then(|v| v.get("skills_paths"))
            .and_then(V::as_array)
        {
            for path in paths {
                if let Some(text) = path.as_str() {
                    found.push(text.to_string());
                }
            }
        }
    } else if agent == "grok" {
        let text = read_lossy(&PathBuf::from(env("GROK_HOME")).join("config.toml"));
        if let Some(rest) = text.split_once("[skills]") {
            if let Some(list) = rest
                .1
                .split_once("paths = [")
                .and_then(|(_, r)| r.split_once(']'))
            {
                for line in list.0.lines() {
                    if let Some(path) = line.split('"').nth(1) {
                        found.push(path.to_string());
                    }
                }
            }
        }
    }
    println!("{}", found.join("\n"));
}

fn child(dir: &str, name: &str) -> String {
    Path::new(dir).join(name).display().to_string()
}

fn more() {
    let args = args();
    if args == ["--version"] {
        println!("0.0.14");
        return;
    }
    let secret = env("ANYR_TEST_KEY");
    if !secret.is_empty() && args.iter().any(|arg| arg.contains(&secret)) {
        die("key in argv");
    }
    let agent = argv0_agent();
    let (url, key, model) = match agent.as_str() {
        "qwen" => (
            format!("{}/chat/completions", env("OPENAI_BASE_URL")),
            env("OPENAI_API_KEY"),
            arg_after(&args, "-m"),
        ),
        "goose" => {
            if env("GOOSE_PROVIDER") != "openai" {
                die("GOOSE_PROVIDER");
            }
            (
                format!("{}/{}", env("OPENAI_HOST"), env("OPENAI_BASE_PATH")),
                env("OPENAI_API_KEY"),
                env("GOOSE_MODEL"),
            )
        }
        "aider" => {
            let model = env("AIDER_MODEL");
            let model = model.strip_prefix("openai/").unwrap_or(&model).to_string();
            (
                format!("{}/chat/completions", env("AIDER_OPENAI_API_BASE")),
                env("AIDER_OPENAI_API_KEY"),
                model,
            )
        }
        "crush" => {
            let path = PathBuf::from(env("CRUSH_GLOBAL_CONFIG")).join("crush.json");
            let cfg = parse_json(&read_lossy(&path)).unwrap_or_else(|e| die(&e));
            let provider = cfg
                .get("providers")
                .and_then(|v| v.get("anyrouter"))
                .unwrap_or_else(|| die("crush provider"));
            let base = provider
                .get("base_url")
                .and_then(V::as_str)
                .unwrap_or("")
                .to_string();
            let key_ref = provider.get("api_key").and_then(V::as_str).unwrap_or("");
            let key_name = key_ref.strip_prefix('$').unwrap_or(key_ref);
            let model = cfg
                .get("models")
                .and_then(|v| v.get("large"))
                .and_then(|v| v.get("model"))
                .and_then(V::as_str)
                .unwrap_or("")
                .to_string();
            let data = env("CRUSH_GLOBAL_DATA");
            let home = env("HOME");
            let forbidden = Path::new(&home).join(".local/share/crush");
            if Path::new(&data) == forbidden {
                die("CRUSH_GLOBAL_DATA is the user's own directory");
            }
            (format!("{base}/chat/completions"), env(key_name), model)
        }
        "fx" => {
            let path = PathBuf::from(env("HOME")).join(".fx/settings.json");
            let cfg = parse_json(&read_lossy(&path)).unwrap_or_else(|e| die(&e));
            let which = env("FX_PROVIDER");
            let conn = cfg
                .get("providers")
                .and_then(|v| v.get(&which))
                .unwrap_or_else(|| die("fx provider"));
            let base = conn
                .get("base_url")
                .and_then(V::as_str)
                .unwrap_or("")
                .to_string();
            let key_name = conn
                .get("auth")
                .and_then(|v| v.get("env"))
                .and_then(V::as_str)
                .unwrap_or("");
            (
                format!("{base}/chat/completions"),
                env(key_name),
                env("FX_MODEL"),
            )
        }
        "kilo" => {
            let cfg = parse_json(&env("KILO_CONFIG_CONTENT")).unwrap_or_else(|e| die(&e));
            let options = cfg
                .get("provider")
                .and_then(|v| v.get("anyrouter"))
                .and_then(|v| v.get("options"))
                .unwrap_or_else(|| die("kilo provider"));
            let base = options
                .get("baseURL")
                .and_then(V::as_str)
                .unwrap_or("")
                .to_string();
            let key_ref = options.get("apiKey").and_then(V::as_str).unwrap_or("");
            let key_name = key_ref
                .strip_prefix("{env:")
                .and_then(|s| s.strip_suffix('}'))
                .unwrap_or(key_ref);
            let model = arg_after(&args, "-m");
            let model = model
                .strip_prefix("anyrouter/")
                .unwrap_or(&model)
                .to_string();
            (format!("{base}/chat/completions"), env(key_name), model)
        }
        other => die(&format!("unknown more-agent {other}")),
    };
    let body = format!("{{\"model\":{}}}", json_string(&model));
    let auth = format!("Bearer {key}");
    match http_post(
        &url,
        &[
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
        ],
        &body,
    ) {
        Ok(_) => {}
        Err(err) => {
            // A 4xx is an answer. Anything else is a failure to reach the mock.
            if !err.starts_with("status ") {
                die(&err);
            }
        }
    }
}

fn arg_after(args: &[String], flag: &str) -> String {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_default()
}

fn argv0_agent() -> String {
    let raw = std::env::args().next().unwrap_or_default();
    let base = Path::new(&raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let base = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base);
    base.strip_prefix("fake-").unwrap_or(base).to_string()
}

fn mcp() {
    let agent = env("FAKE_AGENT");
    let found = match agent.as_str() {
        "claude" => mcp_claude(),
        "codex" => mcp_codex(),
        "opencode" => mcp_opencode("OPENCODE_CONFIG_CONTENT"),
        "kilo" => mcp_opencode("KILO_CONFIG_CONTENT"),
        "crush" => mcp_crush(),
        "grok" => mcp_grok(),
        "pi" => mcp_json_file(
            &PathBuf::from(env("PI_CODING_AGENT_DIR")).join("mcp.json"),
            "url",
        ),
        "qwen" => mcp_json_file(Path::new(&env("QWEN_CODE_SYSTEM_DEFAULTS_PATH")), "httpUrl"),
        _ => None,
    };
    let Some((url, auth)) = found else {
        println!("NO_MCP");
        return;
    };
    rpc(&url, &auth, "initialize", 1);
    let listed = rpc(&url, &auth, "tools/list", 2);
    let tools = listed
        .get("tools")
        .and_then(V::as_array)
        .unwrap_or_else(|| die("no tools"));
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(V::as_str))
        .collect();
    println!("TOOLS {}", names.join(","));
}

fn mcp_claude() -> Option<(String, String)> {
    for arg in args() {
        let Some(raw) = arg.strip_prefix("--mcp-config=") else {
            continue;
        };
        let value = parse_json(raw).ok()?;
        let server = value.get("mcpServers")?.get("anyrouter")?;
        let url = server.get("url")?.as_str()?.to_string();
        let header = server
            .get("headers")?
            .get("Authorization")?
            .as_str()?
            .to_string();
        let auth = expand_dollar_brace(&header, true);
        return Some((url, auth));
    }
    None
}

fn mcp_codex() -> Option<(String, String)> {
    let mut conf: Vec<(String, String)> = Vec::new();
    let args = args();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-c" && i + 1 < args.len() {
            let (k, v) = args[i + 1]
                .split_once('=')
                .unwrap_or((args[i + 1].as_str(), ""));
            conf.push((k.to_string(), v.trim_matches('"').to_string()));
            i += 2;
        } else {
            i += 1;
        }
    }
    let url = conf
        .iter()
        .find(|(k, _)| k == "mcp_servers.anyrouter.url")?
        .1
        .clone();
    let var = conf
        .iter()
        .find(|(k, _)| k == "mcp_servers.anyrouter.bearer_token_env_var")?
        .1
        .clone();
    Some((url, format!("Bearer {}", env(&var))))
}

fn mcp_opencode(var: &str) -> Option<(String, String)> {
    let value = parse_json(&env(var)).ok()?;
    let server = value.get("mcp")?.get("anyrouter")?;
    let url = server.get("url")?.as_str()?.to_string();
    let header = server
        .get("headers")?
        .get("Authorization")?
        .as_str()?
        .to_string();
    Some((url, expand_env_brace(&header)))
}

fn mcp_crush() -> Option<(String, String)> {
    let path = PathBuf::from(env("CRUSH_GLOBAL_CONFIG")).join("crush.json");
    let value = parse_json(&read_lossy(&path)).ok()?;
    let server = value.get("mcp")?.get("anyrouter")?;
    let url = server.get("url")?.as_str()?.to_string();
    let header = server
        .get("headers")?
        .get("Authorization")?
        .as_str()?
        .to_string();
    Some((url, expand_dollar_word(&header)))
}

fn mcp_grok() -> Option<(String, String)> {
    let path = PathBuf::from(env("GROK_HOME")).join("config.toml");
    let text = read_lossy(&path);
    let body = toml_table(&text, "[mcp_servers.anyrouter]")?;
    let url = toml_string(body, "url")?;
    if let Some(var) = toml_string(body, "bearer_token_env_var") {
        return Some((url, format!("Bearer {}", env(&var))));
    }
    let file = toml_string(body, "bearer_token_file")?;
    let token = read_lossy(Path::new(&file)).trim().to_string();
    Some((url, format!("Bearer {token}")))
}

fn mcp_json_file(path: &Path, url_key: &str) -> Option<(String, String)> {
    if !path.is_file() {
        return None;
    }
    let value = parse_json(&read_lossy(path)).ok()?;
    let server = value.get("mcpServers")?.get("anyrouter")?;
    let url = server.get(url_key)?.as_str()?.to_string();
    let header = server
        .get("headers")?
        .get("Authorization")?
        .as_str()?
        .to_string();
    Some((url, expand_dollar_brace(&header, false)))
}

fn toml_table<'a>(text: &'a str, header: &str) -> Option<&'a str> {
    let rest = text.split_once(header)?.1;
    let rest = rest.trim_start_matches('\n');
    let end = rest.find("\n[").unwrap_or(rest.len());
    Some(&rest[..end])
}

fn toml_string(body: &str, key: &str) -> Option<String> {
    let prefix = format!("{key} = \"");
    for line in body.lines() {
        if let Some(rest) = line.trim().strip_prefix(&prefix) {
            return Some(rest.trim_end_matches('"').to_string());
        }
    }
    None
}

fn expand_dollar_brace(text: &str, blank_anthropic: bool) -> String {
    expand(text, "${", "}", |name| {
        if blank_anthropic && name.starts_with("ANTHROPIC_") {
            String::new()
        } else {
            env(name)
        }
    })
}

fn expand_env_brace(text: &str) -> String {
    expand(text, "{env:", "}", env)
}

fn expand_dollar_word(text: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            if end > start {
                let name: String = chars[start..end].iter().collect();
                out.push_str(&env(&name));
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn expand(text: &str, open: &str, close: &str, value: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        rest = &rest[start + open.len()..];
        if let Some(end) = rest.find(close) {
            out.push_str(&value(&rest[..end]));
            rest = &rest[end + close.len()..];
        } else {
            out.push_str(open);
            break;
        }
    }
    out.push_str(rest);
    out
}

fn rpc(url: &str, auth: &str, method: &str, id: i64) -> V {
    let body = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":{},\"params\":{{}}}}",
        json_string(method)
    );
    let (status, bytes) = http_post(
        url,
        &[
            ("Authorization", auth),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        &body,
    )
    .unwrap_or_else(|e| die(&e));
    if !(200..300).contains(&status) {
        die(&format!("status {status}"));
    }
    let text = String::from_utf8_lossy(&bytes);
    let value = parse_json(&text).unwrap_or_else(|e| die(&e));
    value
        .get("result")
        .cloned()
        .unwrap_or_else(|| die("no result"))
}

fn e2e() {
    let agent = env("FAKE_AGENT");
    let (url, key, body) = match agent.as_str() {
        "pi" => e2e_pi(),
        "claude" => {
            let url = format!(
                "{}/v1/messages",
                env("ANTHROPIC_BASE_URL").trim_end_matches('/')
            );
            let body = format!(
                "{{\"model\":{},\"max_tokens\":8}}",
                json_string(&env("ANTHROPIC_MODEL"))
            );
            (url, env("ANTHROPIC_AUTH_TOKEN"), body)
        }
        "codex" => e2e_codex(),
        other => die(&format!("unknown e2e agent {other}")),
    };
    let auth = format!("Bearer {key}");
    let (status, bytes) = http_post(
        &url,
        &[
            ("Authorization", &auth),
            ("Content-Type", "application/json"),
        ],
        &body,
    )
    .unwrap_or_else(|e| die(&e));
    if !(200..300).contains(&status) {
        die(&format!("status {status}"));
    }
    std::io::stdout().write_all(&bytes).ok();
}

fn e2e_pi() -> (String, String, String) {
    let version = env("FAKE_AGENT_VERSION");
    let path = PathBuf::from(env("PI_CODING_AGENT_DIR")).join("models.json");
    let value = parse_json(&read_lossy(&path)).unwrap_or_else(|e| die(&e));
    let provider = value
        .get("providers")
        .and_then(|v| v.get("anyrouter"))
        .unwrap_or_else(|| die("pi provider"));
    let args = args();
    let provider_flag = arg_after(&args, "--provider");
    if provider_flag != "anyrouter" {
        die("pi --provider");
    }
    let model = arg_after(&args, "--model");
    let raw = provider.get("apiKey").and_then(V::as_str).unwrap_or("");
    let key = pi_resolve(raw, &version);
    let base = provider.get("baseUrl").and_then(V::as_str).unwrap_or("");
    let url = format!("{}/chat/completions", base.trim_end_matches('/'));
    let body = format!(
        "{{\"model\":{},\"messages\":[{{\"role\":\"user\",\"content\":\"hi\"}}]}}",
        json_string(&model)
    );
    (url, key, body)
}

fn pi_resolve(value: &str, version: &str) -> String {
    if let Some(rest) = value.strip_prefix('!') {
        let rest = rest.trim();
        if let Some(name) = rest
            .strip_prefix("printf %s ")
            .and_then(|s| s.trim().strip_prefix('"'))
            .and_then(|s| s.strip_suffix('"'))
            .and_then(|s| s.strip_prefix('$'))
        {
            if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return env(name);
            }
        }
        die("refusing to run a shell command from apiKey");
    }
    if version == "old" {
        std::env::var(value).unwrap_or_else(|_| value.to_string())
    } else {
        value.to_string()
    }
}

fn e2e_codex() -> (String, String, String) {
    let mut conf: Vec<(String, String)> = Vec::new();
    let args = args();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-c" && i + 1 < args.len() {
            let (k, v) = args[i + 1].split_once('=').unwrap_or((&args[i + 1], ""));
            conf.push((k.to_string(), v.trim_matches('"').to_string()));
            i += 2;
        } else {
            i += 1;
        }
    }
    let get = |key: &str| {
        conf.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    if get("model_provider") != "anyrouter" {
        die("codex model_provider");
    }
    let base = get("model_providers.anyrouter.base_url");
    let key = env(&get("model_providers.anyrouter.env_key"));
    let url = format!("{}/responses", base.trim_end_matches('/'));
    let body = format!("{{\"model\":{}}}", json_string(&get("model")));
    (url, key, body)
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn http_post(url: &str, headers: &[(&str, &str)], body: &str) -> Result<(u16, Vec<u8>), String> {
    let (host, port, path) = parse_http(url)?;
    let mut stream =
        TcpStream::connect((host.as_str(), port)).map_err(|e| format!("connect {url}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(10))).ok();
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        req.push_str(name);
        req.push_str(": ");
        req.push_str(value);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    stream
        .write_all(req.as_bytes())
        .and_then(|_| stream.write_all(body.as_bytes()))
        .map_err(|e| format!("write {url}: {e}"))?;
    let mut buf = Vec::new();
    stream
        .read_to_end(&mut buf)
        .map_err(|e| format!("read {url}: {e}"))?;
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "response has no header end".to_string())?;
    let head = String::from_utf8_lossy(&buf[..split]);
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("bad status line: {head}"))?;
    if !(200..300).contains(&status) {
        return Err(format!("status {status}"));
    }
    Ok((status, buf[split + 4..].to_vec()))
}

fn parse_http(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("only http:// is allowed, got {url}"))?;
    let (hostport, path) = match rest.split_once('/') {
        Some((host, path)) => (host, format!("/{path}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((host, port)) => (
            host,
            port.parse::<u16>()
                .map_err(|_| format!("bad port in {url}"))?,
        ),
        None => (hostport, 80),
    };
    if host != "127.0.0.1" && host != "localhost" {
        return Err(format!("refusing non-local host {host}"));
    }
    Ok((host.to_string(), port, path))
}

// A small JSON reader, enough for the configs the stand-in is handed.
#[derive(Clone)]
#[allow(dead_code)]
enum V {
    Null,
    Bool(bool),
    Str(String),
    Num(String),
    Arr(Vec<V>),
    Obj(Vec<(String, V)>),
}

impl V {
    fn get(&self, key: &str) -> Option<&V> {
        match self {
            V::Obj(pairs) => pairs.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            V::Str(text) => Some(text),
            _ => None,
        }
    }
    fn as_array(&self) -> Option<&[V]> {
        match self {
            V::Arr(items) => Some(items),
            _ => None,
        }
    }
}

fn parse_json(text: &str) -> Result<V, String> {
    let mut p = Parser {
        s: text.as_bytes(),
        i: 0,
    };
    let value = p.parse()?;
    p.skip();
    if p.i != p.s.len() {
        return Err("trailing json".into());
    }
    Ok(value)
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn skip(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn parse(&mut self) -> Result<V, String> {
        self.skip();
        if self.i >= self.s.len() {
            return Err("truncated json".into());
        }
        match self.s[self.i] {
            b'n' => self.lit("null", V::Null),
            b't' => self.lit("true", V::Bool(true)),
            b'f' => self.lit("false", V::Bool(false)),
            b'"' => Ok(V::Str(self.string()?)),
            b'[' => self.array(),
            b'{' => self.object(),
            b'-' | b'0'..=b'9' => self.number(),
            other => Err(format!("bad json byte {other}")),
        }
    }
    fn lit(&mut self, word: &str, value: V) -> Result<V, String> {
        if self.s[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(value)
        } else {
            Err(format!("expected {word}"))
        }
    }
    fn number(&mut self) -> Result<V, String> {
        let start = self.i;
        if self.s[self.i] == b'-' {
            self.i += 1;
        }
        while self.i < self.s.len()
            && matches!(
                self.s[self.i],
                b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
            )
        {
            self.i += 1;
        }
        let text = std::str::from_utf8(&self.s[start..self.i]).unwrap_or("");
        Ok(V::Num(text.to_string()))
    }
    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut out = String::new();
        while self.i < self.s.len() {
            let c = self.s[self.i];
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = self.s.get(self.i).copied().ok_or("bad escape")?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.i + 4 > self.s.len() {
                                return Err("bad unicode escape".into());
                            }
                            let hex =
                                std::str::from_utf8(&self.s[self.i..self.i + 4]).unwrap_or("");
                            self.i += 4;
                            let code =
                                u32::from_str_radix(hex, 16).map_err(|_| "bad unicode escape")?;
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        _ => return Err("bad escape".into()),
                    }
                }
                c => out.push(c as char),
            }
        }
        Err("unterminated string".into())
    }
    fn array(&mut self) -> Result<V, String> {
        self.i += 1;
        let mut items = Vec::new();
        loop {
            self.skip();
            if self.i < self.s.len() && self.s[self.i] == b']' {
                self.i += 1;
                return Ok(V::Arr(items));
            }
            items.push(self.parse()?);
            self.skip();
            if self.i < self.s.len() && self.s[self.i] == b',' {
                self.i += 1;
            }
        }
    }
    fn object(&mut self) -> Result<V, String> {
        self.i += 1;
        let mut pairs = Vec::new();
        loop {
            self.skip();
            if self.i < self.s.len() && self.s[self.i] == b'}' {
                self.i += 1;
                return Ok(V::Obj(pairs));
            }
            self.skip();
            if self.i >= self.s.len() || self.s[self.i] != b'"' {
                return Err("expected key".into());
            }
            let key = self.string()?;
            self.skip();
            if self.i >= self.s.len() || self.s[self.i] != b':' {
                return Err("expected colon".into());
            }
            self.i += 1;
            pairs.push((key, self.parse()?));
            self.skip();
            if self.i < self.s.len() && self.s[self.i] == b',' {
                self.i += 1;
            }
        }
    }
}
