//! Ratatui widgets + ANSI-free plain frames for dump / tests.
//!
//! Every screen draws from the top-left as plain text: `label  value` status
//! rows, one thin line, the list, and a one-line key hint. No frame, no
//! backdrop, no logo, no centering. All plain_* dumps stay ANSI-free for CI
//! and show the same lines the live screen draws.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use ratatui::Frame;

use super::state::PickerState;
use super::table::{self, PickTable};
use super::theme;
use crate::term::{text_width, truncate, GlyphSet, Styled, Tone};

/// The thin line under the status rows is never wider than this.
const RULE_MAX: usize = 60;

/// Plain dumps never lay out narrower than this.
const DUMP_MIN_COLS: usize = 20;

fn rule_text(width: usize) -> String {
    "─".repeat(width.min(RULE_MAX))
}

fn rule(width: u16, set: GlyphSet) -> Paragraph<'static> {
    let line = set.glyphs().rule.repeat((width as usize).min(RULE_MAX));
    Paragraph::new(Span::styled(line, theme::muted()))
}

/// A table spans its window, so its line does too.
fn table_rule(width: u16, set: GlyphSet) -> Paragraph<'static> {
    Paragraph::new(Span::styled(
        set.glyphs().rule.repeat(width as usize),
        theme::muted(),
    ))
}

/// The search box's lead and its cursor block.
fn search_marks(set: GlyphSet) -> (&'static str, &'static str) {
    match set {
        GlyphSet::Unicode => ("⌕ ", "█"),
        GlyphSet::Ascii => ("/ ", "_"),
    }
}

/// The list's cursor column: the glyph and a space, or two spaces.
fn cursor_col(selected: bool, set: GlyphSet) -> String {
    if selected {
        format!("{} ", set.glyphs().cursor)
    } else {
        "  ".into()
    }
}

/// Turn what is left of Unicode in a drawn frame into ASCII, one column for
/// one column, so a terminal that cannot show it gets no stray bytes: the
/// `…` a cut adds, the `·` and `—` in a cell, a model name in another script.
pub fn asciify(buf: &mut Buffer) {
    for cell in &mut buf.content {
        if cell.symbol().is_ascii() {
            continue;
        }
        let ascii: String = cell
            .symbol()
            .chars()
            .filter(|c| text_width(&c.to_string()) > 0)
            .map(|c| match c {
                '…' => '.',
                '·' | '—' | '–' | '─' => '-',
                _ => '?',
            })
            .collect();
        cell.set_symbol(&ascii);
    }
}

fn hint(text: &str, width: u16) -> Paragraph<'static> {
    Paragraph::new(Span::styled(truncate(text, width as usize), theme::muted()))
}

fn header_style(state: &PickerState) -> ratatui::style::Style {
    if state.header_warn {
        theme::warn()
    } else {
        theme::muted()
    }
}

fn title_line(title: &str) -> Line<'static> {
    Line::from(Span::styled(title.to_string(), theme::title()))
}

/// Stack `rows` heights down `area`; row `grow` also takes the spare
/// height. On a short screen it keeps its own height first and the other
/// rows share what is left, top down.
fn split(area: Rect, rows: &[u16], grow: usize) -> Vec<Rect> {
    let fixed = rows.iter().sum::<u16>() - rows[grow];
    let list = area
        .height
        .saturating_sub(fixed)
        .max(rows[grow])
        .min(area.height);
    let mut left = area.height - list;
    let mut y = area.y;
    rows.iter()
        .enumerate()
        .map(|(i, &h)| {
            let height = if i == grow { list } else { h.min(left) };
            if i != grow {
                left -= height;
            }
            let row = Rect { y, height, ..area };
            y += height;
            row
        })
        .collect()
}

// Picker: title, header, search, line, list, gap, hint.
const PK_HEAD: usize = 0;
const PK_SEARCH: usize = 1;
const PK_RULE: usize = 2;
const PK_LIST: usize = 3;
const PK_HINT: usize = 5;

