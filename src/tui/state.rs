//! Pure picker / launcher state. Drive with `apply()` in tests — no terminal I/O.

use super::keys::{hint_line, Action, Surface};
use super::table::PickTable;
use crate::term::rank_ids;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Selected(usize),
    Cancelled,
    Quit,
}

#[derive(Debug, Clone)]
pub struct PickerState {
    pub title: String,
    pub header: Vec<String>,
    pub items: Vec<String>,
    pub query: String,
    /// Index into the filtered list.
    pub cursor: usize,
    /// Original index pre-selected when query is empty.
    pub initial: Option<usize>,
    /// Aligned columns and a detail block per item; `items` stay the search keys.
    pub table: Option<PickTable>,
}

impl PickerState {
    pub fn new(title: impl Into<String>, items: Vec<String>, current: Option<usize>) -> Self {
        let cursor = current.unwrap_or(0).min(items.len().saturating_sub(1));
        Self {
            title: title.into(),
            header: Vec::new(),
            items,
            query: String::new(),
            cursor,
            initial: current,
            table: None,
        }
    }

    pub fn with_header(mut self, header: Vec<String>) -> Self {
        self.header = header;
        self
    }

    pub fn with_table(mut self, table: PickTable) -> Self {
        self.table = Some(table);
        self
    }

    pub fn surface(&self) -> Surface {
        Surface::Picker
    }

    pub fn filtered(&self) -> Vec<(usize, &str)> {
        if self.query.trim().is_empty() {
            return self
                .items
                .iter()
                .enumerate()
                .map(|(i, s)| (i, s.as_str()))
                .collect();
        }
        let ranked = rank_ids(&self.query, &self.items);
        ranked
            .into_iter()
            .filter_map(|id| {
                self.items
                    .iter()
                    .position(|s| s == &id)
                    .map(|i| (i, self.items[i].as_str()))
            })
            .collect()
    }

    pub fn apply(&mut self, action: Action) -> Outcome {
        match action {
            Action::Quit => Outcome::Quit,
            Action::Esc => Outcome::Cancelled,
            Action::Resize => Outcome::Continue,
            Action::Enter => {
                let filtered = self.filtered();
                if filtered.is_empty() {
                    return Outcome::Continue;
                }
                let idx = self.cursor.min(filtered.len() - 1);
                Outcome::Selected(filtered[idx].0)
            }
            Action::Up => {
                let n = self.filtered().len();
                if n > 0 {
                    self.cursor = if self.cursor == 0 {
                        n - 1
                    } else {
                        self.cursor - 1
                    };
                }
                Outcome::Continue
            }
            Action::Down => {
                let n = self.filtered().len();
                if n > 0 {
                    self.cursor = (self.cursor + 1) % n;
                }
                Outcome::Continue
            }
            Action::Backspace => {
                self.query.pop();
                self.cursor = 0;
                Outcome::Continue
            }
            Action::Char(c) => {
                if c.is_control() {
                    return Outcome::Continue;
                }
                self.query.push(c);
                self.cursor = 0;
                Outcome::Continue
            }
            Action::Unset | Action::NextTab | Action::PrevTab => Outcome::Continue,
        }
    }

    pub fn hint(&self) -> &'static str {
        self.table
            .as_ref()
            .map_or_else(|| hint_line(Surface::Picker), |t| t.keys)
    }
}

#[derive(Debug, Clone)]
pub struct MenuState {
    pub title: String,
    pub header: Vec<String>,
    pub items: Vec<String>,
    pub cursor: usize,
}

impl MenuState {
    pub fn new(title: impl Into<String>, header: Vec<String>, items: Vec<String>) -> Self {
        Self {
            title: title.into(),
            header,
            items,
            cursor: 0,
        }
    }

    pub fn surface(&self) -> Surface {
        Surface::Launcher
    }

