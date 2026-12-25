//! Draws a launcher state as styled lines, one per screen row. No I/O and no
//! terminal crate: the live driver paints these lines, the line driver and
//! `--dump-tui` print them.

use super::{
    bindings, on_off, AgentRow, Binding, Facts, Field, HomeRow, InputField, Launcher, Login, Modal,
    Pref, Remote, Screen, ScreenKind, Shortcut, Show, Update, Value, NO_KEY, PREFS,
};
use crate::agents::Agent;
use crate::cmd::settings::Tier;
use crate::team::Role;
use crate::term::{text_width, Caps, GlyphSet, Glyphs, Layout, Styled, Tone};

mod header;

pub struct Frame {
    pub lines: Vec<Styled>,
    /// The cursor row, drawn bold on a tint.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    pub selected: Option<usize>,
}

impl Frame {
    pub fn plain(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            let text: String = line.iter().map(|(t, _)| t.as_str()).collect();
            out.push_str(text.trim_end());
            out.push('\n');
        }
        out
    }
}

fn piece(text: impl Into<String>, tone: Tone) -> (String, Tone) {
    (text.into(), tone)
}

fn pad(text: &str, width: usize) -> String {
    let mut out = text.to_string();
    out.push_str(&" ".repeat(width.saturating_sub(text_width(text))));
    out
}

/// A screen before it is fitted to the window. `cursor` indexes `body`.
struct Page {
    header: Vec<Styled>,
    /// Lines that stay put while `body` scrolls.
    pinned: Vec<Styled>,
    body: Vec<Styled>,
    cursor: Option<usize>,
    /// The command that does what the cursor row does, at full width.
    command: Option<String>,
    /// One dim line on what the cursor row means, at full width.
    hint: Option<String>,
}

pub fn view(m: &Launcher, caps: &Caps, cols: usize, rows: usize) -> Frame {
    let g = caps.glyphs.glyphs();
    let mut page = match m.screen {
        Screen::Home => home(m, caps, g, cols, rows),
        Screen::Agent(agent) => agent_page(m, agent, caps.layout, g, cols),
        Screen::Account => account(m, caps.layout, g),
        Screen::Settings => settings(m, caps, g, cols),
        Screen::Login => login(m, caps.layout, g, cols),
    };
    match &m.modal {
        Some(Modal::Help { .. }) => page.body = help(m, caps.layout, g, cols),
        Some(Modal::Pick { options, at }) => {
            let at = *at;
            page.body = options
                .iter()
                .enumerate()
                .map(|(i, o)| {
                    vec![
                        lead(caps.layout, g, i, at, options.len()),
                        piece(o.as_deref().unwrap_or("last used"), Tone::Normal),
                    ]
                })
                .collect();
        }
        Some(Modal::Confirm { question, .. }) => {
            page.body = wrap(question, cols)
                .into_iter()
                .map(|l| vec![piece(l, Tone::Warn)])
                .collect();
        }
        Some(Modal::Input { field, text }) => {
            let (label, shown) = match field {
                InputField::Args(_) => ("args", text.clone()),
                InputField::Key => ("key", "*".repeat(text.chars().count())),
                InputField::AccountName => ("account name", text.clone()),
            };
            let prefix = format!("  {label}  ");
            // WHY: what is typed last is what the user is checking, so a line
            // too long for the window loses its start, not its end.
            let room = cols.saturating_sub(text_width(&prefix) + 1);
            let shown = clip_start(&shown, room, g.ellipsis);
            page.body = vec![vec![
                piece(prefix, Tone::Muted),
                piece(format!("{shown}_"), Tone::Normal),
            ]];
        }
        None => {}
    }
    if m.modal.is_some() {
        page.cursor = match &m.modal {
            Some(Modal::Help { at } | Modal::Pick { at, .. }) => Some(*at),
            _ => None,
        };
        page.command = None;
        page.hint = None;
        page.pinned.clear();
    }
    // The footer's height is known before its text, which depends on how much
    // of the page the window cuts.
    let footer_rows = if caps.layout == Layout::Line {
        0
    } else if caps.layout == Layout::Full {
        1 + usize::from(page.hint.is_some()) + usize::from(page.command.is_some())
    } else {
        1
    };
    let mut lines = page.header;
    // WHY: one blank row between the header and the page. A notice set against
    // the logo's last row read as part of it.
    if caps.layout == Layout::Full {
        lines.push(Vec::new());
    }
    // A file that cannot be read stays on every screen until a notice
    // replaces it for a moment.
    let unreadable = m
        .facts
        .config_error
        .as_ref()
        .filter(|_| m.screen == Screen::Settings)
        .map(|_| signed_out_text(m).to_string());
    match (
        &m.notice,
        unreadable.as_ref().or(m.facts.config_error.as_ref()),
    ) {
        (Some(n), _) | (None, Some(n)) => {
            spacer(&mut lines);
            // WHY: one line, so the list never moves by a notice's length. The
            // full text is on `?`, and a blank row keeps it off the list.
            let first = n.lines().next().unwrap_or_default();
            lines.push(vec![piece(first.to_string(), Tone::Warn)]);
        }
        (None, None) => match &m.update {
            // WHY: one quiet line in the reserved row, so the list does not
            // move. The footer names the key whatever the width cuts.
            Update::Ready { version } => {
                let full = format!("anyr {version} is ready {} U restart to apply", g.dots);
                // A narrow footer drops the key, so the line keeps it.
                let text = if text_width(&full) <= cols {
                    full
                } else {
                    format!("anyr {version} ready {} U restart", g.dots)
                };
                lines.push(vec![piece(text, Tone::Muted)]);
            }
            // A failure is a cause, so it wraps like a notice.
            Update::Failed { reason } => {
                spacer(&mut lines);
                let shown = wrap(&format!("Update failed: {reason}"), cols);
                lines.extend(
                    shown
                        .into_iter()
                        .take(NOTICE_LINES)
                        .map(|l| vec![piece(l, Tone::Warn)]),
                );
            }
            Update::Idle if caps.layout != Layout::Full => lines.push(Vec::new()),
            Update::Idle => {}
        },
    }
    // WHY: a notice takes the blank row below it, so the list moves by a
    // notice's rows only when one shows, and sits right under the header
    // otherwise.
    if caps.layout == Layout::Full {
        spacer(&mut lines);
    }
    lines.extend(page.pinned);
    let total = page.body.len();
    let (start, end) = if caps.layout == Layout::Line {
        (0, total)
    } else {
        let avail = rows.saturating_sub(lines.len() + 1 + footer_rows);
        window(total, page.cursor.unwrap_or(0), avail)
    };
    let scrolls = start > 0 || end < total;
    let hint = hints(m, caps.layout, g, cols, scrolls);
    // WHY: a typed line lists every key, and a cut list lost "q quit"; it
    // wraps between keys instead.
    let mut footer: Vec<Styled> = if caps.layout == Layout::Line {
        let mut lines: Vec<String> = Vec::new();
        for (key, _) in hint {
            match lines.last_mut() {
                Some(line) if text_width(line) + 2 + text_width(&key) <= cols => {
                    line.push_str(", ");
                    line.push_str(&key);
                }
                _ => lines.push(key),
            }
        }
        lines
            .into_iter()
            .map(|l| vec![piece(l, Tone::Muted)])
            .collect()
    } else {
        vec![hint]
    };
    if caps.layout == Layout::Full {
        if let Some(text) = page.hint {
            footer.insert(0, vec![piece(text, Tone::Muted)]);
        }
        if let Some(cmd) = page.command {
            footer.push(vec![piece(cmd, Tone::Muted)]);
        }
    }
    let mut selected = None;
    if start > 0 {
        lines.push(more(g.up, start));
    }
    for (i, line) in page.body.into_iter().enumerate().take(end).skip(start) {
        if page.cursor == Some(i) && caps.layout != Layout::Line {
            selected = Some(lines.len());
        }
        lines.push(line);
    }
    if end < total {
        lines.push(more(g.down, total - end));
    }
    // The footer sits on the bottom row, so it does not float up under a
    // short list.
    if caps.layout != Layout::Line && rows != usize::MAX {
        while lines.len() + 1 + footer.len() < rows {
            lines.push(Vec::new());
        }
    }
    lines.push(Vec::new());
    lines.extend(footer);
    let lines = lines
        .into_iter()
        .map(|l| fit(l, caps.glyphs, g.ellipsis, cols))
        .collect();
    Frame { lines, selected }
}

