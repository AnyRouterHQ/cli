//! Draws a launcher state as styled lines, one per screen row. No I/O and no
//! terminal crate: the live driver paints these lines, the line driver and
//! `--dump-tui` print them.

use super::{
    bindings, on_off, AgentRow, Facts, Field, InputField, Launcher, Login, Modal, Pref, Remote,
    Screen, Show, Value, PREFS,
};
use crate::agents::Agent;
use crate::term::{text_width, Caps, GlyphSet, Glyphs, Layout, Styled, Tone};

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
    body: Vec<Styled>,
    cursor: Option<usize>,
    /// The command that does what the cursor row does, at full width.
    command: Option<String>,
}

pub fn view(m: &Launcher, caps: &Caps, cols: usize, rows: usize) -> Frame {
    let g = caps.glyphs.glyphs();
    let mut page = match m.screen {
        Screen::Home => home(m, caps, g),
        Screen::Agent(agent) => agent_page(m, agent, caps.layout, g, cols),
        Screen::Account => account(m, caps.layout, g),
        Screen::Settings => settings(m, caps, g, cols),
        Screen::Login => login(m, caps.layout, g, cols),
    };
    match &m.modal {
        Some(Modal::Help) => page.body = help(m, g),
        Some(Modal::Confirm { question, .. }) => {
            page.body = vec![vec![piece(question.clone(), Tone::Warn)]];
        }
        Some(Modal::Input { field, text }) => {
            let (label, shown) = match field {
                InputField::Args(_) => ("args", text.clone()),
                InputField::Key => ("key", "*".repeat(text.chars().count())),
                InputField::AccountName => ("account name", text.clone()),
            };
            page.body = vec![vec![
                piece(format!("  {label}  "), Tone::Muted),
                piece(format!("{shown}_"), Tone::Normal),
            ]];
        }
        None => {}
    }
    if m.modal.is_some() {
        page.cursor = None;
        page.command = None;
    }
    let mut footer = vec![hints(m, caps.layout, g, cols)];
    if let (Layout::Full, Some(cmd)) = (caps.layout, page.command) {
        footer.push(vec![piece(cmd, Tone::Muted)]);
    }
    let mut lines = page.header;
    // A file that cannot be read stays on every screen until a notice
    // replaces it for a moment.
    lines.push(match (&m.notice, &m.facts.config_error) {
        (Some(text), _) | (None, Some(text)) => vec![piece(text.clone(), Tone::Warn)],
        (None, None) => Vec::new(),
    });
    let total = page.body.len();
    let (start, end) = if caps.layout == Layout::Line {
        (0, total)
    } else {
        let avail = rows.saturating_sub(lines.len() + 1 + footer.len());
        window(total, page.cursor.unwrap_or(0), avail)
    };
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
    lines.push(Vec::new());
    lines.extend(footer);
    let lines = lines
        .into_iter()
        .map(|l| fit(l, caps.glyphs, g.ellipsis, cols))
        .collect();
    Frame { lines, selected }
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
fn hints(m: &Launcher, layout: Layout, g: &Glyphs, cols: usize) -> Styled {
    let pairs: Vec<(String, String, usize)> = match m.modal {
        Some(Modal::Help) => vec![("esc".into(), "close".into(), 0)],
        Some(Modal::Confirm { .. }) => {
            vec![
                ("y".into(), "yes".into(), 0),
                ("esc".into(), "no".into(), 0),
            ]
        }
        Some(Modal::Input { .. }) => vec![
            (key_glyph("↵", g), "save".into(), 0),
            ("esc".into(), "cancel".into(), 0),
        ],
        None => {
            let mut seen: Vec<(String, String, usize)> = Vec::new();
            for b in bindings(m) {
                let shown = match b.show {
                    Show::Help => false,
                    Show::Full => layout != Layout::Compact,
                    Show::Always => true,
                };
                // A typed line names its row, so any row the key acts on counts.
                let acts = if layout == Layout::Line && b.row {
                    (0..m.len()).any(|cursor| {
                        b.acts(&Launcher {
                            cursor,
                            ..m.clone()
                        })
                    })
                } else {
                    b.acts(m)
                };
                if !shown || !acts {
                    continue;
                }
                let key = match (layout, b.glyph, b.row) {
                    (Layout::Line, "↵", _) => "number".to_string(),
                    (Layout::Line, k, true) => format!("{k}<n>"),
                    (_, k, _) => key_glyph(k, g),
                };
                // When the width runs out, the way out and the key list stay.
                let rank = match (b.glyph, b.show) {
                    ("?" | "q" | "esc", _) => 0,
                    (_, Show::Always) => 1,
                    _ => 2,
                };
                // A typed line cannot tell two Enters apart, so the first one names it.
                let dup = seen
                    .iter()
                    .any(|(k, l, _)| *k == key && (l == b.label || layout == Layout::Line));
                if !dup {
                    seen.push((key, b.label.to_string(), rank));
                }
            }
            seen
        }
    };
    if layout == Layout::Line {
        let text: Vec<String> = pairs.iter().map(|(k, l, _)| format!("{k} {l}")).collect();
        return vec![piece(text.join(", "), Tone::Muted)];
    }
    let gap = if layout == Layout::Full { "   " } else { "  " };
    let width = |(k, l, _): &(String, String, usize)| text_width(k) + 1 + text_width(l);
    let mut keep = vec![false; pairs.len()];
    let mut used = 0;
    for rank in 0..3 {
        for (i, pair) in pairs.iter().enumerate().filter(|(_, p)| p.2 == rank) {
            let sep = if used == 0 { 0 } else { gap.len() };
            if used + sep + width(pair) <= cols {
                keep[i] = true;
                used += sep + width(pair);
            }
        }
    }
    let mut out: Styled = Vec::new();
    for ((key, label, _), _) in pairs.into_iter().zip(keep).filter(|(_, k)| *k) {
        if !out.is_empty() {
            out.push(piece(gap, Tone::Muted));
        }
        out.push(piece(key, Tone::Normal));
        out.push(piece(format!(" {label}"), Tone::Muted));
    }
    out
}

fn help(m: &Launcher, g: &Glyphs) -> Vec<Styled> {
    let mut seen: Vec<(String, &str)> = Vec::new();
    for b in bindings(m) {
        let pair = (key_glyph(b.glyph, g), b.label);
        if !seen.contains(&pair) {
            seen.push(pair);
        }
    }
    seen.into_iter()
        .map(|(k, l)| {
            vec![
                piece(format!("  {}", pad(&k, 8)), Tone::Normal),
                piece(l, Tone::Muted),
            ]
        })
        .collect()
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

fn handle(m: &Launcher) -> String {
    match &m.identity {
        Remote::Ready(me) => [&me.username, &me.name, &me.email]
            .into_iter()
            .flatten()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| m.facts.active.clone()),
        _ => m.facts.active.clone(),
    }
}

fn credits_text(m: &Launcher, g: &Glyphs) -> (String, Tone) {
    match &m.credits {
        Remote::Ready(s) => piece(s.clone(), Tone::Good),
        Remote::Loading => piece(g.ellipsis, Tone::Muted),
        Remote::Failed(_) => piece("credits unavailable", Tone::Muted),
    }
}

fn home(m: &Launcher, caps: &Caps, g: &Glyphs) -> Page {
    let f = &m.facts;
    let credits = credits_text(m, g);
    let unavailable = matches!(m.credits, Remote::Failed(_));
    let header = match caps.layout {
        Layout::Full => {
            let identity = match &m.identity {
                Remote::Ready(me) => me.display_label(),
                _ => f.active.clone(),
            };
            let text: [Styled; 3] = if f.signed_in {
                let mut line3 = vec![credits];
                if !unavailable {
                    line3.push(piece(" credits", Tone::Muted));
                }
                [
                    vec![
                        piece("anyr ", Tone::Normal),
                        piece(f.version.clone(), Tone::Muted),
                    ],
                    vec![piece(identity, Tone::Normal)],
                    line3,
                ]
            } else {
                [
                    vec![
                        piece("anyr ", Tone::Normal),
                        piece(f.version.clone(), Tone::Muted),
                    ],
                    vec![piece("not signed in", Tone::Warn)],
                    vec![piece(
                        match f.config_error {
                            Some(_) => format!("fix it: {} config edit", f.bin),
                            None => "press l to sign in".to_string(),
                        },
                        Tone::Muted,
                    )],
                ]
            };
            let mark = caps.mark();
            let width = mark.iter().map(|l| text_width(l)).max().unwrap_or(0) + 4;
            (0..mark.len().max(text.len()))
                .map(|i| {
                    let mut line = vec![piece(pad(mark.get(i).unwrap_or(&""), width), Tone::Brand)];
                    line.extend(text.get(i).cloned().unwrap_or_default());
                    line
                })
                .collect()
        }
        layout => {
            let mark = caps.mark().first().copied().unwrap_or("anyr");
            let mut line = vec![piece(mark, Tone::Brand)];
            if layout == Layout::Line {
                line.push(piece(format!(" {}", f.version), Tone::Muted));
            }
            if f.signed_in {
                line.push(piece(format!(" · {}", handle(m)), Tone::Normal));
                line.push(piece(" · ", Tone::Normal));
                line.push(credits);
                if layout == Layout::Line && !unavailable {
                    line.push(piece(" credits", Tone::Muted));
                }
            } else {
                line.push(piece(" · not signed in", Tone::Warn));
            }
            vec![line]
        }
    };
    let id_w = f.rows.iter().map(|r| r.agent.id.len()).max().unwrap_or(0);
    let name_w = f
        .rows
        .iter()
        .map(|r| text_width(r.agent.name))
        .max()
        .unwrap_or(0);
    let body = f
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut line = vec![lead(caps.layout, g, i, m.cursor, f.rows.len())];
            if caps.layout == Layout::Full {
                line.push(piece(pad(r.agent.id, id_w + 3), Tone::Normal));
                line.push(piece(pad(r.agent.name, name_w + 3), Tone::Muted));
            } else {
                line.push(piece(pad(r.agent.id, id_w + 2), Tone::Normal));
            }
            line.extend(detail(r));
            line
        })
        .collect();
    Page {
        header,
        body,
        cursor: Some(m.cursor),
        command: None,
    }
}

