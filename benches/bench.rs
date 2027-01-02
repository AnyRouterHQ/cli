//! Size and startup bench for the `anyr` binary. Plain std plus serde_json.
//!
//!   cargo bench --bench bench -- measure --bin target/release/anyr \
//!       --asset anyr-linux-x86_64 --kind native --out /tmp/anyr-bench.json
//!   cargo bench --bench bench -- report <dir|json>... --out report.md [--check-budget]
//!
//! `measure` records a binary's size and the wall time of four local commands.
//! `report` folds those records into markdown and can fail on the budget.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use serde_json::{json, Value};

/// Ratchet for the stripped linux x86_64 release binary. Lower it after each
/// size cut; raise it only on purpose. Raised from 3,579,931 for the aws-lc-rs
/// TLS provider (hybrid post-quantum key exchange). Raised from 4,530,000 for
/// the design A launcher strings (branch measured 4,541,656). Lowered to
/// 4,240,000 once ureq's unused ring provider went (measured 4,138,472), and to
/// 4,060,000 with packed relocations (measured 4,003,032). Raised to 4,080,000
/// for the `anyr prompt` picker and use count (main measured 4,040,408, branch
/// 4,063,000).
const LINUX_X86_64_BUDGET_BYTES: u64 = 4_080_000;
const BUDGET_ASSET: &str = "anyr-linux-x86_64";
/// Median wall time each local command must stay under on the budget asset.
const STARTUP_BUDGET_MS: f64 = 5.0;
/// Local commands timed on every native binary. The last two run against a
/// throwaway ANYROUTER_HOME with a fake key and make no network call.
const STARTUP_CMDS: [(&str, &[&str]); 4] = [
    ("startup_version", &["--version"]),
    ("startup_help", &["--help"]),
    ("startup_account", &["account", "--json"]),
    ("startup_dry_run", &["claude", "--dry-run", "--json"]),
];
const FAKE_CONFIG: &str = "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-benchbenchbenchbenchbench0000\n";

fn human_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut x = n as f64;
    for unit in ["KiB", "MiB", "GiB"] {
        x /= 1024.0;
        if x < 1024.0 {
            return format!("{x:.1} {unit}");
        }
    }
    format!("{:.1} TiB", x / 1024.0)
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

fn time_cmd(
    bin: &Path,
    argv: &[&str],
    n: usize,
    env: &BTreeMap<String, String>,
) -> Result<Value, String> {
    let mut samples = Vec::with_capacity(n);
    for i in 0..n {
        let t0 = Instant::now();
        let status = Command::new(bin)
            .args(argv)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("could not run {}: {e}", bin.display()))?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !status.success() && i == 0 {
            return Err(format!(
                "command failed ({status}): {} {}",
                bin.display(),
                argv.join(" ")
            ));
        }
        samples.push(ms);
    }
    samples.sort_by(f64::total_cmp);
    let last = samples.len() - 1;
    let p95 = (0.95 * last as f64).round_ties_even() as usize;
    let median = if samples.len() % 2 == 1 {
        samples[last / 2]
    } else {
        (samples[last / 2] + samples[last / 2 + 1]) / 2.0
    };
    Ok(json!({
        "n": n,
        "min_ms": round2(samples[0]),
        "median_ms": round2(median),
        "p95_ms": round2(samples[p95.min(last)]),
        "mean_ms": round2(samples.iter().sum::<f64>() / samples.len() as f64),
    }))
}

/// `--name value` pairs and bare words from `args`.
struct Args {
    flags: BTreeMap<String, String>,
    words: Vec<String>,
    switches: Vec<String>,
}

fn parse(args: &[String]) -> Args {
    let mut a = Args {
        flags: BTreeMap::new(),
        words: Vec::new(),
        switches: Vec::new(),
    };
    let mut it = args.iter().peekable();
    while let Some(arg) = it.next() {
        match arg.strip_prefix("--") {
            // cargo bench appends --bench; a switch takes no value.
            Some("bench" | "check-budget") => a.switches.push(arg[2..].to_string()),
            Some(name) => match it.next() {
                Some(v) => {
                    a.flags.insert(name.to_string(), v.clone());
                }
                None => a.switches.push(name.to_string()),
            },
            None => a.words.push(arg.clone()),
        }
    }
    a
}

