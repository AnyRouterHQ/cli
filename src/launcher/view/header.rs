//! The Home header. Every field sits in a slot that keeps its place while the
//! value is still on its way, so nothing moves when it arrives.
//!
//! | width   | header                                                      |
//! |---------|-------------------------------------------------------------|
//! | 100+    | logo, then version, account and credits lines with labels    |
//! | 60-99   | logo, then version, account and credits lines                |
//! | 40-59   | one line: mark, email, credits                               |
//! | below   | one line: mark, credits                                      |
//!
//! A window under 20 rows drops the logo first and uses the one line.

use super::{cached, email_of, pad, piece, pretty_usd, signed_out_text, why, Launcher, Remote};
use crate::term::{
    text_width, Caps, GlyphSet, Glyphs, Layout, Styled, Tone, MARK_LINE, MARK_LINE_ASCII,
};
use unicode_width::UnicodeWidthChar;

/// Labelled lines from this width; compact ones below it.
const WIDE_FROM: usize = 100;
/// The logo needs this many rows, or the agent list loses its room.
const LOGO_ROWS: usize = 20;
/// An email shorter than this is not worth showing.
const MIN_EMAIL: usize = 8;
/// Below this width the email is left out and the credits stay.
const EMAIL_FROM: usize = 40;

/// What is known of one header field.
enum Slot {
    Loading,
    Ready(String),
    Stale(String),
    Failed(String),
}

impl Slot {
    /// The slot as styled pieces. The value is cut in the middle to fit
    /// `room`, the note after it never is. `retry` is the key that fixes a failure.
    fn pieces(&self, room: usize, tone: Tone, retry: &str, g: &Glyphs) -> Styled {
        let note = |text: &str| piece(format!(" · {text}"), Tone::Muted);
        match self {
            Slot::Loading => vec![piece(format!("loading{}", g.ellipsis), Tone::Muted)],
            Slot::Ready(v) => vec![piece(clip_middle(v, room, g.ellipsis), tone)],
            Slot::Stale(v) => {
                let room = room.saturating_sub(text_width(" · stale"));
                vec![piece(clip_middle(v, room, g.ellipsis), tone), note("stale")]
            }
            Slot::Failed(reason) => {
                let room = room.saturating_sub(text_width(retry) + 3);
                vec![
                    piece(clip_middle(reason, room, g.ellipsis), Tone::Muted),
                    note(retry),
                ]
            }
        }
    }
}

/// `text` cut to `room` columns, keeping its start and its end.
fn clip_middle(text: &str, room: usize, ellipsis: &str) -> String {
    if text_width(text) <= room {
        return text.to_string();
    }
    let keep = room.saturating_sub(text_width(ellipsis));
    let (head_room, tail_room) = (keep - keep / 2, keep / 2);
    let mut head = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > head_room {
            break;
        }
        used += w;
        head.push(c);
    }
    let mut tail: Vec<char> = Vec::new();
    let mut used = 0;
    for c in text.chars().rev() {
        let w = c.width().unwrap_or(0);
        if used + w > tail_room {
            break;
        }
        used += w;
        tail.push(c);
    }
    tail.reverse();
    format!("{head}{ellipsis}{}", tail.into_iter().collect::<String>())
}

fn width(line: &Styled) -> usize {
    line.iter().map(|(t, _)| text_width(t)).sum()
}

/// The account as the header names it: its profile, then the email of the
/// identity, or of the cached one while the lookup runs or fails. `named`
/// is false where the room is tight, and the email stands alone.
fn account(m: &Launcher, named: bool) -> Slot {
    let shown = |who: String| {
        if named {
            format!("{} · {who}", m.facts.active)
        } else {
            who
        }
    };
    let held = || {
        cached(m)
            .and_then(|id| id.who())
            .map(|w| shown(w.to_string()))
    };
    match &m.identity {
        Remote::Ready(me) => Slot::Ready(shown(email_of(m, me))),
        Remote::Stale(me, _) => Slot::Stale(shown(email_of(m, me))),
        Remote::Loading => held().map_or(Slot::Loading, Slot::Ready),
        Remote::Failed(reason) => held().map_or_else(|| Slot::Failed(why(reason)), Slot::Stale),
    }
}

