//! The built-in coding tools of `anyr chat`: `bash`, `read_file`, `write_file`,
//! `edit_file` and `list_dir`, in plain `std`. Each returns the text sent back
//! to the model; an `Err` is a tool error the model can read and recover from.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

const BASH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT_BYTES: usize = 40 * 1024;
const MAX_OUTPUT_LINES: usize = 500;
/// Most bytes kept from one stream of a command; the rest is read and dropped
/// so a chatty command can neither fill memory nor stall on a full pipe.
const MAX_CAPTURE_BYTES: usize = 1024 * 1024;
const NOISY_DIRS: [&str; 4] = [".git", "target", "node_modules", "dist"];

/// The `tools` array of a chat request.
pub(super) fn definitions() -> Value {
    serde_json::from_str(DEFINITIONS).expect("DEFINITIONS is valid JSON")
}

const DEFINITIONS: &str = r#"[
{"type":"function","function":{"name":"bash","description":"Run a shell command with sh -c in the working directory. 30 second timeout.","parameters":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}}},
{"type":"function","function":{"name":"read_file","description":"Read a UTF-8 file. Lines come back numbered.","parameters":{"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer"},"line_count":{"type":"integer"}},"required":["path"]}}},
{"type":"function","function":{"name":"write_file","description":"Create or replace a file, creating missing parent directories.","parameters":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}}},
{"type":"function","function":{"name":"edit_file","description":"Replace one exact occurrence of target with replacement. Fails if target is missing or ambiguous.","parameters":{"type":"object","properties":{"path":{"type":"string"},"target":{"type":"string"},"replacement":{"type":"string"}},"required":["path","target","replacement"]}}},
{"type":"function","function":{"name":"list_dir","description":"List a directory tree (default depth 2), skipping .git, target, node_modules and dist.","parameters":{"type":"object","properties":{"path":{"type":"string"},"depth":{"type":"integer"}},"required":[]}}}
]"#;

/// Mutating tools need the user's approval; the read-only ones do not.
pub(super) fn is_mutating(name: &str) -> bool {
    matches!(name, "bash" | "write_file" | "edit_file")
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing string argument \"{key}\"."))
}

/// One line naming the call, for the `⚡ name: …` notice.
pub(super) fn summary(name: &str, args: &Value) -> String {
    let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("?");
    match name {
        "bash" => s("command").lines().next().unwrap_or("").to_string(),
        "read_file" => match args.get("start_line").and_then(Value::as_u64) {
            Some(start) => {
                let n = args
                    .get("line_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(200);
                format!(
                    "{} (lines {start}–{})",
                    s("path"),
                    start + n.saturating_sub(1)
                )
            }
            None => s("path").to_string(),
        },
        "write_file" | "edit_file" => s("path").to_string(),
        "list_dir" => args
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or(".")
            .to_string(),
        _ => args.to_string(),
    }
}

/// The unified-diff preview shown before an `edit_file` runs. `None` when the
/// file or target cannot be read; the run itself will report why.
pub(super) fn diff_preview(args: &Value) -> Option<String> {
    let path = args.get("path")?.as_str()?;
    let target = args.get("target")?.as_str()?;
    let replacement = args.get("replacement")?.as_str()?;
    let text = std::fs::read_to_string(path).ok()?;
    let at = text.find(target)?;
    let first = text[..at].matches('\n').count() + 1;
    let (old, new) = (target.lines().count().max(1), replacement.lines().count());
    let mut out = format!("@@ -{first},{old} +{first},{new} @@\n");
    for l in target.lines() {
        out.push_str(&format!("-{l}\n"));
    }
    for l in replacement.lines() {
        out.push_str(&format!("+{l}\n"));
    }
    Some(out)
}

pub(super) fn run(name: &str, args: &Value) -> Result<String, String> {
    match name {
        "bash" => bash(arg_str(args, "command")?, BASH_TIMEOUT),
        "read_file" => read_file(
            arg_str(args, "path")?,
            args.get("start_line").and_then(Value::as_u64),
            args.get("line_count").and_then(Value::as_u64),
        ),
        "write_file" => write_file(arg_str(args, "path")?, arg_str(args, "content")?),
        "edit_file" => edit_file(
            arg_str(args, "path")?,
            arg_str(args, "target")?,
            arg_str(args, "replacement")?,
        ),
        "list_dir" => list_dir(
            args.get("path").and_then(Value::as_str).unwrap_or("."),
            args.get("depth").and_then(Value::as_u64).unwrap_or(2),
        ),
        other => Err(format!("Unknown tool \"{other}\".")),
    }
}

/// Cap `text` at 500 lines / 40 KB, saying so when it cuts.
fn cap(text: String) -> String {
    let mut out: Vec<&str> = text.lines().take(MAX_OUTPUT_LINES).collect();
    let cut_lines = text.lines().count() > out.len();
    let mut joined = out.join("\n");
    let mut cut = cut_lines;
    if joined.len() > MAX_OUTPUT_BYTES {
        let mut end = MAX_OUTPUT_BYTES;
        while !joined.is_char_boundary(end) {
            end -= 1;
        }
        joined.truncate(end);
        cut = true;
    }
    out.clear();
    if cut {
        joined.push_str("\n[output truncated]");
    }
    joined
}

fn bash(command: &str, timeout: Duration) -> Result<String, String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "sh".into());
    let mut cmd = Command::new(&shell);
    cmd.args(["-c", command])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Its own process group, so a timeout can stop the whole tree: a forked
    // child that kept the pipes open would otherwise outlive the kill.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {shell}: {e}"))?;
    let drain = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut chunk = [0u8; 8192];
            while let Ok(n @ 1..) = pipe.read(&mut chunk) {
                let room = MAX_CAPTURE_BYTES.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..n.min(room)]);
            }
            String::from_utf8_lossy(&kept).into_owned()
        })
    };
    let out = drain(Box::new(child.stdout.take().expect("piped stdout")));
    let err = drain(Box::new(child.stderr.take().expect("piped stderr")));
    let start = Instant::now();
    let status = loop {
        match child
            .try_wait()
            .map_err(|e| format!("Could not wait for the command: {e}"))?
        {
            Some(status) => break Some(status),
            None if start.elapsed() >= timeout => {
                kill_tree(&mut child);
                let _ = child.wait();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    let mut text = out;
    if !err.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&err);
    }
    let text = cap(text);
    match status {
        Some(s) => Ok(format!(
            "exit: {}\n{text}",
            s.code().map_or("signal".to_string(), |c| c.to_string())
        )),
        None => Err(format!(
            "Command timed out after {}s and was killed.\n{text}",
            timeout.as_secs()
        )),
    }
}

