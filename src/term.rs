//! Terminal capabilities and color helpers. One palette per color depth;
//! silent when not a TTY or when `NO_COLOR` is set. No extra crates — keep
//! startup cheap.

use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};

pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";
pub const DIM: &str = "\x1b[2m";

/// Styled text: pieces of one line, each with its own tone.
pub type Styled = Vec<(String, Tone)>;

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
    /// Brand orange — the logo and the cursor.
    Brand,
}

/// A color a terminal at some depth can show. `Ansi` is one of the 16 named
/// colors, `Indexed` one of the 256-color table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Rgb(u8, u8, u8),
    Indexed(u8),
    Ansi(u8),
}

impl Color {
    fn fg_params(self) -> String {
        match self {
            Color::Rgb(r, g, b) => format!("38;2;{r};{g};{b}"),
            Color::Indexed(n) => format!("38;5;{n}"),
            Color::Ansi(n) if n < 8 => (30 + n).to_string(),
            Color::Ansi(n) => (90 + n - 8).to_string(),
        }
    }
}

/// A color role. Each depth's `Palette` says what it looks like there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hue {
    Magenta,
    Blue,
    Teal,
    Success,
    Brand,
    Accent,
    Yellow,
    Danger,
    White,
    Muted,
    Label,
}

impl Hue {
    pub const ALL: [Hue; 11] = [
        Hue::Magenta,
        Hue::Blue,
        Hue::Teal,
        Hue::Success,
        Hue::Brand,
        Hue::Accent,
        Hue::Yellow,
        Hue::Danger,
        Hue::White,
        Hue::Muted,
        Hue::Label,
    ];
}

pub const MAGENTA: Hue = Hue::Magenta;
pub const BLUE: Hue = Hue::Blue;
pub const TEAL: Hue = Hue::Teal;
pub const SUCCESS: Hue = Hue::Success;
/// Site orange #F6821F — brand accent (help, links, TUI).
pub const BRAND: Hue = Hue::Brand;
pub const ORANGE: Hue = Hue::Brand;
pub const YELLOW: Hue = Hue::Yellow;
pub const DANGER: Hue = Hue::Danger;
pub const WHITE: Hue = Hue::White;
pub const MUTED: Hue = Hue::Muted;
pub const LABEL: Hue = Hue::Label;

/// Every color one screen uses, at one depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub magenta: Color,
    pub blue: Color,
    pub teal: Color,
    pub success: Color,
    pub brand: Color,
    pub accent: Color,
    pub yellow: Color,
    pub danger: Color,
    pub white: Color,
    pub muted: Color,
    pub label: Color,
    /// Tint under the selected row. `None` where no background is distinct
    /// from the text colors; the cursor glyph and bold still mark the row.
    pub selected_bg: Option<Color>,
}

impl Palette {
    pub const fn hue(&self, hue: Hue) -> Color {
        match hue {
            Hue::Magenta => self.magenta,
            Hue::Blue => self.blue,
            Hue::Teal => self.teal,
            Hue::Success => self.success,
            Hue::Brand => self.brand,
            Hue::Accent => self.accent,
            Hue::Yellow => self.yellow,
            Hue::Danger => self.danger,
            Hue::White => self.white,
            Hue::Muted => self.muted,
            Hue::Label => self.label,
        }
    }
}

/// GrokNight, the colors every screen was drawn in before depth detection.
pub const PALETTE_TRUECOLOR: Palette = Palette {
    magenta: Color::Rgb(187, 154, 247),
    blue: Color::Rgb(122, 162, 247),
    teal: Color::Rgb(58, 149, 171),
    success: Color::Rgb(158, 206, 106),
    brand: Color::Rgb(246, 130, 31),
    accent: Color::Rgb(230, 160, 60),
    yellow: Color::Rgb(224, 175, 104),
    danger: Color::Rgb(247, 118, 142),
    white: Color::Rgb(225, 225, 225),
    muted: Color::Rgb(108, 108, 108),
    label: Color::Rgb(200, 200, 200),
    selected_bg: Some(Color::Rgb(46, 46, 51)),
};

/// Nearest entries of the xterm 256-color table.
pub const PALETTE_256: Palette = Palette {
    magenta: Color::Indexed(141),
    blue: Color::Indexed(111),
    teal: Color::Indexed(67),
    success: Color::Indexed(149),
    brand: Color::Indexed(208),
    accent: Color::Indexed(179),
    yellow: Color::Indexed(179),
    danger: Color::Indexed(210),
    white: Color::Indexed(254),
    muted: Color::Indexed(242),
    label: Color::Indexed(251),
    selected_bg: Some(Color::Indexed(236)),
};

/// The 16 named colors. Yellow stands in for the brand orange: terminals draw
/// it orange or brown, and no other named color is closer.
pub const PALETTE_16: Palette = Palette {
    magenta: Color::Ansi(13),
    blue: Color::Ansi(12),
    teal: Color::Ansi(6),
    success: Color::Ansi(10),
    brand: Color::Ansi(3),
    accent: Color::Ansi(11),
    yellow: Color::Ansi(11),
    danger: Color::Ansi(9),
    white: Color::Ansi(15),
    muted: Color::Ansi(8),
    label: Color::Ansi(7),
    selected_bg: None,
};

/// How many colors the terminal shows. Ordered: `None` < `C16` < `C256` < `True`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColorDepth {
    None,
    C16,
    C256,
    True,
}

impl ColorDepth {
    /// `None` when the terminal shows no color.
    pub const fn palette(self) -> Option<&'static Palette> {
        match self {
            ColorDepth::None => None,
            ColorDepth::C16 => Some(&PALETTE_16),
            ColorDepth::C256 => Some(&PALETTE_256),
            ColorDepth::True => Some(&PALETTE_TRUECOLOR),
        }
    }
}

/// Which character set the screens draw with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphSet {
    Unicode,
    Ascii,
}

/// The glyphs a screen draws with, one constant per `GlyphSet`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyphs {
    pub cursor: &'static str,
    pub dots: &'static str,
    pub rule: &'static str,
    pub up: &'static str,
    pub down: &'static str,
    pub ellipsis: &'static str,
    pub enter: &'static str,
    pub back: &'static str,
    pub on: &'static str,
    pub off: &'static str,
}

pub const GLYPHS_UNICODE: Glyphs = Glyphs {
    cursor: "❯",
    dots: "·",
    rule: "─",
    up: "↑",
    down: "↓",
    ellipsis: "…",
    enter: "↵",
    back: "‹",
    on: "●",
    off: "○",
};

pub const GLYPHS_ASCII: Glyphs = Glyphs {
    cursor: ">",
    dots: "-",
    rule: "-",
    up: "^",
    down: "v",
    ellipsis: "...",
    enter: "enter",
    back: "<",
    on: "*",
    off: "o",
};

impl GlyphSet {
    pub const fn glyphs(self) -> &'static Glyphs {
        match self {
            GlyphSet::Unicode => &GLYPHS_UNICODE,
            GlyphSet::Ascii => &GLYPHS_ASCII,
        }
    }

    /// The last step of drawing a screen. Unicode passes through. ASCII turns
    /// `…` into `...`, `·` into `-`, and any other non-ASCII char into `?`.
    pub fn fold(self, text: &str) -> String {
        if self == GlyphSet::Unicode {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '…' => out.push_str("..."),
                '·' | '−' => out.push('-'),
                c if c.is_ascii() => out.push(c),
                _ => out.push('?'),
            }
        }
        out
    }
}

/// What draws the launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    /// Full-screen model on the alternate screen.
    Fullscreen,
    /// Numbered prompt, plain lines.
    Line,
    /// Nothing draws: output is piped or captured.
    None,
}

/// How much a screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// 3-row logo and the name column.
    Full,
    /// One-line mark and no name column.
    Compact,
    Line,
}

/// What this terminal can show, from the environment and the window size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub driver: Driver,
    pub color: ColorDepth,
    pub glyphs: GlyphSet,
    pub layout: Layout,
}

/// Columns and rows below which only the line driver fits.
const LINE_BELOW: (usize, usize) = (28, 8);
/// Columns and rows from which the full layout fits.
const FULL_FROM: (usize, usize) = (60, 18);

