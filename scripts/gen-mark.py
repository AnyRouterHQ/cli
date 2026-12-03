#!/usr/bin/env python3
"""Render the AnyRouter mark PNG as half-block rows for src/term.rs.

    python3 scripts/gen-mark.py                 print the Rust constants
    python3 scripts/gen-mark.py --write         rewrite them in src/term.rs
    python3 scripts/gen-mark.py --png out.png   also draw the rows in a monospace font

Each cell is two pixels tall: both on is a full block, top only is an upper
half block, bottom only a lower half block. The PNG's alpha is box-averaged to
the grid, so the result depends only on the source, the size and the threshold.
"""
import argparse
import pathlib
import re
import sys

from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = ROOT / "plans/cli-redesign/mark.png"
COLS, ROWS, THRESHOLD = 15, 5, 128
# A 3- and a 4-row grid were drawn in DejaVu Sans Mono and tried (--png with
# ROWS = 3 or 4): the loop of the R closes into a blob and the legs of the A
# lose their slant, so the mark no longer reads as the AR mark. Five rows stay.
# The ASCII logo is the word, not a trace of the mark: tracing it with `_|'`
# gave noise in a plain font. Each letter is 3 cells wide and as tall as the mark.
WORDMARK = {
    "a": ["###", "  #", "###", "# #", "###"],
    "n": ["## ", "# #", "# #", "# #", "# #"],
    "y": ["# #", "# #", "###", "  #", "###"],
    "r": ["###", "# #", "## ", "# #", "# #"],
}
ASCII_ROWS = [" ".join(WORDMARK[c][i] for c in "anyr").rstrip() for i in range(ROWS)]
BEGIN = "// gen-mark: begin"
END = "// gen-mark: end"


def grid(path, cols, rows, threshold):
    alpha = Image.open(path).convert("RGBA").getchannel("A")
    alpha = alpha.crop(alpha.getbbox()).resize((cols, rows * 2), Image.BOX)
    out = []
    for y in range(0, rows * 2, 2):
        line = ""
        for x in range(cols):
            top = alpha.getpixel((x, y)) > threshold
            bottom = alpha.getpixel((x, y + 1)) > threshold
            line += {(1, 1): "\u2588", (1, 0): "\u2580", (0, 1): "\u2584", (0, 0): " "}[(top, bottom)]
        out.append(line.rstrip())
    return out


def rust(lines):
    ascii_lines = ASCII_ROWS
    n = len(lines)

    def array(items):
        return "[\n" + "".join(f'    "{s}",\n' for s in items) + "]"

    return (
        f"{BEGIN} (python3 scripts/gen-mark.py --write)\n"
        f"/// The AR mark from `plans/cli-redesign/mark.png` as half-blocks, for the\n"
        f"/// launcher header. Half-blocks fill the cell in every font.\n"
        f"pub const TUI_MARK_LINES: [&str; {n}] = {array(lines)};\n\n"
        f"/// The word `anyr` in plain `#`, as tall as `TUI_MARK_LINES`, for `ANYR_ASCII` and\n"
        f"/// terminals that cannot draw half-blocks.\n"
        f"pub const MARK_ASCII_LINES: [&str; {n}] = {array(ascii_lines)};\n"
        f"{END}\n"
    )


def png(lines, out):
    from PIL import ImageDraw, ImageFont

    font = ImageFont.truetype("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 32)
    cw = int(font.getlength("M"))
    ch = int(cw * 2.1)
    img = Image.new("RGB", (cw * (COLS + 2), ch * (len(lines) + 2)), (24, 24, 28))
    draw = ImageDraw.Draw(img)
    for r, line in enumerate(lines):
        for c, glyph in enumerate(line):
            draw.text(((c + 1) * cw, (r + 1) * ch), glyph, font=font, fill=(255, 106, 0))
    img.save(out)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--write", action="store_true")
    p.add_argument("--png")
    a = p.parse_args()
    lines = grid(SOURCE, COLS, ROWS, THRESHOLD)
    block = rust(lines)
    if a.png:
        png(lines, a.png)
    if not a.write:
        sys.stdout.write(block)
        return
    term = ROOT / "src/term.rs"
    text = term.read_text()
    pattern = re.compile(re.escape(BEGIN) + r".*?" + re.escape(END) + r"\n", re.S)
    if not pattern.search(text):
        sys.exit(f"no {BEGIN} / {END} block in {term}")
    term.write_text(pattern.sub(lambda _: block, text))


if __name__ == "__main__":
    main()