/// What an agent row says after its name: the model, an own account, and
/// the routing terms that are on.
fn detail(r: &AgentRow) -> Styled {
    if r.path.is_none() {
        return vec![piece("not installed", Tone::Muted)];
    }
    let mut out = vec![piece(r.model.text(), Tone::Model)];
    let mut tags: Vec<&str> = Vec::new();
    if r.account.is_own() {
        tags.push(r.account.text());
    }
    for (on, tag) in [
        (r.exacto, "exacto"),
        (r.tools, "tools"),
        (r.context_1m, "1M"),
    ] {
        if on {
            tags.push(tag);
        }
    }
    for tag in tags {
        out.push(piece(format!(" · {tag}"), Tone::Muted));
    }
    out
}

fn field_label(field: Field) -> &'static str {
    match field {
        Field::Model => "model",
        Field::Account => "account",
        Field::Args => "args",
        Field::Yolo => "yolo",
        Field::Exacto => "exacto",
        Field::Tools => "tools",
        Field::Context1m => "1M ctx",
        Field::Tier(t) => match t {
            crate::cmd::settings::Tier::Haiku => "haiku",
            crate::cmd::settings::Tier::Sonnet => "sonnet",
            crate::cmd::settings::Tier::Opus => "opus",
            crate::cmd::settings::Tier::Fable => "fable",
        },
        Field::Install => "install",
    }
}

