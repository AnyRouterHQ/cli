//! Native interactive TUI — Ratatui + Crossterm.
//!
//! Public surface used by `commands.rs` / `onboard.rs`:
//!   * `pick` / `pick_with_header` — fuzzy list picker
//!   * `wants_dump` / `dump_*` — ANSI-free frames for CI (`--dump-tui`)

pub mod keys;
pub mod live;
#[cfg(unix)]
pub(crate) mod restore;
#[cfg(unix)]
pub(crate) use restore::give_back as give_back_terminal;
pub mod state;
pub mod table;
pub mod theme;
pub mod view;

use std::collections::BTreeMap;

use crate::parse::ParsedArgs;

pub use keys::Action;
pub use live::{dump_picker, is_interactive, run_picker_live, run_picker_ticking};
pub use state::{drive_picker, Outcome, PickerState};

/// Parse a tri-state boolean env var.
/// Returns `true` for "1"/"true"/"yes", `false` for "0"/"false"/"no"
/// (all case-insensitive), and `default` when unset or unrecognized.
pub fn bool_env(var: &str, env: &BTreeMap<String, String>, default: bool) -> bool {
    match env.get(var).map(|s| s.trim()) {
        Some(t) if t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("yes") => {
            true
        }
        Some(t) if t == "0" || t.eq_ignore_ascii_case("false") || t.eq_ignore_ascii_case("no") => {
            false
        }
        _ => default,
    }
}

pub fn wants_dump(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> bool {
    parsed.flag_true("dump-tui") || bool_env("ANYR_TUI_DUMP", env, false)
}

pub fn dump_cols(env: &BTreeMap<String, String>) -> usize {
    env.get("COLUMNS")
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n >= 20)
        .unwrap_or(80)
}

/// Interactive fuzzy picker. Returns the index into `items`, or `Err("Cancelled.")`.
pub fn pick(title: &str, items: &[String], current: Option<usize>) -> Result<usize, String> {
    pick_with_header(title, &[], items, current)
}

pub fn pick_with_header(
    title: &str,
    header: &[String],
    items: &[String],
    current: Option<usize>,
) -> Result<usize, String> {
    if items.is_empty() {
        return Err("Nothing to pick.".into());
    }
    let state = PickerState::new(title, items.to_vec(), current).with_header(header.to_vec());
    if !is_interactive() {
        return Err("Cancelled.".into());
    }
    match run_picker_live(state)? {
        Outcome::Selected(i) => Ok(i),
        Outcome::Cancelled | Outcome::Quit => Err("Cancelled.".into()),
        Outcome::Continue => Err("Cancelled.".into()),
    }
}

pub fn dump_pick(title: &str, items: &[String], current: Option<usize>, cols: usize) -> String {
    dump_picker(&PickerState::new(title, items.to_vec(), current), cols)
}

/// Picker over `items` (the search keys) drawn as aligned `table` rows.
pub fn pick_table(
    title: &str,
    items: &[String],
    table: table::PickTable,
    current: Option<usize>,
) -> Result<usize, String> {
    if items.is_empty() {
        return Err("Nothing to pick.".into());
    }
    if !is_interactive() {
        return Err("Cancelled.".into());
    }
    let state = PickerState::new(title, items.to_vec(), current).with_table(table);
    match run_picker_live(state)? {
        Outcome::Selected(i) => Ok(i),
        Outcome::Cancelled | Outcome::Quit | Outcome::Continue => Err("Cancelled.".into()),
    }
}

/// `pick_table` over a state whose list fills in while the picker is open:
/// `tick` returns true when it changed the state. Returns the index into the
/// state's items as they are when the pick is made.
pub fn pick_loading(
    state: &mut PickerState,
    tick: &mut dyn FnMut(&mut PickerState) -> bool,
) -> Result<usize, String> {
    if !is_interactive() {
        return Err("Cancelled.".into());
    }
    match run_picker_ticking(state, tick)? {
        Outcome::Selected(i) => Ok(i),
        Outcome::Cancelled | Outcome::Quit | Outcome::Continue => Err("Cancelled.".into()),
    }
}

pub fn dump_pick_table(
    title: &str,
    items: &[String],
    table: table::PickTable,
    current: Option<usize>,
    cols: usize,
) -> String {
    dump_picker(
        &PickerState::new(title, items.to_vec(), current).with_table(table),
        cols,
    )
}