/// A blank line between the header and a notice, so the notice never sits
/// against the header's last row. The idle page already has the blank.
fn spacer(lines: &mut Vec<Styled>) {
    if lines.last().is_some_and(|l| !l.is_empty()) {
        lines.push(Vec::new());
    }
}

/// The most lines a notice takes before it is cut.
const NOTICE_LINES: usize = 4;

/// Break `text` into lines of at most `width` columns at spaces, and inside a
/// word too long for a line, so no part of it is lost to the edge.
fn wrap(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;
    let width = width.max(8);
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for word in text.split_whitespace() {
        let w = text_width(word);
        if !line.is_empty() && used + 1 + w <= width {
            line.push(' ');
            line.push_str(word);
            used += 1 + w;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        for c in word.chars() {
            let cw = c.width().unwrap_or(0);
            if used + cw > width {
                lines.push(std::mem::take(&mut line));
                used = 0;
            }
            line.push(c);
            used += cw;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The rows of a list of `n` that fit in `avail` lines with the cursor in view,
/// leaving a line for each `n more` mark.
fn window(n: usize, cursor: usize, avail: usize) -> (usize, usize) {
    if n <= avail {
        return (0, n);
    }
    let avail = avail.max(3);
    if cursor < avail - 1 {
        return (0, avail - 1);
    }
    if cursor >= n - (avail - 1) {
        return (n - (avail - 1), n);
    }
    let start = cursor + 1 - (avail - 2);
    (start, start + avail - 2)
}

fn more(arrow: &str, n: usize) -> Styled {
    vec![piece(format!("  {arrow} {n} more"), Tone::Muted)]
}

/// The end of `text` that fits `room` columns, behind an ellipsis.
fn clip_start(text: &str, room: usize, ellipsis: &str) -> String {
    use unicode_width::UnicodeWidthChar;
    if text_width(text) <= room {
        return text.to_string();
    }
    let mut left = room.saturating_sub(text_width(ellipsis));
    let mut tail: Vec<char> = Vec::new();
    for c in text.chars().rev() {
        let w = c.width().unwrap_or(0);
        if w > left {
            break;
        }
        left -= w;
        tail.push(c);
    }
    let tail: String = tail.into_iter().rev().collect();
    format!("{ellipsis}{tail}")
}

/// Fold to the glyph set, then cut to the width with the set's ellipsis, so an
/// ASCII line never grows past the width.
fn fit(line: Styled, set: GlyphSet, ellipsis: &str, cols: usize) -> Styled {
    use unicode_width::UnicodeWidthChar;
    let line: Styled = line
        .into_iter()
        .map(|(t, tone)| (set.fold(&t), tone))
        .collect();
    let width: usize = line.iter().map(|(t, _)| text_width(t)).sum();
    if width <= cols {
        return line;
    }
    let mut room = cols.saturating_sub(text_width(ellipsis));
    let mut out: Styled = Vec::new();
    for (text, tone) in line {
        let mut kept = String::new();
        for c in text.chars() {
            let w = c.width().unwrap_or(0);
            if w > room {
                break;
            }
            room -= w;
            kept.push(c);
        }
        let cut = kept.len() < text.len();
        if cut {
            kept.truncate(kept.trim_end().len());
        }
        out.push((kept, tone));
        if cut {
            break;
        }
    }
    let tone = out.last().map_or(Tone::Muted, |(_, t)| *t);
    out.push((ellipsis.to_string(), tone));
    out
}

fn key_glyph<'a>(glyph: &'a str, g: &'a Glyphs) -> String {
    match glyph {
        "↵" => g.enter.to_string(),
        "↑↓" => format!("{}{}", g.up, g.down),
        other => other.to_string(),
    }
}

/// The keys that act right now. A key the overlay lists but that does
/// nothing in this state never reaches the footer.
fn hints(m: &Launcher, layout: Layout, g: &Glyphs, cols: usize, scrolls: bool) -> Styled {
    // A slot is one key's place in the footer: its text, its rank when the
    // width runs out, the width it keeps even when it does nothing right now,
    // and whether it is drawn.
    struct Slot {
        key: String,
        label: String,
        rank: usize,
        reserve: usize,
        live: bool,
    }
    let fixed = |key: String, label: &str| Slot {
        reserve: text_width(&key) + 1 + text_width(label),
        key,
        label: label.to_string(),
        rank: 0,
        live: true,
    };
    let slots: Vec<Slot> = match m.modal {
        Some(Modal::Help { .. }) => {
            let mut slots = Vec::new();
            // A help list that fits has nothing to scroll.
            if layout != Layout::Line && scrolls {
                slots.push(fixed(key_glyph("↑↓", g), "scroll"));
            }
            slots.push(fixed("esc".into(), "close"));
            slots
        }
        Some(Modal::Pick { .. }) => {
            let mut slots = Vec::new();
            if layout != Layout::Line {
                slots.push(fixed(key_glyph("↑↓", g), "move"));
            }
            slots.push(fixed(key_glyph("↵", g), "select"));
            slots.push(fixed("esc".into(), "cancel"));
            slots
        }
        Some(Modal::Confirm { .. }) => vec![fixed("y".into(), "yes"), fixed("n".into(), "no")],
        Some(Modal::Input { .. }) => vec![
            fixed(key_glyph("↵", g), "save"),
            fixed("esc".into(), "cancel"),
        ],
        None => {
            let mut slots: Vec<Slot> = Vec::new();
            for b in bindings(m) {
                let shown = match b.show {
                    Show::Help => false,
                    Show::Full => layout != Layout::Compact,
                    Show::Always => true,
                };
                // A key that acts on some row keeps its place while the cursor
                // is on a row it does nothing on, so the footer does not jump.
                let now = acts_here(b, m, layout);
                let somewhere = now
                    || (b.row
                        && (0..m.len()).any(|cursor| {
                            b.acts(&Launcher {
                                cursor,
                                ..m.clone()
                            })
                        }));
                if !shown || !somewhere {
                    continue;
                }
                let key = match (layout, b.glyph, b.row) {
                    (Layout::Line, "↵", true) => "number".to_string(),
                    (Layout::Line, "↵", false) => "enter".to_string(),
                    (Layout::Line, k, true) => format!("{k}<n>"),
                    (_, k, _) => key_glyph(k, g),
                };
                // When the width runs out, the way out and the key list stay. A
                // signed-out user needs the account and settings keys more than
                // the model key, since another account may already hold a key.
                let signed_out_home = !m.facts.signed_in && b.screen == ScreenKind::Home;
                let rank = match (b.glyph, b.show) {
                    ("?" | "q" | "esc", _) => 0,
                    ("a" | "s", _) if signed_out_home => 1,
                    ("m", _) if signed_out_home => 2,
                    // On an installed agent Enter signs in too, so l is the last to
                    // go; on a missing one it is the only way in.
                    ("l", _) if m.row().is_some_and(|r| r.path.is_some()) => 3,
                    ("l", _) => 1,
                    (_, Show::Always) => 1,
                    _ => 2,
                };
                let width = text_width(&key) + 1 + text_width(b.label);
                // Two bindings on one key never act together, and a typed line
                // cannot tell two Enters apart: they share one place.
                match slots.iter_mut().find(|s| s.key == key) {
                    Some(slot) if now && !slot.live => {
                        slot.label = b.label.to_string();
                        slot.reserve = width;
                        slot.live = true;
                    }
                    Some(slot) => {
                        if !slot.live {
                            slot.reserve = slot.reserve.max(width);
                        }
                    }
                    // Narrow footers have no room to spare for a key that does
                    // nothing yet.
                    None if !now && layout != Layout::Full => {}
                    None => slots.push(Slot {
                        key,
                        label: b.label.to_string(),
                        rank,
                        reserve: width,
                        live: now,
                    }),
                }
            }
            slots
        }
    };
    if layout == Layout::Line {
        let text: Vec<String> = slots
            .iter()
            .map(|s| format!("{} {}", s.key, s.label))
            .collect();
        return text.into_iter().map(|t| piece(t, Tone::Muted)).collect();
    }
    // One separator at every width: a narrow footer drops keys, it does not
    // change how they are spaced.
    let gap = "   ";
    let mut keep = vec![false; slots.len()];
    let mut used = 0;
    for rank in 0..4 {
        for (i, slot) in slots.iter().enumerate().filter(|(_, s)| s.rank == rank) {
            let sep = if used == 0 { 0 } else { gap.len() };
            if used + sep + slot.reserve <= cols {
                keep[i] = true;
                used += sep + slot.reserve;
            }
        }
    }
    let mut out: Styled = Vec::new();
    for (slot, _) in slots.into_iter().zip(keep).filter(|(s, k)| *k && s.live) {
        if !out.is_empty() {
            out.push(piece(gap, Tone::Muted));
        }
        out.push(piece(slot.key, Tone::Normal));
        out.push(piece(format!(" {}", slot.label), Tone::Muted));
    }
    out
}

/// Whether the key does anything on this screen now. A typed line names its
/// row, so any row the key acts on counts there.
fn acts_here(b: &Binding, m: &Launcher, layout: Layout) -> bool {
    if layout == Layout::Line && b.row {
        (0..m.len()).any(|cursor| {
            b.acts(&Launcher {
                cursor,
                ..m.clone()
            })
        })
    } else {
        b.acts(m)
    }
}

/// The overlay lists what the footer could show: keys that act now.
fn help(m: &Launcher, layout: Layout, g: &Glyphs, cols: usize) -> Vec<Styled> {
    // A notice shows one line on the page; its whole text is here.
    let mut out: Vec<Styled> = Vec::new();
    if let Some(full) = m.notice.as_ref().or(m.facts.config_error.as_ref()) {
        out.extend(
            wrap(full, cols)
                .into_iter()
                .map(|l| vec![piece(l, Tone::Warn)]),
        );
        out.push(Vec::new());
    }
    let mut seen: Vec<(String, &str)> = Vec::new();
    for b in bindings(m) {
        // A typed line has no arrow keys, so movement is not a key there.
        if !acts_here(b, m, layout) || (layout == Layout::Line && b.label == "move") {
            continue;
        }
        let pair = (key_glyph(b.glyph, g), b.label);
        if !seen.contains(&pair) {
            seen.push(pair);
        }
    }
    out.extend(seen.into_iter().map(|(k, l)| {
        vec![
            piece(format!("  {}", pad(&k, 8)), Tone::Normal),
            piece(l, Tone::Muted),
        ]
    }));
    out
}

/// The start of a list row: the cursor, a gap, or in line mode the number
/// to type.
fn lead(layout: Layout, g: &Glyphs, i: usize, cursor: usize, count: usize) -> (String, Tone) {
    if layout == Layout::Line {
        let w = count.to_string().len();
        return piece(format!("  {:<w$}  ", i + 1), Tone::Muted);
    }
    if i == cursor {
        piece(format!("{} ", g.cursor), Tone::Brand)
    } else {
        piece("  ", Tone::Normal)
    }
}

fn title(g: &Glyphs, text: &str) -> Styled {
    vec![
        piece(format!("{} ", g.back), Tone::Muted),
        piece(text, Tone::Normal),
    ]
}

/// What the identity cache holds for the active account.
fn cached(m: &Launcher) -> Option<&crate::identity::Identity> {
    m.facts
        .accounts
        .iter()
        .find(|a| a.name == m.facts.active)
        .and_then(|a| a.identity.as_ref())
}

fn handle(m: &Launcher) -> String {
    match m.identity.value() {
        Some(me) => [&me.username, &me.name, &me.email]
            .into_iter()
            .flatten()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| m.facts.active.clone()),
        None => cached(m)
            .and_then(|id| id.who())
            .map_or_else(|| m.facts.active.clone(), str::to_string),
    }
}

/// Who the header names: the account's user and email once known, from this
/// session or the identity cache; until then the profile and a note.
fn who(m: &Launcher, g: &Glyphs) -> String {
    let active = &m.facts.active;
    if let Some(me) = m.identity.value() {
        return format!("{active} · {}", email_of(m, me));
    }
    if let Some(who) = cached(m).and_then(|id| id.who()) {
        return format!("{active} · {who}");
    }
    match m.identity {
        Remote::Loading => format!("{active} · loading{}", g.ellipsis),
        _ => active.clone(),
    }
}

/// The email the gateway gave, or the next best name for the user.
fn email_of(m: &Launcher, me: &crate::http::MeInfo) -> String {
    me.email
        .clone()
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| handle(m))
}

/// An account as every screen names it: its profile, then who it is when the
/// identity cache knows.
fn account_named(f: &Facts, name: &str) -> String {
    match f
        .accounts
        .iter()
        .find(|a| a.name == name)
        .and_then(|a| a.identity.as_ref())
        .and_then(|id| id.who())
    {
        Some(who) => format!("{name} · {who}"),
        None => name.to_string(),
    }
}

/// What a missing key reads as: a file that cannot be read says so, because
/// the keys may well still be in it.
/// A sign-in error as the screen reads it. An error that already says
/// "Sign-in failed" is not given a second prefix.
fn sign_in_failed(err: &str) -> String {
    if err.starts_with("Sign-in failed") {
        err.to_string()
    } else {
        format!("Sign-in failed: {err}")
    }
}

fn signed_out_text(m: &Launcher) -> &'static str {
    if m.facts.config_error.is_some() {
        "config unreadable · e edit"
    } else {
        "not signed in"
    }
}