impl Caps {
    /// Pure: the environment, whether stdout is a terminal, and its size in
    /// columns and rows decide everything.
    pub fn detect(env: &BTreeMap<String, String>, is_tty: bool, cols: usize, rows: usize) -> Caps {
        let get = |k: &str| env.get(k).cloned();
        Caps::from_lookup(&get, is_tty, cols, rows)
    }

    fn from_lookup(
        get: &dyn Fn(&str) -> Option<String>,
        is_tty: bool,
        cols: usize,
        rows: usize,
    ) -> Caps {
        let tui_off = get("ANYR_TUI").is_some_and(|v| is_falsy(&v));
        let driver = if !is_tty {
            Driver::None
        } else if is_dumb(get) || tui_off || cols < LINE_BELOW.0 || rows < LINE_BELOW.1 {
            Driver::Line
        } else {
            Driver::Fullscreen
        };
        let layout = match driver {
            Driver::Fullscreen if cols >= FULL_FROM.0 && rows >= FULL_FROM.1 => Layout::Full,
            Driver::Fullscreen => Layout::Compact,
            Driver::Line | Driver::None => Layout::Line,
        };
        Caps {
            driver,
            color: detect_color(get, is_tty),
            glyphs: detect_glyphs(get),
            layout,
        }
    }

    /// The logo rows for this terminal; empty when nothing draws.
    pub fn mark(&self) -> &'static [&'static str] {
        match (self.driver, self.layout, self.glyphs) {
            (Driver::None, _, _) => &[],
            (_, Layout::Full, GlyphSet::Unicode) => &TUI_MARK_LINES,
            (_, Layout::Full, GlyphSet::Ascii) => &MARK_ASCII_LINES,
            (_, _, GlyphSet::Unicode) => &[MARK_LINE],
            (_, _, GlyphSet::Ascii) => &[MARK_LINE_ASCII],
        }
    }
}

fn is_falsy(v: &str) -> bool {
    let v = v.trim();
    v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no")
}

fn is_truthy(v: &str) -> bool {
    let v = v.trim();
    v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
}

/// `TERM=dumb`: the terminal cannot take colors or cursor moves.
fn is_dumb(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get("TERM").is_some_and(|t| t.trim() == "dumb")
}

fn detect_color(get: &dyn Fn(&str) -> Option<String>, is_tty: bool) -> ColorDepth {
    if get("NO_COLOR").is_some() || is_dumb(get) || !is_tty {
        return ColorDepth::None;
    }
    let colorterm = get("COLORTERM").unwrap_or_default().to_ascii_lowercase();
    if colorterm == "truecolor" || colorterm == "24bit" || get("WT_SESSION").is_some() {
        ColorDepth::True
    } else if get("TERM").is_some_and(|t| t.contains("256color")) {
        ColorDepth::C256
    } else {
        ColorDepth::C16
    }
}

/// ASCII for `ANYR_ASCII`, a dumb terminal, or on Unix a locale that is not
/// UTF-8. With no locale variable set there is nothing to go by: Unicode.
fn detect_glyphs(get: &dyn Fn(&str) -> Option<String>) -> GlyphSet {
    if get("ANYR_ASCII").is_some_and(|v| is_truthy(&v)) || is_dumb(get) {
        return GlyphSet::Ascii;
    }
    if cfg!(unix) {
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .filter_map(|k| get(k))
            .find(|v| !v.trim().is_empty());
        if locale.is_some_and(|v| !v.to_ascii_lowercase().contains("utf")) {
            return GlyphSet::Ascii;
        }
    }
    GlyphSet::Unicode
}

fn process_env(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

/// `TERM=dumb` in this process.
pub fn dumb_terminal() -> bool {
    is_dumb(&process_env)
}

/// Color depth of stdout: `None` for a pipe, `NO_COLOR` or `TERM=dumb`.
pub fn color_depth() -> ColorDepth {
    detect_color(&process_env, io::stdout().is_terminal())
}

/// Color depth from the environment alone, for screens that only run on a
/// terminal.
pub fn terminal_color_depth() -> ColorDepth {
    detect_color(&process_env, true)
}

pub fn color_enabled() -> bool {
    color_depth() != ColorDepth::None
}

/// The escape that sets `hue` as the foreground at the depth of this
/// terminal. Callers check `color_enabled` first; with no depth it falls back
/// to 16 colors so the escape is never empty.
pub fn sgr(hue: Hue) -> String {
    let palette = terminal_color_depth().palette().unwrap_or(&PALETTE_16);
    format!("\x1b[{}m", palette.hue(hue).fg_params())
}

/// A writer that turns the 256-color escapes for the first 16 colors into the
/// plain 16-color ones (`ESC[38;5;10m` into `ESC[92m`). crossterm writes the
/// named colors the first way, which a 16-color terminal does not understand.
/// Anything else passes through unchanged. A no-op unless `active`.
pub struct Sgr16<W: io::Write> {
    inner: W,
    active: bool,
    /// An escape that has not ended yet; it can arrive in pieces.
    pending: Vec<u8>,
}

impl<W: io::Write> Sgr16<W> {
    pub fn new(inner: W, active: bool) -> Self {
        Sgr16 {
            inner,
            active,
            pending: Vec::new(),
        }
    }

    /// `1;38;5;10` as `1;92`; None when no parameter needs changing.
    fn rewrite(params: &str) -> Option<String> {
        let parts: Vec<&str> = params.split(';').collect();
        let mut out: Vec<String> = Vec::new();
        let mut changed = false;
        let mut i = 0;
        while i < parts.len() {
            let ground = match parts[i] {
                "38" => Some(0),
                "48" => Some(10),
                _ => None,
            };
            let named = ground
                .filter(|_| parts.get(i + 1) == Some(&"5"))
                .and_then(|g| Some((g, parts.get(i + 2)?.parse::<u8>().ok().filter(|n| *n < 16)?)));
            match named {
                Some((g, n)) => {
                    let base = if n < 8 { 30 + n } else { 82 + n };
                    out.push((base as u16 + g).to_string());
                    changed = true;
                    i += 3;
                }
                None => {
                    out.push(parts[i].to_string());
                    i += 1;
                }
            }
        }
        changed.then(|| out.join(";"))
    }

    fn finish(&mut self, out: &mut Vec<u8>) {
        let seq = std::mem::take(&mut self.pending);
        let rewritten = (seq.last() == Some(&b'm'))
            .then(|| std::str::from_utf8(&seq[2..seq.len() - 1]).ok())
            .flatten()
            .and_then(Self::rewrite);
        match rewritten {
            Some(params) => out.extend_from_slice(format!("\x1b[{params}m").as_bytes()),
            None => out.extend_from_slice(&seq),
        }
    }
}

impl<W: io::Write> io::Write for Sgr16<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if !self.active {
            return self.inner.write(buf);
        }
        let mut out = Vec::with_capacity(buf.len());
        for &b in buf {
            match self.pending.len() {
                0 if b == 0x1b => self.pending.push(b),
                0 => out.push(b),
                1 if b == b'[' => self.pending.push(b),
                1 => {
                    out.append(&mut self.pending);
                    out.push(b);
                }
                _ => {
                    self.pending.push(b);
                    if (0x40..=0x7e).contains(&b) {
                        self.finish(&mut out);
                    }
                }
            }
        }
        self.inner.write_all(&out)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Columns of the terminal on stdout, else `COLUMNS`. `None` for a pipe,
/// where nothing wraps.
pub fn width() -> Option<usize> {
    #[cfg(feature = "native")]
    if io::stdout().is_terminal() {
        if let Ok((w, _)) = crossterm::terminal::size() {
            if w > 0 {
                return Some(w as usize);
            }
        }
    }
    std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|n: &usize| *n > 0)
}

/// Display columns of plain text (wide characters count two).
pub fn text_width(s: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(s)
}

