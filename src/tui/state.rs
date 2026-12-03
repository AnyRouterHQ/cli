//! Pure picker / launcher state. Drive with `apply()` in tests — no terminal I/O.

use super::keys::{self, Action};
use super::table::PickTable;
use crate::term::{rank_ids, GlyphSet};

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
    /// Draw the header lines as a warning instead of muted.
    pub header_warn: bool,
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
            header_warn: false,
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
        }
    }

    /// The keys line for a screen `width` columns wide.
    pub fn hint(&self, width: usize) -> &'static str {
        keys::hint(width)
    }

    /// `hint`, in the glyphs this terminal can show.
    pub fn hint_in(&self, width: usize, set: GlyphSet) -> &'static str {
        keys::hint_in(width, set)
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
}
