//! Runtime control for a running relay: shared counters, the stop/rescan
//! flags that signals and keys flip, output routing, the state-file ticker,
//! and the one-screen live view at a terminal.

use std::collections::VecDeque;
use std::io::IsTerminal as _;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::state::{self, Conn, Paths, Snapshot};
use super::view::{self, Paint};

// ---------------------------------------------------------------------------
// Stop / rescan flags
// ---------------------------------------------------------------------------

/// 0 = keep running, `STOP_INT` = Ctrl-C, `STOP_QUIT` = SIGTERM or `q`.
static STOP: AtomicU8 = AtomicU8::new(0);
pub(super) const STOP_INT: u8 = 1;
pub(super) const STOP_QUIT: u8 = 2;
static RESCAN: AtomicBool = AtomicBool::new(false);

pub(super) fn stop_requested() -> u8 {
    STOP.load(Ordering::SeqCst)
}

pub(super) fn request_stop(code: u8) {
    STOP.store(code, Ordering::SeqCst);
}

pub(super) fn take_rescan() -> bool {
    RESCAN.swap(false, Ordering::SeqCst)
}

pub(super) fn request_rescan() {
    RESCAN.store(true, Ordering::SeqCst);
}

// ---------------------------------------------------------------------------
// Child servers the relay started: killed on the hard-exit paths too
// ---------------------------------------------------------------------------

/// Pids of managed child servers (0 = free slot). Atomics, not a Mutex, so
/// the signal handler can read them.
static CHILD_PIDS: [AtomicI32; 8] = [const { AtomicI32::new(0) }; 8];

pub(super) fn track_child(pid: u32) {
    let pid = pid as i32;
    for slot in &CHILD_PIDS {
        if slot
            .compare_exchange(0, pid, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return;
        }
    }
}