/// A short why for a failed lookup, for the places that have the room.
fn why(reason: &str) -> String {
    crate::cmd::status::short_reason(reason)
}

/// `$-12.50` as `-$12.50`, and thousands separated. True when nothing is left
/// to spend. A string that is not an amount comes back as it was.
fn pretty_usd(raw: &str) -> (String, bool) {
    let body = raw.trim().trim_start_matches('$');
    let Ok(n) = body.parse::<f64>() else {
        return (raw.to_string(), false);
    };
    let negative = body.starts_with('-');
    let digits = body.trim_start_matches('-');
    let (whole, cents) = digits
        .split_once('.')
        .map_or((digits, None), |(w, c)| (w, Some(c)));
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let cents = cents.map_or(String::new(), |c| format!(".{c}"));
    let sign = if negative { "-" } else { "" };
    (format!("{sign}${grouped}{cents}"), n <= 0.0)
}

/// The credits as a value; `bare` drops the word "credits" from a failure,
/// for a row that already says it.
fn credits_text(m: &Launcher, g: &Glyphs, bare: bool) -> (String, Tone) {
    match &m.credits {
        Remote::Ready(s) | Remote::Stale(s, _) => {
            let (text, spent) = pretty_usd(s);
            piece(text, if spent { Tone::Warn } else { Tone::Good })
        }
        Remote::Loading => piece(g.ellipsis, Tone::Muted),
        Remote::Failed(reason) if bare => {
            piece(format!("unavailable ({})", why(reason)), Tone::Muted)
        }
        Remote::Failed(_) if m.key_rejected() => piece("key rejected", Tone::Warn),
        Remote::Failed(reason) => {
            piece(format!("credits unavailable: {}", why(reason)), Tone::Muted)
        }
    }
}