fn measure(a: &Args) -> Result<(), String> {
    let need = |k: &str| {
        a.flags
            .get(k)
            .cloned()
            .ok_or_else(|| format!("measure needs --{k}"))
    };
    let bin = fs::canonicalize(need("bin")?).map_err(|e| format!("binary not found: {e}"))?;
    let kind = a.flags.get("kind").map_or("native", String::as_str);
    if !matches!(kind, "native" | "wasm") {
        return Err(format!("--kind must be native or wasm, not {kind}"));
    }
    let iters: usize = a.flags.get("iters").map_or(Ok(21), |s| {
        s.parse()
            .map_err(|_| "--iters must be a number".to_string())
    })?;
    let size = fs::metadata(&bin).map_err(|e| e.to_string())?.len();
    let flag = |k: &str| a.flags.get(k).cloned().unwrap_or_default();
    let version = if kind == "native" {
        let out = Command::new(&bin)
            .arg("--version")
            .output()
            .map_err(|e| format!("--version failed: {e}"))?;
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    } else {
        a.flags
            .get("version")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| "wasm".into())
    };
    let mut record = json!({
        "asset": need("asset")?,
        "kind": kind,
        "path": bin.display().to_string(),
        "bytes": size,
        "size": human_bytes(size),
        "version": version,
        "target": flag("target"),
        "os": flag("os"),
    });
    if kind == "native" {
        let home = std::env::temp_dir().join(format!("anyr-bench-{}", std::process::id()));
        fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        fs::write(home.join("config.yaml"), FAKE_CONFIG).map_err(|e| e.to_string())?;
        let mut env: BTreeMap<String, String> = std::env::vars()
            .filter(|(k, _)| !k.starts_with("ANYR") && k != "CI")
            .collect();
        for k in ["ANYROUTER_HOME", "HOME", "USERPROFILE"] {
            env.insert(k.into(), home.display().to_string());
        }
        env.insert("ANYR_NO_UPDATE".into(), "1".into());
        env.insert("ANYR_NO_CATALOG".into(), "1".into());
        let timed: Result<Vec<_>, String> = STARTUP_CMDS
            .iter()
            .map(|(key, argv)| time_cmd(&bin, argv, iters, &env).map(|t| (*key, t)))
            .collect();
        let _ = fs::remove_dir_all(&home);
        for (key, t) in timed? {
            record[key] = t;
        }
    }
    let out = PathBuf::from(need("out")?);
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?;
    fs::write(&out, format!("{text}\n"))
        .map_err(|e| format!("could not write {}: {e}", out.display()))?;
    println!("{text}");
    Ok(())
}

fn json_files(path: &Path, out: &mut Vec<PathBuf>) {
    if path.is_dir() {
        let mut kids: Vec<_> = fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        kids.sort();
        for k in kids {
            json_files(&k, out);
        }
    } else if path.extension().is_some_and(|e| e == "json") || path.is_file() && out.is_empty() {
        out.push(path.to_path_buf());
    }
}

fn load_records(inputs: &[String]) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    for input in inputs {
        let path = Path::new(input);
        let mut files = Vec::new();
        if path.is_dir() {
            json_files(path, &mut files);
        } else if path.is_file() {
            files.push(path.to_path_buf());
        }
        for f in files {
            let text = fs::read_to_string(&f)
                .map_err(|e| format!("could not read {}: {e}", f.display()))?;
            let v: Value = serde_json::from_str(&text)
                .map_err(|e| format!("{} is not JSON: {e}", f.display()))?;
            rows.push(v);
        }
    }
    let key = |r: &Value| {
        r["asset"]
            .as_str()
            .or(r["path"].as_str())
            .unwrap_or("")
            .to_string()
    };
    rows.sort_by_key(key);
    Ok(rows)
}