/// The value a row shows, and whether it is set here, when it can be.
fn field_value(r: &AgentRow, field: Field) -> (String, Option<bool>) {
    let of = |v: &Value| (v.text().to_string(), Some(v.is_own()));
    match field {
        Field::Model => of(&r.model),
        Field::Account => of(&r.account),
        Field::Args => of(&r.args),
        Field::Yolo => of(&r.yolo),
        Field::Exacto => (on_off(r.exacto).into(), None),
        Field::Tools => (on_off(r.tools).into(), None),
        Field::Context1m => (on_off(r.context_1m).into(), None),
        Field::Tier(t) => r
            .tiers
            .iter()
            .find(|(x, _)| *x == t)
            .map_or((String::new(), None), |(_, v)| of(v)),
        Field::Install => (r.agent.install.to_string(), None),
    }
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
            body: Vec::new(),
            cursor: None,
            command: None,
        };
    };
    if let (Layout::Full, Some(path)) = (layout, &row.path) {
        let used: usize = header.iter().map(|(t, _)| text_width(t)).sum();
        let gap = cols.saturating_sub(used + text_width(path)).max(3);
        header.push(piece(format!("{}{path}", " ".repeat(gap)), Tone::Muted));
    }
    let fields = Field::for_agent(agent);
    let label_w = if layout == Layout::Full { 13 } else { 9 };
    let body = fields
        .iter()
        .enumerate()
        .map(|(i, &field)| {
            let (value, own) = field_value(row, field);
            let tone = match field {
                Field::Model | Field::Tier(_) => Tone::Model,
                Field::Install => Tone::Muted,
                _ => Tone::Normal,
            };
            let mut line = vec![
                lead(layout, g, i, m.cursor, fields.len()),
                piece(pad(field_label(field), label_w), Tone::Muted),
            ];
            match (layout, own) {
                (Layout::Full, Some(own)) => {
                    line.push(piece(pad(&value, 34), tone));
                    line.push(piece(if own { "set here" } else { "default" }, Tone::Muted));
                }
                (_, Some(true)) => {
                    line.push(piece(value, tone));
                    line.push(piece(" *", Tone::Brand));
                }
                _ => line.push(piece(value, tone)),
            }
            line
        })
        .collect();
    let command = m.field().map(|field| match field.setting(agent) {
        None => format!("$ {} agents install {}", f.bin, agent.id),
        Some(s) => {
            let arg = match field {
                Field::Model | Field::Tier(_) => "<id>",
                Field::Account => "<name>",
                Field::Args => "<args>",
                _ => "on|off",
            };
            format!("$ {} config set {} {arg}", f.bin, s.key())
        }
    });
    Page {
        header: vec![header],
        body,
        cursor: Some(m.cursor),
        command,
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
        "not signed in".to_string()
    } else {
        match &m.identity {
            Remote::Ready(me) if full => me.display_label(),
            Remote::Ready(_) => handle(m),
            Remote::Loading => g.ellipsis.to_string(),
            Remote::Failed(_) => "unavailable".to_string(),
        }
    };
    let mut info: Vec<(&str, (String, Tone))> = vec![("user", piece(user, Tone::Normal))];
    if let Remote::Ready(me) = &m.identity {
        if let Some(plan) = me.plan.as_ref().filter(|p| !p.is_empty()) {
            info.push(("plan", piece(plan.clone(), Tone::Normal)));
        }
    }
    if f.signed_in {
        info.push(("credits", credits_text(m, g)));
    }
    info.push(("key", piece(f.key_masked.clone(), Tone::Normal)));
    if full {
        info.push(("gateway", piece(f.base_url.clone(), Tone::Muted)));
    }
    let label_w = if full { 11 } else { 9 };
    let mut body: Vec<Styled> = info
        .into_iter()
        .map(|(label, value)| {
            vec![
                piece(format!("  {}", pad(label, label_w)), Tone::Muted),
                value,
            ]
        })
        .collect();
    body.push(Vec::new());
    let first = body.len();
    let name_w = f
        .accounts
        .iter()
        .map(|a| text_width(&a.name))
        .max()
        .unwrap_or(0)
        + 2;
    for (i, a) in f.accounts.iter().enumerate() {
        let active = a.name == f.active;
        let dot = if active { g.on } else { g.off };
        let key = if full {
            a.key_masked.clone()
        } else {
            key_tail(&a.key_masked)
        };
        body.push(vec![
            lead(layout, g, i, m.cursor, f.accounts.len()),
            piece(
                format!("{dot} "),
                if active { Tone::Good } else { Tone::Muted },
            ),
            piece(pad(&a.name, name_w), Tone::Normal),
            piece(key, Tone::Muted),
        ]);
    }
    let command = f.accounts.get(m.cursor).map(|a| {
        if a.name == f.active {
            format!("$ {} whoami", f.bin)
        } else {
            format!("$ {} account use {}", f.bin, a.name)
        }
    });
    Page {
        header: vec![title(g, "Account")],
        cursor: (!f.accounts.is_empty()).then_some(first + m.cursor),
        body,
        command,
    }
}

