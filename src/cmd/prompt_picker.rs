//! Bare `anyr prompt`: the whole library in one screen. A list on the left, the
//! highlighted prompt on the right, a search box that filters as you type.
//!
//! One request loads the library, bodies included; every sort and every search
//! after that is local. Enter prints the prompt text on stdout, Ctrl-Y copies it.
//!
//! A person at the terminal is `stdin` and `stderr` on a terminal, not `stdout`:
//! in `anyr prompt | anyr chat` the screen is drawn on the terminal itself and
//! only the chosen text goes down the pipe, the way `fzf` works.

use std::collections::BTreeMap;
use std::io::IsTerminal;

use crossterm::event::{self, Event};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use serde_json::Value;

use crate::api::{get, rows, Ctx};
use crate::cmd::prompt::{cell_of, emit, printable, used};
use crate::parse::ParsedArgs;
use crate::term::{text_width, truncate, Driver, GlyphSet};
use crate::tui::keys::{KeyCode, KeyEvent};
use crate::tui::live::{picker_caps, translate_key, LiveTerminal};
use crate::tui::theme;

/// The server's page size limit: one request covers the library.
const PAGE: u32 = 100;
/// Pages to fetch at most, so a server that never stops cannot hold the command.
const MAX_PAGES: u32 = 20;
/// From this width the preview sits beside the list, not under it.
const SIDE_BY_SIDE: u16 = 88;
/// Preview text beyond this is never drawn, so a huge body costs no layout time.
const PREVIEW_CHARS: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sort {
    Trending,
    New,
    Top,
    Copied,
    Rated,
}