    pub fn apply(&mut self, action: Action) -> Outcome {
        match action {
            Action::Quit | Action::Esc => Outcome::Quit,
            Action::Resize => Outcome::Continue,
            Action::Enter => {
                if self.items.is_empty() {
                    return Outcome::Quit;
                }
                Outcome::Selected(self.cursor.min(self.items.len() - 1))
            }
            Action::Up => {
                let n = self.items.len();
                if n > 0 {
                    self.cursor = if self.cursor == 0 {
                        n - 1
                    } else {
                        self.cursor - 1
                    };
                }
                Outcome::Continue
            }
            Action::Down => {
                let n = self.items.len();
                if n > 0 {
                    self.cursor = (self.cursor + 1) % n;
                }
                Outcome::Continue
            }
            Action::Backspace => Outcome::Continue,
            Action::Char(_) | Action::Unset | Action::NextTab | Action::PrevTab => {
                Outcome::Continue
            }
        }
    }

    pub fn hint(&self) -> &'static str {
        hint_line(Surface::Launcher)
    }
}

/// Color tone for a settings value — drives TUI color and dump annotations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Plain white value.
    Normal,
    /// Green — enabled / healthy.
    Good,
    /// Teal — a model id.
    Model,
    /// Orange — needs attention.
    Warn,
    /// Dim — unset / default.
    Muted,
}

/// One row of the settings screen: a section header, spacer, or editable entry.
#[derive(Debug, Clone)]
pub enum SettingRow {
    Section(String),
    /// Blank line between sections — not selectable.
    Gap,
    Entry {
        label: String,
        value: String,
        tone: Tone,
    },
}

impl SettingRow {
    pub fn selectable(&self) -> bool {
        matches!(self, SettingRow::Entry { .. })
    }
}

/// What the settings screen wants the caller to do after a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsOutcome {
    Stay,
    /// Edit the entry at the given row index.
    Edit(usize),
    /// Reset the entry at the given row index to its default (`x`).
    Reset(usize),
    NextTab,
    PrevTab,
    GotoTab(usize),
    Close,
}

/// Cursor-style settings screen: grouped rows, right-aligned current values.
pub struct SettingsState {
    pub title: String,
    pub header: Vec<String>,
    pub rows: Vec<SettingRow>,
    /// Cursor index into `rows`; always points at an Entry.
    pub cursor: usize,
    pub tabs: Vec<String>,
    pub tab: usize,
}

impl SettingsState {
    pub fn new(title: impl Into<String>, header: Vec<String>, rows: Vec<SettingRow>) -> Self {
        let mut state = Self {
            title: title.into(),
            header,
            rows,
            cursor: 0,
            tabs: Vec::new(),
            tab: 0,
        };
        state.cursor = state.rows.iter().position(|r| r.selectable()).unwrap_or(0);
        state
    }

    pub fn with_tabs(mut self, tabs: Vec<String>, tab: usize) -> Self {
        self.tab = if tabs.is_empty() {
            0
        } else {
            tab.min(tabs.len() - 1)
        };
        self.tabs = tabs;
        self
    }

    /// Indices of selectable (Entry) rows.
    pub fn entries(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.selectable())
            .map(|(i, _)| i)
            .collect()
    }

    pub fn apply(&mut self, action: Action) -> SettingsOutcome {
        let entries = self.entries();
        if entries.is_empty() {
            return match action {
                Action::Quit | Action::Esc => SettingsOutcome::Close,
                Action::NextTab => SettingsOutcome::NextTab,
                Action::PrevTab => SettingsOutcome::PrevTab,
                _ => SettingsOutcome::Stay,
            };
        }
        let pos = entries.iter().position(|i| *i == self.cursor).unwrap_or(0);
        match action {
            Action::Quit | Action::Esc => SettingsOutcome::Close,
            Action::Enter => SettingsOutcome::Edit(self.cursor),
            Action::Unset => SettingsOutcome::Reset(self.cursor),
            Action::NextTab => SettingsOutcome::NextTab,
            Action::PrevTab => SettingsOutcome::PrevTab,
            Action::Up => {
                let prev = if pos == 0 { entries.len() - 1 } else { pos - 1 };
                self.cursor = entries[prev];
                SettingsOutcome::Stay
            }
            Action::Down => {
                let next = (pos + 1) % entries.len();
                self.cursor = entries[next];
                SettingsOutcome::Stay
            }
            Action::Resize | Action::Backspace | Action::Char(_) => SettingsOutcome::Stay,
        }
    }

    pub fn hint(&self) -> &'static str {
        hint_line(Surface::Settings)
    }
}