/// Cut `text` to `room` columns with an ellipsis.
fn clip(text: &str, room: usize, ellipsis: &str) -> String {
    use unicode_width::UnicodeWidthChar;
    if text_width(text) <= room {
        return text.to_string();
    }
    let mut left = room.saturating_sub(text_width(ellipsis));
    let mut out = String::new();
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if w > left {
            break;
        }
        left -= w;
        out.push(c);
    }
    out.push_str(ellipsis);
    out
}

fn home(m: &Launcher, caps: &Caps, g: &Glyphs, cols: usize, rows: usize) -> Page {
    let f = &m.facts;
    let header = header::header(m, caps, g, cols, rows);
    let id_w = f.rows.iter().map(|r| r.agent.id.len()).max().unwrap_or(0);
    let name_w = f
        .rows
        .iter()
        .map(|r| text_width(r.agent.name))
        .max()
        .unwrap_or(0);
    let id_pad = if caps.layout == Layout::Full {
        id_w + 3
    } else {
        id_w + 2
    };
    let rows = f.home_rows();
    let divider = |text: &str| vec![piece(format!("  {} {text}", g.rule.repeat(2)), Tone::Muted)];
    let mut body: Vec<Styled> = Vec::new();
    let mut at = 0;
    for (i, row) in rows.iter().enumerate() {
        let before = i.checked_sub(1).map(|j| rows[j]);
        let mut line = vec![lead(caps.layout, g, i, m.cursor, rows.len())];
        let r = match *row {
            HomeRow::Agent(agent) => match f.row(agent) {
                Some(r) => r,
                None => continue,
            },
            HomeRow::Missing => {
                let text = if f.show_uninstalled {
                    "− hide not installed".to_string()
                } else {
                    format!("+ show not installed ({})", f.missing_count())
                };
                if i == m.cursor {
                    at = body.len();
                }
                line.push(piece(text, Tone::Muted));
                body.push(line);
                continue;
            }
            HomeRow::Shortcut(s) => {
                if !matches!(before, Some(HomeRow::Shortcut(_))) {
                    body.push(divider("shortcuts"));
                }
                if i == m.cursor {
                    at = body.len();
                }
                let label = pad(shortcut_label(s), id_pad);
                // The lead is wider in a typed list, where it holds the number.
                let room = cols.saturating_sub(text_width(&line[0].0) + text_width(&label));
                line.push(piece(label, Tone::Normal));
                line.extend(shortcut_value(m, s, room, g, cols));
                body.push(line);
                continue;
            }
        };
        // With nothing installed there is no toggle row: every agent shows,
        // under one divider.
        if i == 0 && r.path.is_none() {
            body.push(divider("not installed"));
        }
        if i == m.cursor {
            at = body.len();
        }
        let id = pad(r.agent.id, id_pad);
        // WHY: a name equal to the id ("fx fx") says nothing twice.
        let shown_name = if r.agent.name == r.agent.id {
            ""
        } else {
            r.agent.name
        };
        let name = (caps.layout == Layout::Full).then(|| pad(shown_name, name_w + 3));
        let room = cols.saturating_sub(
            text_width(&line[0].0) + text_width(&id) + name.as_deref().map_or(0, text_width),
        );
        line.push(piece(id, Tone::Normal));
        if let Some(name) = name {
            line.push(piece(name, Tone::Muted));
        }
        line.extend(detail(r, Some(room), g.ellipsis));
        body.push(line);
    }
    if caps.layout == Layout::Full {
        // A row of the shortcuts block, not a cursor stop: an editor gets a
        // config to paste, not a launch.
        let label = pad("editors", id_pad);
        let room = cols.saturating_sub(2 + text_width(&label));
        let note = clip("cursor · cline · windsurf   anyr cursor", room, g.ellipsis);
        body.push(vec![
            piece("  ", Tone::Muted),
            piece(label, Tone::Muted),
            piece(note, Tone::Muted),
        ]);
    }
    Page {
        header,
        pinned: Vec::new(),
        body,
        cursor: Some(at),
        command: None,
        hint: match m.home_row() {
            Some(HomeRow::Agent(agent)) => f.row(agent).and_then(tag_hint),
            _ => None,
        },
    }
}