fn picker_chunks(area: Rect, state: &PickerState) -> Vec<Rect> {
    split(
        area,
        &[1 + state.header.len() as u16, 1, 1, 1, 1, 1],
        PK_LIST,
    )
}

pub fn render_picker(frame: &mut Frame, state: &PickerState) {
    render_picker_in(frame, state, GlyphSet::Unicode);
}

/// `render_picker` with the glyphs this terminal can show.
pub fn render_picker_in(frame: &mut Frame, state: &PickerState, set: GlyphSet) {
    if let Some(t) = &state.table {
        return render_table_picker(frame, state, t, set);
    }
    let area = frame.area();
    let chunks = picker_chunks(area, state);
    let width = area.width as usize;

    let mut head = vec![title_line(&state.title)];
    for h in &state.header {
        head.push(Line::from(Span::styled(
            truncate(h, width),
            header_style(state),
        )));
    }
    frame.render_widget(Paragraph::new(head), chunks[PK_HEAD]);

    let (lead, block) = search_marks(set);
    let search = Paragraph::new(Line::from(vec![
        Span::styled(lead, theme::accent()),
        Span::styled(state.query.clone(), theme::white()),
        Span::styled(block, theme::accent()),
    ]));
    frame.render_widget(search, chunks[PK_SEARCH]);
    frame.render_widget(rule(area.width, set), chunks[PK_RULE]);

    let filtered = state.filtered();
    let mut items: Vec<ListItem> = Vec::new();
    if filtered.is_empty() {
        items.push(ListItem::new(Span::styled("  no matches", theme::muted())));
    }
    items.extend(filtered.iter().enumerate().map(|(i, (_, label))| {
        let selected = i == state.cursor;
        let icon = match set {
            GlyphSet::Unicode => item_icon(label),
            GlyphSet::Ascii if item_icon(label).is_empty() => "",
            GlyphSet::Ascii => "> ",
        };
        let room = width.saturating_sub(2 + text_width(icon));
        ListItem::new(Line::from(vec![
            Span::styled(cursor_col(selected, set), theme::accent()),
            Span::styled(icon, item_icon_style(label)),
            Span::styled(
                truncate(label, room),
                if selected {
                    theme::selected()
                } else {
                    theme::white()
                },
            ),
        ]))
    }));
    let mut list_state = ListState::default()
        .with_selected((!filtered.is_empty()).then(|| state.cursor.min(filtered.len() - 1)));
    frame.render_stateful_widget(List::new(items), chunks[PK_LIST], &mut list_state);
    frame.render_widget(hint(state.hint_in(width, set), area.width), chunks[PK_HINT]);
}

// Table picker: title, header, search, line, column titles, list, gap, then
// detail, gap and legend when the terminal is tall enough, then keys.
const TB_SEARCH: usize = 1;
const TB_RULE: usize = 2;
const TB_COLS: usize = 3;
const TB_LIST: usize = 4;
const TB_DETAIL: usize = 6;
const TB_LEGEND: usize = 8;
/// The list keeps at least this many rows before the detail block hides.
const TB_LIST_MIN: u16 = 5;

fn detail_height(t: &PickTable) -> u16 {
    t.details.iter().map(Vec::len).max().unwrap_or(0) as u16
}

/// Layout rects, and whether the detail block and legend fit.
fn table_chunks(area: Rect, state: &PickerState, t: &PickTable) -> (Vec<Rect>, bool) {
    let head = 1 + state.header.len() as u16;
    let full = [head, 1, 1, 1, TB_LIST_MIN, 1, detail_height(t), 1, 1, 1];
    if area.height >= full.iter().sum::<u16>() {
        (split(area, &full, TB_LIST), true)
    } else {
        (split(area, &[head, 1, 1, 1, 1, 1, 1], TB_LIST), false)
    }
}

/// First filtered row on screen, rows shown, and whether more sit below.
fn table_window(state: &PickerState, rows: usize) -> (usize, usize, bool) {
    let n = state.filtered().len();
    if n <= rows {
        return (0, n, false);
    }
    let (start, vis) = palette_window(state.cursor, n, rows.saturating_sub(1).max(1));
    (start, vis, start + vis < n)
}