/// Kill `child` and, on unix, everything it started.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    let _ = child.kill();
}

fn read_file(path: &str, start: Option<u64>, count: Option<u64>) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read {path}: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8 text."))?;
    let start = start.unwrap_or(1).max(1) as usize;
    let count = count
        .map_or(MAX_OUTPUT_LINES, |c| c as usize)
        .min(MAX_OUTPUT_LINES);
    let total = text.lines().count();
    if start > total.max(1) {
        return Err(format!(
            "{path} has {total} lines; start_line {start} is past the end."
        ));
    }
    let body: Vec<String> = text
        .lines()
        .enumerate()
        .skip(start - 1)
        .take(count)
        .map(|(i, l)| format!("{} | {l}", i + 1))
        .collect();
    Ok(cap(body.join("\n")))
}

fn write_file(path: &str, content: &str) -> Result<String, String> {
    if let Some(parent) = Path::new(path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    std::fs::write(path, content).map_err(|e| format!("Could not write {path}: {e}"))?;
    Ok(format!("Wrote {} bytes to {path}", content.len()))
}

fn edit_file(path: &str, target: &str, replacement: &str) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Could not read {path}: {e}"))?;
    if target.is_empty() {
        return Err("target must not be empty.".into());
    }
    match text.matches(target).count() {
        0 => Err(format!("target was not found in {path}.")),
        1 => {
            std::fs::write(path, text.replacen(target, replacement, 1))
                .map_err(|e| format!("Could not write {path}: {e}"))?;
            Ok(format!("Edited {path}"))
        }
        n => Err(format!(
            "target appears {n} times in {path}; add context so it is unique."
        )),
    }
}