/// What the tags on an agent row mean, for the tags that row shows.
fn tag_hint(r: &AgentRow) -> Option<String> {
    let parts: Vec<&str> = [
        (r.exacto, FIELD_HINT_EXACTO),
        (r.tools, FIELD_HINT_TOOLS),
        (r.context_1m, FIELD_HINT_1M),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, text)| text)
    .collect();
    (!parts.is_empty() && r.path.is_some()).then(|| parts.join(" · "))
}

const FIELD_HINT_EXACTO: &str = "exacto: providers that follow tool calls exactly";
const FIELD_HINT_TOOLS: &str = "tools: only providers with tool support";
const FIELD_HINT_1M: &str = "1M: only models with a 1M-token context";
const FIELD_HINT_YOLO: &str = "yolo: skip the agent's permission prompts on every launch";

/// From this width the header carries the account (see `header.rs`).
const ACCOUNT_IN_HEADER: usize = 40;

fn shortcut_label(s: Shortcut) -> &'static str {
    match s {
        Shortcut::Account => "account",
        Shortcut::Model => "model",
        Shortcut::Config => "settings",
    }
}

/// What a shortcut row shows: who is signed in, the shared model, or where
/// the config file is.
fn shortcut_value(m: &Launcher, s: Shortcut, room: usize, g: &Glyphs, cols: usize) -> Styled {
    let f = &m.facts;
    match s {
        Shortcut::Account if !f.signed_in => vec![piece(signed_out_text(m), Tone::Warn)],
        // WHY: the header already names the account from 40 columns; the row
        // says what its key does instead of saying it twice.
        Shortcut::Account if cols >= ACCOUNT_IN_HEADER => vec![piece(
            clip("switch · keys · sign out", room, g.ellipsis),
            Tone::Muted,
        )],
        Shortcut::Account => vec![piece(clip(&who(m, g), room, g.ellipsis), Tone::Normal)],
        Shortcut::Model => {
            // WHY: the model is what the row is for, so the note after it goes
            // before the model is cut.
            let tag = "  shared default";
            if text_width(&f.default_model) + text_width(tag) <= room {
                return vec![
                    piece(f.default_model.clone(), Tone::Model),
                    piece(tag, Tone::Muted),
                ];
            }
            vec![piece(
                clip(&f.default_model, room.max(4), g.ellipsis),
                Tone::Model,
            )]
        }
        Shortcut::Config => vec![piece(
            shorten_path(&f.config_path, room, g.ellipsis),
            Tone::Muted,
        )],
    }
}

/// What an agent row says after its name: an own account first, so the user
/// sees who pays before what model, then the model and the routing terms that
/// are on. A model too long for `room` is cut; the account and the terms never.
/// A missing agent says nothing: the divider above it says so.
fn detail(r: &AgentRow, room: Option<usize>, ellipsis: &str) -> Styled {
    if r.path.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut taken = 0;
    if r.account.is_own() {
        let who = format!("@{} ", r.account.text());
        taken += text_width(&who);
        out.push(piece(who, Tone::Muted));
    }
    // Design A's EFFORT column, as a tag: shown only once one is saved.
    let tags: Vec<String> = r
        .effort
        .iter()
        .map(|e| format!(" · effort {e}"))
        .chain(
            [
                (r.exacto, "exacto"),
                (r.tools, "tools"),
                (r.context_1m, "1M"),
            ]
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, tag)| format!(" · {tag}")),
        )
        .collect();
    taken += tags.iter().map(|t| text_width(t)).sum::<usize>();
    let model = match room {
        Some(room) => clip(r.model.text(), room.saturating_sub(taken).max(4), ellipsis),
        None => r.model.text().to_string(),
    };
    out.push(piece(model, Tone::Model));
    out.extend(tags.into_iter().map(|t| piece(t, Tone::Muted)));
    out
}

fn tier_name(tier: Tier) -> &'static str {
    match tier {
        Tier::Haiku => "haiku",
        Tier::Sonnet => "sonnet",
        Tier::Opus => "opus",
        Tier::Fable => "fable",
    }
}

