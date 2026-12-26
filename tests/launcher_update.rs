//! The launcher offers a build the background updater staged, and `U`
//! restarts into it. The real `anyr` runs in a pseudo-terminal against a
//! loopback release server, so nothing here reaches GitHub or production.
//!
//! Each test copies the built `anyr` into a temp "install" dir (a binary
//! under cargo `target/` refuses to self-update). The release listing is the
//! shape of `tests/fixtures/releases.json` with its URLs pointed at the
//! server, and the "new binary" is a shell script that writes a marker file.
#![cfg(all(unix, feature = "native"))]

mod common;
#[path = "common/pty.rs"]
mod pty;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyr_cli::channel::{asset_name, current_arch, current_os};
use common::unique_temp_dir;
use pty::{Pty, DEADLINE};
use sha2::{Digest, Sha256};

/// The newest stable release in `tests/fixtures/releases.json`.
const NEW_VERSION: &str = "0.1.99";
const GITHUB: &str = "https://github.com/AnyRouterHQ/cli";
const FIXTURE: &str = include_str!("fixtures/releases.json");

/// The "new build": answers `--version` as the updater's health check wants,
/// and otherwise records where it ran, on what screen and with which args.
const NEW_BUILD: &str = "#!/bin/sh
case \"$1\" in
  --version) echo \"0.1.99\"; exit 0 ;;
esac
{ echo \"$0\"; echo \"$ANYR_TUI_SCREEN\"; for a in \"$@\"; do echo \"arg:$a\"; done; } > \"$ANYR_TEST_MARKER\"
";

struct Release {
    base: String,
    hits: Arc<AtomicUsize>,
}

/// Serves the fixture's listing, the new build and its checksums.
/// `checksum` overrides the hash the server states for the build.
fn serve(checksum: Option<String>) -> Release {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let (b, h) = (base.clone(), Arc::clone(&hits));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let (base, checksum) = (b.clone(), checksum.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/");
                let (status, body) = route(path, &base, checksum.as_deref());
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            });
        }
    });
    Release { base, hits }
}

fn sha_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn route(path: &str, base: &str, checksum: Option<&str>) -> (u16, Vec<u8>) {
    let asset = common::own_assets(&asset_name(current_os(), current_arch()));
    let dir = format!("/releases/download/v{NEW_VERSION}/");
    if path == "/releases.json" {
        return (
            200,
            common::own_assets(&FIXTURE.replace(GITHUB, base)).into_bytes(),
        );
    }
    match path.strip_prefix(&dir) {
        Some(f) if f == common::checksums_file() => {
            let sum = checksum.map_or_else(|| sha_hex(NEW_BUILD.as_bytes()), str::to_string);
            (200, format!("{sum}  {asset}\n").into_bytes())
        }
        Some(file) if file == asset => (200, NEW_BUILD.as_bytes().to_vec()),
        _ => (404, b"not found".to_vec()),
    }
}

/// An install dir holding a copy of `anyr`, a home with a config and no key
/// (so the launcher asks nothing of any gateway), and a marker path.
struct Install {
    root: common::TempDir,
    exe: PathBuf,
    marker: PathBuf,
}