/// The account line where both lookups failed together: the profile alone, so
/// the one failure note and its retry key, on the credits, are the only ones.
fn account_beside(m: &Launcher, credit: &Slot) -> Slot {
    match (account(m, true), credit) {
        (Slot::Failed(_), Slot::Failed(_)) => Slot::Ready(m.facts.active.clone()),
        (slot, _) => slot,
    }
}

/// The credits and whether they are spent. `noun` adds the word "credits".
fn credits(m: &Launcher, noun: bool) -> (Slot, Tone) {
    let word = if noun { " credits" } else { "" };
    match &m.credits {
        Remote::Ready(raw) | Remote::Stale(raw, _) => {
            let (text, spent) = pretty_usd(raw);
            let tone = if spent { Tone::Warn } else { Tone::Good };
            let text = format!("{text}{word}");
            match &m.credits {
                Remote::Ready(_) => (Slot::Ready(text), tone),
                _ => (Slot::Stale(text), tone),
            }
        }
        Remote::Loading => (Slot::Loading, Tone::Muted),
        Remote::Failed(_) if m.key_rejected() => (Slot::Failed("key rejected".into()), Tone::Warn),
        Remote::Failed(reason) => (Slot::Failed(why(reason)), Tone::Muted),
    }
}

/// The key that follows a failure. A refused key is not helped by a retry.
fn retry(m: &Launcher, short: bool) -> &'static str {
    match (m.key_rejected(), short) {
        (true, true) => "l sign in",
        (true, false) => "l sign in again",
        (false, _) => "r retry",
    }
}

pub(super) fn header(
    m: &Launcher,
    caps: &Caps,
    g: &Glyphs,
    cols: usize,
    rows: usize,
) -> Vec<Styled> {
    let mark = caps.mark();
    if caps.layout != Layout::Full || rows < LOGO_ROWS || mark.is_empty() {
        let name = match (mark.is_empty(), caps.glyphs) {
            (true, _) => "anyr",
            (_, GlyphSet::Unicode) => MARK_LINE,
            (_, GlyphSet::Ascii) => MARK_LINE_ASCII,
        };
        let version = (caps.layout == Layout::Line).then_some(m.facts.version.as_str());
        return vec![one_line(m, g, name, version, cols)];
    }
    let mark_w = mark.iter().map(|l| text_width(l)).max().unwrap_or(0) + 4;
    let room = cols.saturating_sub(mark_w);
    let text = if cols >= WIDE_FROM {
        wide(m, g, room)
    } else {
        compact(m, g, room)
    };
    // The text sits in the middle of the taller logo.
    let top = mark.len().saturating_sub(text.len()) / 2;
    (0..mark.len().max(text.len()))
        .map(|i| {
            let mut line = vec![piece(pad(mark.get(i).unwrap_or(&""), mark_w), Tone::Brand)];
            line.extend(
                i.checked_sub(top)
                    .and_then(|i| text.get(i))
                    .cloned()
                    .unwrap_or_default(),
            );
            line
        })
        .collect()
}

fn signed_out(m: &Launcher) -> [Styled; 2] {
    let f = &m.facts;
    let how = match (&f.config_error, f.accounts.iter().any(|a| a.has_key)) {
        (Some(e), _) => e.clone(),
        (None, true) => "press l to sign in, or a to switch account".to_string(),
        (None, false) => "press l to sign in".to_string(),
    };
    [
        vec![piece(signed_out_text(m), Tone::Warn)],
        vec![piece(how, Tone::Muted)],
    ]
}