/// Drive state with a scripted key sequence (unit / e2e, no TTY).
pub fn drive_picker(state: &mut PickerState, actions: &[Action]) -> Outcome {
    for action in actions {
        let out = state.apply(*action);
        if out != Outcome::Continue {
            return out;
        }
    }
    Outcome::Continue
}

/// One command-palette row: what it runs plus the metadata shown on the right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    /// Row title, e.g. "claude" or "model…".
    pub label: String,
    /// Right-side detail, e.g. the pinned model id or "config".
    pub detail: String,
    /// Group header shown above runs of same-group rows ("launch", "configure").
    pub group: String,
    /// The launcher action string handed back to `launcher_dispatch`.
    pub action: String,
}

impl PaletteEntry {
    pub fn new(
        label: impl Into<String>,
        detail: impl Into<String>,
        group: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
            group: group.into(),
            action: action.into(),
        }
    }
}

/// Command palette state: one input, fuzzy filter over every entry,
/// groups rendered only where they change. Same Outcome contract as Menu.
///
/// `focused_agent` is the hub for inline model/account/key rows: moving onto
/// a launch row selects that agent; moving onto configure rows keeps it so
/// LAUNCH stays visible while settings apply to the highlighted agent.
#[derive(Debug, Clone)]
pub struct PaletteState {
    pub header: Vec<String>,
    pub entries: Vec<PaletteEntry>,
    pub query: String,
    /// Index into the filtered list.
    pub cursor: usize,
    /// Coding-agent id whose model/account/key configure rows target.
    pub focused_agent: Option<String>,
}

impl PaletteState {
    pub fn new(header: Vec<String>, entries: Vec<PaletteEntry>) -> Self {
        let mut state = Self {
            header,
            entries,
            query: String::new(),
            cursor: 0,
            focused_agent: None,
        };
        state.sync_focus();
        state
    }

    pub fn surface(&self) -> Surface {
        Surface::Palette
    }

    /// Fuzzy-ranked matches against label + detail; order is stable when the
    /// query is empty so "launch" actions stay on top.
    pub fn filtered(&self) -> Vec<usize> {
        if self.query.trim().is_empty() {
            return (0..self.entries.len()).collect();
        }
        let haystacks: Vec<String> = self
            .entries
            .iter()
            .map(|e| format!("{} {}", e.label, e.detail))
            .collect();
        rank_ids(&self.query, &haystacks)
            .into_iter()
            .filter_map(|hay| haystacks.iter().position(|h| *h == hay))
            .collect()
    }