fn field_label(field: Field) -> &'static str {
    match field {
        Field::Model => "model",
        Field::Role(role) => role.name(),
        Field::Account => "account",
        Field::Args => "args",
        Field::Yolo => "yolo",
        Field::Exacto => "exacto",
        Field::Tools => "tools",
        Field::Context1m => "1M ctx",
        Field::Tier(t) => tier_name(t),
        Field::Install => "install",
    }
}

/// The value a row shows, and whether it is set here, when it can be.
fn field_value(r: &AgentRow, field: Field) -> (String, Option<bool>) {
    let of = |v: &Value| (v.text().to_string(), Some(v.is_own()));
    match field {
        Field::Model => of(&r.model),
        Field::Role(role) => match r.team.iter().find(|(x, _)| *x == role) {
            Some((_, Some(v))) => of(v),
            _ => (r.model.text().to_string(), Some(false)),
        },
        Field::Account => of(&r.account),
        Field::Args => of(&r.args),
        Field::Yolo => of(&r.yolo),
        // A routing switch is set here when it is on, and the default is off.
        Field::Exacto => (on_off(r.exacto).into(), Some(r.exacto)),
        Field::Tools => (on_off(r.tools).into(), Some(r.tools)),
        Field::Context1m => (on_off(r.context_1m).into(), Some(r.context_1m)),
        Field::Tier(t) => r
            .tiers
            .iter()
            .find(|(x, _)| *x == t)
            .map_or((String::new(), None), |(_, v)| of(v)),
        Field::Install => (r.agent.install.to_string(), None),
    }
}

/// The team role that fills a Claude tier, and its model: it wins over the
/// tier's own setting.
fn tier_role(r: &AgentRow, field: Field) -> Option<(Role, &str)> {
    let Field::Tier(tier) = field else {
        return None;
    };
    r.team.iter().find_map(|(role, v)| {
        let fills = crate::team::claude::slot(*role) == tier_name(tier);
        v.as_ref().filter(|_| fills).map(|v| (*role, v.text()))
    })
}

fn agent_page(
    m: &Launcher,
    agent: &'static Agent,
    layout: Layout,
    g: &Glyphs,
    cols: usize,
) -> Page {
    let f = &m.facts;
    let mut header = title(g, agent.id);
    header.push(piece(format!(" · {}", agent.name), Tone::Muted));
    let Some(row) = f.row(agent) else {
        return Page {
            header: vec![header],
            pinned: Vec::new(),
            body: Vec::new(),
            cursor: None,
            command: None,
            hint: None,
        };
    };
    if let (Layout::Full, Some(path)) = (layout, &row.path) {
        let used: usize = header.iter().map(|(t, _)| text_width(t)).sum();
        // WHY: the user needs this path to find the program, so a long one
        // loses its middle, never its file name.
        let path = shorten_path(path, cols.saturating_sub(used + 3), g.ellipsis);
        let gap = cols.saturating_sub(used + text_width(&path)).max(3);
        header.push(piece(format!("{}{path}", " ".repeat(gap)), Tone::Muted));
    }
    let fields = m.fields();
    let label_w = if layout == Layout::Full { 13 } else { 9 };
    // The four model tiers sit under one heading, so they read as one group.
    let first_tier = fields.iter().position(|f| matches!(f, Field::Tier(_)));
    let mut body: Vec<Styled> = Vec::new();
    let mut at = 0;
    for (i, &field) in fields.iter().enumerate() {
        if Some(i) == first_tier {
            // The tier models belong to the account Claude launches with.
            body.push(vec![piece(
                format!(
                    "  {} Claude tiers · {}",
                    g.rule.repeat(2),
                    row.account.text()
                ),
                Tone::Muted,
            )]);
        }
        if i == m.cursor {
            at = body.len();
        }
        let (mut value, own) = field_value(row, field);
        let from_role = tier_role(row, field);
        if let Some((_, id)) = from_role {
            value = id.to_string();
        }
        if field == Field::Account {
            value = account_named(f, &value);
        }
        let tone = match field {
            Field::Model | Field::Role(_) | Field::Tier(_) => Tone::Model,
            Field::Install => Tone::Muted,
            _ => Tone::Normal,
        };
        // The tiers sit one step in under their heading.
        let indent = if matches!(field, Field::Tier(_)) {
            "  "
        } else {
            ""
        };
        let mut line = vec![
            lead(layout, g, i, m.cursor, fields.len()),
            piece(
                pad(&format!("{indent}{}", field_label(field)), label_w),
                Tone::Muted,
            ),
        ];
        match (layout, own) {
            (Layout::Full, Some(own)) => {
                // The marker is what says where a value comes from, so the
                // value gives way to it.
                let unset = |role| row.team.iter().any(|(r, v)| *r == role && v.is_none());
                let marker = if let Some((role, _)) = from_role {
                    match role {
                        Role::Think => "same as think",
                        Role::Code => "same as code",
                        Role::Fast => "same as fast",
                    }
                } else if own {
                    "set here"
                } else if matches!(field, Field::Role(role) if unset(role)) {
                    "same as model"
                } else if matches!(field, Field::Tier(_)) {
                    "account default"
                } else if field == Field::Account {
                    // An account is often named "default".
                    "shared"
                } else {
                    "default"
                };
                let room = cols.saturating_sub(2 + label_w + marker.len());
                let col = 34.min(room).max(9);
                line.push(piece(pad(&clip(&value, col - 1, g.ellipsis), col), tone));
                line.push(piece(marker, Tone::Muted));
            }
            (_, Some(true)) => {
                let room = cols.saturating_sub(2 + label_w + 2);
                line.push(piece(clip(&value, room.max(4), g.ellipsis), tone));
                line.push(piece(" *", Tone::Brand));
            }
            _ => line.push(piece(value, tone)),
        }
        body.push(line);
    }
    let command = m.field().map(|field| match field.setting(agent) {
        None => format!("$ {} agents install {}", f.bin, agent.id),
        Some(s) => {
            let arg = match field {
                Field::Model | Field::Role(_) | Field::Tier(_) => "<id>",
                Field::Account => "<name>",
                Field::Args => "<args>",
                _ => "on|off",
            };
            format!("$ {} config set {} {arg}", f.bin, s.key())
        }
    });
    Page {
        header: vec![header],
        pinned: Vec::new(),
        body,
        cursor: Some(at),
        command,
        hint: match m.field() {
            Some(Field::Exacto) => Some(FIELD_HINT_EXACTO.to_string()),
            Some(Field::Tools) => Some(FIELD_HINT_TOOLS.to_string()),
            Some(Field::Context1m) => Some(FIELD_HINT_1M.to_string()),
            Some(Field::Yolo) => Some(FIELD_HINT_YOLO.to_string()),
            _ => None,
        },
    }
}