pub(super) fn untrack_child(pid: u32) {
    let pid = pid as i32;
    for slot in &CHILD_PIDS {
        let _ = slot.compare_exchange(pid, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// SIGTERM every tracked child. Async-signal-safe: atomics and `kill` only.
fn kill_children() {
    #[cfg(unix)]
    for slot in &CHILD_PIDS {
        let pid = slot.load(Ordering::SeqCst);
        if pid > 0 {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
    }
}

#[cfg(unix)]
extern "C" fn on_signal(sig: libc::c_int) {
    let code = if sig == libc::SIGINT {
        STOP_INT
    } else {
        STOP_QUIT
    };
    // A second Ctrl-C while shutting down exits at once (clig.dev). The
    // normal restore path is skipped by `_exit`, so undo raw mode and the
    // alternate screen here with async-signal-safe calls only.
    if STOP.swap(code, Ordering::SeqCst) != 0 {
        kill_children();
        unsafe {
            if let Some(t) = SAVED_TERMIOS.get() {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, t);
            }
            if LIVE.load(Ordering::Relaxed) {
                let b = LEAVE_SCREEN.as_bytes();
                libc::write(libc::STDOUT_FILENO, b.as_ptr().cast(), b.len());
            }
            libc::_exit(130)
        };
    }
}

/// Terminal settings from before raw mode, for the signal path.
#[cfg(unix)]
static SAVED_TERMIOS: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

/// SIGINT and SIGTERM ask for a graceful stop, and so does SIGHUP in the
/// foreground. A detached relay ignores SIGHUP so closing the terminal that
/// launched it does not kill it.
pub(super) fn install_signal_handlers(detached: bool) {
    #[cfg(unix)]
    unsafe {
        let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGTERM, handler);
        // Closing the terminal of a foreground relay stops it gracefully,
        // so the servers it started are stopped too.
        libc::signal(libc::SIGHUP, if detached { libc::SIG_IGN } else { handler });
    }
    #[cfg(not(unix))]
    let _ = detached;
}

/// How often a reconnect sleep looks at the stop flag. screens.py treats a
/// quiet process as settled after 80ms, so a longer step swallows `q`.
pub(super) const SLEEP_STEP: Duration = Duration::from_millis(20);

/// How long the key thread blocks before it looks at the stop flag again.
pub(super) const KEY_POLL: Duration = Duration::from_millis(20);

/// Sleep up to `total`, waking early for a stop or rescan request.
pub(super) fn interruptible_sleep(total: Duration) {
    let step = SLEEP_STEP;
    let mut left = total;
    while !left.is_zero() {
        if stop_requested() != 0 || RESCAN.load(Ordering::SeqCst) {
            return;
        }
        let d = left.min(step);
        std::thread::sleep(d);
        left -= d;
    }
}

// ---------------------------------------------------------------------------
// Output routing: plain lines, or events inside the live screen
// ---------------------------------------------------------------------------

static LIVE: AtomicBool = AtomicBool::new(false);
static QUIET: AtomicBool = AtomicBool::new(false);
static EVENTS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
const MAX_EVENTS: usize = 5;

pub(super) fn set_quiet(on: bool) {
    QUIET.store(on, Ordering::Relaxed);
}

/// Informational line. While the live screen owns the terminal a raw
/// `eprintln` would tear the redraw, so it becomes an on-screen event.
pub(super) fn log(msg: &str) {
    // One event per line (screen and log file alike): fold multi-line errors.
    // A tagged command error must not show its marker in the log or on screen.
    let msg = crate::exit::visible(msg);
    let msg = crate::key::mask_secrets(&msg);
    let msg = msg.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    if LIVE.load(Ordering::Relaxed) {
        let mut ev = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
        ev.push_back(format!(
            "{} {msg}",
            &view::utc_stamp(state::now_secs())[11..19]
        ));
        while ev.len() > MAX_EVENTS {
            ev.pop_front();
        }
        return;
    }
    if QUIET.load(Ordering::Relaxed) {
        return;
    }
    if std::io::stderr().is_terminal() {
        eprintln!("{msg}");
    } else {
        // Background log files and pipes get a timestamp per line.
        eprintln!("{} {msg}", view::utc_stamp(state::now_secs()));
    }
}

fn events() -> Vec<String> {
    EVENTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

// ---------------------------------------------------------------------------
// Shared counters
// ---------------------------------------------------------------------------

/// Everything the status screen and state file show. Written by the socket
/// loop, read by the ticker.
pub(super) struct Stats {
    pub requests: AtomicU64,
    pub in_flight: AtomicU64,
    pub errors: AtomicU64,
    pub tokens: AtomicU64,
    pub tokens_seen: AtomicBool,
    pub pool: AtomicBool,
    pub conn: Mutex<Conn>,
    pub last_error: Mutex<Option<String>>,
    pub models: Mutex<Vec<String>>,
    pub endpoints: Mutex<Vec<(String, String)>>,
}

impl Default for Stats {
    fn default() -> Self {
        Stats {
            requests: AtomicU64::new(0),
            in_flight: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            tokens: AtomicU64::new(0),
            tokens_seen: AtomicBool::new(false),
            pool: AtomicBool::new(false),
            conn: Mutex::new(Conn::Connecting),
            last_error: Mutex::new(None),
            models: Mutex::new(Vec::new()),
            endpoints: Mutex::new(Vec::new()),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Stats {
    pub fn set_conn(&self, conn: Conn) {
        *lock(&self.conn) = conn;
    }

    pub fn set_error(&self, err: Option<String>) {
        *lock(&self.last_error) = err;
    }

    pub fn set_router(&self, models: Vec<String>, endpoints: Vec<(String, String)>) {
        *lock(&self.models) = models;
        *lock(&self.endpoints) = endpoints;
    }

    pub fn add_tokens(&self, n: u64) {
        self.tokens.fetch_add(n, Ordering::Relaxed);
        self.tokens_seen.store(true, Ordering::Relaxed);
    }

    pub fn finish_request(&self, failed: bool) {
        // Saturating decrement. A CAS loop rather than `fetch_update`, which
        // newer toolchains deprecate in favor of a method older ones lack.
        let mut n = self.in_flight.load(Ordering::Relaxed);
        while n > 0 {
            match self.in_flight.compare_exchange_weak(
                n,
                n - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(cur) => n = cur,
            }
        }
        if failed {
            self.errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn snapshot(&self, meta: &Meta, now: u64) -> Snapshot {
        Snapshot {
            pid: meta.pid,
            started_at: meta.started_at,
            updated_at: now,
            detached: meta.detached,
            device: meta.device.clone(),
            conn: lock(&self.conn).clone(),
            last_error: lock(&self.last_error).clone(),
            pool: self.pool.load(Ordering::Relaxed),
            models: lock(&self.models).clone(),
            endpoints: lock(&self.endpoints).clone(),
            requests: self.requests.load(Ordering::Relaxed),
            in_flight: self.in_flight.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
            tokens: self
                .tokens_seen
                .load(Ordering::Relaxed)
                .then(|| self.tokens.load(Ordering::Relaxed)),
        }
    }
}

/// Fixed facts about this relay process.
#[derive(Clone)]
pub(super) struct Meta {
    pub pid: u32,
    pub started_at: u64,
    pub detached: bool,
    pub device: String,
}

/// Largest `"total_tokens": N` in `text`. Responses report usage once
/// (non-stream body, or the final SSE chunk), so the max is that request's
/// total.
pub(super) fn total_tokens(text: &str) -> Option<u64> {
    const KEY: &str = "\"total_tokens\"";
    let mut best = None;
    let mut rest = text;
    while let Some(i) = rest.find(KEY) {
        rest = &rest[i + KEY.len()..];
        let after = rest.trim_start().strip_prefix(':').map(str::trim_start);
        if let Some(num) = after {
            let digits: String = num.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = digits.parse::<u64>() {
                best = Some(best.map_or(n, |b: u64| b.max(n)));
            }
        }
    }
    best
}

// ---------------------------------------------------------------------------
// Ticker + live screen
// ---------------------------------------------------------------------------

/// Whether the menu would draw a full screen here. A dumb terminal, `ANYR_TUI=0`,
/// or a window under 28 by 8 gets the line driver and must not take the screen.
pub(super) fn live_screen_fits(
    env: &std::collections::BTreeMap<String, String>,
    cols: usize,
    rows: usize,
) -> bool {
    crate::term::Caps::detect(env, true, cols, rows).driver == crate::term::Driver::Fullscreen
}

fn window_size(env: &std::collections::BTreeMap<String, String>) -> (usize, usize) {
    #[cfg(feature = "native")]
    if let Ok((cols, rows)) = crossterm::terminal::size() {
        if cols > 0 && rows > 0 {
            return (cols as usize, rows as usize);
        }
    }
    let n = |key: &str, default: usize| {
        env.get(key)
            .and_then(|s| s.trim().parse().ok())
            .filter(|n: &usize| *n > 0)
            .unwrap_or(default)
    };
    (n("COLUMNS", 80), n("LINES", 24))
}

/// Whether `start` should take over the terminal with the live screen.
pub(super) fn wants_live_screen(
    quiet: bool,
    detached: bool,
    env: &std::collections::BTreeMap<String, String>,
) -> bool {
    if quiet || detached {
        return false;
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return false;
    }
    let (cols, rows) = window_size(env);
    live_screen_fits(env, cols, rows)
}

const ENTER_SCREEN: &str = "\x1b[?1049h\x1b[?25l";
const LEAVE_SCREEN: &str = "\x1b[?25h\x1b[?1049l";

fn leave_screen() {
    use std::io::Write as _;
    let _ = crossterm::terminal::disable_raw_mode();
    let mut out = std::io::stdout();
    let _ = out.write_all(LEAVE_SCREEN.as_bytes());
    let _ = out.flush();
}

/// Background work for one relay run: refresh the state file every second,
/// redraw the live screen, and (live only) read keys.
pub(super) struct Ticker {
    done: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
    live: bool,
}

/// What the `p` key needs to persist and push the pool change.
pub(super) type PoolToggle = Box<dyn Fn(bool) + Send>;

impl Ticker {
    pub fn start(
        stats: Arc<Stats>,
        meta: Meta,
        paths: Paths,
        live: bool,
        follow_pool_pref: bool,
        on_pool: PoolToggle,
    ) -> Ticker {
        let done = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();
        if live {
            LIVE.store(true, Ordering::Relaxed);
            let prev = std::panic::take_hook();
            // Release builds abort on panic, so no Drop runs: restore the
            // terminal from the hook instead.
            std::panic::set_hook(Box::new(move |info| {
                leave_screen();
                prev(info);
            }));
            #[cfg(unix)]
            unsafe {
                let mut t: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(libc::STDIN_FILENO, &mut t) == 0 {
                    let _ = SAVED_TERMIOS.set(t);
                }
            }
            let _ = crate::term::enter_raw_mode();
            print!("{ENTER_SCREEN}");
            let (stats_k, done_k) = (Arc::clone(&stats), Arc::clone(&done));
            handles.push(std::thread::spawn(move || {
                read_keys(&stats_k, &done_k, &on_pool)
            }));
        }
        let done_t = Arc::clone(&done);
        handles.push(std::thread::spawn(move || {
            let mut tick: u64 = 0;
            loop {
                let finished = done_t.load(Ordering::SeqCst);
                // `relay pool on|off` from another terminal shows up here.
                if follow_pool_pref && tick.is_multiple_of(4) {
                    if let Some(on) = state::load_prefs(&paths).pool {
                        stats.pool.store(on, Ordering::Relaxed);
                    }
                }
                let snap = stats.snapshot(&meta, state::now_secs());
                if tick.is_multiple_of(2) || finished {
                    let _ = state::write_snapshot(&paths, &snap);
                }
                if live && !finished {
                    draw(&snap);
                }
                if finished {
                    return;
                }
                tick += 1;
                std::thread::sleep(Duration::from_millis(500));
            }
        }));
        Ticker {
            done,
            handles,
            live,
        }
    }

    /// Stop the threads, write the final snapshot and give the terminal back.
    pub fn finish(self) {
        self.done.store(true, Ordering::SeqCst);
        for h in self.handles {
            let _ = h.join();
        }
        if self.live {
            LIVE.store(false, Ordering::Relaxed);
            leave_screen();
        }
    }
}

/// Keep the status block on a short window. Writing every line scrolls the
/// header off the top, and the two builds then show different rows. The last
/// row stays empty: a frame ends in a line break.
fn clip_to_rows(body: &str, rows: usize) -> String {
    let rows = rows.saturating_sub(1);
    if rows == 0 {
        return body.to_string();
    }
    let lines: Vec<&str> = body.lines().collect();
    if lines.len() <= rows {
        return body.to_string();
    }
    lines[..rows].join("\n")
}

fn draw(s: &Snapshot) {
    use std::io::Write as _;
    let p = Paint(crate::term::color_enabled());
    let rows = crossterm::terminal::size()
        .ok()
        .map(|(_, r)| r as usize)
        .unwrap_or(0);
    let body = clip_to_rows(
        &(view::render_running(s, state::now_secs(), p) + &view::render_live_footer(&events(), p)),
        rows,
    );
    // Raw mode: the shared writer ends each line in `\r\n` and cuts it to
    // the width, so nothing wraps.
    let width = crossterm::terminal::size().ok().map(|(w, _)| w as usize);
    let frame = format!("\x1b[H\x1b[J{}", crate::term::raw_frame_bytes(&body, width));
    let mut out = std::io::stdout();
    let _ = out.write_all(frame.as_bytes());
    let _ = out.flush();
}

fn read_keys(stats: &Stats, done: &AtomicBool, on_pool: &PoolToggle) {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    while !done.load(Ordering::SeqCst) {
        if !event::poll(KEY_POLL).unwrap_or(false) {
            continue;
        }
        let Ok(Event::Key(k)) = event::read() else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        match k.code {
            // Raw mode turns Ctrl-C into a key, not SIGINT.
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                if stop_requested() != 0 {
                    leave_screen();
                    kill_children();
                    std::process::exit(130);
                }
                request_stop(STOP_INT);
            }
            KeyCode::Char('q') | KeyCode::Esc => request_stop(STOP_QUIT),
            KeyCode::Char('r') => {
                request_rescan();
                log("rescanning local servers");
            }
            KeyCode::Char('p') => {
                let on = !stats.pool.load(Ordering::Relaxed);
                stats.pool.store(on, Ordering::Relaxed);
                on_pool(on);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_counter_reads_usage_from_bodies_and_sse() {
        let body =
            r#"{"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":7,"total_tokens":12}}"#;
        assert_eq!(total_tokens(body), Some(12));
        let sse = "data: {\"usage\": {\"total_tokens\" : 40}}\n\ndata: [DONE]\n";
        assert_eq!(total_tokens(sse), Some(40));
        // WHY: fm serve may never report usage; that must read as unknown,
        // not as zero tokens.
        assert_eq!(total_tokens(r#"{"choices":[]}"#), None);
    }

    #[test]
    fn stats_snapshot_counts_and_reports_unknown_tokens() {
        let s = Stats::default();
        let meta = Meta {
            pid: 1,
            started_at: 0,
            detached: false,
            device: "d".into(),
        };
        assert_eq!(s.snapshot(&meta, 5).tokens, None);
        s.requests.fetch_add(2, Ordering::Relaxed);
        s.in_flight.fetch_add(2, Ordering::Relaxed);
        s.finish_request(false);
        s.finish_request(true);
        s.finish_request(true); // never underflows
        s.add_tokens(30);
        let snap = s.snapshot(&meta, 5);
        assert_eq!((snap.requests, snap.in_flight, snap.errors), (2, 0, 2));
        assert_eq!(snap.tokens, Some(30));
    }

    #[test]
    fn live_screen_never_runs_quiet_detached_or_on_a_dumb_terminal() {
        let empty = std::collections::BTreeMap::new();
        assert!(!wants_live_screen(true, false, &empty));
        assert!(!wants_live_screen(false, true, &empty));
        let mut dumb = std::collections::BTreeMap::new();
        dumb.insert("TERM".into(), "dumb".into());
        assert!(!live_screen_fits(&dumb, 80, 24));
        let mut term = std::collections::BTreeMap::new();
        term.insert("TERM".into(), "xterm-256color".into());
        // The menu's line driver: under 28 columns or 8 rows.
        assert!(!live_screen_fits(&term, 20, 6));
        assert!(live_screen_fits(&term, 80, 24));
    }
}