/// Cut plain text to `max` display columns, ending in `…` when cut.
pub fn truncate(s: &str, max: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    if text_width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > max - 1 {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

/// Cut a line that may hold color codes to `max` visible columns. Escape
/// sequences pass through untouched and do not count; a cut line ends in
/// `…` plus a reset so the color does not bleed into the next line.
pub fn truncate_ansi(s: &str, max: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    if text_width(&strip_ansi(s)) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            out.push(c);
            if chars.peek() == Some(&'[') {
                for n in chars.by_ref() {
                    out.push(n);
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        let w = c.width().unwrap_or(0);
        if used + w > max.saturating_sub(1) {
            break;
        }
        out.push(c);
        used += w;
    }
    if max > 0 {
        out.push('…');
    }
    if out.contains('\x1b') {
        out.push_str(RESET);
    }
    out
}

/// Drop `ESC [ … letter` sequences.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

pub fn paint(hue: Hue, text: &str) -> String {
    match color_depth().palette() {
        Some(palette) => format!("\x1b[{}m{text}{RESET}", palette.hue(hue).fg_params()),
        None => text.to_string(),
    }
}

pub fn bold(text: &str) -> String {
    if !color_enabled() {
        return text.to_string();
    }
    format!("{BOLD}{text}{RESET}")
}

pub fn dim(text: &str) -> String {
    paint(MUTED, text)
}

pub fn accent(text: &str) -> String {
    paint(BRAND, text)
}

pub fn ok(text: &str) -> String {
    paint(SUCCESS, text)
}

pub fn warn(text: &str) -> String {
    paint(YELLOW, text)
}

pub fn err(text: &str) -> String {
    paint(DANGER, &crate::key::mask_secrets(text))
}

pub fn model_id(text: &str) -> String {
    paint(TEAL, text)
}

/// Official AR ligature as half-blocks. Source is `anyrouter-logo-white.png`,
/// not the 32px favicon. Half-blocks fill the cell so the mark stays readable
/// in fonts where braille dots collapse into noise.
pub const MARK_LINES: [&str; 5] = [
    "        ▄█▄▀█████████▄",
    "      ▄█████▄       ███",
    "    ▄███▀  ▀██▄ ▄▄▄███▀",
    "  ▄███▀      ▀██▄▀███▄",
    "▄███▀          ▀██▄▀███▄",
];

// gen-mark: begin (python3 scripts/gen-mark.py --write)
/// The AR mark from `plans/cli-redesign/mark.png` as half-blocks, for the
/// launcher header. Half-blocks fill the cell in every font.
pub const TUI_MARK_LINES: [&str; 5] = [
    "     ▄▄▀█████▄",
    "    ▄███    ▀█",
    "   ██  ▀█▄▄▄█▀",
    " ▄█▀    ▀█▄██",
    "▄█▀      ▀█▄▀█▄",
];

/// The word `anyr` in plain `#`, as tall as `TUI_MARK_LINES`, for `ANYR_ASCII` and
/// terminals that cannot draw half-blocks.
pub const MARK_ASCII_LINES: [&str; 5] = [
    "### ##  # # ###",
    "  # # # # # # #",
    "### # # ### ##",
    "# # # #   # # #",
    "### # # ### # #",
];
// gen-mark: end

/// One-line mark where the block logo does not fit.
pub const MARK_LINE: &str = "▲ anyr";
pub const MARK_LINE_ASCII: &str = "^ anyr";

/// One-line chip: ▲ anyr + official half-block mark + captions.
pub fn brand_chip(captions: &[&str]) -> String {
    let mut out = String::new();
    out.push_str(&accent("▲ anyr"));
    out.push_str("  ");
    out.push_str(&paint(WHITE, MARK_LINES[0].trim()));
    let first = captions.first().copied().unwrap_or("").trim();
    if !first.is_empty() {
        out.push_str("  ");
        out.push_str(first);
    }
    out.push('\n');
    for cap in captions.iter().skip(1) {
        if cap.is_empty() {
            continue;
        }
        out.push_str(cap);
        out.push('\n');
    }
    out
}

/// OSC 8 hyperlink when color/TTY is on; plain URL otherwise.
pub fn link(url: &str) -> String {
    if !color_enabled() {
        return url.to_string();
    }
    format!(
        "\x1b]8;;{url}\x1b\\{}{url}{RESET}\x1b]8;;\x1b\\",
        sgr(BRAND)
    )
}

pub fn tool_color(tool: &str) -> Hue {
    use crate::agents::Tint;
    match crate::agents::agent(tool).map(|a| a.tint) {
        Some(Tint::Orange) => ORANGE,
        Some(Tint::Green) => SUCCESS,
        Some(Tint::White) => WHITE,
        Some(Tint::Blue) => BLUE,
        Some(Tint::Teal) => TEAL,
        Some(Tint::Magenta) => MAGENTA,
        None => BRAND,
    }
}

/// One line of a label/value block: a row, or the thin line between groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelLine {
    /// `label` is padded to the block's label column; `value` is already cut
    /// to the width.
    Row {
        label: String,
        value: String,
    },
    Divider(usize),
}

/// Lay out `label  value` rows from column 0: labels padded to one column,
/// groups split by one thin line, every value cut with `…` so no row is wider
/// than `width`. Empty groups add nothing.
pub fn label_lines(groups: &[&[(&str, String)]], width: Option<usize>) -> Vec<LabelLine> {
    let rows = || groups.iter().flat_map(|g| g.iter());
    let label_w = rows().map(|(l, _)| text_width(l)).max().unwrap_or(0);
    let value_max = width.map(|w| w.saturating_sub(label_w + 2));
    let line_w = rows()
        .map(|(_, v)| label_w + 2 + text_width(v))
        .max()
        .unwrap_or(0)
        .min(60)
        .min(width.unwrap_or(usize::MAX));
    let mut out = Vec::new();
    for (i, group) in groups.iter().filter(|g| !g.is_empty()).enumerate() {
        if i > 0 {
            out.push(LabelLine::Divider(line_w));
        }
        for (label, value) in group.iter() {
            let pad = label_w - text_width(label);
            out.push(LabelLine::Row {
                label: format!("{label}{}", " ".repeat(pad)),
                value: match value_max {
                    Some(max) => truncate(value, max),
                    None => value.clone(),
                },
            });
        }
    }
    out
}

/// `label_lines` for the current terminal, painted: labels dimmed, a thin
/// line between groups. No frame. NO_COLOR drops the dim.
pub fn label_rows(groups: &[&[(&str, String)]]) -> String {
    let mut out = String::new();
    for line in label_lines(groups, width()) {
        match line {
            LabelLine::Row { label, value } => {
                out.push_str(&dim(&label));
                out.push_str("  ");
                out.push_str(&value);
            }
            LabelLine::Divider(w) => out.push_str(&divider(w)),
        }
        out.push('\n');
    }
    out
}

pub fn divider(width: usize) -> String {
    dim(&"─".repeat(width))
}

/// Set by `--no-input` or `ANYR_NO_INPUT=1`: this run never prompts, never
/// opens the launcher and never opens a browser, whatever the terminal is.
static NO_INPUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_no_input(on: bool) {
    NO_INPUT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// `--no-input` or `ANYR_NO_INPUT=1` is on.
pub fn no_input() -> bool {
    NO_INPUT.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn is_interactive() -> bool {
    !no_input() && io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// True when an agent or script drives this run: `--json`, `ANYR_OUTPUT=json`,
/// `--quiet`, `ANYR_QUIET=1`, or no TTY on stdin/stdout. Such runs get no
/// update notices, no background update check and no prompts.
pub fn agent_mode(
    parsed: &crate::parse::ParsedArgs,
    env: &std::collections::BTreeMap<String, String>,
) -> bool {
    machine_output(parsed, env) || !is_interactive()
}

/// `agent_mode` without the TTY check: the run asked for machine output
/// (`--json`, `--quiet`, `ANYR_OUTPUT=json`, `ANYR_QUIET=1`).
pub fn machine_output(
    parsed: &crate::parse::ParsedArgs,
    env: &std::collections::BTreeMap<String, String>,
) -> bool {
    machine_output_flags(&parsed.flags, env)
}

/// `machine_output` for callers that hold only the parsed flags.
pub fn machine_output_flags(
    flags: &std::collections::HashMap<String, crate::parse::FlagValue>,
    env: &std::collections::BTreeMap<String, String>,
) -> bool {
    let on = |k: &str| {
        env.get(k)
            .is_some_and(|v| !matches!(v.trim(), "" | "0" | "false"))
    };
    let flag = |k: &str| matches!(flags.get(k), Some(crate::parse::FlagValue::Bool(true)));
    flag("json")
        || flag("quiet")
        || env
            .get("ANYR_OUTPUT")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("json"))
        || on("ANYR_QUIET")
}

pub fn prompt(label: &str) -> Result<String, String> {
    prompt_from(label, &mut crate::out::stdin_lines())
}

/// `prompt` over an explicit reader, so tests never block on real stdin.
fn prompt_from(label: &str, input: &mut dyn io::BufRead) -> Result<String, String> {
    eprint!("{label}");
    let _ = io::stderr().flush();
    let mut line = String::new();
    input
        .read_line(&mut line)
        .map_err(|e| format!("Could not read input: {e}"))?;
    Ok(line.trim().to_string())
}

/// Read a line with terminal echo disabled (for API keys). Falls back to
/// normal reading when stdin is not a TTY or termios control fails.
///
/// Windows keeps echo on (pre-existing limitation; no new deps).
pub fn prompt_secret(label: &str) -> Result<String, String> {
    #[cfg(unix)]
    {
        if !io::stdin().is_terminal() {
            return prompt(label);
        }

        let fd = libc::STDIN_FILENO;
        // SAFETY: zeroed termios is only a write buffer for tcgetattr.
        let mut original: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: fd 0 is stdin; `original` is a valid termios buffer we own.
        if unsafe { libc::tcgetattr(fd, &mut original) } != 0 {
            return prompt(label);
        }

        // Ctrl-C here must not leave a shell that hides what is typed.
        #[cfg(feature = "native")]
        crate::tui::restore::arm_hidden_prompt();
        let mut hidden = original;
        hidden.c_lflag &= !libc::ECHO;
        // SAFETY: `hidden` is a copy of the termios returned by tcgetattr.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &hidden) } != 0 {
            #[cfg(feature = "native")]
            crate::tui::restore::disarm();
            return prompt(label);
        }

        let result = prompt(label);
        // Restore echo even if read_line failed — restore before return.
        // SAFETY: `original` came from tcgetattr on this same fd.
        let _ = unsafe { libc::tcsetattr(fd, libc::TCSANOW, &original) };
        #[cfg(feature = "native")]
        crate::tui::restore::disarm();
        let _ = io::stderr().write_all(b"\n");
        let _ = io::stderr().flush();
        result
    }
    #[cfg(not(unix))]
    {
        // Windows: documented limitation, same as before.
        prompt(label)
    }
}

pub fn confirm(question: &str) -> bool {
    match prompt(&format!("{question} [y/N] ")) {
        Ok(ans) => matches!(ans.to_ascii_lowercase().as_str(), "y" | "yes"),
        Err(_) => false,
    }
}

/// Interactive picker (Ratatui when `native`). `current` is pre-selected.
#[cfg(feature = "native")]
pub fn pick(title: &str, items: &[String], current: Option<usize>) -> Result<usize, String> {
    crate::tui::pick(title, items, current)
}

/// Render a compact on-screen menu (no alt-screen) for the arrow-key picker.
pub fn render_inline_menu(
    header: &[String],
    question: &str,
    items: &[String],
    cursor: usize,
    footer: &str,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    for h in header {
        if !h.is_empty() {
            lines.push(h.clone());
        }
    }
    if !header.is_empty() {
        lines.push(String::new());
    }
    if !question.is_empty() {
        lines.push(dim(question));
    }
    for (i, item) in items.iter().enumerate() {
        let n = i + 1;
        // The `›` marks the row without color, so NO_COLOR still shows it.
        if i == cursor {
            lines.push(format!("{} {}", accent(&format!("› {n}.")), item));
        } else {
            lines.push(format!("  {n}. {item}"));
        }
    }
    if !footer.is_empty() {
        lines.push(String::new());
        lines.push(dim(footer));
    }
    lines.join("\n")
}

/// Arrow-key picker on the current screen. No alt-screen, no "type a number".
pub fn pick_inline(
    header: &[String],
    question: &str,
    items: &[String],
    footer: &str,
    current: Option<usize>,
) -> Result<usize, String> {
    if items.is_empty() {
        return Err("Nothing to pick.".into());
    }
    #[cfg(feature = "native")]
    if is_interactive() && !dumb_terminal() {
        return pick_inline_raw(header, question, items, footer, current);
    }
    pick_numbered("anyr", items, current)
}

/// Write a frame while raw mode is on. Raw mode turns off the terminal's
/// newline translation, so a bare `\n` moves down without going back to
/// column 0 and every line starts where the last one ended. Each line ends in
/// `\r\n` and is cut to the terminal width: a wrapped line would also throw
/// off the line count the next redraw moves up by. Returns that count.
#[cfg(feature = "native")]
fn write_raw_frame(out: &mut impl Write, frame: &str) -> Result<u16, String> {
    let width = crossterm::terminal::size()
        .ok()
        .map(|(w, _)| w as usize)
        .filter(|w| *w > 0);
    let bytes = raw_frame_bytes(frame, width);
    out.write_all(bytes.as_bytes()).map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    Ok(frame.lines().count().max(1) as u16)
}

/// The rows that fit in `rows`, with the selected line (`›`) kept on screen.
/// A short window otherwise scrolls the selection off the top. The last row
/// stays empty: a frame ends in a line break.
fn window_around_selection(frame: &str, rows: usize) -> String {
    let lines: Vec<&str> = frame.lines().collect();
    let rows = rows.saturating_sub(1);
    if rows == 0 || lines.len() <= rows {
        return frame.to_string();
    }
    let at = lines.iter().position(|l| l.contains('›')).unwrap_or(0);
    let mut start = at.saturating_sub(rows / 2);
    if start + rows > lines.len() {
        start = lines.len() - rows;
    }
    lines[start..start + rows].join("\n")
}

/// The bytes `write_raw_frame` sends: each line cut to `width`, then `\r\n`.
pub fn raw_frame_bytes(frame: &str, width: Option<usize>) -> String {
    let mut out = String::with_capacity(frame.len() + 16);
    for line in frame.lines() {
        match width {
            // One column spare: writing the last column parks the cursor in
            // a pending-wrap state some terminals resolve as a new line.
            Some(w) => out.push_str(&truncate_ansi(line, w.saturating_sub(1))),
            None => out.push_str(line),
        }
        out.push_str("\r\n");
    }
    out
}

/// Enter raw mode, and end `anyr` if the terminal goes away under it.
#[cfg(feature = "native")]
pub(crate) fn enter_raw_mode() -> io::Result<()> {
    crossterm::terminal::enable_raw_mode()?;
    #[cfg(unix)]
    {
        static WATCH: std::sync::Once = std::sync::Once::new();
        WATCH.call_once(|| {
            if io::stdin().is_terminal() {
                let _ = std::thread::Builder::new().spawn(exit_on_hangup);
            }
        });
    }
    Ok(())
}

/// Sleep until the terminal closes, then end the process if a prompt or a
/// screen was reading it. A closed terminal normally sends SIGHUP, but not
/// under `nohup` or when it is not the controlling one (`setsid`), and then
/// crossterm 0.28 reads the end of input in a loop, at full CPU, for good.
/// With an agent running the terminal is not raw, and `anyr` stays to put the
/// agent's settings back.
#[cfg(all(feature = "native", unix))]
fn exit_on_hangup() {
    let mut fd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        // Linux always reports the hangup; macOS only when it is asked for.
        events: libc::POLLHUP,
        revents: 0,
    };
    // On macOS a hangup can wake only the thread that reads the terminal, and
    // this poll then sleeps on for good: look again every second.
    let wait_ms = if cfg!(target_os = "macos") { 1000 } else { -1 };
    loop {
        // SAFETY: `fd` is one valid pollfd entry.
        match unsafe { libc::poll(&mut fd, 1, wait_ms) } {
            // macOS also returns early for a typed key, with nothing to report.
            0 => std::thread::sleep(std::time::Duration::from_millis(250)),
            n if n > 0 => break,
            _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
            _ => return,
        }
    }
    let raw = crossterm::terminal::is_raw_mode_enabled().unwrap_or(false);
    if fd.revents & libc::POLLHUP == 0 || !raw {
        return;
    }
    // The usual signal first, so a handler (the relay's) can finish its work.
    // SAFETY: plain system calls.
    unsafe { libc::kill(libc::getpid(), libc::SIGHUP) };
    std::thread::sleep(std::time::Duration::from_secs(2));
    std::process::exit(128 + libc::SIGHUP);
}

#[cfg(feature = "native")]
fn pick_inline_raw(
    header: &[String],
    question: &str,
    items: &[String],
    footer: &str,
    current: Option<usize>,
) -> Result<usize, String> {
    use std::io::stderr;

    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use crossterm::terminal::{self, Clear, ClearType};
    use crossterm::{cursor, execute, queue};

    enter_raw_mode().map_err(|e| e.to_string())?;
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let mut out = stderr();
            let _ = execute!(out, cursor::Show);
            let _ = terminal::disable_raw_mode();
        }
    }
    let _restore = Restore;
    let mut out = stderr();
    let _ = execute!(out, cursor::Hide);

    let mut cursor_i = current.unwrap_or(0).min(items.len() - 1);
    let mut last_lines: u16 = 0;
    loop {
        let frame = render_inline_menu(header, question, items, cursor_i, footer);
        let rows = terminal::size().ok().map(|(_, r)| r as usize).unwrap_or(0);
        let frame = window_around_selection(&frame, rows);
        if last_lines > 0 {
            queue!(
                out,
                cursor::MoveToColumn(0),
                cursor::MoveUp(last_lines),
                Clear(ClearType::FromCursorDown),
            )
            .map_err(|e| e.to_string())?;
        }
        last_lines = write_raw_frame(&mut out, &frame)?;

        match event::read().map_err(|e| e.to_string())? {
            Event::Key(ev) if ev.kind == KeyEventKind::Press => match ev.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    cursor_i = if cursor_i == 0 {
                        items.len() - 1
                    } else {
                        cursor_i - 1
                    };
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    cursor_i = (cursor_i + 1) % items.len();
                }
                KeyCode::Enter => return Ok(cursor_i),
                KeyCode::Esc => return Err("Cancelled.".into()),
                KeyCode::Char('q') if !ev.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Err("Cancelled.".into());
                }
                KeyCode::Char('c') if ev.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Err("Cancelled.".into());
                }
                _ => {}
            },
            Event::Resize(_, _) => {}
            _ => {}
        }
    }
}