    /// Launch-row agent under the cursor, if any.
    pub fn cursor_launch_agent(&self) -> Option<String> {
        let filtered = self.filtered();
        if filtered.is_empty() {
            return None;
        }
        let idx = filtered[self.cursor.min(filtered.len() - 1)];
        launch_id_from_action(&self.entries[idx].action)
    }

    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor;
        self.sync_focus();
    }

    /// Follow the cursor onto a launch row; retarget configure rows in place
    /// so model/account/key never replace the launch list.
    pub fn sync_focus(&mut self) {
        if let Some(agent) = self.cursor_launch_agent() {
            self.focused_agent = Some(agent);
        } else if self.focused_agent.is_none() {
            self.focused_agent = self
                .entries
                .iter()
                .find_map(|e| launch_id_from_action(&e.action));
        }
        self.retarget_configure();
    }

    fn retarget_configure(&mut self) {
        let Some(agent) = self.focused_agent.clone() else {
            return;
        };
        // Launch-row detail already carries per-agent routing flags
        // (`exacto` / `tools` / `1M`). Read those so toggles do not copy
        // the previous agent's on/off when focus moves.
        let launch_detail = self
            .entries
            .iter()
            .find(|e| e.group == "launch" && e.label == agent)
            .map(|e| e.detail.clone())
            .unwrap_or_default();
        let exacto_on = launch_flag(&launch_detail, "exacto");
        let tools_on = launch_flag(&launch_detail, "tools");
        let ctx_on = launch_flag(&launch_detail, "1M");
        let group = format!("configure · {agent}");
        for entry in &mut self.entries {
            let Some(kind) = configure_kind(&entry.action, &entry.label) else {
                continue;
            };
            entry.group = group.clone();
            match kind {
                ConfigureKind::Model => {
                    entry.action = format!("Switch model {agent}");
                    entry.detail = format!("for {agent}");
                }
                ConfigureKind::Account => {
                    entry.action = format!("Switch account {agent}");
                    entry.detail = format!("for {agent}");
                }
                ConfigureKind::Exacto => {
                    entry.action = format!("Toggle exacto {agent}");
                    entry.detail =
                        format!("{} · for {agent}", if exacto_on { "on" } else { "off" });
                }
                ConfigureKind::Tools => {
                    entry.action = format!("Toggle tools {agent}");
                    entry.detail = format!("{} · for {agent}", if tools_on { "on" } else { "off" });
                }
                ConfigureKind::MinContext => {
                    entry.action = format!("Toggle 1m {agent}");
                    entry.detail = format!("{} · for {agent}", if ctx_on { "on" } else { "off" });
                }
            }
        }
    }

    pub fn apply(&mut self, action: Action) -> Outcome {
        match action {
            Action::Quit | Action::Esc => Outcome::Quit,
            Action::Resize => Outcome::Continue,
            Action::Enter => {
                let filtered = self.filtered();
                if filtered.is_empty() {
                    return Outcome::Continue;
                }
                let idx = self.cursor.min(filtered.len() - 1);
                Outcome::Selected(filtered[idx])
            }
            Action::Up => {
                let n = self.filtered().len();
                if n > 0 {
                    self.cursor = if self.cursor == 0 {
                        n - 1
                    } else {
                        self.cursor - 1
                    };
                    self.sync_focus();
                }
                Outcome::Continue
            }
            Action::Down => {
                let n = self.filtered().len();
                if n > 0 {
                    self.cursor = (self.cursor + 1) % n;
                    self.sync_focus();
                }
                Outcome::Continue
            }
            Action::Backspace => {
                self.query.pop();
                self.cursor = 0;
                self.sync_focus();
                Outcome::Continue
            }
            Action::Char(c) => {
                if c.is_control() {
                    return Outcome::Continue;
                }
                self.query.push(c);
                self.cursor = 0;
                self.sync_focus();
                Outcome::Continue
            }
            Action::Unset | Action::NextTab | Action::PrevTab => Outcome::Continue,
        }
    }

    pub fn hint(&self) -> &'static str {
        hint_line(Surface::Palette)
    }
}

fn launch_flag(detail: &str, flag: &str) -> bool {
    detail.split('·').any(|part| part.trim() == flag)
}

