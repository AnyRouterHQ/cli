//! Build and place the stand-in agent. It is a separate program compiled with
//! `rustc` when a test needs it, not a bin of the anyr crate, so it is not in
//! the release or the release size. `compare/run.py` copies test executables
//! and rewrites only the baked anyr path, so the stand-in lives under
//! `target/` and tests copy it to the temp PATH themselves.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// `dir/<name>` on Unix, `dir/<name>.exe` on Windows, plus `<that>.spec`.
pub fn install_agent(dir: &Path, name: &str, spec: &str) -> PathBuf {
    let src = pretend_bin();
    std::fs::create_dir_all(dir).unwrap();
    let file_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let dest = dir.join(file_name);
    std::fs::copy(&src, &dest)
        .unwrap_or_else(|e| panic!("copy stand-in to {}: {e}", dest.display()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let spec_path = spec_path(&dest);
    if spec.is_empty() {
        let _ = std::fs::remove_file(&spec_path);
    } else {
        std::fs::write(&spec_path, spec)
            .unwrap_or_else(|e| panic!("write {}: {e}", spec_path.display()));
    }
    dest
}

fn spec_path(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(".spec");
    PathBuf::from(name)
}

/// PATH entry that finds a stand-in placed in `bin`, and still finds `sh` on Unix.
pub fn path_with(bin: &Path) -> String {
    if cfg!(windows) {
        bin.display().to_string()
    } else {
        format!("{}:/usr/bin:/bin", bin.display())
    }
}

/// `env_clear` drops the variables Windows needs to load any program.
pub fn keep_spawn_env(cmd: &mut Command) {
    #[cfg(windows)]
    {
        for key in [
            "SYSTEMROOT",
            "SYSTEMDRIVE",
            "WINDIR",
            "COMSPEC",
            "PATHEXT",
            "TMP",
            "TEMP",
        ] {
            if let Ok(value) = std::env::var(key) {
                cmd.env(key, value);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn pretend_bin() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let source = manifest.join("tests/common/pretend_agent.rs");
    let out_dir = manifest.join("target");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join(if cfg!(windows) {
        "anyr-pretend.exe"
    } else {
        "anyr-pretend"
    });
    if up_to_date(&source, &out) {
        return out;
    }
    let lock = out_dir.join("anyr-pretend.lock");
    let started = Instant::now();
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
        {
            Ok(_file) => {
                if !up_to_date(&source, &out) {
                    compile(&source, &out);
                }
                let _ = std::fs::remove_file(&lock);
                return out;
            }
            Err(_) => {
                if started.elapsed() > Duration::from_secs(120) {
                    let _ = std::fs::remove_file(&lock);
                }
                if up_to_date(&source, &out) {
                    return out;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn up_to_date(source: &Path, out: &Path) -> bool {
    let Ok(out_meta) = out.metadata() else {
        return false;
    };
    let Ok(src_meta) = source.metadata() else {
        return false;
    };
    out_meta.modified().ok() >= src_meta.modified().ok() && out_meta.len() > 0
}

/// Compiled beside `out` and renamed: another test process may be looking, and
/// must never copy a half-written program.
fn compile(source: &Path, out: &Path) {
    let part = out.with_file_name(format!("anyr-pretend-{}.part", std::process::id()));
    let status = Command::new("rustc")
        .args([
            "--edition=2021",
            "-C",
            "opt-level=2",
            "-C",
            "debuginfo=0",
            "-C",
            "strip=symbols",
            "-o",
        ])
        .arg(&part)
        .arg(source)
        .output()
        .unwrap_or_else(|e| panic!("run rustc for the stand-in agent: {e}"));
    if !status.status.success() {
        panic!(
            "rustc failed to build the stand-in agent:\n{}",
            String::from_utf8_lossy(&status.stderr)
        );
    }
    std::fs::rename(&part, out).unwrap();
}