/// `…6789` from a masked key: enough to tell keys apart.
fn key_tail(masked: &str) -> String {
    match masked.rsplit_once('…') {
        Some((_, tail)) if !tail.is_empty() => format!("…{tail}"),
        _ => masked.to_string(),
    }
}

fn account(m: &Launcher, layout: Layout, g: &Glyphs) -> Page {
    let f = &m.facts;
    let full = layout == Layout::Full;
    let user = if !f.signed_in {
        signed_out_text(m).to_string()
    } else {
        match &m.identity {
            Remote::Ready(_) | Remote::Stale(..) => handle(m),
            Remote::Loading => g.ellipsis.to_string(),
            Remote::Failed(reason) => match cached(m).and_then(|id| id.who()) {
                Some(who) => format!("{who} (unavailable: {})", why(reason)),
                None => format!("unavailable ({})", why(reason)),
            },
        }
    };
    // The key shows once, on its account's row below.
    let mut info: Vec<(&str, (String, Tone))> = vec![("user", piece(user, Tone::Normal))];
    if let Some(me) = m.identity.value() {
        if let Some(plan) = me.plan.as_ref().filter(|p| !p.is_empty()) {
            info.push(("plan", piece(plan.clone(), Tone::Normal)));
        }
    }
    if f.signed_in {
        let (mut text, tone) = credits_text(m, g, true);
        if let Remote::Stale(_, reason) = &m.credits {
            text = format!("{text} (stale: {})", why(reason));
        }
        info.push(("credits", (text, tone)));
    }
    if full {
        info.push(("gateway", piece(f.base_url.clone(), Tone::Muted)));
    }
    let label_w = if full { 11 } else { 9 };
    // WHY: the user and credits block stays on screen while a long list of
    // accounts scrolls under it.
    let mut pinned: Vec<Styled> = info
        .into_iter()
        .map(|(label, value)| {
            vec![
                piece(format!("  {}", pad(label, label_w)), Tone::Muted),
                value,
            ]
        })
        .collect();
    pinned.push(Vec::new());
    let body = f
        .accounts
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let active = a.name == f.active;
            let dot = if active { g.on } else { g.off };
            let key = match (a.has_key, full) {
                (false, _) => NO_KEY.to_string(),
                (true, true) => a.key_masked.clone(),
                (true, false) => key_tail(&a.key_masked),
            };
            // The owner leads when known; the profile name stays where it says
            // something, and the key name and masked key follow, dim.
            let who = a.identity.as_ref().and_then(|id| id.who());
            let mut line = vec![
                lead(layout, g, i, m.cursor, f.accounts.len()),
                piece(
                    format!("{dot} "),
                    if active { Tone::Good } else { Tone::Muted },
                ),
            ];
            // WHY: one shape for every account, here and everywhere else it is
            // named: `profile · email · key name · key`.
            line.push(piece(a.name.clone(), Tone::Normal));
            if let Some(who) = who {
                line.push(piece(format!(" · {who}"), Tone::Normal));
            }
            let key_name = a.identity.as_ref().and_then(|id| id.key_name.as_deref());
            for part in key_name.into_iter().chain([key.as_str()]) {
                line.push(piece(format!(" · {part}"), Tone::Muted));
            }
            line
        })
        .collect();
    let command = f.accounts.get(m.cursor).map(|a| {
        if a.name == f.active {
            format!("$ {} whoami", f.bin)
        } else {
            format!("$ {} account use {}", f.bin, a.name)
        }
    });
    Page {
        header: vec![title(g, "Account")],
        pinned,
        cursor: (!f.accounts.is_empty()).then_some(m.cursor),
        body,
        command,
        hint: None,
    }
}

fn pref_row(f: &Facts, pref: Pref, full: bool) -> (&'static str, String) {
    match pref {
        Pref::Model => ("model", f.default_model.clone()),
        Pref::Agent => (
            if full { "default agent" } else { "agent" },
            match (&f.default_agent, &f.last_agent) {
                (Some(a), _) => a.clone(),
                (None, Some(last)) if full => format!("last used ({last})"),
                _ => "last used".into(),
            },
        ),
        Pref::AutoUpdate => (
            if full { "auto-update" } else { "update" },
            match f.update_off_by {
                Some(var) => format!("off ({var})"),
                None => on_off(f.auto_update.unwrap_or(true)).into(),
            },
        ),
        Pref::Channel => (
            "channel",
            f.channel.clone().unwrap_or_else(|| "stable".into()),
        ),
        Pref::Mcp => (
            if full { "MCP gateway" } else { "MCP" },
            match f.mcp_auto {
                None => "follow workspace".into(),
                Some(on) => on_off(on).into(),
            },
        ),
        Pref::ConfigFile => (
            if full { "config file" } else { "config" },
            f.config_path.clone(),
        ),
    }
}

/// Fit a file path into `room` columns: the whole path when it fits, else its
/// start, an ellipsis, and its last component, so `…/config.yaml` still names
/// the file. A name too long for the room keeps its end.
fn shorten_path(path: &str, room: usize, ellipsis: &str) -> String {
    use unicode_width::UnicodeWidthChar;
    if text_width(path) <= room {
        return path.to_string();
    }
    let split = path
        .rfind(['/', '\\'])
        .filter(|&i| i > 0)
        .unwrap_or(path.len());
    let (dir, name) = path.split_at(split);
    let mut left = room.saturating_sub(text_width(ellipsis));
    let mut tail: Vec<char> = Vec::new();
    for c in name.chars().rev() {
        let w = c.width().unwrap_or(0);
        if w > left {
            break;
        }
        left -= w;
        tail.push(c);
    }
    let tail: String = tail.into_iter().rev().collect();
    let mut head = String::new();
    for c in dir.chars() {
        let w = c.width().unwrap_or(0);
        if w > left {
            break;
        }
        left -= w;
        head.push(c);
    }
    format!("{head}{ellipsis}{tail}")
}