/// Three labelled lines, the labels in one column.
fn wide(m: &Launcher, g: &Glyphs, room: usize) -> [Styled; 3] {
    const LABEL: usize = 9;
    let label = |text: &str| piece(pad(text, LABEL), Tone::Muted);
    let f = &m.facts;
    let channel = f.channel.clone().unwrap_or_else(|| "stable".into());
    let first = vec![
        piece(pad("anyr", LABEL), Tone::Normal),
        piece(format!("{} · {channel}", f.version), Tone::Muted),
    ];
    if !f.signed_in {
        let [who, how] = signed_out(m);
        let mut second = vec![label("account")];
        second.extend(who);
        let mut third = vec![label("")];
        third.extend(how);
        return [first, second, third];
    }
    let room = room.saturating_sub(LABEL);
    let mut second = vec![label("account")];
    let (credit_slot, credit_tone) = credits(m, false);
    let slot = account_beside(m, &credit_slot);
    let key = cached(m).and_then(|id| id.key_name.clone());
    // The key name goes first when the line is short.
    let key = key.filter(|k| room >= MIN_EMAIL + 3 + text_width(k) + 12);
    let value_room = room.saturating_sub(key.as_deref().map_or(0, |k| 3 + text_width(k)));
    second.extend(slot.pieces(value_room, Tone::Normal, retry(m, false), g));
    if let (Some(k), Slot::Ready(_) | Slot::Stale(_)) = (key, &slot) {
        second.push(piece(format!(" · {k}"), Tone::Muted));
    }
    let (slot, tone) = (credit_slot, credit_tone);
    let plan = m
        .identity
        .value()
        .and_then(|me| me.plan.clone())
        .filter(|p| !p.is_empty());
    let mut third = vec![label("credits")];
    third.extend(slot.pieces(room, tone, retry(m, false), g));
    if let (Some(p), Slot::Ready(_) | Slot::Stale(_)) = (plan, &slot) {
        third.push(piece(format!(" · {p}"), Tone::Muted));
    }
    if let (Some(today), Slot::Ready(_)) = (&m.today, &slot) {
        third.push(piece(
            format!(" · today {}", pretty_usd(today).0),
            Tone::Muted,
        ));
    }
    [first, second, third]
}

/// Version, account and credits, one per line.
fn compact(m: &Launcher, g: &Glyphs, room: usize) -> [Styled; 3] {
    let f = &m.facts;
    let first = vec![
        piece("anyr ", Tone::Normal),
        piece(f.version.clone(), Tone::Muted),
    ];
    if !f.signed_in {
        let [who, how] = signed_out(m);
        return [first, who, how];
    }
    // A value names itself. A placeholder or a failure says whose it is.
    let line = |label: &str, slot: &Slot, tone: Tone| {
        let named = !matches!(slot, Slot::Ready(_) | Slot::Stale(_));
        let room = room.saturating_sub(if named { label.len() + 1 } else { 0 });
        let mut line = if named {
            vec![piece(format!("{label} "), Tone::Muted)]
        } else {
            Vec::new()
        };
        line.extend(slot.pieces(room, tone, retry(m, false), g));
        line
    };
    let (credit, tone) = credits(m, true);
    [
        first,
        line("account", &account_beside(m, &credit), Tone::Normal),
        line("credits", &credit, tone),
    ]
}

/// `▲ anyr · email · $credits`. The email is cut first and the credits never.
fn one_line(m: &Launcher, g: &Glyphs, name: &str, version: Option<&str>, cols: usize) -> Styled {
    let mut line = vec![piece(name, Tone::Brand)];
    if let Some(v) = version {
        line.push(piece(format!(" {v}"), Tone::Muted));
    }
    if !m.facts.signed_in {
        line.push(piece(format!(" · {}", signed_out_text(m)), Tone::Warn));
        return line;
    }
    let typed = version.is_some();
    let (credit, tone) = credits(m, typed);
    // WHY: both lookups usually fail together, and the reason says it once.
    let account = match (account(m, false), &credit) {
        (Slot::Failed(_), Slot::Failed(_)) => Slot::Ready(m.facts.active.clone()),
        // The credits carry the one "stale".
        (Slot::Stale(v), Slot::Stale(_)) => Slot::Ready(v),
        (slot, _) => slot,
    };
    let credit = credit.pieces(usize::MAX, tone, retry(m, true), g);
    let room = cols.saturating_sub(width(&line) + 3 + width(&credit) + 3);
    if cols >= EMAIL_FROM && room >= MIN_EMAIL {
        line.push(piece(" · ", Tone::Normal));
        line.extend(account.pieces(room, Tone::Normal, retry(m, true), g));
    }
    line.push(piece(" · ", Tone::Normal));
    line.extend(credit);
    line
}