fn pref_row(f: &Facts, pref: Pref, full: bool) -> (&'static str, String) {
    match pref {
        Pref::Model => ("model", f.default_model.clone()),
        Pref::Agent => (
            "agent",
            match (&f.default_agent, &f.last_agent) {
                (Some(a), _) => a.clone(),
                (None, Some(last)) if full => format!("last used ({last})"),
                _ => "last used".into(),
            },
        ),
        Pref::AutoUpdate => (
            if full { "auto-update" } else { "update" },
            on_off(f.auto_update.unwrap_or(true)).into(),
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
    let label_w = if full { 13 } else { 9 };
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
        body,
        cursor: Some(m.cursor),
        command,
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
        Login::Failed(err) => vec![line(format!("{indent}Sign-in failed: {err}"), Tone::Warn)],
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
        header: vec![title(g, "Sign in")],
        body,
        cursor: None,
        command: Some(format!("$ {} login --device", m.facts.bin)),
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
        out.push_str(&format!("account  {}  {}\n", f.active, f.key_masked));
        out.push_str(&format!("credits  not checked, run: {} credits\n", f.bin));
    } else {
        out.push_str(&format!(
            "account  {}  not signed in, run: {} login\n",
            f.active, f.bin
        ));
    }
    let id_w = f.rows.iter().map(|r| r.agent.id.len()).max().unwrap_or(0) + 2;
    let details: Vec<String> = f
        .rows
        .iter()
        .map(|r| match r.path {
            Some(_) => detail(r).into_iter().map(|(t, _)| t).collect(),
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