/// Render a checkbox list: `[x]`/`[ ]` per item, cursor row highlighted.
pub fn render_checkboxes(
    question: &str,
    items: &[String],
    checked: &[bool],
    cursor: usize,
) -> String {
    let mut lines = vec![dim(question)];
    for (i, item) in items.iter().enumerate() {
        let mark = if checked.get(i).copied().unwrap_or(false) {
            "[x]"
        } else {
            "[ ]"
        };
        if i == cursor {
            lines.push(format!("{} {} {item}", accent(">"), accent(mark)));
        } else {
            lines.push(format!("  {mark} {item}"));
        }
    }
    lines.join("\n")
}

/// Multi-select on the current screen: arrows move, space toggles, `a`
/// toggles all, enter confirms. Returns the final checked state. Without a
/// TTY the initial state is returned unchanged.
pub fn pick_checkboxes(
    question: &str,
    items: &[String],
    checked: &[bool],
) -> Result<Vec<bool>, String> {
    let state: Vec<bool> = (0..items.len())
        .map(|i| checked.get(i).copied().unwrap_or(false))
        .collect();
    #[cfg(feature = "native")]
    if is_interactive() && !dumb_terminal() && !items.is_empty() {
        return pick_checkboxes_raw(question, items, state);
    }
    Ok(state)
}