fn launch_id_from_action(action: &str) -> Option<String> {
    let rest = action.strip_prefix("Launch ")?.trim();
    if rest.is_empty() || rest == "coding agent…" {
        return None;
    }
    Some(rest.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigureKind {
    Model,
    Account,
    Exacto,
    Tools,
    MinContext,
}

/// model / account / routing toggles — inline home-TUI switches.
fn configure_kind(action: &str, label: &str) -> Option<ConfigureKind> {
    let a = action.to_ascii_lowercase();
    let l = label.to_ascii_lowercase();
    if a.starts_with("switch model") || l.starts_with("model") {
        Some(ConfigureKind::Model)
    } else if a.starts_with("switch account") || l.starts_with("account") {
        Some(ConfigureKind::Account)
    } else if a.starts_with("toggle exacto") || l.starts_with("exacto") {
        Some(ConfigureKind::Exacto)
    } else if a.starts_with("toggle tools") || l.starts_with("tools") {
        Some(ConfigureKind::Tools)
    } else if a.starts_with("toggle 1m") || l.starts_with("1m") {
        Some(ConfigureKind::MinContext)
    } else {
        None
    }
}

/// Drive palette state with a scripted key sequence (unit / e2e, no TTY).
pub fn drive_palette(state: &mut PaletteState, actions: &[Action]) -> Outcome {
    for action in actions {
        let out = state.apply(*action);
        if out != Outcome::Continue {
            return out;
        }
    }
    Outcome::Continue
}

pub fn drive_menu(state: &mut MenuState, actions: &[Action]) -> Outcome {
    for action in actions {
        let out = state.apply(*action);
        if out != Outcome::Continue {
            return out;
        }
    }
    Outcome::Continue
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_enter_selects_current() {
        let mut s = PickerState::new(
            "Pick",
            vec!["alpha".into(), "beta".into(), "gamma".into()],
            Some(1),
        );
        assert_eq!(s.apply(Action::Enter), Outcome::Selected(1));
    }

    #[test]
    fn picker_filter_narrows() {
        let mut s = PickerState::new(
            "Pick",
            vec![
                "openai/gpt".into(),
                "anthropic/claude".into(),
                "google/gemma".into(),
            ],
            Some(0),
        );
        s.apply(Action::Char('c'));
        s.apply(Action::Char('l'));
        assert_eq!(s.filtered().len(), 1);
        assert_eq!(s.apply(Action::Enter), Outcome::Selected(1));
    }

    #[test]
    fn picker_esc_cancels() {
        let mut s = PickerState::new("Pick", vec!["a".into()], Some(0));
        assert_eq!(s.apply(Action::Esc), Outcome::Cancelled);
    }

    #[test]
    fn picker_typeahead_selects_anyrouter_auto_preset() {
        let mut s = PickerState::new(
            "Default model",
            vec![
                "anyrouter/auto".into(),
                "stealth/ox-alpha  ·  1M".into(),
                "openai/gpt-5.4-mini".into(),
            ],
            Some(1),
        );
        for c in "anyrouter/auto".chars() {
            assert_eq!(s.apply(Action::Char(c)), Outcome::Continue);
        }
        assert_eq!(s.filtered()[0].1, "anyrouter/auto");
        assert_eq!(s.apply(Action::Enter), Outcome::Selected(0));
    }

    #[test]
    fn menu_wraps_and_selects() {
        let mut s = MenuState::new(
            "Menu",
            vec!["header".into()],
            vec!["one".into(), "two".into(), "three".into()],
        );
        s.apply(Action::Down);
        s.apply(Action::Down);
        s.apply(Action::Down);
        assert_eq!(s.cursor, 0);
        s.apply(Action::Up);
        assert_eq!(s.cursor, 2);
        assert_eq!(s.apply(Action::Enter), Outcome::Selected(2));
    }

    #[test]
    fn drive_menu_script() {
        let mut s = MenuState::new("M", vec![], vec!["a".into(), "b".into()]);
        let out = drive_menu(&mut s, &[Action::Down, Action::Enter]);
        assert_eq!(out, Outcome::Selected(1));
    }

    fn sample_settings() -> SettingsState {
        SettingsState::new(
            "Config",
            vec![],
            vec![
                SettingRow::Section("Account".into()),
                SettingRow::Entry {
                    label: "account".into(),
                    value: "duyet".into(),
                    tone: Tone::Normal,
                },
                SettingRow::Entry {
                    label: "api key".into(),
                    value: "sk-ar-v1-ab…wxyz".into(),
                    tone: Tone::Muted,
                },
                SettingRow::Gap,
                SettingRow::Section("Model".into()),
                SettingRow::Entry {
                    label: "default".into(),
                    value: "auto".into(),
                    tone: Tone::Model,
                },
            ],
        )
    }

    #[test]
    fn settings_cursor_skips_sections() {
        let mut s = sample_settings();
        // Cursor starts on the first Entry (row 1), never the Section (row 0).
        assert_eq!(s.cursor, 1);
        s.apply(Action::Down);
        assert_eq!(s.cursor, 2);
        s.apply(Action::Down);
        assert_eq!(s.cursor, 5); // skips Gap + Section
        s.apply(Action::Down); // wraps back to first entry
        assert_eq!(s.cursor, 1);
        s.apply(Action::Up); // wraps up to last entry
        assert_eq!(s.cursor, 5);
    }

    #[test]
    fn settings_edit_and_reset_report_row_index() {
        let mut s = sample_settings();
        s.cursor = 2;
        assert_eq!(s.apply(Action::Enter), SettingsOutcome::Edit(2));
        assert_eq!(s.apply(Action::Unset), SettingsOutcome::Reset(2));
        assert_eq!(s.apply(Action::Esc), SettingsOutcome::Close);
        assert_eq!(s.apply(Action::Quit), SettingsOutcome::Close);
        // Typing does nothing on a settings screen.
        assert_eq!(s.apply(Action::Char('a')), SettingsOutcome::Stay);
    }

    fn sample_palette() -> PaletteState {
        PaletteState::new(
            vec!["account  duyet".into()],
            vec![
                PaletteEntry::new("claude", "stealth/ox-alpha", "launch", "Launch claude"),
                PaletteEntry::new("opencode", "gpt-5.5", "launch", "Launch opencode"),
                PaletteEntry::new("model…", "switch sonnet alias", "configure", "Switch model"),
                PaletteEntry::new("quit", "", "configure", "Quit"),
            ],
        )
    }

    #[test]
    fn palette_empty_query_keeps_entry_order() {
        let s = sample_palette();
        let filtered = s.filtered();
        // Launch actions stay on top when the user hasn't typed anything.
        assert_eq!(filtered, vec![0, 1, 2, 3]);
    }

    #[test]
    fn palette_typing_ranks_and_enter_returns_action_index() {
        let mut s = sample_palette();
        for c in "cod".chars() {
            s.apply(Action::Char(c));
        }
        // OpenCode ranks first. model… may also match once focus retargets
        // its detail to "for opencode".
        assert_eq!(s.filtered()[0], 1);
        assert_eq!(s.apply(Action::Enter), Outcome::Selected(1));
    }

    #[test]
    fn palette_query_matches_detail_column_too() {
        let mut s = sample_palette();
        for c in "ox-alpha".chars() {
            s.apply(Action::Char(c));
        }
        // Model id lives on the launch row detail — still findable.
        assert_eq!(s.filtered(), vec![0]);
    }

    #[test]
    fn palette_q_is_a_search_char_esc_quits() {
        let mut s = sample_palette();
        s.apply(Action::Char('q'));
        assert_eq!(s.query, "q");
        // Matches both "claude" (subsequence) and the literal quit row.
        assert!(!s.filtered().is_empty());
        assert_eq!(s.apply(Action::Esc), Outcome::Quit);
    }

    #[test]
    fn palette_backspace_shrinks_query_and_resets_cursor() {
        let mut s = sample_palette();
        for c in "cod".chars() {
            s.apply(Action::Char(c));
        }
        assert_eq!(s.filtered()[0], 1);
        s.apply(Action::Backspace);
        assert_eq!(s.query, "co");
        assert_eq!(s.cursor, 0);
    }

    #[test]
    fn drive_palette_script_types_and_runs() {
        let mut s = sample_palette();
        let out = drive_palette(
            &mut s,
            &[
                Action::Char('c'),
                Action::Char('o'),
                Action::Char('d'),
                Action::Enter,
            ],
        );
        assert_eq!(out, Outcome::Selected(1));
    }

    #[test]
    fn palette_focus_starts_on_first_launch_agent() {
        let s = sample_palette();
        assert_eq!(s.focused_agent.as_deref(), Some("claude"));
        assert_eq!(s.entries[2].action, "Switch model claude");
        assert_eq!(s.entries[2].group, "configure · claude");
        assert_eq!(s.entries[2].detail, "for claude");
        // Launch list is still present — configure does not replace it.
        assert_eq!(s.entries[0].group, "launch");
        assert_eq!(s.entries[1].group, "launch");
    }

    #[test]
    fn palette_retargets_routing_toggles_without_dropping_launch() {
        let mut s = PaletteState::new(
            vec!["account  duyet".into()],
            vec![
                PaletteEntry::new(
                    "claude",
                    "anyrouter/auto  ·  exacto  ·  tools  ·  1M",
                    "launch",
                    "Launch claude",
                ),
                PaletteEntry::new("opencode", "anyrouter/free", "launch", "Launch opencode"),
                PaletteEntry::new(
                    "model…",
                    "for claude",
                    "configure · claude",
                    "Switch model claude",
                ),
                PaletteEntry::new(
                    "exacto",
                    "on · for claude",
                    "configure · claude",
                    "Toggle exacto claude",
                ),
                PaletteEntry::new(
                    "tools",
                    "on · for claude",
                    "configure · claude",
                    "Toggle tools claude",
                ),
                PaletteEntry::new(
                    "1M ctx",
                    "on · for claude",
                    "configure · claude",
                    "Toggle 1m claude",
                ),
            ],
        );
        assert!(s.entries.iter().any(|e| e.group == "launch"));
        assert!(s.entries.iter().any(|e| e.group.starts_with("configure")));
        let exacto = s.entries.iter().find(|e| e.label == "exacto").unwrap();
        assert_eq!(exacto.detail, "on · for claude");
        s.apply(Action::Down); // opencode — flags come from that agent's launch row
        assert_eq!(s.focused_agent.as_deref(), Some("opencode"));
        let exacto = s.entries.iter().find(|e| e.label == "exacto").unwrap();
        assert_eq!(exacto.action, "Toggle exacto opencode");
        assert_eq!(exacto.detail, "off · for opencode");
        let tools = s.entries.iter().find(|e| e.label == "tools").unwrap();
        assert_eq!(tools.detail, "off · for opencode");
        let ctx = s.entries.iter().find(|e| e.label == "1M ctx").unwrap();
        assert_eq!(ctx.detail, "off · for opencode");
        assert!(s.entries.iter().any(|e| e.action == "Launch claude"));
        assert!(s.entries.iter().any(|e| e.action == "Launch opencode"));
    }

    #[test]
    fn palette_moving_to_grok_retargets_model_without_dropping_launch() {
        let mut s = sample_palette();
        s.apply(Action::Down);
        assert_eq!(s.focused_agent.as_deref(), Some("opencode"));
        assert_eq!(s.entries[2].action, "Switch model opencode");
        assert!(s.entries.iter().any(|e| e.action == "Launch claude"));
        assert!(s.entries.iter().any(|e| e.action == "Launch opencode"));
        assert_eq!(s.entries[0].group, "launch");
    }

    #[test]
    fn palette_configure_row_keeps_highlighted_agent() {
        let mut s = sample_palette();
        s.apply(Action::Down); // opencode
        s.apply(Action::Down); // model…
        assert_eq!(s.focused_agent.as_deref(), Some("opencode"));
        assert_eq!(s.apply(Action::Enter), Outcome::Selected(2));
        assert_eq!(s.entries[2].action, "Switch model opencode");
    }
}