fn list_dir(path: &str, depth: u64) -> Result<String, String> {
    fn walk(dir: &Path, level: u64, depth: u64, out: &mut Vec<String>) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("Could not list {}: {e}", dir.display()))?
            .filter_map(Result::ok)
            .collect();
        crate::sort::sort_by_key(&mut entries, |e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if NOISY_DIRS.contains(&name.as_str()) {
                continue;
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let pad = "  ".repeat(level as usize);
            out.push(format!("{pad}{name}{}", if is_dir { "/" } else { "" }));
            if is_dir && level + 1 < depth {
                walk(&e.path(), level + 1, depth, out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(Path::new(path), 0, depth.max(1), &mut out)?;
    Ok(cap(out.join("\n")))
}

/// Show at most `max` lines of `text`: the head and tail around a fold note.
/// Returns the shown text and how many lines were folded away.
pub(super) fn fold(text: &str, max: usize) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max {
        return (text.to_string(), 0);
    }
    let tail = max / 3;
    let head = max - tail - 1;
    let folded = lines.len() - head - tail;
    let mut shown: Vec<String> = lines[..head].iter().map(|l| l.to_string()).collect();
    shown.push(format!("... [{folded} lines folded] ..."));
    shown.extend(lines[lines.len() - tail..].iter().map(|l| l.to_string()));
    (shown.join("\n"), folded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> crate::test_dir::TestDir {
        let d = crate::test_dir::TestDir::new(&format!("anyr-tools-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn bash_reports_exit_code_and_both_streams() {
        let out = bash("echo out; echo err >&2; exit 3", BASH_TIMEOUT).unwrap();
        assert!(out.starts_with("exit: 3\n"), "{out}");
        assert!(out.contains("out") && out.contains("err"), "{out}");
    }

    #[test]
    fn output_is_capped_by_lines_and_says_so() {
        let out = bash("seq 1 2000", BASH_TIMEOUT).unwrap();
        assert!(out.ends_with("[output truncated]"), "{out}");
        assert!(out.lines().count() < 510);
    }

    #[test]
    #[cfg(unix)]
    fn a_timeout_stops_the_whole_command_tree_and_returns_promptly() {
        // WHY: the shell forks `sleep`, which keeps the output pipes open; killing
        // only the shell would leave the reader waiting out the sleep.
        let started = Instant::now();
        let err = bash("sleep 30; echo late", Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "took {:?}",
            started.elapsed()
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_command_cannot_flood_memory_with_output() {
        let out = bash("head -c 5000000 /dev/zero | tr '\\0' a", BASH_TIMEOUT).unwrap();
        assert!(out.ends_with("[output truncated]"), "{}", out.len());
        assert!(out.len() <= MAX_OUTPUT_BYTES + 64);
    }

    #[test]
    fn read_file_numbers_lines_from_the_start_line() {
        let d = scratch("read");
        let f = d.join("a.txt");
        std::fs::write(&f, "one\ntwo\nthree\n").unwrap();
        let out = read_file(f.to_str().unwrap(), Some(2), Some(1)).unwrap();
        assert_eq!(out, "2 | two");
        let past = read_file(f.to_str().unwrap(), Some(9), None).unwrap_err();
        assert!(
            past.contains("3 lines") && past.contains("past the end"),
            "{past}"
        );
        assert!(read_file("/no/such/file", None, None)
            .unwrap_err()
            .contains("Could not read"));
    }

    #[test]
    fn write_file_creates_parents_and_edit_demands_a_unique_target() {
        let d = scratch("edit");
        let f = d.join("deep/er/a.txt");
        write_file(f.to_str().unwrap(), "a b a").unwrap();
        let p = f.to_str().unwrap();
        assert!(edit_file(p, "a", "z").unwrap_err().contains("2 times"));
        assert!(edit_file(p, "q", "z").unwrap_err().contains("not found"));
        edit_file(p, "b", "c").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "a c a");
    }

    #[test]
    fn list_dir_skips_noisy_directories_and_honours_depth() {
        let d = scratch("list");
        for sub in [".git", "target", "src/inner"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        std::fs::write(d.join("src/inner/deep.rs"), "").unwrap();
        let shallow = list_dir(d.to_str().unwrap(), 1).unwrap();
        assert_eq!(shallow, "src/");
        let two = list_dir(d.to_str().unwrap(), 2).unwrap();
        assert_eq!(two, "src/\n  inner/");
    }

    #[test]
    fn fold_keeps_head_and_tail_and_counts_the_rest() {
        let text: String = (1..=142).map(|n| format!("l{n}\n")).collect();
        let (shown, folded) = fold(&text, 15);
        assert_eq!(folded, 142 - 9 - 5);
        assert!(
            shown.contains("[128 lines folded]")
                && shown.starts_with("l1\n")
                && shown.ends_with("l142")
        );
        assert_eq!(fold("a\nb", 15), ("a\nb".to_string(), 0));
    }

    #[test]
    fn the_five_definitions_parse_and_every_name_runs() {
        let defs = definitions();
        let names: Vec<&str> = defs
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["function"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["bash", "read_file", "write_file", "edit_file", "list_dir"]
        );
        // A name the model can call must never reach "Unknown tool".
        for n in names {
            let err = run(n, &json!({})).err().unwrap_or_default();
            assert!(!err.starts_with("Unknown tool"), "{n}: {err}");
        }
    }

    #[test]
    fn only_shell_and_file_writes_are_mutating() {
        assert!(is_mutating("bash") && is_mutating("write_file") && is_mutating("edit_file"));
        assert!(!is_mutating("read_file") && !is_mutating("list_dir"));
    }
}