impl Sort {
    fn label(self) -> &'static str {
        match self {
            Sort::Trending => "Trending",
            Sort::New => "New",
            Sort::Top => "Top",
            Sort::Copied => "Copied",
            Sort::Rated => "Rated",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Item {
    pub(crate) id: String,
    title: String,
    category: String,
    author: String,
    pub(crate) body: String,
    /// Lower case title, slug, category, description, tags and body: what a word must be in.
    haystack: String,
    uses_week: Option<u64>,
    featured: bool,
    votes: i64,
    copies: u64,
    rating: f64,
    reviews: u64,
    created: String,
}

/// Text a stranger wrote, as one line.
fn line_of(v: &Value, key: &str) -> String {
    let raw = v.get(key).and_then(Value::as_str).unwrap_or_default();
    cell_of(raw)
}

fn item(v: &Value) -> Option<Item> {
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .filter(|i| !i.is_empty())?;
    let body = printable(v.get("body").and_then(Value::as_str).unwrap_or_default());
    if body.trim().is_empty() {
        return None;
    }
    let title = line_of(v, "title");
    let category = line_of(v, "category");
    let tags = v
        .get("tags")
        .and_then(Value::as_array)
        .map(|t| {
            t.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let haystack = format!(
        "{title}\n{id}\n{category}\n{}\n{tags}\n{body}",
        line_of(v, "description")
    )
    .to_lowercase();
    let int = |k: &str| v.get(k).and_then(Value::as_i64).unwrap_or(0);
    let created = match v.get("created_at") {
        Some(Value::String(s)) => s.clone(),
        Some(n) => format!("{:020}", n.as_i64().unwrap_or(0)),
        None => String::new(),
    };
    Some(Item {
        id: id.to_string(),
        title,
        category,
        author: v
            .pointer("/author/name")
            .and_then(Value::as_str)
            .map(cell_of)
            .unwrap_or_default(),
        body,
        haystack,
        uses_week: v.get("uses_week").and_then(Value::as_u64),
        featured: v.get("featured").and_then(Value::as_bool).unwrap_or(false),
        votes: int("upvotes") - int("downvotes"),
        copies: int("copy_count").max(0) as u64,
        rating: v.get("rating").and_then(Value::as_f64).unwrap_or(0.0),
        reviews: int("review_count").max(0) as u64,
        created,
    })
}

/// What a key did to the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Stay,
    /// Enter: print this item (index into `items`) and leave.
    Print(usize),
    /// Ctrl-Y: copy this item and stay.
    Copy(usize),
    Quit,
}

/// The screen's state, with no terminal in it, so tests can drive it.
pub(crate) struct Picker {
    pub(crate) items: Vec<Item>,
    sorts: Vec<Sort>,
    sort: usize,
    pub(crate) query: String,
    /// Index into `shown`.
    cursor: usize,
    /// Indexes into `items`: the ones that match, in the order of the sort.
    shown: Vec<usize>,
    /// One line in place of the keys, until the next key.
    note: Option<String>,
    /// The server sent no weekly counts, so there is no Trending tab.
    unranked: bool,
}

impl Picker {
    pub(crate) fn new(items: Vec<Item>) -> Self {
        // An older server has no `uses_week`: a Trending tab would rank by
        // nothing, so it is not offered.
        let unranked = items.iter().any(|i| i.uses_week.is_none());
        let mut sorts = vec![Sort::New, Sort::Top, Sort::Copied, Sort::Rated];
        if !unranked {
            sorts.insert(0, Sort::Trending);
        }
        let mut p = Picker {
            items,
            sorts,
            sort: 0,
            query: String::new(),
            cursor: 0,
            shown: Vec::new(),
            note: None,
            unranked,
        };
        p.refresh();
        p
    }

    fn current_sort(&self) -> Sort {
        self.sorts[self.sort]
    }

    /// Every word of the query must be somewhere in the prompt, as the server's search reads it.
    fn refresh(&mut self) {
        let query = self.query.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut shown: Vec<usize> = (0..self.items.len())
            .filter(|&i| words.iter().all(|w| self.items[i].haystack.contains(w)))
            .collect();
        let sort = self.current_sort();
        let items = &self.items;
        shown.sort_by(|&a, &b| {
            let (a, b) = (&items[a], &items[b]);
            let newest = (b.created.as_str()).cmp(a.created.as_str());
            match sort {
                Sort::Trending => b
                    .uses_week
                    .cmp(&a.uses_week)
                    .then(b.featured.cmp(&a.featured))
                    .then(newest),
                Sort::New => b.featured.cmp(&a.featured).then(newest),
                Sort::Top => b.votes.cmp(&a.votes).then(newest),
                Sort::Copied => b.copies.cmp(&a.copies).then(newest),
                Sort::Rated => b
                    .rating
                    .total_cmp(&a.rating)
                    .then(b.reviews.cmp(&a.reviews))
                    .then(newest),
            }
        });
        self.shown = shown;
        self.cursor = 0;
    }

    fn current(&self) -> Option<usize> {
        self.shown.get(self.cursor).copied()
    }

    pub(crate) fn apply(&mut self, key: KeyEvent) -> Step {
        self.note = None;
        if key.ctrl {
            return match key.code {
                KeyCode::Char('c' | 'd') => Step::Quit,
                KeyCode::Char('y') => self.current().map_or(Step::Stay, Step::Copy),
                KeyCode::Char('p') => self.step(false),
                KeyCode::Char('n') => self.step(true),
                _ => Step::Stay,
            };
        }
        match key.code {
            KeyCode::Esc => Step::Quit,
            KeyCode::Enter => self.current().map_or(Step::Stay, Step::Print),
            KeyCode::Up => self.step(false),
            KeyCode::Down => self.step(true),
            KeyCode::Tab | KeyCode::BackTab => {
                let k = self.sorts.len();
                self.sort = match key.code {
                    KeyCode::Tab => (self.sort + 1) % k,
                    _ => (self.sort + k - 1) % k,
                };
                self.refresh();
                Step::Stay
            }
            KeyCode::Backspace | KeyCode::Delete => {
                self.query.pop();
                self.refresh();
                Step::Stay
            }
            KeyCode::Char(c) if !c.is_control() => {
                self.query.push(c);
                self.refresh();
                Step::Stay
            }
            KeyCode::Char(_) => Step::Stay,
        }
    }

    fn step(&mut self, down: bool) -> Step {
        let n = self.shown.len();
        if n > 0 {
            self.cursor = if down {
                (self.cursor + 1) % n
            } else {
                (self.cursor + n - 1) % n
            };
        }
        Step::Stay
    }
}

// ── Screen ───────────────────────────────────────────────────────────────

fn marks(set: GlyphSet) -> (&'static str, &'static str, &'static str) {
    match set {
        GlyphSet::Unicode => ("› ", "█", " · "),
        GlyphSet::Ascii => ("> ", "_", " - "),
    }
}

pub(crate) fn draw(f: &mut Frame, p: &Picker, set: GlyphSet) {
    let area = f.area();
    let (pointer, block, dot) = marks(set);
    // The tabs, the search line, the body and the keys, top down.
    let row = |y: u16| Rect {
        y: area.y + y,
        height: 1,
        ..area
    };
    let (tabs, search) = (row(0), row(1));
    let foot = row(area.height.saturating_sub(1));
    let body = Rect {
        y: area.y + 2,
        height: area.height.saturating_sub(3),
        ..area
    };

    let mut t = Vec::new();
    for (i, s) in p.sorts.iter().enumerate() {
        let style = if i == p.sort {
            theme::title()
        } else {
            theme::muted()
        };
        t.push(Span::styled(s.label(), style));
        t.push(Span::raw("  "));
    }
    if p.unranked {
        t.push(Span::styled(
            "no weekly counts on this server",
            theme::muted(),
        ));
    }
    f.render_widget(Paragraph::new(Line::from(t)), tabs);

    let count = format!("{} of {}", p.shown.len(), p.items.len());
    let room = (area.width as usize).saturating_sub(text_width(&count) + 3);
    let typed = truncate(&p.query, room.saturating_sub(4));
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(pointer, theme::accent()),
            Span::styled(typed.clone(), theme::white()),
            Span::styled(block, theme::accent()),
            Span::raw(" ".repeat(room.saturating_sub(text_width(&typed) + 2))),
            Span::styled(count, theme::muted()),
        ])),
        search,
    );

    let (list, preview) = split(body);
    f.render_widget(Paragraph::new(list_lines(p, list, pointer)), list);
    if let Some(preview) = preview {
        let lines = preview_lines(p, dot, preview.width as usize);
        f.render_widget(Paragraph::new(lines), preview);
    }

    let keys = match &p.note {
        Some(n) => n.clone(),
        None => "type to search · tab sort · enter print · ctrl-y copy · esc quit".into(),
    };
    f.render_widget(
        Paragraph::new(Span::styled(
            truncate(&keys, area.width as usize),
            theme::muted(),
        )),
        foot,
    );
}