impl Install {
    fn new() -> Install {
        let root = unique_temp_dir("anyr-live-update");
        let bin = root.join("install");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("anyr");
        // A binary copied in while another test thread forks can briefly be
        // "text file busy"; that is the harness, not the updater.
        for _ in 0..20 {
            match std::fs::copy(env!("CARGO_BIN_EXE_anyr"), &exe) {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                done => {
                    done.unwrap();
                    break;
                }
            }
        }
        let home = root.join("home/.anyrouter");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("config.yaml"),
            "active_profile: default\nprofiles:\n  default:\n    base_url: http://127.0.0.1:9\n",
        )
        .unwrap();
        Install {
            marker: root.join("marker.txt"),
            root,
            exe,
        }
    }

    fn sibling(&self, kind: &str) -> PathBuf {
        let name = format!(".anyr.{}", common::own_sibling(kind));
        self.root.join("install").join(name)
    }

    fn pending(&self) -> PathBuf {
        self.sibling("pending")
    }

    fn state(&self) -> String {
        let home = self.root.join("home/.anyrouter");
        std::fs::read_to_string(home.join(common::update_state_file())).unwrap_or_default()
    }

    /// The launcher in a 100x30 terminal, updates on, pointed at `release`.
    fn launcher(&self, release: &Release, extra: &[(&str, &str)]) -> Pty {
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.join("home"))
            .env("ANYROUTER_HOME", self.root.join("home/.anyrouter"))
            .env("ANYR_UPDATE_BASE_URL", &release.base)
            .env("ANYR_TEST_MARKER", &self.marker)
            .env("ANYR_TELEMETRY", "0")
            .env("LANG", "C.UTF-8")
            .env("TERM", "xterm-256color");
        for (k, v) in extra {
            cmd.env(k, v);
        }
        Pty::spawn(cmd, 100, 30)
    }

    fn wait_for_marker(&self) -> String {
        let start = Instant::now();
        while !self.marker.exists() {
            assert!(
                start.elapsed() < DEADLINE,
                "the new build never ran; state: {}",
                self.state()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // The script writes it in one redirect; give the shell a moment to close it.
        std::thread::sleep(Duration::from_millis(100));
        std::fs::read_to_string(&self.marker).unwrap()
    }
}

const READY: &str = "anyr 0.1.99 is ready";

#[test]
fn a_build_staged_while_the_launcher_is_open_is_offered_and_u_restarts_into_it() {
    let install = Install::new();
    let old = std::fs::read(&install.exe).unwrap();
    let release = serve(None);
    let mut pty = install.launcher(&release, &[]);
    // The first frame never waits for the network; the build shows once the
    // detached check has staged it.
    let screen = pty.wait_for(&["shortcuts", READY, "U restart to apply"]);
    // WHY: the footer drops the key when the other keys fill the width (a
    // signed-out screen at 100 columns); the notice line always names it.
    assert!(
        screen
            .lines()
            .any(|l| l.contains(READY) && l.contains("U restart to apply")),
        "the notice names the key:\n{screen}"
    );
    assert_eq!(
        std::fs::read(&install.exe).unwrap(),
        old,
        "nothing swapped yet"
    );
    assert!(!install.marker.exists());

    pty.send(b"a");
    pty.wait_for(&["‹ Account"]);
    pty.send(b"U");
    let marker = install.wait_for_marker();
    let lines: Vec<&str> = marker.lines().collect();
    assert_eq!(
        lines,
        [install.exe.to_str().unwrap(), "account"],
        "the new build ran at the install path, on the screen the user was on"
    );
    assert_eq!(std::fs::read_to_string(&install.exe).unwrap(), NEW_BUILD);
    assert_eq!(
        std::fs::read(install.sibling("prev")).unwrap(),
        old,
        "the old build is kept for `anyr update --rollback`"
    );
    assert!(!install.pending().exists());
    // WHY: exec skips destructors, so the screen must have been given back first.
    let raw = String::from_utf8_lossy(&pty.raw()).into_owned();
    let left = raw.find("\x1b[?1049l").expect("left the alternate screen");
    // WHY: the health checks that follow can take seconds, and the screen
    // was blank until the new build drew.
    let said = raw.find("Updating to 0.1.99…");
    assert!(
        said.is_some_and(|at| at > left),
        "the user is told what is happening once the screen is back:\n{raw:?}"
    );
    pty.finish();
}

#[test]
fn quitting_with_a_staged_build_says_it_installs_on_the_next_start() {
    let install = Install::new();
    let release = serve(None);
    let mut pty = install.launcher(&release, &[]);
    pty.wait_for(&[READY]);
    pty.send(b"q");
    let start = Instant::now();
    while !String::from_utf8_lossy(&pty.raw()).contains("Updated to 0.1.99 on next start") {
        assert!(start.elapsed() < DEADLINE, "{}", pty.text());
        std::thread::sleep(Duration::from_millis(20));
    }
    // The build stays staged: the next start swaps it in, as it always has.
    assert!(install.pending().exists());
    assert!(!install.marker.exists());
    pty.finish();
}

#[test]
fn a_staged_build_that_changed_on_disk_shows_why_and_the_old_version_keeps_running() {
    let install = Install::new();
    let old = std::fs::read(&install.exe).unwrap();
    let release = serve(None);
    let mut pty = install.launcher(&release, &[]);
    pty.wait_for(&[READY]);
    std::fs::write(install.pending(), "not the build that was verified").unwrap();
    pty.send(b"U");
    let screen = pty.wait_for(&["Update failed", "changed on disk since it was verified"]);
    assert!(!screen.contains(READY), "{screen}");
    assert!(!install.marker.exists(), "the staged bytes never ran");
    assert_eq!(std::fs::read(&install.exe).unwrap(), old);
    assert!(pty.child.try_wait().unwrap().is_none(), "still running");
    pty.send(b"q");
    pty.finish();
}

#[test]
fn a_checksum_that_does_not_match_is_never_staged_and_the_launcher_offers_nothing() {
    let install = Install::new();
    let old = std::fs::read(&install.exe).unwrap();
    let release = serve(Some("0".repeat(64)));
    let mut pty = install.launcher(&release, &[]);
    pty.wait_for(&["shortcuts"]);
    let start = Instant::now();
    while !install.state().contains("checksum") {
        assert!(start.elapsed() < DEADLINE, "state: {}", install.state());
        std::thread::sleep(Duration::from_millis(50));
    }
    // The poll looks every few seconds; wait past one.
    std::thread::sleep(Duration::from_secs(4));
    assert!(!pty.text().contains("is ready"), "{}", pty.text());
    assert!(!install.pending().exists());
    assert_eq!(std::fs::read(&install.exe).unwrap(), old);
    pty.send(b"q");
    pty.finish();
}

#[test]
fn every_opt_out_keeps_the_launcher_from_checking_at_all() {
    // WHY: the periodic check re-fires every few seconds with a short
    // interval, and it used to ignore the opt-outs the first check honours.
    let installs: Vec<_> = (0..3).map(|_| Install::new()).collect();
    let releases: Vec<_> = (0..3).map(|_| serve(None)).collect();
    let outs: [&[(&str, &str)]; 3] = [
        &[("ANYR_NO_UPDATE", "1")],
        &[("CI", "1")],
        &[("ANYR_AUTO_UPDATE", "0")],
    ];
    let mut ptys: Vec<Pty> = installs
        .iter()
        .zip(&releases)
        .zip(outs)
        .map(|((i, r), out)| {
            let mut env = vec![("ANYR_UPDATE_INTERVAL_SECS", "5")];
            env.extend_from_slice(out);
            i.launcher(r, &env)
        })
        .collect();
    for pty in &mut ptys {
        pty.wait_for(&["shortcuts"]);
    }
    std::thread::sleep(Duration::from_secs(8));
    for ((pty, release), install) in ptys.iter().zip(&releases).zip(&installs) {
        assert_eq!(release.hits.load(Ordering::SeqCst), 0, "{}", pty.text());
        assert!(!pty.text().contains("is ready"));
        assert!(!install.pending().exists());
    }
    // And with them off the key does nothing.
    for pty in &mut ptys {
        pty.send(b"Uq");
    }
    for pty in ptys {
        pty.finish();
    }
}