/// Human-readable violations; empty means the budget holds.
fn check_budget(rows: &[Value]) -> Vec<String> {
    let mut bad = Vec::new();
    for row in rows {
        let asset = row["asset"].as_str().unwrap_or("");
        if !(asset == BUDGET_ASSET || asset.ends_with("linux-x86_64")) || row["kind"] != "native" {
            continue;
        }
        let bytes = row["bytes"].as_u64().unwrap_or(0);
        if bytes > LINUX_X86_64_BUDGET_BYTES {
            bad.push(format!(
                "{asset} is {} ({bytes} bytes), over budget {} ({LINUX_X86_64_BUDGET_BYTES} bytes)",
                human_bytes(bytes),
                human_bytes(LINUX_X86_64_BUDGET_BYTES)
            ));
        }
        for (key, argv) in STARTUP_CMDS {
            match row[key]["median_ms"].as_f64() {
                None => bad.push(format!("{asset} has no `anyr {}` timing", argv.join(" "))),
                Some(m) if m > STARTUP_BUDGET_MS => bad.push(format!(
                    "{asset} `anyr {}` median {m} ms, over {STARTUP_BUDGET_MS} ms",
                    argv.join(" ")
                )),
                Some(_) => {}
            }
        }
    }
    bad
}

fn to_markdown(rows: &[Value], title: &str) -> String {
    let mut l = vec![
        format!("## {title}"),
        String::new(),
        "Startup is wall time for a cold local command (median of 21 runs; `account --json` and `claude --dry-run --json` use a throwaway home and a fake key). Size is the stripped release binary, or the `.wasm` for the browser demo.".into(),
        String::new(),
        format!(
            "**Size budget:** `{BUDGET_ASSET}` must stay ≤ {} ({LINUX_X86_64_BUDGET_BYTES} bytes) stripped, and each command ≤ {STARTUP_BUDGET_MS} ms median.",
            human_bytes(LINUX_X86_64_BUDGET_BYTES)
        ),
        String::new(),
        "| Asset | Kind | Size | `--version` | `--help` | `account --json` | `claude --dry-run` |".into(),
        "| --- | --- | ---: | ---: | ---: | ---: | ---: |".into(),
    ];
    let text = |v: &Value| v.as_str().unwrap_or("?").to_string();
    for row in rows {
        let cells: Vec<String> = STARTUP_CMDS
            .iter()
            .map(|(k, _)| {
                row[*k]["median_ms"]
                    .as_f64()
                    .map_or("—".into(), |m| format!("{m} ms"))
            })
            .collect();
        l.push(format!(
            "| `{}` | {} | {} | {} |",
            text(&row["asset"]),
            text(&row["kind"]),
            text(&row["size"]),
            cells.join(" | ")
        ));
    }
    let bad = check_budget(rows);
    l.push(String::new());
    if bad.is_empty() {
        l.push("**Budget check:** ok".into());
    } else {
        l.push("**Budget check:** FAILED".into());
        l.extend(bad.iter().map(|v| format!("- {v}")));
    }
    l.extend([
        String::new(),
        "<details><summary>raw timings</summary>".into(),
        String::new(),
        "```json".into(),
        serde_json::to_string_pretty(rows).unwrap_or_default(),
        "```".into(),
        String::new(),
        "</details>".into(),
        String::new(),
    ]);
    l.join("\n")
}

fn report(a: &Args) -> Result<(), String> {
    let rows = load_records(&a.words[1..])?;
    if rows.is_empty() {
        return Err("no bench JSON found".into());
    }
    let out = PathBuf::from(a.flags.get("out").ok_or("report needs --out")?);
    let title = a
        .flags
        .get("title")
        .map_or("anyr size and startup", String::as_str);
    let md = to_markdown(&rows, title);
    fs::write(&out, &md).map_err(|e| format!("could not write {}: {e}", out.display()))?;
    let json_out = a
        .flags
        .get("json-out")
        .filter(|p| !p.is_empty())
        .map_or_else(|| out.with_extension("json"), PathBuf::from);
    let text = serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?;
    fs::write(&json_out, format!("{text}\n"))
        .map_err(|e| format!("could not write {}: {e}", json_out.display()))?;
    print!("{md}");
    if a.switches.iter().any(|s| s == "check-budget") {
        let bad = check_budget(&rows);
        if !bad.is_empty() {
            return Err(bad.join("\n"));
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = parse(&args);
    let result = match a.words.first().map(String::as_str) {
        Some("measure") => measure(&a),
        Some("report") => report(&a),
        // `cargo test --all-targets` runs this with no words; nothing to do.
        _ => {
            eprintln!("usage: cargo bench --bench bench -- measure|report ...");
            Ok(())
        }
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
