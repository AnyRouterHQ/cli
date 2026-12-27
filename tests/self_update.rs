//! Background self-update against a mock release server.
//!
//! Each test copies the built `anyr` into a temp "install" dir (a binary under
//! cargo `target/` refuses to self-update) and points it at a loopback server
//! through `ANYR_UPDATE_BASE_URL`.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyr_cli::channel::{asset_name, current_arch, current_os};
use sha2::{Digest, Sha256};

/// A build that cannot start: the post-swap health check must reject it.
const BAD_BUILD: &[u8] = b"anyr build 999.0.0 from the mock release server";

/// A build that starts (`--version` exits 0), so the swap is kept. Unix: a
/// shell script. Windows: the real exe plus a trailer, which still runs and
/// differs from the installed copy byte for byte.
fn new_build() -> Vec<u8> {
    if cfg!(windows) {
        let mut exe = fs::read(env!("CARGO_BIN_EXE_anyr")).unwrap();
        exe.extend_from_slice(b"\0anyr mock build 999.0.0");
        exe
    } else {
        b"#!/bin/sh\necho '999.0.0 (mock build)'\n".to_vec()
    }
}

fn asset() -> String {
    common::own_assets(&asset_name(current_os(), current_arch()))
}

fn sha_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct MockRelease {
    base: String,
    hits: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct Release {
    tag: &'static str,
    prerelease: bool,
    /// None: the asset returns HTTP 500.
    body: Option<Vec<u8>>,
    /// Checksum line written for the asset; defaults to the real hash.
    checksum: Option<String>,
    /// `published_at` in the listing; None leaves it out.
    published_at: Option<String>,
}

impl Release {
    fn good(tag: &'static str, prerelease: bool) -> Self {
        Self {
            tag,
            prerelease,
            body: Some(new_build()),
            checksum: None,
            published_at: None,
        }
    }
}

/// RFC 3339 UTC time `secs` seconds ago, as the GitHub API writes it.
fn published_ago(secs: i64) -> String {
    let t = anyr_cli::civil::now_secs() - secs;
    let (y, m, d) = anyr_cli::civil::civil_from_days(t.div_euclid(86_400));
    let s = t.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

/// Serves `/releases.json` (after `listing_delay`), each asset and each
/// release's `checksums.txt`.
fn serve(releases: Vec<Release>, listing_delay: Duration) -> MockRelease {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let (b, h) = (base.clone(), Arc::clone(&hits));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let (base, releases) = (b.clone(), releases.clone());
            thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (status, body) = route(&path, &base, &releases, listing_delay);
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            });
        }
    });
    MockRelease { base, hits }
}

/// Serves a weird non-JSON body for `/releases.json` (a GitHub page variant
/// no parser understands), to prove a bad listing stays silent.
fn serve_garbage_listing() -> MockRelease {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let h = Arc::clone(&hits);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                if reader.read_line(&mut line).is_err() {
                    return;
                }
                loop {
                    let mut header = String::new();
                    if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                        break;
                    }
                }
                let body = b"<html>weird page, no releases here</html>";
                let head = format!(
                    "HTTP/1.1 200 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            });
        }
    });
    MockRelease { base, hits }
}

fn route(path: &str, base: &str, releases: &[Release], delay: Duration) -> (u16, Vec<u8>) {
    let asset = asset();
    if path == "/releases.json" {
        thread::sleep(delay);
        let list: Vec<serde_json::Value> = releases
            .iter()
            .map(|r| {
                serde_json::json!({
                    "tag_name": r.tag,
                    "prerelease": r.prerelease,
                    "published_at": r.published_at,
                    "assets": [{
                        "name": asset,
                        "browser_download_url":
                            format!("{base}/releases/download/{}/{asset}", r.tag),
                    }],
                })
            })
            .collect();
        return (200, serde_json::Value::Array(list).to_string().into_bytes());
    }
    for r in releases {
        let dir = format!("/releases/download/{}/", r.tag);
        let Some(file) = path.strip_prefix(&dir) else {
            continue;
        };
        if file == common::checksums_file() {
            let sum = r
                .checksum
                .clone()
                .unwrap_or_else(|| sha_hex(r.body.as_deref().unwrap_or_default()));
            return (200, format!("{sum}  {asset}\n").into_bytes());
        }
        if file == asset {
            return match &r.body {
                Some(b) => (200, b.clone()),
                None => (500, b"boom".to_vec()),
            };
        }
    }
    (404, b"not found".to_vec())
}