#[cfg(feature = "native")]
fn pick_checkboxes_raw(
    question: &str,
    items: &[String],
    mut state: Vec<bool>,
) -> Result<Vec<bool>, String> {
    use std::io::stderr;

    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use crossterm::terminal::{self, Clear, ClearType};
    use crossterm::{cursor, execute, queue};

    enter_raw_mode().map_err(|e| e.to_string())?;
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            let mut out = stderr();
            let _ = execute!(out, cursor::Show);
            let _ = terminal::disable_raw_mode();
        }
    }
    let _restore = Restore;
    let mut out = stderr();
    let _ = execute!(out, cursor::Hide);

    let mut cursor_i = 0usize;
    let mut last_lines: u16 = 0;
    loop {
        let frame = render_checkboxes(question, items, &state, cursor_i);
        if last_lines > 0 {
            queue!(
                out,
                cursor::MoveToColumn(0),
                cursor::MoveUp(last_lines),
                Clear(ClearType::FromCursorDown),
            )
            .map_err(|e| e.to_string())?;
        }
        last_lines = write_raw_frame(&mut out, &frame)?;

        if let Event::Key(ev) = event::read().map_err(|e| e.to_string())? {
            if ev.kind != KeyEventKind::Press {
                continue;
            }
            match ev.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    cursor_i = cursor_i.checked_sub(1).unwrap_or(items.len() - 1);
                }
                KeyCode::Down | KeyCode::Char('j') => cursor_i = (cursor_i + 1) % items.len(),
                KeyCode::Char(' ') => state[cursor_i] = !state[cursor_i],
                KeyCode::Char('a') => {
                    let all = state.iter().all(|b| *b);
                    state.iter_mut().for_each(|b| *b = !all);
                }
                KeyCode::Enter => return Ok(state),
                KeyCode::Char('c') if ev.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Err("Cancelled.".into());
                }
                KeyCode::Esc | KeyCode::Char('q') => return Err("Cancelled.".into()),
                _ => {}
            }
        }
    }
}

/// Compact HUD prompt on the current screen — no alt-screen.
pub fn pick_numbered(
    title: &str,
    items: &[String],
    current: Option<usize>,
) -> Result<usize, String> {
    const PAGE: usize = 12;
    if items.is_empty() {
        return Err("Nothing to pick.".into());
    }
    let mut page = current
        .map(|i| i / PAGE)
        .unwrap_or(0)
        .min(items.len().saturating_sub(1) / PAGE);

    loop {
        let start = page * PAGE;
        let end = (start + PAGE).min(items.len());
        let pages = items.len().div_ceil(PAGE);
        eprintln!("{}", accent(&format!("▲ {title}")));
        if pages > 1 {
            eprintln!(
                "{}",
                dim(&format!("page {}/{}  ·  n next · p prev", page + 1, pages))
            );
        }
        for (i, item) in items.iter().enumerate().take(end).skip(start) {
            let marker = if current == Some(i) { "◆" } else { " " };
            eprintln!("{marker} {item}");
        }
        let hint = current
            .map(|i| format!("Enter = {} · ", i + 1))
            .unwrap_or_default();
        let ans = prompt(&format!(
            "{} {hint}1-{}  ·  q quit: ",
            accent("❯"),
            items.len()
        ))?;
        let t = ans.trim();
        if t.is_empty() {
            if let Some(i) = current {
                return Ok(i);
            }
            continue;
        }
        if t.eq_ignore_ascii_case("q") || t.eq_ignore_ascii_case("quit") {
            return Err("Cancelled.".into());
        }
        if t.eq_ignore_ascii_case("n") && page + 1 < pages {
            page += 1;
            continue;
        }
        if t.eq_ignore_ascii_case("p") && page > 0 {
            page -= 1;
            continue;
        }
        if let Ok(n) = t.parse::<usize>() {
            if n >= 1 && n <= items.len() {
                return Ok(n - 1);
            }
        }
        eprintln!("{}", dim("  type a number in range, or q"));
    }
}

/// Fallback readline picker when the native TUI feature is off.
#[cfg(not(feature = "native"))]
pub fn pick(title: &str, items: &[String], current: Option<usize>) -> Result<usize, String> {
    const PAGE: usize = 12;
    if items.is_empty() {
        return Err("Nothing to pick.".into());
    }
    let mut page = current
        .map(|i| i / PAGE)
        .unwrap_or(0)
        .min(items.len().saturating_sub(1) / PAGE);

    loop {
        let start = page * PAGE;
        let end = (start + PAGE).min(items.len());
        let pages = items.len().div_ceil(PAGE);
        eprintln!("{}", bold(title));
        if pages > 1 {
            eprintln!(
                "{}",
                dim(&format!(
                    "  page {}/{}  ·  n next · p prev · q cancel",
                    page + 1,
                    pages
                ))
            );
        } else {
            eprintln!("{}", dim("  q cancel"));
        }
        for (i, item) in items.iter().enumerate().take(end).skip(start) {
            let marker = if current == Some(i) { "*" } else { " " };
            eprintln!("  {marker} {:>2}. {item}", i + 1);
        }
        let hint = current
            .map(|i| format!("Enter = {} · ", i + 1))
            .unwrap_or_default();
        let ans = prompt(&format!("{hint}Pick 1-{}: ", items.len()))?;
        let lower = ans.to_ascii_lowercase();
        if ans.is_empty() {
            return current.ok_or_else(|| "Cancelled.".into());
        }
        if lower == "q" || lower == "quit" || lower == "cancel" {
            return Err("Cancelled.".into());
        }
        if pages > 1 && (lower == "n" || lower == "next") {
            page = (page + 1) % pages;
            continue;
        }
        if pages > 1 && (lower == "p" || lower == "prev" || lower == "previous") {
            page = if page == 0 { pages - 1 } else { page - 1 };
            continue;
        }
        if let Ok(n) = ans.parse::<usize>() {
            if n >= 1 && n <= items.len() {
                return Ok(n - 1);
            }
        }
        let hits: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.to_ascii_lowercase() == lower || item.to_ascii_lowercase().contains(&lower)
            })
            .map(|(i, _)| i)
            .collect();
        if hits.len() == 1 {
            return Ok(hits[0]);
        }
        if let Some(i) = items
            .iter()
            .position(|item| item.to_ascii_lowercase() == lower)
        {
            return Ok(i);
        }
        eprintln!("{}", dim(&format!("Not a valid pick: {ans}")));
    }
}