/// The list area, and the preview's when there is room for one.
fn split(body: Rect) -> (Rect, Option<Rect>) {
    if body.width >= SIDE_BY_SIDE {
        let list = body.width * 52 / 100;
        let preview = Rect {
            x: body.x + list + 3,
            width: body.width - list - 3,
            ..body
        };
        return (
            Rect {
                width: list,
                ..body
            },
            Some(preview),
        );
    }
    if body.height >= 14 {
        let list = body.height * 55 / 100;
        let preview = Rect {
            y: body.y + list,
            height: body.height - list,
            ..body
        };
        return (
            Rect {
                height: list,
                ..body
            },
            Some(preview),
        );
    }
    (body, None)
}

/// `text` cut into lines of at most `width` columns, at spaces where it can.
fn wrap(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.lines() {
        let (mut cur, mut used) = (String::new(), 0);
        for word in line.split_inclusive(' ') {
            // The spaces after a word never start a new line by themselves.
            let core = word.trim_end_matches(' ');
            if used + text_width(core) > width && used > 0 {
                out.push(std::mem::take(&mut cur).trim_end().to_string());
                used = 0;
            }
            for c in core.chars() {
                let cw = c.width().unwrap_or(0);
                if used + cw > width {
                    out.push(std::mem::take(&mut cur));
                    used = 0;
                }
                cur.push(c);
                used += cw;
            }
            cur.push_str(&word[core.len()..]);
            used += word.len() - core.len();
        }
        out.push(cur);
    }
    out
}