/// A binary copied in while another test thread forks can briefly be "text
/// file busy" (ETXTBSY); that is the harness, not the updater.
fn retry_busy<T>(mut run: impl FnMut() -> std::io::Result<T>) -> T {
    for _ in 0..20 {
        match run() {
            Err(e) if e.raw_os_error() == Some(26) && cfg!(unix) => {
                thread::sleep(Duration::from_millis(50));
            }
            out => return out.unwrap(),
        }
    }
    run().unwrap()
}

struct Install {
    root: PathBuf,
    bin: PathBuf,
    original: Vec<u8>,
}

impl Install {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "anyr-self-update-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("home")).unwrap();
        let name = if cfg!(windows) { "anyr.exe" } else { "anyr" };
        let bin = root.join("bin").join(name);
        fs::copy(env!("CARGO_BIN_EXE_anyr"), &bin).unwrap();
        let original = fs::read(&bin).unwrap();
        Self {
            root,
            bin,
            original,
        }
    }

    fn sibling(&self, kind: &str) -> PathBuf {
        let name = self.bin.file_name().unwrap().to_string_lossy();
        self.bin
            .with_file_name(format!(".{name}.{}", common::own_sibling(kind)))
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn state(&self) -> serde_json::Value {
        fs::read_to_string(self.home().join(common::update_state_file()))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(serde_json::Value::Null)
    }

    fn write_config(&self, body: &str) {
        fs::write(self.home().join("config.yaml"), body).unwrap();
    }

    /// Run the installed copy. Auto-update is allowed off a TTY (tests have
    /// none) unless `extra` turns it off.
    fn run(&self, mock: &MockRelease, args: &[&str], extra: &[(&str, &str)]) -> Output {
        retry_busy(|| self.command(mock, args, extra).output())
    }

    fn spawn(&self, mock: &MockRelease, args: &[&str]) -> Child {
        retry_busy(|| self.command(mock, args, &[]).spawn())
    }

    fn command(&self, mock: &MockRelease, args: &[&str], extra: &[(&str, &str)]) -> Command {
        let home = self.home();
        let mut env: BTreeMap<&str, &str> = BTreeMap::from([
            ("ANYROUTER_HOME", home.to_str().unwrap()),
            ("ANYR_UPDATE_BASE_URL", mock.base.as_str()),
            ("ANYR_AUTO_UPDATE", "1"),
            ("NO_COLOR", "1"),
        ]);
        for (k, v) in extra {
            env.insert(k, v);
        }
        let mut cmd = Command::new(&self.bin);
        for k in [
            "CI",
            "ANYR_NO_UPDATE",
            "ANYR_NO_AUTO_UPDATE",
            "ANYR_CHANNEL",
            "ANYR_OUTPUT",
            "ANYR_QUIET",
            "ANYR_LAUNCHER_CHILD",
            "ANYR_AUTO_CHILD",
            "ANYR_RELAY_DETACHED",
            "ANYR_UPDATE_INTERVAL_SECS",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "ANYR_GITHUB_TOKEN",
        ] {
            cmd.env_remove(k);
        }
        cmd.envs(env)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// Is `update.lock` held by a live process right now?
    fn lock_held(&self) -> bool {
        let Ok(file) = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.home().join("update.lock"))
        else {
            return false;
        };
        match file.try_lock() {
            Ok(()) => false,
            Err(fs::TryLockError::WouldBlock) => true,
            Err(fs::TryLockError::Error(e)) => panic!("lock probe failed: {e}"),
        }
    }

    /// Wait for the detached checker to finish. It records `last_check` and
    /// its result while holding `update.lock`, so see the check start, then
    /// the lock free, and only then read the result. A state read before
    /// the lock probe can predate the checker's final save.
    fn wait_checked(&self) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let started = self.state()["last_check"].as_u64().unwrap_or(0) > 0;
            if started && !self.lock_held() {
                return self.state();
            }
            assert!(
                Instant::now() < deadline,
                "background check never finished: {}",
                self.state()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A swapped binary that is not the new build prints the update state, so the
/// next failure names last_error, the pending fields, and hint.
fn assert_swapped(install: &Install) {
    let got = fs::read(&install.bin).expect("read installed binary");
    if got == new_build() {
        return;
    }
    let state = install.state();
    panic!(
        "staged build was not swapped in\nlast_error: {}\npending_path: {}\npending_version: {}\npending_sha256: {}\nhint: {}\n{state}",
        state["last_error"], state["pending_path"], state["pending_version"], state["pending_sha256"],
        state["hint"],
    );
}

#[test]
fn check_never_blocks_the_command() {
    // WHY: a slow GitHub must never slow `anyr`; the listing here takes 3s.
    let mock = serve(
        vec![Release::good("v999.0.0", false)],
        Duration::from_secs(3),
    );
    let install = Install::new();
    let started = Instant::now();
    let out = install.run(&mock, &["config"], &[]);
    let took = started.elapsed();
    assert!(
        took < Duration::from_millis(1500),
        "command waited {took:?} on the update check; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The detached check still runs to completion afterwards.
    let state = install.wait_checked();
    assert_eq!(state["pending_version"], "999.0.0", "{state}");
}

#[test]
fn update_listing_failure_stays_silent_like_no_new_version() {
    // WHY: a weird release page (rate limit, markup change, proxy) must not
    // break `anyr update` with a hard error. It stays silent like "no new
    // version"; the failure is kept for `anyr update --status`.
    let mock = serve_garbage_listing();
    let install = Install::new();
    let out = install.run(&mock, &["update", "--beta"], &[]);
    assert!(
        out.status.success(),
        "update failed on a bad listing: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Already up to date"), "{stdout}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("error"), "{stderr}");
    let state = install.state();
    assert!(
        !state["last_error"].as_str().unwrap_or_default().is_empty(),
        "{state}"
    );
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
}

#[test]
fn update_check_listing_failure_stays_silent_like_no_new_version() {
    let mock = serve_garbage_listing();
    let install = Install::new();
    let out = install.run(&mock, &["update", "--check", "--json"], &[]);
    assert!(
        out.status.success(),
        "check failed on a bad listing: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body: serde_json::Value = common::data(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(body["status"], "up_to_date", "{body}");
    assert_eq!(body["current"], env!("CARGO_PKG_VERSION"), "{body}");
    assert_eq!(body["latest"], env!("CARGO_PKG_VERSION"), "{body}");
}

#[test]
fn update_check_without_a_release_asset_still_has_a_json_status() {
    // A readable listing with no stable asset for this platform used to exit 1
    // with only an `error` object, breaking `anyr update --check --json` (#427).
    let mock = serve(vec![], Duration::ZERO);
    let install = Install::new();
    let out = install.run(&mock, &["update", "--check", "--json"], &[]);
    assert!(
        out.status.success(),
        "check failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body: serde_json::Value = common::data(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(body["status"], "no_release", "{body}");
    assert_eq!(body["current"], env!("CARGO_PKG_VERSION"), "{body}");
}

#[test]
fn pending_update_applies_on_the_next_run_and_rollback_restores() {
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();

    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert_eq!(state["pending_version"], "999.0.0", "{state}");
    assert_eq!(
        fs::read(&install.bin).unwrap(),
        install.original,
        "the check must stage, not swap, the binary"
    );
    assert_eq!(fs::read(install.sibling("pending")).unwrap(), new_build());

    // Next run: the staged build replaces the binary, the old one is kept.
    let out = install.run(&mock, &["config"], &[]);
    assert_swapped(&install);
    assert_eq!(fs::read(install.sibling("prev")).unwrap(), install.original);
    assert!(!install.sibling("pending").exists());
    assert!(install.state()["pending_path"].is_null());
    // Off a TTY the "anyr updated" line stays out of the output.
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("anyr updated"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // The swapped-in build is a stub that cannot run, so put the real anyr
    // back as the binary with the stub as `prev`, then roll back to the stub.
    let prev = install.sibling("prev");
    fs::rename(&prev, install.root.join("prev-copy")).unwrap();
    fs::write(&prev, new_build()).unwrap();
    fs::rename(&install.bin, install.root.join("stub")).unwrap();
    fs::rename(install.root.join("prev-copy"), &install.bin).unwrap();
    let out = install.run(&mock, &["update", "--rollback"], &[]);
    assert!(
        out.status.success(),
        "rollback failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_swapped(&install);
    assert_eq!(fs::read(&prev).unwrap(), install.original);
    assert_eq!(
        install.state()["skip_version"],
        env!("CARGO_PKG_VERSION"),
        "auto-update must not reinstall the version just rolled back from"
    );
}

/// Two installs can share one home, and so one state file. A run of the other
/// install must not forget the build staged for this one.
#[test]
fn another_install_leaves_a_staged_build_for_its_owner() {
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let (a, b) = (Install::new(), Install::new());
    let home = a.home();
    let shared = [("ANYROUTER_HOME", home.to_str().unwrap())];
    a.run(&mock, &["config"], &[]);
    let staged = a.wait_checked()["pending_path"].clone();
    assert!(staged.is_string(), "{}", a.state());

    b.run(&mock, &["config"], &shared);
    assert_eq!(a.state()["pending_path"], staged, "{}", a.state());
    assert_eq!(fs::read(&b.bin).unwrap(), b.original);

    a.run(&mock, &["config"], &[]);
    assert_swapped(&a);
}

/// A virus scanner opens a new exe for a moment, and Windows then refuses to
/// rename it. The update must wait for that instead of throwing it away.
#[cfg(windows)]
#[test]
fn a_staged_build_held_by_a_scanner_is_still_swapped_in() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();
    install.run(&mock, &["config"], &[]);
    install.wait_checked();
    let pending = install.sibling("pending");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&pending)
        .unwrap();
    assert!(
        fs::rename(&pending, install.root.join("moved")).is_err(),
        "the open file must block a rename, or this test proves nothing"
    );
    let scanner = thread::spawn(move || {
        thread::sleep(Duration::from_secs(1));
        drop(held);
    });
    install.run(&mock, &["config"], &[]);
    scanner.join().unwrap();
    assert_swapped(&install);
}

/// A staging file left beside this install is not its pending build when the
/// record names the other install's file: the check must stage its own again.
#[test]
fn a_leftover_staging_file_does_not_stop_the_check_from_staging() {
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let (a, b) = (Install::new(), Install::new());
    let home = a.home();
    let shared = [("ANYROUTER_HOME", home.to_str().unwrap())];
    a.run(&mock, &["config"], &[]);
    let mut state = a.wait_checked();
    let first = state["pending_path"].clone();
    state["last_check"] = 0.into();
    fs::write(
        home.join(common::update_state_file()),
        serde_json::to_string(&state).unwrap(),
    )
    .unwrap();
    fs::write(b.sibling("pending"), "left over").unwrap();

    b.run(&mock, &["config"], &shared);
    // The record moves off A's file. The path is not compared to B's text:
    // the program may resolve links in its own path.
    let state = a.wait_checked();
    assert_ne!(state["pending_path"], first, "{state}");
    assert_eq!(fs::read(b.sibling("pending")).unwrap(), new_build());
}

#[test]
fn checksum_mismatch_is_rejected_and_recorded() {
    let mut bad = Release::good("v999.0.0", false);
    bad.checksum = Some("0".repeat(64));
    let mock = serve(vec![bad], Duration::ZERO);
    let install = Install::new();
    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert!(state["pending_path"].is_null(), "{state}");
    assert!(
        state["last_error"]
            .as_str()
            .unwrap_or_default()
            .contains("checksum mismatch"),
        "{state}"
    );
    assert!(!install.sibling("pending").exists());
    assert!(!install.sibling("download").exists());
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
}

#[test]
fn failed_download_leaves_the_binary_intact() {
    let mut broken = Release::good("v999.0.0", false);
    broken.body = None;
    let mock = serve(vec![broken], Duration::ZERO);
    let install = Install::new();
    let out = install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert!(state["last_error"].as_str().is_some(), "{state}");
    assert!(state["pending_path"].is_null(), "{state}");
    assert!(!install.sibling("download").exists());
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
    // Silent: nothing about the failure on the command's own output.
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("download"), "{stderr}");
    // `update --status --json` reports it.
    let status = install.run(&mock, &["update", "--status", "--json"], &[]);
    let body = common::data(&String::from_utf8_lossy(&status.stdout));
    assert!(body["last_error"].as_str().is_some(), "{body}");
    assert_eq!(body["current"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn opt_outs_never_touch_the_network() {
    // WHY: no update traffic or swap in CI, for agents parsing --json, or
    // when the user turned it off.
    type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)]);
    let cases: &[Case] = &[
        (&["config"], &[("CI", "true")]),
        (&["config"], &[("ANYR_NO_AUTO_UPDATE", "1")]),
        (&["config", "--json"], &[]),
        (&["config"], &[("ANYR_OUTPUT", "json")]),
        (&["config"], &[("ANYR_LAUNCHER_CHILD", "1")]),
    ];
    for (args, extra) in cases {
        let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
        let install = Install::new();
        install.run(&mock, args, extra);
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(
            mock.hits.load(Ordering::SeqCst),
            0,
            "{args:?} {extra:?} reached the release server"
        );
        assert!(install.state().is_null(), "{args:?} {extra:?}");
    }
}

#[test]
fn stable_install_ignores_beta_and_never_downgrades() {
    let mock = serve(
        vec![
            Release::good("v999.0.0-beta.1", true),
            Release::good("v0.0.1", false),
        ],
        Duration::ZERO,
    );
    let install = Install::new();
    install.write_config("active_profile: default\nchannel: stable\n");
    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert!(state["pending_path"].is_null(), "{state}");
    assert!(state["latest_seen"].is_null(), "{state}");
    assert_eq!(state["channel"], "stable");
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
}

#[test]
fn beta_install_stays_on_beta() {
    let mock = serve(
        vec![
            Release::good("v999.0.0-beta.1", true),
            Release::good("v0.0.1", false),
        ],
        Duration::ZERO,
    );
    let install = Install::new();
    install.write_config("active_profile: default\nchannel: beta\n");
    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert_eq!(state["pending_version"], "999.0.0-beta.1", "{state}");
    assert_eq!(state["channel"], "beta");
}

#[cfg(unix)]
#[test]
fn read_only_install_gets_a_hint_and_no_download() {
    use std::os::unix::fs::PermissionsExt;
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();
    let dir = install.bin.parent().unwrap().to_path_buf();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::File::create(dir.join("probe")).is_ok() {
        // Running as root: permissions are not enforced, nothing to test.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(state["pending_path"].is_null(), "{state}");
    assert!(
        state["hint"]
            .as_str()
            .unwrap_or_default()
            .contains("update"),
        "{state}"
    );
    assert!(
        state["last_error"]
            .as_str()
            .unwrap_or_default()
            .contains("not writable"),
        "{state}"
    );
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
}

#[test]
fn manual_update_refuses_while_the_stager_holds_the_lock() {
    // WHY: `anyr update` and the background stager shared one staging file;
    // running together they could swap a half-written download in.
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();
    // Stand in for a live stager: hold the OS lock on update.lock.
    let held = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(install.home().join("update.lock"))
        .unwrap();
    held.lock().unwrap();
    let out = install.run(&mock, &["update"], &[]);
    assert!(!out.status.success(), "update ran while the lock was held");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("another anyr update is running"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
    assert!(install.lock_held(), "lock is not ours to release");
    drop(held);
}

#[test]
fn manual_update_installs_and_uses_a_per_process_staging_file() {
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();
    let out = install.run(&mock, &["update"], &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_swapped(&install);
    assert_eq!(fs::read(install.sibling("prev")).unwrap(), install.original);
    assert_no_download_files(&install);
    assert!(!install.lock_held(), "lock released");
}

fn assert_no_download_files(install: &Install) {
    let left: Vec<_> = fs::read_dir(install.bin.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("download"))
        .collect();
    assert!(left.is_empty(), "staging files left behind: {left:?}");
}

#[test]
fn staged_beta_is_dropped_when_switching_to_stable() {
    // WHY: a beta found on the beta channel must not install after the user
    // moved to stable.
    let mock = serve(
        vec![
            Release::good("v999.0.0-beta.1", true),
            Release::good("v0.0.1", false),
        ],
        Duration::ZERO,
    );
    let install = Install::new();
    install.write_config("active_profile: default\nchannel: beta\n");
    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert_eq!(state["pending_version"], "999.0.0-beta.1", "{state}");
    assert!(install.sibling("pending").exists());

    let out = install.run(&mock, &["update", "--stable"], &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let state = install.state();
    assert!(state["pending_path"].is_null(), "{state}");
    assert!(!install.sibling("pending").exists());

    install.run(&mock, &["config"], &[]);
    install.wait_checked();
    assert_eq!(
        fs::read(&install.bin).unwrap(),
        install.original,
        "the beta must not install on stable"
    );
}

#[test]
fn last_check_is_saved_before_the_slow_network_work() {
    // WHY: a stager that hangs or dies mid-run must not be respawned by every
    // command; the check is recorded under the lock before it starts.
    let mock = serve(
        vec![Release::good("v999.0.0", false)],
        Duration::from_secs(3),
    );
    let install = Install::new();
    install.run(&mock, &["config"], &[]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while install.state()["last_check"].as_u64().unwrap_or(0) == 0 {
        assert!(Instant::now() < deadline, "no last_check recorded");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        install.lock_held(),
        "last_check only appeared after the check finished"
    );
    install.wait_checked();
}

#[test]
fn background_check_gives_up_after_its_deadline() {
    // WHY: a stager that hangs on the network must stop at its deadline,
    // not run until its own (60s) request timeouts serialise.
    let mock = serve(
        vec![Release::good("v999.0.0", false)],
        Duration::from_secs(2),
    );
    let install = Install::new();
    install.run(&mock, &["config"], &[("ANYR_UPDATE_DEADLINE_SECS", "1")]);
    let state = install.wait_checked();
    assert!(
        state["last_error"]
            .as_str()
            .unwrap_or_default()
            .contains("timed out"),
        "{state}"
    );
    assert!(state["pending_path"].is_null(), "{state}");
}

#[test]
fn background_stager_tries_at_most_two_releases() {
    // WHY: a bad run of releases must not make the stager download the whole
    // history in the background.
    let broken = |tag| {
        let mut r = Release::good(tag, false);
        r.body = None;
        r
    };
    let mock = serve(
        vec![broken("v999.0.0"), broken("v998.0.0"), broken("v997.0.0")],
        Duration::ZERO,
    );
    let install = Install::new();
    install.run(&mock, &["config"], &[]);
    install.wait_checked();
    let hits = mock.hits.load(Ordering::SeqCst);
    assert_eq!(hits, 3, "one listing + two asset attempts, got {hits}");
}

#[test]
fn staged_hash_matches_the_verified_build() {
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();
    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert_eq!(state["pending_sha256"], sha_hex(&new_build()), "{state}");
    assert_no_download_files(&install);
}

#[test]
fn launcher_start_spawns_a_background_check() {
    // WHY: the bare `anyr` launcher is the first long-lived context: it must
    // stage the next build without ever blocking on the network.
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();
    // ANYR_TUI_DUMP opens the launcher without a TTY; ANYR_AUTO_UPDATE=1 in
    // the harness lets it check off a TTY.
    let out = install.run(&mock, &[], &[("ANYR_TUI_DUMP", "1")]);
    assert!(
        out.status.success(),
        "launcher dump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let state = install.wait_checked();
    assert_eq!(state["pending_version"], "999.0.0", "{state}");
    assert_eq!(
        fs::read(&install.bin).unwrap(),
        install.original,
        "a launcher start stages, not swaps, the binary"
    );
    // Next launcher start applies the staged build.
    install.run(&mock, &[], &[("ANYR_TUI_DUMP", "1")]);
    assert_swapped(&install);
    assert!(install.state()["pending_path"].is_null());
}

#[test]
fn agent_launch_stages_on_first_run_and_applies_on_the_next() {
    // WHY: `anyr claude` is the second long-lived context: its parent must
    // stage before the agent starts and apply on the next launch.
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();
    // --dry-run never spawns a real agent, but on_startup still ran first.
    install.run(&mock, &["claude", "--dry-run"], &[]);
    let state = install.wait_checked();
    assert_eq!(state["pending_version"], "999.0.0", "{state}");
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
    let out = install.run(&mock, &["claude", "--dry-run"], &[]);
    assert_swapped(&install);
    assert!(install.state()["pending_path"].is_null());
    // Off a TTY the notice stays out of the output.
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("anyr updated"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn running_process_is_never_disturbed_while_a_build_stages() {
    // WHY: while the old `anyr` (here the detached stager itself, standing
    // in for any long-lived launcher or agent) is still running, the binary
    // must not be replaced under it; the swap waits for the next start.
    let mock = serve(
        vec![Release::good("v999.0.0", false)],
        Duration::from_secs(3),
    );
    let install = Install::new();
    let mut stager = install.spawn(&mock, &["update", "--auto"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while install.state()["last_check"].as_u64().unwrap_or(0) == 0 {
        assert!(Instant::now() < deadline, "stager never started");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
    stager.wait().unwrap();
    install.wait_checked();
    assert_eq!(
        fs::read(&install.bin).unwrap(),
        install.original,
        "the staged build must not swap while the process runs"
    );
    install.run(&mock, &["config"], &[]);
    assert_swapped(&install);
}

#[cfg(unix)]
#[test]
fn staged_build_applies_on_the_next_tty_start_and_prints_notice() {
    // WHY: on a real terminal the swap notice is the only visible sign; off
    // a TTY (proven above) it must stay hidden.
    let mock = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let install = Install::new();
    install.run(&mock, &["config"], &[]);
    install.wait_checked();
    let helper = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(".agents/skills/verify-anyr/helpers/pty-anyr.py");
    if !helper.exists() {
        return; // PTY helper is dev-machine tooling; other tests cover the swap.
    }
    let transcript = install.root.join("tty.txt");
    let out = std::process::Command::new("python3")
        .args([
            helper.to_str().unwrap(),
            "--timeout",
            "8",
            "--out",
            transcript.to_str().unwrap(),
            "--",
            install.bin.to_str().unwrap(),
            "config",
        ])
        .env("ANYROUTER_HOME", install.home())
        .env("ANYR_UPDATE_BASE_URL", &mock.base)
        .env("ANYR_AUTO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env_remove("ANYR_NO_UPDATE")
        .env_remove("CI")
        .output()
        .expect("pty config");
    let captured = std::fs::read_to_string(&transcript)
        .unwrap_or_else(|_| String::from_utf8_lossy(&out.stdout).into_owned());
    let combined = format!(
        "{}{}{}",
        captured,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.status.code().unwrap_or(1),
        0,
        "pty config failed:\n{combined}"
    );
    assert!(combined.contains("anyr updated"), "{combined}");
    assert!(combined.contains("999.0.0"), "{combined}");
    assert_swapped(&install);
}

#[test]
fn a_killed_stager_does_not_block_the_next_update() {
    // WHY: the OS frees the lock when the owner dies, so a stager killed
    // mid-check (closed laptop, OOM, kill -9) never blocks the next update.
    let mock = serve(
        vec![Release::good("v999.0.0", false)],
        Duration::from_secs(30),
    );
    let install = Install::new();
    let mut stager = install.spawn(&mock, &["update", "--auto"]);
    let deadline = Instant::now() + Duration::from_secs(10);
    while install.state()["last_check"].as_u64().unwrap_or(0) == 0 {
        assert!(Instant::now() < deadline, "stager never took the lock");
        thread::sleep(Duration::from_millis(20));
    }
    stager.kill().unwrap();
    stager.wait().unwrap();
    // Windows frees a dead process's locks soon after, not at once.
    let deadline = Instant::now() + Duration::from_secs(5);
    while install.lock_held() {
        assert!(
            Instant::now() < deadline,
            "killed stager still holds the lock"
        );
        thread::sleep(Duration::from_millis(20));
    }

    let fast = serve(vec![Release::good("v999.0.0", false)], Duration::ZERO);
    let out = install.run(&fast, &["update"], &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_swapped(&install);
}

#[test]
fn a_staged_build_that_does_not_start_is_rolled_back_and_never_retried() {
    // WHY: a release that passes its checksum but cannot run (wrong target,
    // truncated upload, a crash at start) must not leave the user without a
    // working anyr, and the background check must not stage it again.
    let mut broken = Release::good("v999.0.0", false);
    broken.body = Some(BAD_BUILD.to_vec());
    let mock = serve(vec![broken], Duration::ZERO);
    let install = Install::new();
    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert_eq!(state["pending_version"], "999.0.0", "{state}");

    let out = install.run(&mock, &["config"], &[]);
    assert!(
        out.status.success(),
        "the command that hit the bad build must still run: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
    assert!(
        !install.sibling("prev").exists(),
        "the bad build must not stay as the rollback target"
    );
    let state = install.state();
    assert_eq!(state["bad_versions"], serde_json::json!(["999.0.0"]));
    assert!(state["pending_path"].is_null(), "{state}");
    assert!(
        state["last_error"]
            .as_str()
            .unwrap_or_default()
            .contains("did not start"),
        "{state}"
    );

    // A forced check sees 999.0.0 again and leaves it alone.
    let hits = mock.hits.load(Ordering::SeqCst);
    install.run(&mock, &["update", "--auto", "--force"], &[]);
    let state = install.state();
    assert!(state["pending_path"].is_null(), "{state}");
    assert_eq!(
        mock.hits.load(Ordering::SeqCst),
        hits + 1,
        "only the listing is fetched; the bad build is not downloaded again"
    );
    let status = install.run(&mock, &["update", "--status"], &[]);
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("999.0.0 (did not start"),
        "{}",
        String::from_utf8_lossy(&status.stdout)
    );
}

#[test]
fn manual_update_to_a_build_that_does_not_start_keeps_the_old_one() {
    let mut broken = Release::good("v999.0.0", false);
    broken.body = Some(BAD_BUILD.to_vec());
    let mock = serve(vec![broken], Duration::ZERO);
    let install = Install::new();
    let out = install.run(&mock, &["update"], &[]);
    assert!(
        !out.status.success(),
        "a failed health check must fail update"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("did not start"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read(&install.bin).unwrap(), install.original);
    assert!(!install.sibling("prev").exists());
    assert_eq!(
        install.state()["bad_versions"],
        serde_json::json!(["999.0.0"])
    );
    assert_no_download_files(&install);
}

#[test]
fn background_check_waits_for_a_beta_to_age_but_update_takes_it_now() {
    // WHY: a beta is public before its install-smoke job finishes; the
    // background check waits 30 minutes so a broken one can be withdrawn.
    // An explicit `anyr update` is the user asking for it now.
    let mut fresh = Release::good("v999.0.0-beta.2", true);
    fresh.published_at = Some(published_ago(60));
    let mut aged = Release::good("v999.0.0-beta.1", true);
    aged.published_at = Some(published_ago(2 * 60 * 60));
    let mock = serve(vec![fresh.clone(), aged], Duration::ZERO);
    let install = Install::new();
    install.write_config("active_profile: default\nchannel: beta\n");
    install.run(&mock, &["config"], &[]);
    let state = install.wait_checked();
    assert_eq!(
        state["pending_version"], "999.0.0-beta.1",
        "the young beta.2 is skipped, the aged beta.1 staged: {state}"
    );

    let only_fresh = serve(vec![fresh], Duration::ZERO);
    let install = Install::new();
    install.write_config("active_profile: default\nchannel: beta\n");
    install.run(&only_fresh, &["config"], &[]);
    let state = install.wait_checked();
    assert!(state["pending_path"].is_null(), "{state}");
    let out = install.run(&only_fresh, &["update"], &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_swapped(&install);
}