/// Port of the JS fuzzy matcher (contiguous substring + subsequence bonuses).
pub fn fuzzy_score(query: &str, target: &str) -> i32 {
    let q = query.to_ascii_lowercase();
    let t = target.to_ascii_lowercase();
    if q.is_empty() {
        return 0;
    }
    let q_chars: Vec<char> = q.chars().collect();
    let t_chars: Vec<char> = t.chars().collect();
    let mut score = 0i32;
    if let Some(sub_idx) = t.find(&q) {
        score += 50;
        if sub_idx == 0 {
            score += 25;
        } else if t[..sub_idx].chars().next_back().is_some_and(is_sep) {
            // `sub_idx` counts bytes, so the character before is read from the text.
            score += 20;
        }
    }
    let mut qi = 0usize;
    let mut run = 0i32;
    for (ti, ch) in t_chars.iter().enumerate() {
        if qi >= q_chars.len() {
            break;
        }
        if *ch == q_chars[qi] {
            if run > 0 {
                score += 8 + run;
            } else {
                score += 1;
            }
            run += 1;
            if ti == 0 {
                score += 30;
            }
            if ti > 0 && is_sep(t_chars[ti - 1]) {
                score += 15;
            }
            qi += 1;
        } else {
            run = 0;
        }
    }
    if qi < q_chars.len() && t.find(&q).is_none() {
        return -1;
    }
    if qi < q_chars.len() {
        return -1;
    }
    score
}

fn is_sep(c: char) -> bool {
    matches!(c, '/' | '-' | '_' | '.' | ':' | ' ' | '\t' | '\n')
}

