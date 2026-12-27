//! Workspace in, patch out. The repo goes up as a tar of the files git knows
//! (tracked plus untracked, minus ignored and `.env*`), is committed as a base
//! inside the sandbox, and `pull` brings back `git diff --binary` against that
//! base. The local working tree is touched only by `pull --apply`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const WORK_DIR: &str = "/work";

/// `.env`, `.env.local`, ... stay home; `.env.example` is a template, not a secret.
fn is_secret_env(path: &[u8]) -> bool {
    let name = path.rsplit(|b| *b == b'/').next().unwrap_or(path);
    name.starts_with(b".env") && name != b".env.example"
}

/// NUL-separated `ls-files` output minus deleted files and (unless asked) `.env*`.
pub fn filter_paths(listed: &[u8], deleted: &[u8], include_env: bool) -> Vec<u8> {
    let gone: Vec<&[u8]> = deleted
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .collect();
    let mut out = Vec::new();
    let mut seen: Vec<&[u8]> = Vec::new();
    for p in listed.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        if gone.contains(&p) || seen.contains(&p) || (!include_env && is_secret_env(p)) {
            continue;
        }
        seen.push(p);
        out.extend_from_slice(p);
        out.push(0);
    }
    out
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The tar of the working tree, built locally.
pub fn pack(dir: &Path, include_env: bool) -> Result<Vec<u8>, String> {
    let listed = git(
        dir,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )
    .map_err(|e| format!("not a git repository? {e}"))?;
    let deleted = git(dir, &["ls-files", "-z", "--deleted"])?;
    let paths = filter_paths(&listed, &deleted, include_env);
    if paths.is_empty() {
        return Err("no files to upload".into());
    }
    let mut child = Command::new("tar")
        .arg("-C")
        .arg(dir)
        .args(["--null", "-T", "-", "-cf", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("tar: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("tar: no stdin")?;
    let writer = std::thread::spawn(move || crate::out::feed(&mut stdin, &paths));
    let out = child.wait_with_output().map_err(|e| format!("tar: {e}"))?;
    writer
        .join()
        .map_err(|_| "tar: writer panicked".to_string())?
        .map_err(|e| format!("tar: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "tar: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

/// Unpacks stdin into /work and commits it as the base the patch is cut against.
pub fn unpack_script() -> String {
    format!(
        "set -e\nmkdir -p {WORK_DIR} && cd {WORK_DIR}\ntar -xf -\n\
         git init -q . 2>/dev/null || true\n\
         git add -A\n\
         git -c user.name=anyr -c user.email=anyr@localhost commit -q --allow-empty -m 'anyr base'\n\
         git rev-parse HEAD > .git/anyr-base\n"
    )
}

/// Prints the patch of everything changed since the base, binary files included.
pub fn pull_script() -> String {
    format!(
        "set -e\ncd {WORK_DIR}\ngit add -A\ngit diff --binary --cached \"$(cat .git/anyr-base)\"\n"
    )
}

/// (files changed, lines added, lines removed) of a patch.
pub fn patch_stat(patch: &[u8]) -> (usize, usize, usize) {
    let text = String::from_utf8_lossy(patch);
    let (mut files, mut add, mut del) = (0, 0, 0);
    for l in text.lines() {
        if l.starts_with("diff --git ") {
            files += 1;
        } else if l.starts_with('+') && !l.starts_with("+++") {
            add += 1;
        } else if l.starts_with('-') && !l.starts_with("---") {
            del += 1;
        }
    }
    (files, add, del)
}

/// `.git/anyr/<id>.patch`: inside the repo's own metadata, so the working tree stays clean.
pub fn default_patch_path(dir: &Path, id: &str) -> Result<PathBuf, String> {
    let git_dir = String::from_utf8_lossy(&git(dir, &["rev-parse", "--absolute-git-dir"])?)
        .trim()
        .to_string();
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    Ok(PathBuf::from(git_dir)
        .join("anyr")
        .join(format!("{safe}.patch")))
}

pub fn write_patch(path: &Path, patch: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, patch).map_err(|e| format!("{}: {e}", path.display()))
}

/// The only call that edits the local tree. `--check` first so a conflict changes nothing.
pub fn apply_patch(dir: &Path, patch_file: &Path) -> Result<(), String> {
    let p = patch_file.to_string_lossy().into_owned();
    git(dir, &["apply", "--check", &p])?;
    git(dir, &["apply", &p]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn env_files_are_dropped_but_templates_stay() {
        let listed = b"a.rs\0.env\0sub/.env.local\0.env.example\0b.rs\0";
        let out = filter_paths(listed, b"", false);
        assert_eq!(out, b"a.rs\0.env.example\0b.rs\0");
        let all = filter_paths(listed, b"", true);
        assert!(all.windows(4).any(|w| w == b".env"));
    }

    #[test]
    fn deleted_and_duplicate_paths_are_dropped() {
        let out = filter_paths(b"a\0b\0a\0", b"b\0", false);
        assert_eq!(out, b"a\0");
    }

    #[test]
    fn patch_stat_counts_files_and_lines() {
        let p = b"diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1,2 @@\n-old\n+new\n+more\n";
        assert_eq!(patch_stat(p), (1, 2, 1));
        assert_eq!(patch_stat(b""), (0, 0, 0));
    }

    #[test]
    fn pack_pull_apply_round_trip_leaves_the_tree_alone_until_apply() {
        let base = crate::test_dir::TestDir::new("sandbox-sync");
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let sh = |dir: &Path, args: &[&str]| {
            let s = Command::new(args[0])
                .args(&args[1..])
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(
                s.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&s.stderr)
            );
        };
        sh(&repo, &["git", "init", "-q"]);
        // Windows git defaults to core.autocrlf=true and would write CRLF on apply.
        sh(&repo, &["git", "config", "core.autocrlf", "false"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
        let tar = pack(&repo, false).unwrap();

        // Play the sandbox: unpack, commit the base, edit, cut the patch.
        let sbx = base.join("work");
        std::fs::create_dir_all(&sbx).unwrap();
        let mut t = Command::new("tar")
            .args(["-xf", "-"])
            .current_dir(&sbx)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        t.stdin.take().unwrap().write_all(&tar).unwrap();
        assert!(t.wait().unwrap().success());
        assert!(!sbx.join(".env").exists(), ".env must not be uploaded");
        sh(&sbx, &["git", "init", "-q"]);
        sh(&sbx, &["git", "add", "-A"]);
        sh(
            &sbx,
            &[
                "git",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        );
        std::fs::write(sbx.join("a.txt"), "two\n").unwrap();
        sh(&sbx, &["git", "add", "-A"]);
        let patch = Command::new("git")
            .args(["diff", "--binary", "--cached", "HEAD"])
            .current_dir(&sbx)
            .output()
            .unwrap()
            .stdout;

        let path = default_patch_path(&repo, "sb-1/../x").unwrap();
        assert!(path.ends_with("anyr/sb-1x.patch"), "{path:?}");
        write_patch(&path, &patch).unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "one\n"
        );
        apply_patch(&repo, &path).unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "two\n"
        );
        // A second apply conflicts, and says so without half-applying.
        assert!(apply_patch(&repo, &path).is_err());
    }
}