fn settings(m: &Launcher, caps: &Caps, g: &Glyphs, cols: usize) -> Page {
    let layout = caps.layout;
    let f = &m.facts;
    let full = layout == Layout::Full;
    let label_w = if full { 15 } else { 9 };
    let body = PREFS
        .iter()
        .enumerate()
        .map(|(i, &pref)| {
            let (label, mut value) = pref_row(f, pref, full);
            let lead = lead(layout, g, i, m.cursor, PREFS.len());
            if pref == Pref::ConfigFile {
                // WHY: the user needs this path to find the file, so a long one
                // loses its middle, never its file name.
                let room = cols.saturating_sub(text_width(&lead.0) + label_w);
                value = shorten_path(&caps.glyphs.fold(&value), room, g.ellipsis);
            }
            let tone = if pref == Pref::Model {
                Tone::Model
            } else {
                Tone::Normal
            };
            vec![
                lead,
                piece(pad(label, label_w), Tone::Muted),
                piece(value, tone),
            ]
        })
        .collect();
    let command = m.pref().map(|pref| match (pref, pref.setting()) {
        (Pref::Model, _) => format!("$ {} models use <id>", f.bin),
        (_, Some(s)) => {
            let arg = match pref {
                Pref::Agent => "<agent>",
                Pref::Channel => "stable|beta",
                _ => "on|off",
            };
            format!("$ {} config set {} {arg}", f.bin, s.key())
        }
        _ => format!("$ {} config edit", f.bin),
    });
    Page {
        header: vec![title(g, "Settings")],
        pinned: Vec::new(),
        body,
        cursor: Some(m.cursor),
        command,
        hint: None,
    }
}

fn login(m: &Launcher, layout: Layout, g: &Glyphs, cols: usize) -> Page {
    let full = layout == Layout::Full;
    let indent = if full { "  " } else { "" };
    let line = |text: String, tone: Tone| vec![piece(text, tone)];
    let body = match &m.login {
        Login::Starting => vec![line(
            format!("{indent}Contacting AnyRouter{}", g.ellipsis),
            Tone::Muted,
        )],
        Login::Failed(err) => wrap(&sign_in_failed(err), cols.saturating_sub(indent.len()))
            .into_iter()
            .map(|l| line(format!("{indent}{l}"), Tone::Warn))
            .collect(),
        Login::Waiting(d) => {
            let wait = if m.now == 0 {
                String::new()
            } else {
                let left = d.expires_at.saturating_sub(m.now);
                format!(" Expires in {}:{:02}.", left / 60, left % 60)
            };
            let page = d.uri.split('?').next().unwrap_or(&d.uri).to_string();
            if full {
                // The joined link only when it fits on one line; the code
                // shows below either way.
                let link = if text_width(&d.uri) + 5 <= cols {
                    d.uri.clone()
                } else {
                    page
                };
                let mut body = vec![
                    line("  1. Open this page in any browser".into(), Tone::Normal),
                    Vec::new(),
                    line(format!("     {link}"), Tone::Model),
                    Vec::new(),
                    line("  2. Check that it shows this code".into(), Tone::Normal),
                    Vec::new(),
                    line(format!("     {}", d.code), Tone::Brand),
                    Vec::new(),
                    line(format!("  Waiting for approval.{wait}"), Tone::Muted),
                ];
                if d.opened {
                    body.push(line(
                        "  A browser was opened on this machine.".into(),
                        Tone::Muted,
                    ));
                }
                body
            } else {
                let mut body = vec![
                    line("Open in any browser:".into(), Tone::Normal),
                    line(page, Tone::Model),
                    Vec::new(),
                    vec![
                        piece("Code: ", Tone::Normal),
                        piece(d.code.clone(), Tone::Brand),
                    ],
                    Vec::new(),
                    line(format!("Waiting.{wait}"), Tone::Muted),
                ];
                if layout == Layout::Line {
                    body.push(line("Press Enter after you approve.".into(), Tone::Normal));
                }
                body
            }
        }
    };
    Page {
        header: vec![match &m.login_for {
            Some(name) => {
                let mut head = title(g, "Sign in");
                head.push(piece(format!(" · {name}"), Tone::Muted));
                head
            }
            None => title(g, "Sign in"),
        }],
        pinned: Vec::new(),
        body,
        cursor: None,
        command: Some(match &m.login_for {
            // Without the flag the command signs in the active account.
            Some(name) if *name != m.facts.active => {
                format!("$ {} login --device --profile {name}", m.facts.bin)
            }
            _ => format!("$ {} login --device", m.facts.bin),
        }),
        hint: None,
    }
}

/// `anyr menu` off a terminal: the account, then every agent with the
/// command that launches or installs it.
pub fn listing(f: &Facts) -> String {
    let mut out = String::new();
    if let Some(error) = &f.config_error {
        out.push_str(&format!("config   {error}\n"));
    }
    if f.signed_in {
        let row = f.accounts.iter().find(|a| a.name == f.active);
        let account = row.map_or_else(
            || format!("{}  {}", f.active, f.key_masked),
            |a| a.label().replace(" · ", "  "),
        );
        out.push_str(&format!("account  {account}\n"));
        out.push_str(&format!("credits  not checked, run: {} credits\n", f.bin));
    } else {
        let state = if f.config_error.is_some() {
            format!("config unreadable · run: {} config edit", f.bin)
        } else {
            format!("not signed in, run: {} login", f.bin)
        };
        out.push_str(&format!("account  {}  {state}\n", f.active));
    }
    let id_w = f.rows.iter().map(|r| r.agent.id.len()).max().unwrap_or(0) + 2;
    let details: Vec<String> = f
        .rows
        .iter()
        .map(|r| match r.path {
            Some(_) => detail(r, None, "…").into_iter().map(|(t, _)| t).collect(),
            None => String::new(),
        })
        .collect();
    let detail_w = details.iter().map(|d| text_width(d)).max().unwrap_or(0) + 3;
    for (r, d) in f.rows.iter().zip(details) {
        let (status, cmd) = match r.path {
            Some(_) => ("installed", format!("{} {}", f.bin, r.agent.id)),
            None => (
                "not installed",
                format!("{} agents install {}", f.bin, r.agent.id),
            ),
        };
        out.push_str(&format!(
            "{}{}{}{cmd}\n",
            pad(r.agent.id, id_w),
            pad(status, 15),
            pad(&d, detail_w)
        ));
    }
    out
}