pub fn rank_ids(query: &str, ids: &[String]) -> Vec<String> {
    if query.trim().is_empty() {
        return ids.to_vec();
    }
    let mut scored: Vec<(i32, usize, String)> = ids
        .iter()
        .enumerate()
        .filter_map(|(i, id)| {
            let s = fuzzy_score(query, id);
            if s < 0 {
                None
            } else {
                Some((s, i, id.clone()))
            }
        })
        .collect();
    crate::sort::sort_by(&mut scored, |a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, id)| id).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn raw_frames_return_to_column_zero_on_every_line() {
        // WHY: raw mode turns off the terminal's newline translation; a bare
        // `\n` left each menu row starting where the last one ended.
        let out = super::raw_frame_bytes("  1. Switch account\n  2. Log out", Some(80));
        assert_eq!(out, "  1. Switch account\r\n  2. Log out\r\n");
        assert!(!out.replace("\r\n", "").contains('\n'), "{out:?}");
    }

    #[test]
    fn raw_frames_cut_lines_to_the_width_and_keep_color_codes_whole() {
        let line = format!("{}{}", "\x1b[2m", "x".repeat(100));
        let out = super::raw_frame_bytes(&line, Some(40));
        let row = out.trim_end_matches("\r\n");
        assert_eq!(super::text_width(&super::strip_ansi(row)), 39, "{row:?}");
        assert!(
            row.starts_with("\x1b[2m") && row.ends_with(super::RESET),
            "{row:?}"
        );
    }

    #[test]
    fn label_lines_cut_values_to_the_width_with_an_ellipsis() {
        let long = "y".repeat(300);
        let rows = [("scopes", long), ("key", "sk-ar-v1-ab…wxyz".to_string())];
        for width in [40, 80, 200] {
            for line in super::label_lines(&[&rows], Some(width)) {
                if let super::LabelLine::Row { label, value } = line {
                    let w = super::text_width(&label) + 2 + super::text_width(&value);
                    assert!(w <= width, "{width}: {label}{value}");
                }
            }
        }
        let lines = super::label_lines(&[&rows], Some(40));
        assert!(matches!(&lines[0], super::LabelLine::Row { value, .. } if value.ends_with('…')));
    }

    #[test]
    fn label_rows_align_one_column_and_split_groups_with_one_line() {
        let a = [("account", "duyet".to_string()), ("plan", "free".into())];
        let b = [("base url", "https://x".to_string())];
        let out = super::label_rows(&[&a, &[], &b]);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "account   duyet");
        assert_eq!(lines[1], "plan      free");
        assert!(lines[2].chars().all(|c| c == '─'), "{out}");
        assert_eq!(lines[3], "base url  https://x");
        assert_eq!(lines.len(), 4, "empty groups add no separator:\n{out}");
    }

    use super::*;

    #[test]
    fn prompt_reads_one_trimmed_line_from_the_reader() {
        // The non-TTY fallback of prompt_secret is this path. It takes an
        // injected reader so the test cannot hang on inherited stdin.
        let got = prompt_from("x: ", &mut "  sk-ar-v1-abc \nsecond\n".as_bytes()).unwrap();
        assert_eq!(got, "sk-ar-v1-abc");
        assert_eq!(prompt_from("x: ", &mut "".as_bytes()).unwrap(), "");
    }

    #[test]
    fn paint_is_plain_when_no_tty() {
        let out = paint(MAGENTA, "hello");
        assert_eq!(out, "hello");
        assert!(!out.contains('\u{1b}'));
    }

    #[test]
    fn fuzzy_contiguous_outranks_scattered() {
        let glm = fuzzy_score("glm", "z-ai/glm-4.7");
        let gem = fuzzy_score("glm", "google/gemini-2.5");
        assert!(glm > gem, "glm={glm} gem={gem}");
        assert!(glm >= 0);
    }

    #[test]
    fn fuzzy_miss_is_negative() {
        assert_eq!(fuzzy_score("zzzz", "anthropic/claude-sonnet-4.6"), -1);
    }

    /// Text before a match must not move where the separator is looked for.
    #[test]
    fn fuzzy_scores_count_characters_not_bytes() {
        assert_eq!(fuzzy_score("glm", "é/glm"), 105);
        assert_eq!(fuzzy_score("é", "é"), 106);
        assert_eq!(fuzzy_score("é", "èĩ"), -1);
    }

    #[test]
    fn rank_ids_keeps_order_on_empty_query() {
        let ids = vec!["b".into(), "a".into()];
        assert_eq!(rank_ids("", &ids), ids);
    }

    #[test]
    fn inline_menu_highlights_cursor_and_numbers_rows() {
        let frame = render_inline_menu(
            &["anyr  ● duyet  ·  claude".into()],
            "What do you want to do?",
            &["Launch claude".into(), "Config".into(), "Quit".into()],
            0,
            "# no fullscreen",
        );
        assert!(frame.contains("1."), "{frame}");
        assert!(frame.contains("Launch claude"), "{frame}");
        assert!(frame.contains("What do you want to do?"), "{frame}");
        assert!(frame.contains("# no fullscreen"), "{frame}");
        assert!(!frame.contains("type a number"), "{frame}");
    }

    #[test]
    fn brand_chip_is_one_line_mark_plus_caption() {
        let out = brand_chip(&["AnyRouter CLI v0.1.x", "One key."]);
        assert!(out.contains("▲ anyr"), "{out}");
        assert!(out.contains("▀█████████▄"), "{out}");
        assert!(out.contains("AnyRouter CLI v0.1.x"), "{out}");
        assert!(out.contains("One key."), "{out}");
        assert!(out.lines().count() >= 2, "{out}");
        assert!(
            !out.contains(MARK_LINES[1].trim()),
            "chip must not print the 5-row hero:\n{out}"
        );
    }

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    const UTF8: (&str, &str) = ("LANG", "en_US.UTF-8");

    fn caps(pairs: &[(&str, &str)], is_tty: bool, cols: usize, rows: usize) -> Caps {
        Caps::detect(&env(pairs), is_tty, cols, rows)
    }

    fn assert_caps(
        got: Caps,
        driver: Driver,
        color: ColorDepth,
        glyphs: GlyphSet,
        layout: Layout,
        mark_rows: usize,
    ) {
        let want = Caps {
            driver,
            color,
            glyphs,
            layout,
        };
        assert_eq!(got, want);
        assert_eq!(got.mark().len(), mark_rows, "{:?}", got.mark());
    }

    #[test]
    fn modern_terminals_get_truecolor_and_the_block_logo() {
        // kitty, iTerm2, Ghostty, WezTerm, Alacritty and VS Code all export COLORTERM.
        for term in [
            "xterm-kitty",
            "xterm-ghostty",
            "alacritty",
            "xterm-256color",
        ] {
            let got = caps(
                &[("TERM", term), ("COLORTERM", "truecolor"), UTF8],
                true,
                100,
                30,
            );
            assert_caps(
                got,
                Driver::Fullscreen,
                ColorDepth::True,
                GlyphSet::Unicode,
                Layout::Full,
                TUI_MARK_LINES.len(),
            );
            assert_eq!(got.mark(), TUI_MARK_LINES);
        }
        let got = caps(
            &[("TERM", "xterm-256color"), ("COLORTERM", "24bit"), UTF8],
            true,
            100,
            30,
        );
        assert_eq!(got.color, ColorDepth::True);
    }

    #[test]
    fn windows_terminal_is_truecolor_without_colorterm() {
        let got = caps(&[("WT_SESSION", "1b2c"), UTF8], true, 120, 30);
        assert_caps(
            got,
            Driver::Fullscreen,
            ColorDepth::True,
            GlyphSet::Unicode,
            Layout::Full,
            TUI_MARK_LINES.len(),
        );
    }

    #[test]
    fn apple_terminal_and_multiplexers_without_colorterm_get_256_colors() {
        for pairs in [
            &[
                ("TERM", "xterm-256color"),
                ("TERM_PROGRAM", "Apple_Terminal"),
            ][..],
            &[("TERM", "xterm-256color"), ("SSH_CONNECTION", "1 2 3 4")][..],
            &[
                ("TERM", "tmux-256color"),
                ("TMUX", "/tmp/tmux-1/default,1,0"),
            ][..],
            &[("TERM", "screen-256color"), ("STY", "1.pts")][..],
        ] {
            let mut full = pairs.to_vec();
            full.push(UTF8);
            let got = caps(&full, true, 100, 30);
            assert_caps(
                got,
                Driver::Fullscreen,
                ColorDepth::C256,
                GlyphSet::Unicode,
                Layout::Full,
                TUI_MARK_LINES.len(),
            );
        }
    }

    #[test]
    fn linux_console_and_plain_xterm_get_16_colors() {
        for term in ["linux", "xterm", "screen"] {
            let got = caps(&[("TERM", term), UTF8], true, 80, 25);
            assert_caps(
                got,
                Driver::Fullscreen,
                ColorDepth::C16,
                GlyphSet::Unicode,
                Layout::Full,
                TUI_MARK_LINES.len(),
            );
        }
    }

    #[test]
    fn no_color_keeps_the_block_logo_and_drops_color() {
        let pairs = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("NO_COLOR", "1"),
            UTF8,
        ];
        let got = caps(&pairs, true, 100, 30);
        assert_caps(
            got,
            Driver::Fullscreen,
            ColorDepth::None,
            GlyphSet::Unicode,
            Layout::Full,
            TUI_MARK_LINES.len(),
        );
        assert_eq!(got.mark(), TUI_MARK_LINES);
        let empty = [("TERM", "xterm"), ("NO_COLOR", ""), UTF8];
        assert_eq!(
            caps(&empty, true, 100, 30).color,
            ColorDepth::None,
            "set but empty still counts"
        );
    }

    #[test]
    fn anyr_ascii_draws_the_ascii_logo_at_the_depth_of_the_terminal() {
        let got = caps(
            &[
                ("TERM", "xterm-256color"),
                ("COLORTERM", "truecolor"),
                ("ANYR_ASCII", "1"),
                UTF8,
            ],
            true,
            100,
            30,
        );
        assert_caps(
            got,
            Driver::Fullscreen,
            ColorDepth::True,
            GlyphSet::Ascii,
            Layout::Full,
            MARK_ASCII_LINES.len(),
        );
        assert_eq!(got.mark(), MARK_ASCII_LINES);
    }

    #[cfg(unix)]
    #[test]
    fn a_locale_that_is_not_utf8_draws_ascii() {
        let base = [("TERM", "xterm-256color")];
        let at = |extra: &[(&str, &str)]| {
            let mut pairs = base.to_vec();
            pairs.extend_from_slice(extra);
            caps(&pairs, true, 100, 30).glyphs
        };
        assert_eq!(at(&[("LANG", "C")]), GlyphSet::Ascii);
        assert_eq!(at(&[("LANG", "POSIX")]), GlyphSet::Ascii);
        assert_eq!(at(&[("LANG", "en_US.ISO-8859-1")]), GlyphSet::Ascii);
        assert_eq!(at(&[("LANG", "en_US.UTF-8")]), GlyphSet::Unicode);
        assert_eq!(at(&[("LANG", "C.utf8")]), GlyphSet::Unicode);
        // The first non-empty of LC_ALL, LC_CTYPE, LANG decides.
        assert_eq!(at(&[("LC_ALL", "C"), UTF8]), GlyphSet::Ascii);
        assert_eq!(
            at(&[("LC_ALL", "en_US.UTF-8"), ("LANG", "C")]),
            GlyphSet::Unicode
        );
        assert_eq!(at(&[("LC_CTYPE", "C"), UTF8]), GlyphSet::Ascii);
        assert_eq!(at(&[("LC_ALL", ""), ("LANG", "C")]), GlyphSet::Ascii);
        assert_eq!(at(&[("LC_ALL", ""), UTF8]), GlyphSet::Unicode);
        // No locale variable at all: nothing says the terminal cannot take Unicode.
        assert_eq!(at(&[]), GlyphSet::Unicode);
    }

    #[test]
    fn small_windows_keep_the_fullscreen_driver_with_a_one_line_mark() {
        let pairs = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), UTF8];
        for (cols, rows) in [(59, 30), (100, 17), (28, 8), (40, 16)] {
            let got = caps(&pairs, true, cols, rows);
            assert_caps(
                got,
                Driver::Fullscreen,
                ColorDepth::True,
                GlyphSet::Unicode,
                Layout::Compact,
                1,
            );
            assert_eq!(got.mark(), [MARK_LINE], "{cols}x{rows}");
        }
        let got = caps(&pairs, true, 60, 18);
        assert_caps(
            got,
            Driver::Fullscreen,
            ColorDepth::True,
            GlyphSet::Unicode,
            Layout::Full,
            TUI_MARK_LINES.len(),
        );
        let ascii = [("TERM", "xterm"), ("ANYR_ASCII", "1")];
        let got = caps(&ascii, true, 40, 16);
        assert_eq!(got.mark(), [MARK_LINE_ASCII]);
    }

    #[test]
    fn a_dumb_terminal_gets_the_line_driver_plain_and_ascii() {
        // dumb wins over every sign of a capable terminal.
        let pairs = [
            ("TERM", "dumb"),
            ("COLORTERM", "truecolor"),
            ("WT_SESSION", "1"),
            UTF8,
        ];
        let got = caps(&pairs, true, 120, 40);
        assert_caps(
            got,
            Driver::Line,
            ColorDepth::None,
            GlyphSet::Ascii,
            Layout::Line,
            1,
        );
        assert_eq!(got.mark(), [MARK_LINE_ASCII]);
    }

    #[test]
    fn anyr_tui_off_picks_the_line_driver_and_keeps_color_and_unicode() {
        for off in ["0", "false", "no"] {
            let pairs = [("TERM", "xterm-256color"), ("ANYR_TUI", off), UTF8];
            let got = caps(&pairs, true, 120, 40);
            assert_caps(
                got,
                Driver::Line,
                ColorDepth::C256,
                GlyphSet::Unicode,
                Layout::Line,
                1,
            );
            assert_eq!(got.mark(), [MARK_LINE]);
        }
        let on = caps(&[("TERM", "xterm"), ("ANYR_TUI", "1"), UTF8], true, 120, 40);
        assert_eq!(on.driver, Driver::Fullscreen);
    }

    #[test]
    fn windows_below_28_columns_or_8_rows_get_the_line_driver() {
        let pairs = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), UTF8];
        for (cols, rows) in [(27, 30), (100, 7), (20, 5)] {
            let got = caps(&pairs, true, cols, rows);
            assert_caps(
                got,
                Driver::Line,
                ColorDepth::True,
                GlyphSet::Unicode,
                Layout::Line,
                1,
            );
        }
    }

    #[test]
    fn a_pipe_draws_nothing_and_colors_nothing() {
        let pairs = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), UTF8];
        let got = caps(&pairs, false, 100, 30);
        assert_caps(
            got,
            Driver::None,
            ColorDepth::None,
            GlyphSet::Unicode,
            Layout::Line,
            0,
        );
        #[cfg(unix)]
        {
            let c = caps(&[("LANG", "C")], false, 0, 0);
            assert_eq!(
                (c.driver, c.glyphs, c.mark().len()),
                (Driver::None, GlyphSet::Ascii, 0)
            );
        }
    }

    #[test]
    fn ascii_fold_leaves_no_byte_above_0x7f() {
        let text = "↵ launch · m model … ❯ ● ○ ‹ ↑ 3 more — é 日本 ▲";
        let out = GlyphSet::Ascii.fold(text);
        assert!(out.is_ascii(), "{out:?}");
        assert_eq!(GlyphSet::Ascii.fold("a … b · c"), "a ... b - c");
        assert_eq!(GlyphSet::Ascii.fold("↵ é"), "? ?");
        assert_eq!(GlyphSet::Ascii.fold("plain text 123"), "plain text 123");
        assert_eq!(GlyphSet::Unicode.fold(text), text);
    }

    #[test]
    fn the_ascii_glyphs_and_marks_are_ascii() {
        let g = GLYPHS_ASCII;
        for s in [g.cursor, g.dots, g.rule, g.up, g.down, g.ellipsis] {
            assert!(s.is_ascii(), "{s:?}");
        }
        assert_eq!(GlyphSet::Ascii.glyphs(), &GLYPHS_ASCII);
        assert_eq!(GlyphSet::Unicode.glyphs(), &GLYPHS_UNICODE);
        for line in MARK_ASCII_LINES {
            assert!(line.is_ascii(), "{line:?}");
        }
        assert!(MARK_LINE_ASCII.is_ascii());
        assert!(MARK_LINE.contains('▲') && MARK_LINE_ASCII.starts_with('^'));
    }

    #[test]
    fn the_ascii_logo_spells_the_word_in_hashes_and_is_as_tall_as_the_mark() {
        // WHY: tracing the mark with `_|'` read as noise in a plain font; the
        // word reads in any font, and the header keeps its shape.
        assert_eq!(MARK_ASCII_LINES.len(), TUI_MARK_LINES.len());
        for line in MARK_ASCII_LINES {
            assert!(line.chars().all(|c| c == '#' || c == ' '), "{line:?}");
        }
        assert_eq!(MARK_ASCII_LINES[0], "### ##  # # ###");
    }

    fn through_sgr16(chunks: &[&[u8]], active: bool) -> String {
        use std::io::Write;
        let mut w = Sgr16::new(Vec::new(), active);
        for c in chunks {
            w.write_all(c).unwrap();
        }
        w.flush().unwrap();
        String::from_utf8(w.inner).unwrap()
    }

    #[test]
    fn sixteen_colors_are_sent_as_sixteen_color_escapes() {
        // WHY: a 16-color terminal reads `ESC[92m`, not the 256-color form
        // crossterm writes for a named color.
        let got = through_sgr16(
            &[b"\x1b[38;5;10mok\x1b[0m \x1b[1;38;5;3;48;5;8mx\x1b[38;5;208mq"],
            true,
        );
        assert_eq!(got, "\x1b[92mok\x1b[0m \x1b[1;33;100mx\x1b[38;5;208mq");
        // An escape split across writes is still one escape.
        let got = through_sgr16(&[b"a\x1b", b"[38;5", b";9mb"], true);
        assert_eq!(got, "a\x1b[91mb");
        let same = "\x1b[38;5;10m";
        assert_eq!(through_sgr16(&[same.as_bytes()], false), same);
    }

    #[test]
    fn every_mark_row_fits_the_narrowest_full_layout() {
        // The header text needs the rest of the narrowest full-layout row.
        for line in TUI_MARK_LINES.iter().chain(MARK_ASCII_LINES.iter()) {
            assert!(text_width(line) <= FULL_FROM.0 / 4, "{line:?}");
        }
    }

    #[test]
    fn color_depths_are_ordered_by_how_much_they_show() {
        assert!(ColorDepth::None < ColorDepth::C16);
        assert!(ColorDepth::C16 < ColorDepth::C256);
        assert!(ColorDepth::C256 < ColorDepth::True);
        assert!(ColorDepth::None.palette().is_none());
    }

    #[test]
    fn the_truecolor_palette_keeps_every_color_the_screens_were_drawn_in() {
        let old = [
            (MAGENTA, "\x1b[38;2;187;154;247m"),
            (BLUE, "\x1b[38;2;122;162;247m"),
            (TEAL, "\x1b[38;2;58;149;171m"),
            (SUCCESS, "\x1b[38;2;158;206;106m"),
            (BRAND, "\x1b[38;2;246;130;31m"),
            (ORANGE, "\x1b[38;2;246;130;31m"),
            (Hue::Accent, "\x1b[38;2;230;160;60m"),
            (YELLOW, "\x1b[38;2;224;175;104m"),
            (DANGER, "\x1b[38;2;247;118;142m"),
            (WHITE, "\x1b[38;2;225;225;225m"),
            (MUTED, "\x1b[38;2;108;108;108m"),
            (LABEL, "\x1b[38;2;200;200;200m"),
        ];
        for (hue, sgr) in old {
            let got = format!("\x1b[{}m", PALETTE_TRUECOLOR.hue(hue).fg_params());
            assert_eq!(got, sgr, "{hue:?}");
        }
        assert_eq!(PALETTE_TRUECOLOR.selected_bg, Some(Color::Rgb(46, 46, 51)));
    }

    #[test]
    fn the_16_color_palette_has_only_named_colors() {
        for hue in Hue::ALL {
            assert!(
                matches!(PALETTE_16.hue(hue), Color::Ansi(n) if n < 16),
                "{hue:?}"
            );
        }
        assert_eq!(PALETTE_16.selected_bg, None);
        assert_eq!(ColorDepth::C16.palette(), Some(&PALETTE_16));
    }

    #[test]
    fn the_256_color_palette_has_no_rgb() {
        for hue in Hue::ALL {
            assert!(matches!(PALETTE_256.hue(hue), Color::Indexed(_)), "{hue:?}");
        }
        assert!(matches!(PALETTE_256.selected_bg, Some(Color::Indexed(_))));
        assert_eq!(ColorDepth::C256.palette(), Some(&PALETTE_256));
    }

    #[test]
    fn every_depth_draws_the_hues_apart_that_the_truecolor_palette_does() {
        // brand orange vs yellow warning must stay distinct from muted text.
        for depth in [ColorDepth::C16, ColorDepth::C256, ColorDepth::True] {
            let p = depth.palette().unwrap();
            assert_ne!(p.brand, p.muted, "{depth:?}");
            assert_ne!(p.success, p.danger, "{depth:?}");
            assert_ne!(p.white, p.muted, "{depth:?}");
        }
    }

    #[test]
    fn colors_become_the_escape_each_depth_understands() {
        assert_eq!(Color::Rgb(1, 2, 3).fg_params(), "38;2;1;2;3");
        assert_eq!(Color::Indexed(208).fg_params(), "38;5;208");
        assert_eq!(Color::Ansi(3).fg_params(), "33");
        assert_eq!(Color::Ansi(7).fg_params(), "37");
        assert_eq!(Color::Ansi(8).fg_params(), "90");
        assert_eq!(Color::Ansi(15).fg_params(), "97");
    }
}