fn list_lines(p: &Picker, area: Rect, pointer: &str) -> Vec<Line<'static>> {
    let rows = area.height as usize;
    let width = area.width as usize;
    if p.shown.is_empty() {
        return vec![Line::from(Span::styled("  no matches", theme::muted()))];
    }
    let start = (p.cursor + 1).saturating_sub(rows);
    p.shown
        .iter()
        .enumerate()
        .skip(start)
        .take(rows)
        .map(|(row, &i)| {
            let it = &p.items[i];
            let on = row == p.cursor;
            let cat = truncate(&it.category, width / 3);
            let room = width.saturating_sub(2 + text_width(&cat) + 2);
            let title = truncate(&it.title, room);
            let gap = width.saturating_sub(2 + text_width(&title) + text_width(&cat));
            Line::from(vec![
                Span::styled(
                    if on { pointer.to_string() } else { "  ".into() },
                    theme::accent(),
                ),
                Span::styled(
                    title,
                    if on {
                        theme::selected()
                    } else {
                        theme::white()
                    },
                ),
                Span::raw(" ".repeat(gap)),
                Span::styled(cat, theme::muted()),
            ])
        })
        .collect()
}

fn preview_lines(p: &Picker, dot: &str, width: usize) -> Vec<Line<'static>> {
    let Some(i) = p.current() else {
        return Vec::new();
    };
    let it = &p.items[i];
    let mut facts = Vec::new();
    if !it.author.is_empty() {
        facts.push(it.author.clone());
    }
    facts.push(it.category.clone());
    if let Some(n) = it.uses_week {
        facts.push(format!("{n} uses this week"));
    }
    let mut out = vec![
        Line::from(Span::styled(truncate(&it.title, width), theme::title())),
        Line::from(Span::styled(
            truncate(&facts.join(dot), width),
            theme::muted(),
        )),
        Line::raw(""),
    ];
    let body: String = it.body.chars().take(PREVIEW_CHARS).collect();
    out.extend(
        wrap(&body.replace('\t', "    "), width)
            .into_iter()
            .map(|l| Line::from(Span::styled(l, theme::white()))),
    );
    out
}

// ── Running it ───────────────────────────────────────────────────────────

/// A person can answer a picker: a terminal on stdin and on stderr, and no
/// `--no-input`. Windows also wants one on stdout, since it cannot draw on the
/// terminal behind a pipe.
pub(crate) fn person_here() -> bool {
    let tty = !crate::term::no_input()
        && std::io::stdin().is_terminal()
        && std::io::stderr().is_terminal();
    tty && (cfg!(unix) || std::io::stdout().is_terminal())
}

/// The whole library, every page, as items.
fn load(ctx: &Ctx) -> Result<Vec<Item>, String> {
    let mut items = Vec::new();
    for page in 1..=MAX_PAGES {
        let got = get(
            ctx,
            &format!("/v1/community-prompts?page={page}&limit={PAGE}"),
            false,
        )?;
        let batch = rows(&got);
        let total = got.get("total").and_then(Value::as_u64).unwrap_or(0);
        let fetched = batch.len();
        items.extend(batch.iter().filter_map(item));
        if fetched == 0 || u64::from(page) * u64::from(PAGE) >= total {
            break;
        }
    }
    Ok(items)
}