fn styled_line(styled: &Styled) -> Line<'static> {
    Line::from(
        styled
            .iter()
            .map(|(text, tone)| Span::styled(text.clone(), tone_style(*tone)))
            .collect::<Vec<_>>(),
    )
}

fn render_table_picker(frame: &mut Frame, state: &PickerState, t: &PickTable, set: GlyphSet) {
    let area = frame.area();
    let width = area.width as usize;
    let (chunks, detail) = table_chunks(area, state, t);

    let mut head = vec![title_line(&state.title)];
    for h in &state.header {
        head.push(Line::from(Span::styled(
            truncate(h, width),
            header_style(state),
        )));
    }
    frame.render_widget(Paragraph::new(head), chunks[0]);

    let (lead, block) = search_marks(set);
    let mut search = vec![Span::styled(lead, theme::accent())];
    if state.query.is_empty() {
        search.push(Span::styled(block, theme::accent()));
        search.push(Span::styled(" type to search", theme::muted()));
    } else {
        search.push(Span::styled(state.query.clone(), theme::white()));
        search.push(Span::styled(block, theme::accent()));
    }
    frame.render_widget(Paragraph::new(Line::from(search)), chunks[TB_SEARCH]);
    frame.render_widget(table_rule(area.width, set), chunks[TB_RULE]);

    let widths = table::layout(t, width);
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate(&format!("  {}", table::header(t, &widths)), width),
            theme::muted(),
        )),
        chunks[TB_COLS],
    );

    let filtered = state.filtered();
    let list = chunks[TB_LIST];
    let mut lines: Vec<Line> = Vec::new();
    if filtered.is_empty() {
        lines.push(Line::from(Span::styled("  no matches", theme::muted())));
    }
    let (start, vis, more) = table_window(state, list.height as usize);
    for (i, (item, _)) in filtered.iter().enumerate().skip(start).take(vis) {
        let selected = i == state.cursor;
        let mut spans = vec![Span::styled(cursor_col(selected, set), theme::accent())];
        for (n, (text, tone)) in table::row(t, *item, &widths).into_iter().enumerate() {
            let style = match (n, selected) {
                (0, true) => theme::selected(),
                (0, false) => theme::white(),
                (_, true) => theme::on_selected(tone_style(tone)),
                (_, false) => tone_style(tone),
            };
            spans.push(Span::styled(text, style));
        }
        lines.push(Line::from(spans));
    }
    if more {
        lines.push(Line::from(Span::styled(
            format!("  {} more below", set.glyphs().down),
            theme::muted(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), list);

    if detail {
        let current = filtered.get(state.cursor).map(|(i, _)| *i);
        let rows: Vec<Line> = current
            .and_then(|i| t.details.get(i))
            .into_iter()
            .flatten()
            .map(|l| styled_line(&table::fit(l, width)))
            .collect();
        frame.render_widget(Paragraph::new(rows), chunks[TB_DETAIL]);
        frame.render_widget(
            Paragraph::new(styled_line(&table::fit(&t.legend, width))),
            chunks[TB_LEGEND],
        );
    }
    frame.render_widget(
        hint(state.hint_in(width, set), area.width),
        chunks[chunks.len() - 1],
    );
}

fn dump_width(cols: usize) -> usize {
    cols.max(DUMP_MIN_COLS)
}

/// ANSI-free plain frame for `--dump-tui` and unit tests.
pub fn plain_picker_lines(state: &PickerState, cols: usize) -> Vec<String> {
    if let Some(t) = &state.table {
        return plain_table_picker_lines(state, t, cols);
    }
    let width = dump_width(cols);
    let mut lines = vec![truncate(&state.title, width)];
    for h in &state.header {
        lines.push(truncate(h, width));
    }
    lines.push(truncate(&format!("search: {}", state.query), width));
    lines.push(rule_text(width));
    let filtered = state.filtered();
    if filtered.is_empty() {
        lines.push(truncate("  (no matches)", width));
    } else {
        for (i, (_, label)) in filtered.iter().enumerate() {
            let marker = if i == state.cursor { "❯" } else { " " };
            lines.push(truncate(&format!("{marker} {label}"), width));
        }
    }
    lines.push(String::new());
    lines.push(truncate(state.hint(width), width));
    lines
}

fn plain_table_picker_lines(state: &PickerState, t: &PickTable, cols: usize) -> Vec<String> {
    let width = dump_width(cols);
    let mut lines = vec![truncate(&state.title, width)];
    for h in &state.header {
        lines.push(truncate(h, width));
    }
    lines.push(truncate(&format!("search: {}", state.query), width));
    lines.push("─".repeat(width));
    let widths = table::layout(t, width);
    lines.push(truncate(&format!("  {}", table::header(t, &widths)), width));
    let filtered = state.filtered();
    if filtered.is_empty() {
        lines.push(truncate("  no matches", width));
    }
    for (i, (item, _)) in filtered.iter().enumerate() {
        let marker = if i == state.cursor { "❯" } else { " " };
        let row = table::plain(&table::row(t, *item, &widths));
        lines.push(format!("{marker} {}", row.trim_end()));
    }
    lines.push(String::new());
    if let Some((item, _)) = filtered.get(state.cursor) {
        for l in t.details.get(*item).into_iter().flatten() {
            lines.push(table::plain(&table::fit(l, width)));
        }
        lines.push(String::new());
    }
    lines.push(table::plain(&table::fit(&t.legend, width)));
    lines.push(truncate(state.hint(width), width));
    lines
}

/// Rows a numbered list shows at once; the rest is reached by typing.
pub const NUMBERED_ROWS: usize = 20;

/// The picker as numbered lines, for a terminal that takes no cursor moves:
/// the title, the header, one numbered row per match (the cursor row marked),
/// and what to type. ASCII under `GlyphSet::Ascii`.
pub fn numbered_lines(state: &PickerState, set: GlyphSet, cols: usize) -> Vec<String> {
    let width = dump_width(cols);
    let g = set.glyphs();
    let mut lines = vec![truncate(&state.title, width)];
    for h in &state.header {
        lines.push(truncate(h, width));
    }
    if !state.query.is_empty() {
        lines.push(format!("search: {}", state.query));
    }
    let filtered = state.filtered();
    let widths = state.table.as_ref().map(|t| table::layout(t, width));
    if let (Some(t), Some(w)) = (&state.table, &widths) {
        lines.push(truncate(&format!("      {}", table::header(t, w)), width));
    }
    if filtered.is_empty() {
        lines.push("  no matches".into());
    }
    for (n, (item, label)) in filtered.iter().enumerate().take(NUMBERED_ROWS) {
        let marker = if n == state.cursor { g.cursor } else { " " };
        let text = match (&state.table, &widths) {
            (Some(t), Some(w)) => table::plain(&table::row(t, *item, w))
                .trim_end()
                .to_string(),
            _ => (*label).to_string(),
        };
        lines.push(truncate(&format!("{marker}{:>3}. {text}", n + 1), width));
    }
    if filtered.len() > NUMBERED_ROWS {
        lines.push(format!(
            "  {} more{} type text to narrow the list",
            filtered.len() - NUMBERED_ROWS,
            g.dots
        ));
    }
    lines.into_iter().map(|l| set.fold(&l)).collect()
}

pub fn plain_picker_frame(state: &PickerState, cols: usize) -> String {
    let mut lines = plain_picker_lines(state, cols);
    lines.push(String::new());
    lines.join("\n")
}

/// Geometric row prefix (› for launch rows). No emoji.
pub fn item_icon(label: &str) -> &'static str {
    let l = label.to_ascii_lowercase();
    let stem = l.trim_end_matches('…').trim();
    if label.starts_with("Launch")
        || stem == "agent"
        || crate::agents::IDS.contains(&stem)
        || l.contains("claude")
        || l.contains("codex")
    {
        "› "
    } else {
        ""
    }
}

fn item_icon_style(label: &str) -> ratatui::style::Style {
    let l = label.to_ascii_lowercase();
    if label.starts_with("Launch") {
        theme::success()
    } else if l.contains("quit") || l.contains("done") {
        theme::muted()
    } else if l.contains("credit") {
        theme::model()
    } else {
        theme::accent()
    }
}

fn palette_window(cursor: usize, n: usize, max: usize) -> (usize, usize) {
    if n == 0 {
        return (0, 0);
    }
    let vis = n.min(max.max(1));
    let cursor = cursor.min(n - 1);
    let start = if n <= vis {
        0
    } else {
        cursor.saturating_sub(vis - 1).min(n - vis)
    };
    (start, vis)
}

fn tone_style(tone: Tone) -> ratatui::style::Style {
    match tone {
        Tone::Normal => theme::white(),
        Tone::Good => theme::success(),
        Tone::Model => theme::model(),
        Tone::Warn => theme::warn(),
        Tone::Muted => theme::muted(),
        Tone::Brand => theme::brand(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every dumped line starts near column 0 and fits the width: the
    /// owner's plain top-left rule, with no frame characters.
    fn assert_plain(frame: &str, cols: usize) {
        assert!(!frame.contains('\u{1b}'), "must be ANSI-free: {frame}");
        for line in frame.lines() {
            assert!(
                text_width(line) <= cols,
                "line wider than {cols}: {line:?}\n{frame}"
            );
            let indent = line.chars().take_while(|c| *c == ' ').count();
            assert!(indent <= 4, "indented {indent}: {line:?}\n{frame}");
            for c in ['╭', '╮', '╰', '╯', '│', '├', '┤'] {
                assert!(!line.contains(c), "frame char {c} in {line:?}");
            }
        }
    }

    #[test]
    fn the_list_row_takes_the_spare_height_and_keeps_its_own_on_a_short_screen() {
        // WHY: the picker list grows with the terminal while every other row
        // keeps its height; a short screen still shows a list row, and no row
        // draws past the area.
        let area = Rect::new(0, 2, 80, 10);
        let heights = |rows: Vec<Rect>| rows.iter().map(|r| (r.y, r.height)).collect::<Vec<_>>();
        assert_eq!(
            heights(split(area, &[2, 1, 1, 1, 1], 2)),
            [(2, 2), (4, 1), (5, 5), (10, 1), (11, 1)],
        );
        assert_eq!(
            heights(split(Rect::new(0, 0, 80, 3), &[2, 1, 1, 1], 2)),
            [(0, 2), (2, 0), (2, 1), (3, 0)],
        );
    }

    #[test]
    fn pickers_draw_at_every_short_height() {
        use crate::term::Tone;
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let cell = |t: &str| Some(vec![(t.to_string(), Tone::Normal)]);
        let plain = PickerState::new("Model", vec!["a".into(), "b".into()], Some(0));
        let mut tabled = plain.clone();
        tabled.table = Some(PickTable {
            columns: vec![table::Column {
                title: "model",
                align: table::Align::Left,
                drop_rank: 0,
            }],
            cells: vec![vec![cell("a")], vec![cell("b")]],
            details: vec![vec![vec![("detail".into(), Tone::Normal)]]; 2],
            legend: Styled::new(),
        });
        for state in [plain, tabled] {
            for rows in 0..16 {
                let mut term = Terminal::new(TestBackend::new(40, rows)).unwrap();
                term.draw(|f| render_picker(f, &state)).unwrap();
            }
        }
    }

    fn screen(state: &PickerState, cols: u16, rows: u16) -> String {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut term = Terminal::new(TestBackend::new(cols, rows)).unwrap();
        term.draw(|f| render_picker(f, state)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..rows)
            .map(|y| {
                (0..cols)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_search_with_no_match_says_so_in_both_pickers() {
        // WHY: a filter that matched nothing drew a blank list.
        let mut plain = PickerState::new("Account", vec!["default".into(), "work".into()], Some(0));
        plain.query = "zzz".into();
        assert!(
            screen(&plain, 50, 10).contains("no matches"),
            "{}",
            screen(&plain, 50, 10)
        );
        let mut tabled = plain.clone();
        tabled.table = Some(PickTable {
            columns: vec![table::Column {
                title: "model",
                align: table::Align::Left,
                drop_rank: 0,
            }],
            cells: vec![vec![None], vec![None]],
            details: vec![vec![], vec![]],
            legend: Styled::new(),
        });
        assert!(
            screen(&tabled, 50, 16).contains("no matches"),
            "{}",
            screen(&tabled, 50, 16)
        );
    }

    #[test]
    fn a_narrow_picker_cuts_its_keys_line_to_whole_keys_and_keeps_esc() {
        let state = PickerState::new("Model", vec!["a".into()], Some(0));
        for width in [24u16, 32, 40, 60, 100] {
            let shown = screen(&state, width, 8);
            let last = shown.lines().last().unwrap();
            assert!(last.ends_with("esc cancel"), "{width}: {last:?}");
            assert!(!last.contains('…'), "{width}: {last:?}");
        }
    }

    #[test]
    fn an_ascii_picker_draws_only_ascii() {
        // WHY: ANYR_ASCII and LANG=C drew ❯ ⌕ ─ █ ↓ in both pickers, so a
        // terminal that cannot show them got bytes it prints as garbage.
        let long: Vec<String> = (0..40).map(|i| format!("vendor/model-{i} · 1M")).collect();
        let mut tabled = PickerState::new("Model", long, Some(2));
        tabled.table = Some(PickTable {
            columns: vec![table::Column {
                title: "model",
                align: table::Align::Left,
                drop_rank: 0,
            }],
            cells: (0..40).map(|_| vec![None]).collect(),
            details: vec![vec![]; 40],
            legend: Styled::new(),
        });
        let plain = PickerState::new("Account", vec!["default · me@example.com".into()], Some(0));
        for state in [plain, tabled] {
            for (cols, rows) in [(100, 30), (40, 10)] {
                let mut term =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(cols, rows)).unwrap();
                term.draw(|f| {
                    render_picker_in(f, &state, GlyphSet::Ascii);
                    asciify(f.buffer_mut());
                })
                .unwrap();
                let shown: String = term
                    .backend()
                    .buffer()
                    .content()
                    .iter()
                    .map(|c| c.symbol())
                    .collect();
                assert!(shown.is_ascii(), "non-ASCII in the frame: {shown}");
                assert!(shown.contains("> ") && shown.contains("-----"), "{shown}");
            }
        }
    }

    #[test]
    fn a_numbered_picker_lists_numbers_and_no_cursor_moves() {
        // WHY: TERM=dumb opened a full-screen picker; a line terminal gets
        // numbered lines it can answer by typing.
        let state = PickerState::new(
            "Account for claude",
            vec![
                "default · me@example.com".into(),
                "work · w@example.com".into(),
            ],
            Some(1),
        )
        .with_header(vec!["applies only to this agent".into()]);
        let ascii = numbered_lines(&state, GlyphSet::Ascii, 80).join("\n");
        assert!(ascii.is_ascii(), "{ascii}");
        assert!(ascii.contains("  1. default - me@example.com"), "{ascii}");
        assert!(ascii.contains(">  2. work - w@example.com"), "{ascii}");
        assert!(!ascii.contains('\u{1b}'), "{ascii}");
        let unicode = numbered_lines(&state, GlyphSet::Unicode, 80).join("\n");
        assert!(unicode.contains("❯  2. work · w@example.com"), "{unicode}");
    }

    #[test]
    fn dump_picker_shows_search() {
        let mut state = PickerState::new("Model", vec!["a".into(), "b".into()], Some(0));
        state.query = "a".into();
        let frame = plain_picker_frame(&state, 80);
        assert!(frame.contains("search: a"));
        assert_plain(&frame, 80);
    }
}