pub(crate) fn browse(
    ctx: &Ctx,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let caps = picker_caps();
    if caps.driver == Driver::Line && !crate::tui::is_interactive() {
        print!(
            "{}",
            crate::help::command_help("prompt").unwrap_or_default()
        );
        return Ok(0);
    }
    eprint!("Loading prompts…");
    let loaded = load(ctx);
    // Back to the start of the line, and the line cleared.
    eprint!("\r\x1b[2K");
    let items = loaded?;
    if items.is_empty() {
        eprintln!("No prompts found.");
        return Ok(0);
    }
    let mut picker = Picker::new(items);
    let chosen = if caps.driver == Driver::Line {
        numbered(&picker)
    } else {
        let _screen = Screen::on_terminal();
        run(&mut picker, caps.glyphs, ctx, parsed, env)?
    };
    let Some(i) = chosen else {
        return Err("Cancelled.".into());
    };
    let it = &picker.items[i];
    emit(&it.body);
    used(&ctx.base, parsed, env, &it.id);
    Ok(0)
}

/// The numbered list for a terminal that cannot draw a screen.
fn numbered(p: &Picker) -> Option<usize> {
    let labels: Vec<String> = p
        .shown
        .iter()
        .map(|&i| format!("{} · {}", p.items[i].title, p.items[i].category))
        .collect();
    crate::tui::pick("Prompts", &labels, None)
        .ok()
        .map(|n| p.shown[n])
}

fn run(
    p: &mut Picker,
    set: GlyphSet,
    ctx: &Ctx,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<Option<usize>, String> {
    let mut live = LiveTerminal::start_plain()?;
    let mut dirty = true;
    loop {
        if dirty {
            live.terminal
                .draw(|f| {
                    draw(f, p, set);
                    if set == GlyphSet::Ascii {
                        crate::tui::view::asciify(f.buffer_mut());
                    }
                })
                .map_err(|e| e.to_string())?;
            dirty = false;
        }
        match event::read().map_err(|e| e.to_string())? {
            Event::Resize(..) => dirty = true,
            Event::Key(ev) => {
                let Some(key) = translate_key(ev) else {
                    continue;
                };
                dirty = true;
                match p.apply(key) {
                    Step::Stay => {}
                    Step::Quit => return Ok(None),
                    Step::Print(i) => return Ok(Some(i)),
                    Step::Copy(i) => {
                        let it = &p.items[i];
                        p.note = Some(match crate::onboard::copy_to_clipboard(&it.body) {
                            Ok(()) => {
                                used(&ctx.base, parsed, env, &it.id);
                                format!("Copied {}.", it.id)
                            }
                            Err(e) => e,
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

/// While it lives, what the screen writes to stdout goes to the terminal: a
/// pipe or a file on stdout must get the chosen text and nothing else.
struct Screen {
    #[cfg(unix)]
    saved: Option<libc::c_int>,
}

impl Screen {
    #[cfg(unix)]
    fn on_terminal() -> Screen {
        use std::os::fd::AsRawFd;
        if std::io::stdout().is_terminal() {
            return Screen { saved: None };
        }
        let Ok(tty) = std::fs::OpenOptions::new().write(true).open("/dev/tty") else {
            return Screen { saved: None };
        };
        // SAFETY: plain descriptor calls on descriptors this function owns or
        // the process's own stdout; a failed dup2 leaves stdout as it was.
        unsafe {
            let saved = libc::dup(libc::STDOUT_FILENO);
            if saved < 0 {
                return Screen { saved: None };
            }
            if libc::dup2(tty.as_raw_fd(), libc::STDOUT_FILENO) < 0 {
                libc::close(saved);
                return Screen { saved: None };
            }
            Screen { saved: Some(saved) }
        }
    }

    #[cfg(not(unix))]
    fn on_terminal() -> Screen {
        Screen {}
    }
}

#[cfg(unix)]
impl Drop for Screen {
    fn drop(&mut self) {
        if let Some(saved) = self.saved.take() {
            // SAFETY: `saved` is the descriptor `on_terminal` duplicated.
            unsafe {
                libc::dup2(saved, libc::STDOUT_FILENO);
                libc::close(saved);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::keys::KeyEvent;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            ctrl: false,
            shift: false,
        }
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent {
            ctrl: true,
            ..key(KeyCode::Char(c))
        }
    }

    fn typed(p: &mut Picker, text: &str) {
        for c in text.chars() {
            p.apply(key(KeyCode::Char(c)));
        }
    }

    fn library(week: bool) -> Vec<Item> {
        let row =
            |id: &str, title: &str, body: &str, week_n: u64, up: i64, copies: i64, at: &str| {
                let mut v = json!({
                    "id": id, "title": title, "body": body, "category": "skills",
                    "upvotes": up, "downvotes": 0, "copy_count": copies,
                    "created_at": at, "featured": false, "tags": ["t"],
                    "author": { "name": "Ann" },
                });
                if week {
                    v["uses_week"] = json!(week_n);
                }
                item(&v).unwrap()
            };
        vec![
            row("old", "Old one", "Keep it simple", 1, 9, 5, "2026-01-01"),
            row("hot", "Hot one", "Fix root causes", 40, 1, 2, "2026-02-01"),
            row("new", "New one", "Write a plan", 5, 3, 90, "2026-03-01"),
        ]
    }

    fn ids(p: &Picker) -> Vec<&str> {
        p.shown.iter().map(|&i| p.items[i].id.as_str()).collect()
    }

    #[test]
    fn each_tab_orders_the_library_like_the_server_does() {
        // WHY: the picker sorts locally; a different order than the page's
        // would make the same tab name mean two things.
        let mut p = Picker::new(library(true));
        assert_eq!(p.current_sort(), Sort::Trending);
        assert_eq!(ids(&p), ["hot", "new", "old"]);
        let tab = |p: &mut Picker| {
            p.apply(key(KeyCode::Tab));
            (p.current_sort(), ids(p).join(" "))
        };
        assert_eq!(tab(&mut p), (Sort::New, "new hot old".into()));
        assert_eq!(tab(&mut p), (Sort::Top, "old new hot".into()));
        assert_eq!(tab(&mut p), (Sort::Copied, "new old hot".into()));
        assert_eq!(tab(&mut p).0, Sort::Rated);
        assert_eq!(tab(&mut p).0, Sort::Trending, "tab wraps");
        p.apply(key(KeyCode::BackTab));
        assert_eq!(p.current_sort(), Sort::Rated, "shift-tab goes back");
    }

    #[test]
    fn with_no_weekly_counts_there_is_no_trending_tab() {
        // WHY: an older server sends no `uses_week`; ranking by nothing is a false ranking.
        let p = Picker::new(library(false));
        assert!(p.unranked);
        assert_eq!(p.current_sort(), Sort::New);
        assert!(!p.sorts.contains(&Sort::Trending));
        assert!(p.note.is_none());
    }

    #[test]
    fn every_word_must_match_the_title_the_id_or_the_text() {
        let mut p = Picker::new(library(true));
        typed(&mut p, "root fix");
        assert_eq!(ids(&p), ["hot"], "the words are in the body");
        p.apply(key(KeyCode::Backspace));
        p.apply(key(KeyCode::Backspace));
        assert_eq!(p.query, "root f");
        typed(&mut p, "  NEW");
        assert!(ids(&p).is_empty(), "every word, any case: {:?}", ids(&p));
        p.query.clear();
        typed(&mut p, "new");
        assert_eq!(ids(&p), ["new"]);
    }

    #[test]
    fn enter_prints_ctrl_y_copies_and_esc_or_ctrl_c_quit() {
        let mut p = Picker::new(library(true));
        p.apply(key(KeyCode::Down));
        let second = p.shown[1];
        assert_eq!(p.apply(key(KeyCode::Enter)), Step::Print(second));
        assert_eq!(p.apply(ctrl('y')), Step::Copy(second));
        assert_eq!(p.apply(key(KeyCode::Esc)), Step::Quit);
        assert_eq!(p.apply(ctrl('c')), Step::Quit);
        typed(&mut p, "no such prompt");
        assert_eq!(p.apply(key(KeyCode::Enter)), Step::Stay, "nothing to print");
        assert_eq!(p.apply(ctrl('y')), Step::Stay, "nothing to copy");
    }

    #[test]
    fn the_cursor_wraps_and_returns_to_the_top_when_the_list_changes() {
        let mut p = Picker::new(library(true));
        p.apply(key(KeyCode::Up));
        assert_eq!(p.cursor, 2, "up from the first row wraps to the last");
        p.apply(key(KeyCode::Down));
        assert_eq!(p.cursor, 0);
        p.apply(ctrl('n'));
        p.apply(key(KeyCode::Tab));
        assert_eq!(p.cursor, 0, "a new sort starts at the top");
    }

    #[test]
    fn a_stranger_cannot_put_terminal_codes_into_the_list_or_the_text() {
        let v = json!({
            "id": "x", "title": "Ti\u{1b}[31mtle\u{7}", "category": "a\nb",
            "body": "One\u{1b}[2J\n\ttwo\u{7}",
        });
        let it = item(&v).unwrap();
        assert_eq!((it.title.as_str(), it.category.as_str()), ("Title ", "a b"));
        assert_eq!(it.body, "One\n\ttwo");
        assert!(
            item(&json!({ "id": "x", "body": "  " })).is_none(),
            "no text, no row"
        );
        assert!(item(&json!({ "body": "text" })).is_none(), "no id, no row");
    }

    fn screen(p: &Picker, width: u16, height: u16) -> String {
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        term.draw(|f| draw(f, p, GlyphSet::Unicode)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_wide_screen_shows_the_list_and_the_preview_side_by_side() {
        let p = Picker::new(library(true));
        let out = screen(&p, 100, 20);
        let first = out.lines().nth(2).unwrap();
        assert!(
            first.contains("› Hot one") && first.contains("skills"),
            "{out}"
        );
        assert!(
            first.contains("Hot one") && first.rfind("Hot one") > first.find("Hot one"),
            "{out}"
        );
        assert!(out.contains("Ann · skills · 40 uses this week"), "{out}");
        assert!(out.contains("Fix root causes"), "{out}");
        assert!(
            out.lines()
                .next()
                .unwrap()
                .starts_with("Trending  New  Top"),
            "{out}"
        );
        assert!(out.lines().last().unwrap().contains("ctrl-y copy"), "{out}");
        assert!(out.contains("3 of 3"), "{out}");
    }

    #[test]
    fn a_narrow_screen_stacks_the_preview_and_a_tiny_one_keeps_the_list() {
        let p = Picker::new(library(true));
        let stacked = screen(&p, 60, 24);
        assert!(stacked.contains("Fix root causes"), "{stacked}");
        let tiny = screen(&p, 40, 10);
        assert!(
            tiny.contains("Hot one") && !tiny.contains("Fix root causes"),
            "{tiny}"
        );
        for line in stacked.lines().chain(tiny.lines()) {
            assert!(crate::term::text_width(line) <= 60, "{line}");
        }
    }

    #[test]
    fn the_preview_wraps_at_spaces_keeps_blank_lines_and_cuts_a_long_word() {
        assert_eq!(wrap("aaa bbb ccc", 7), ["aaa bbb", "ccc"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\n\nb", 5), ["a", "", "b"]);
        assert_eq!(
            wrap("日本語日本語", 6),
            ["日本語", "日本語"],
            "wide characters count 2"
        );
        assert_eq!(wrap("  two spaces", 20), ["  two spaces"], "indent is kept");
    }

    #[test]
    fn the_unranked_notice_and_an_empty_search_are_said_plainly() {
        let mut p = Picker::new(library(false));
        assert!(screen(&p, 100, 20).contains("no weekly counts on this server"));
        typed(&mut p, "zzz");
        let out = screen(&p, 100, 20);
        assert!(
            out.contains("no matches") && out.contains("0 of 3"),
            "{out}"
        );
    }
}
