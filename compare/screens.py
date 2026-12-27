#!/usr/bin/env python3
"""Compare what two anyr builds paint, under the same generated key presses.

Unix only. Standard library only. A small terminal emulator applies the bytes
each build writes and the screens are compared as a person would see them:
text, colours and the cursor. Raw bytes are not compared.

    python3 compare/screens.py --seed 1 --count 300

The gateway, the throwaway home, the pretend agents and the normaliser all
come from compare/diff.py. Nothing here contacts a real host.

What is masked, and why it is not a behaviour difference:

- Braille spinner glyphs. They move with the clock; two builds are caught on
  different frames of the same spinner.
- The blink attribute. It turns on and off with the clock.
- ISO timestamps, unix times, uuids, versions, "(built ...)", gateway ports
  and the throwaway home. Same stand-ins as compare/diff.py.
- A clock written as HH:MM or HH:MM:SS.
- The cell a hidden cursor sits on. A hidden cursor is not on the screen.
  Whether the cursor is shown is still compared.
- The relay's "connecting" or "reconnecting in Ns" status. The snapshot
  catches the dial on different attempts. The rest of that screen still counts.
"""
from __future__ import annotations

import argparse
import atexit
import errno
import fcntl
import hashlib
import json
import os
import pty
import select
import signal
import struct
import sys
import termios
import time
import unicodedata
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import diff  # noqa: E402
from run import TMP, die  # noqa: E402

QUIET_S = 0.08
STABLE_S = 0.25
STEP_CAP_S = 2.5
OPEN_CAP_S = 4.0
# A key that only resizes. Blood notices a new size on its next wake, which
# can be a one second poll, so this step waits longer.
RESIZE_CAP_S = 2.8
SHOW = 15

# These code points are the frames of a braille spinner, not a logo.
SPINNERS = set("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏⣾⣽⣻⢿⡿⣟⣯⣷")
CLOCK_RE = diff.re.compile(r"\b\d{1,2}:\d{2}(?::\d{2})?\b")
# The relay names a device at random, and the pid and the retry clock move.
DEVICE_RE = diff.re.compile(r"\b[a-z]+-[a-z]+-\d+\b")
PID_RE = diff.re.compile(r"\bpid \d+\b")
UP_RE = diff.re.compile(r"\bup \d+s\b")
# The digits only. A fixed width, so "9ms" and "250ms" do not shift the line.
NUMBER_WIDTH = 6
NUMBER_RES = (
    diff.re.compile(r"first token (\d+(?:\.\d+)?)"),
    diff.re.compile(r"(?i)(?:pre)?connecting in (\d+(?:\.\d+)?)"),
    diff.re.compile(r"\bin (\d+(?:\.\d+)?)s\b"),
    diff.re.compile(r"\b(\d+)ms\b"),
    diff.re.compile(r"\(attempt (\d+)\)"),
    diff.re.compile(r"stopped after (\d+)"),
    # A wrapped reconnect line keeps only the fraction: ".6s (attempt 2)".
    diff.re.compile(r"\.(\d+)s \(attempt"),
)
VOLATILE = (CLOCK_RE, DEVICE_RE, PID_RE, UP_RE)

SIZES = ((80, 24), (120, 40), (40, 12), (20, 6))
TERMS = (
    {"TERM": "xterm-256color"},
    {"TERM": "xterm-256color", "NO_COLOR": "1"},
    {"TERM": "dumb"},
    {"TERM": "linux"},
)
SURFACES = (
    ("menu", []),
    ("picker", ["models", "--pick"]),
    ("chat", ["chat"]),
    ("login", ["login"]),
    ("confirm", ["keys", "create", "--name", "demo"]),
    ("status", ["status"]),
    ("relay", ["relay", "start"]),
)
NAV = (
    "up", "down", "left", "right", "tab", "btab", "enter", "esc",
    "pgup", "pgdn", "home", "end", "bs",
)
LETTERS = list("abcdefghijklmnopqrstuvwxyz/ ?")
SEARCH = ("glm", "free", "claude", "q", "你好", "a\u0301", "Ａ")
PASTES = ("hello", "model", "你好", "a\u0301e")

# Ctrl-Z is not here. It would stop the process (SIGTSTP) instead of being a key.
CONTROLS = ("ctrl-c", "ctrl-d")

MASKS = (
    "Braille spinner glyphs: they move with the clock, so two builds are on different frames.",
    "The blink attribute: it turns on and off with the clock.",
    "ISO timestamps, unix times, uuids, versions, (built ...), ports and the throwaway home: same stand-ins as compare/diff.py.",
    "A clock written HH:MM or HH:MM:SS: the time of day is not behaviour.",
    "A relay device name (word-word-number) and its pid and 'up Ns': the name is random and the rest is how long something took.",
    "The digits in 'first token Nms', 'connecting in N.Ns' and '(attempt N)': the number's width, not the words around it.",
    "A chat footer cut inside the total time after 'first token': the clock, not a token count.",
    "A device name the window cut, with or without an ellipsis. 'foreground' and 'background' stay: they are the mode.",
    "A run id cut to one to five hex digits at the end of a line.",
    "A prefetch of the model list and model-benchmarks when only one build sent that GET. Blood asks which model first, on purpose. The cache files and the directory mode written by that fetch go with it.",
    "Repeat GETs of the relay connect when both sides dialled: how many retries finished before the snapshot is the clock.",
    "A relay log line that is only a time plus 'reconnecting' or 'connect failed': how many retries fit before the snapshot depends on the clock.",
    "The cell a hidden cursor sits on: a hidden cursor is not on the screen. Whether it is shown is still compared.",
    "relay.pid and the pid, device name, started_at, updated_at, retry_at and attempt in relay/state.json: the process id, the random name and the reconnect clock.",
    "On the plain relay log (not the live screen), retry lines, key echoes stuck to them, and the cursor cell. The log thread and the terminal echo race, and a later retry scrolls the top off before the snapshot. Wrapping the same line at another column is the same race. Cursor visibility still counts.",
    "The live screen's connecting or reconnecting status: the snapshot catches the dial on different attempts. The title and the rows under it still count.",
    "How many seconds 'Relay stopped after Ns' reports: that is how long the process had been up.",
    "Live-screen event lines (a time plus a sentence, such as 'rescanning' or 'pool turned off'): which of them fit in the window is the clock. The status rows and the help line still count.",
)

LIVE: list = []


class UnknownSequence(Exception):
    """The program wrote bytes this emulator does not know. That is a bug here."""

    def __init__(self, kind: str, data: bytes) -> None:
        self.kind = kind
        self.data = data
        shown = data[:80]
        super().__init__(f"unknown {kind}: {shown!r}")


def _blank_cell() -> dict:
    return {
        "text": " ", "w": 1, "skip": False,
        "fg": ("default",), "bg": ("default",),
        "bold": False, "dim": False, "italic": False, "under": False,
        "blink": False, "reverse": False, "hidden": False, "strike": False,
    }


def _pen() -> dict:
    cell = _blank_cell()
    cell.pop("text")
    cell.pop("w")
    cell.pop("skip")
    return cell


def _char_width(ch: str) -> int:
    if unicodedata.combining(ch) or unicodedata.category(ch) in ("Mn", "Me", "Cf"):
        return 0
    if unicodedata.east_asian_width(ch) in ("W", "F"):
        return 2
    return 1


class Term:
    """A terminal the size of the pty. Unknown sequences raise."""

    def __init__(self, cols: int, rows: int) -> None:
        self.cols = max(1, cols)
        self.rows = max(1, rows)
        self.main = self._grid(self.cols, self.rows)
        self.alt_grid = self._grid(self.cols, self.rows)
        self.grid = self.main
        self.cx = 0
        self.cy = 0
        self.saved = (0, 0)
        self.pen = _pen()
        self.cursor_visible = True
        self.alt = False
        self.wrap = True
        self.pending_wrap = False
        self.app_cursor = False
        self.bracketed = False
        self.mouse = False
        self.mouse_sgr = False
        self.focus = False
        self.insert = False
        self.scroll_top = 0
        self.scroll_bot = self.rows - 1
        self.replies: list[bytes] = []
        self._buf = bytearray()
        self._utf = []
        self._osc = bytearray()
        self._state = "ground"
        self.modes: dict[int, bool] = {}

    @staticmethod
    def _grid(cols: int, rows: int) -> list:
        return [[_blank_cell() for _ in range(cols)] for _ in range(rows)]

    def _fit(self, grid: list, cols: int, rows: int) -> list:
        out = self._grid(cols, rows)
        for y in range(min(rows, len(grid))):
            for x in range(min(cols, len(grid[0]) if grid else 0)):
                out[y][x] = grid[y][x]
        return out

    def resize(self, cols: int, rows: int) -> None:
        cols, rows = max(1, cols), max(1, rows)
        self.main = self._fit(self.main, cols, rows)
        self.alt_grid = self._fit(self.alt_grid, cols, rows)
        self.cols, self.rows = cols, rows
        self.grid = self.alt_grid if self.alt else self.main
        self.cx = min(self.cx, cols - 1)
        self.cy = min(self.cy, rows - 1)
        self.scroll_top = 0
        self.scroll_bot = rows - 1
        self.pending_wrap = False

    def feed(self, data: bytes) -> None:
        self._buf.extend(data)
        self._pump()

    def finish(self) -> None:
        """The program has stopped. A half-written sequence is a real error."""
        self._pump()
        if self._state != "ground" or self._buf or self._utf:
            pending = bytes(self._buf)
            if self._state == "esc":
                pending = b"\x1b" + pending
            elif self._state == "csi":
                pending = b"\x1b[" + pending
            elif self._state == "osc":
                pending = b"\x1b]" + bytes(self._osc) + pending
            raise UnknownSequence("truncated sequence at exit", pending)

    def _pump(self) -> None:
        while self._buf or (self._state == "ground" and self._utf):
            if self._state == "ground":
                if not self._buf:
                    return
                b = self._buf[0]
                if b == 0x1B:
                    del self._buf[0]
                    self._state = "esc"
                    continue
                if b < 0x20 or b == 0x7F:
                    del self._buf[0]
                    self._c0(b)
                    continue
                if not self._take_utf8():
                    return
                continue
            if self._state == "esc":
                if not self._buf:
                    return
                b = self._buf[0]
                del self._buf[0]
                self._esc(b)
                continue
            if self._state == "csi":
                if not self._collect_csi():
                    return
                continue
            if self._state == "osc":
                if not self._collect_osc():
                    return
                continue
            if self._state == "esc-charset":
                if not self._buf:
                    return
                b = self._buf[0]
                del self._buf[0]
                self._state = "ground"
                if not (0x20 <= b <= 0x7E):
                    raise UnknownSequence("charset", bytes([b]))
                continue
            raise UnknownSequence("state", self._state.encode())

    def _take_utf8(self) -> bool:
        lead = self._buf[0]
        if lead < 0x80:
            need = 1
        elif lead & 0xE0 == 0xC0:
            need = 2
        elif lead & 0xF0 == 0xE0:
            need = 3
        elif lead & 0xF8 == 0xF0:
            need = 4
        else:
            raise UnknownSequence("byte", bytes(self._buf[:8]))
        if len(self._buf) < need:
            return False
        raw = bytes(self._buf[:need])
        del self._buf[:need]
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise UnknownSequence("utf-8", raw) from exc
        for ch in text:
            self._put(ch)
        return True

    def _c0(self, b: int) -> None:
        if b == 0x00 or b == 0x07:  # NUL is padding; bell is ignored
            return
        if b == 0x08:  # backspace
            self.pending_wrap = False
            self.cx = max(0, self.cx - 1)
            return
        if b == 0x09:  # tab
            self.pending_wrap = False
            self.cx = min(self.cols - 1, (self.cx + 8) & ~7)
            return
        if b == 0x0A or b == 0x0B or b == 0x0C:  # lf, vt, ff
            self._index()
            return
        if b == 0x0D:
            self.pending_wrap = False
            self.cx = 0
            return
        if b == 0x0E or b == 0x0F:  # shift in/out, no alternate charset in these builds
            return
        raise UnknownSequence("control", bytes([b]))

    def _esc(self, b: int) -> None:
        if b == 0x1B:
            # ESC ESC abandons the first escape and starts another.
            self._state = "esc"
            return
        if b == ord("["):
            self._state = "csi"
            self._csi = bytearray()
            return
        if b == ord("]"):
            self._state = "osc"
            self._osc = bytearray()
            return
        if b == ord("P") or b == ord("X") or b == ord("^") or b == ord("_"):
            # DCS, SOS, PM, APC. These builds do not send them.
            raise UnknownSequence("string introducer", bytes([0x1B, b]))
        self._state = "ground"
        if b == ord("7"):
            self.saved = (self.cx, self.cy)
            return
        if b == ord("8"):
            self.cx, self.cy = self.saved
            self.pending_wrap = False
            return
        if b == ord("D"):
            self._index()
            return
        if b == ord("E"):
            self.cx = 0
            self._index()
            return
        if b == ord("M"):
            self._reverse_index()
            return
        if b == ord("c"):
            self.__init__(self.cols, self.rows)
            return
        if b == ord("m"):
            # ESC m is a reset some writers emit when a format ate the "[" of CSI m.
            self.pen = _pen()
            return
        if b >= 0x80:
            # Alt plus a non-ASCII key is echoed as ESC then the character.
            self._buf.insert(0, b)
            return
        if b == ord("'"):
            # Login on a dumb terminal emits ESC '. It does not move the cursor
            # or change a cell, so it is not a screen of its own.
            return
        if b in (ord("="), ord(">"), ord("("), ord(")"), ord("*"), ord("+")):
            # Keypad mode, or a character-set designation. The next byte finishes
            # a designation. Hold it by switching through a one-byte wait.
            if b in (ord("("), ord(")"), ord("*"), ord("+")):
                self._state = "esc-charset"
                self._charset = b
                return
            return
        raise UnknownSequence("escape", bytes([0x1B, b]))

    def _collect_csi(self) -> bool:
        while self._buf:
            b = self._buf[0]
            del self._buf[0]
            self._csi.append(b)
            if 0x40 <= b <= 0x7E:
                body = bytes(self._csi[:-1]).decode("latin1")
                final = chr(b)
                self._state = "ground"
                self._dispatch_csi(body, final)
                return True
            if not (0x20 <= b <= 0x3F):
                raise UnknownSequence("csi byte", bytes(self._csi))
        return False

    def _collect_osc(self) -> bool:
        while self._buf:
            b = self._buf[0]
            del self._buf[0]
            if b == 0x07:
                self._state = "ground"
                self._osc_done()
                return True
            if b == 0x1B:
                if not self._buf:
                    self._buf.insert(0, b)
                    return False
                if self._buf[0] == ord("\\"):
                    del self._buf[0]
                    self._state = "ground"
                    self._osc_done()
                    return True
                raise UnknownSequence("osc", bytes(self._osc) + bytes([b]))
            self._osc.append(b)
            if len(self._osc) > 4096:
                raise UnknownSequence("osc too long", bytes(self._osc[:40]))
        return False

    def _osc_done(self) -> None:
        text = bytes(self._osc).decode("latin1", "replace")
        cmd = text.split(";", 1)[0]
        # Title (0, 1, 2) and hyperlink (8). Neither is a cell on the screen.
        if cmd in ("0", "1", "2", "8", ""):
            return
        raise UnknownSequence("osc", bytes(self._osc[:40]))

    def _dispatch_csi(self, body: str, final: str) -> None:
        private = ""
        # An empty string is a substring of every string, so test the first byte.
        if body and body[0] in "?<>=!":
            private = body[0]
            body = body[1:]
        inter = ""
        while body and body[-1] in " !\"#$%&'()*+,-./":
            inter = body[-1] + inter
            body = body[:-1]
        if ":" in body and not (final == "m" and body.split(";")[0].split(":")[0] in ("4", "38", "48", "58")):
            raise UnknownSequence("csi colon", (private + body + inter + final).encode())
        nums = self._nums(body) if body else []
        if private == "" and inter == "" and final in "ABCD":
            n = nums[0] if nums else 1
            self._move(final, n)
            return
        if private == "" and inter == "" and final == "E":
            self.cx = 0
            self._move("B", nums[0] if nums else 1)
            return
        if private == "" and inter == "" and final == "F":
            self.cx = 0
            self._move("A", nums[0] if nums else 1)
            return
        if private == "" and inter == "" and final == "G":
            self.cx = min(self.cols - 1, max(0, (nums[0] if nums else 1) - 1))
            self.pending_wrap = False
            return
        if private == "" and inter == "" and final == "d":
            self.cy = min(self.rows - 1, max(0, (nums[0] if nums else 1) - 1))
            self.pending_wrap = False
            return
        if private == "" and inter == "" and final in "Hf":
            row = nums[0] if len(nums) >= 1 else 1
            col = nums[1] if len(nums) >= 2 else 1
            self.cy = min(self.rows - 1, max(0, row - 1))
            self.cx = min(self.cols - 1, max(0, col - 1))
            self.pending_wrap = False
            return
        if private == "" and inter == "" and final == "J":
            self._erase_display(nums[0] if nums else 0)
            return
        if private == "" and inter == "" and final == "K":
            self._erase_line(nums[0] if nums else 0)
            return
        if private == "" and inter == "" and final == "X":
            n = nums[0] if nums else 1
            for i in range(n):
                x = self.cx + i
                if x >= self.cols:
                    break
                self.grid[self.cy][x] = _blank_cell()
            return
        if private == "" and inter == "" and final == "m":
            self._sgr(body)
            return
        if private == "" and inter == "" and final in "hl":
            on = final == "h"
            for n in nums or [0]:
                if n == 4:
                    self.insert = on
                else:
                    raise UnknownSequence("mode", f"{n}{final}".encode())
            return
        if private == "?" and inter == "" and final in "hl":
            on = final == "h"
            for n in nums or [0]:
                self._private(n, on)
            return
        if private == "" and inter == "" and final == "r":
            top = (nums[0] if len(nums) >= 1 else 1) - 1
            bot = (nums[1] if len(nums) >= 2 else self.rows) - 1
            self.scroll_top = max(0, min(top, self.rows - 1))
            self.scroll_bot = max(self.scroll_top, min(bot, self.rows - 1))
            return
        if private == "" and inter == "" and final in "ST":
            n = nums[0] if nums else 1
            self._scroll(n if final == "S" else -n)
            return
        if private == "" and inter == "" and final in "LM":
            n = nums[0] if nums else 1
            self._insert_lines(n if final == "L" else -n)
            return
        if private == "" and inter == "" and final in "@P":
            n = nums[0] if nums else 1
            self._insert_chars(n if final == "@" else -n)
            return
        if private == "" and inter == "" and final in "su":
            if final == "s":
                self.saved = (self.cx, self.cy)
            else:
                self.cx, self.cy = self.saved
                self.pending_wrap = False
            return
        if private == "" and inter == "" and final == "n":
            code = nums[0] if nums else 0
            if code == 6:
                self.replies.append(f"\x1b[{self.cy + 1};{self.cx + 1}R".encode())
                return
            if code == 5:
                self.replies.append(b"\x1b[0n")
                return
            raise UnknownSequence("dsr", body.encode() + final.encode())
        if private == "" and inter == "" and final == "c":
            self.replies.append(b"\x1b[?1;0c")
            return
        if private == ">" and inter == "" and final == "c":
            self.replies.append(b"\x1b[>0;0;0c")
            return
        if private == ">" and inter == "" and final == "u":
            # Kitty keyboard protocol push. Neither build reads it back.
            return
        if private == "<" and inter == "" and final == "u":
            return
        if private == "" and inter.strip() == "" and final == "q" and " " in inter:
            return  # cursor shape
        if private == "" and inter == "" and final == "~":
            return  # a function key echoed back, not a draw
        if private == "" and inter == "" and final == "Z":
            return  # backtab echoed back
        if private == "" and inter == "" and final == "t":
            self._window(nums)
            return
        raise UnknownSequence("csi", (private + body + inter + final).encode())

    def _window(self, nums: list[int]) -> None:
        code = nums[0] if nums else 0
        if code == 8:
            return  # the pty size is ours, not the program's
        if code == 18:
            self.replies.append(f"\x1b[8;{self.rows};{self.cols}t".encode())
            return
        if code == 11:
            self.replies.append(b"\x1b[1t")
            return
        raise UnknownSequence("window", str(nums).encode())

    def _private(self, n: int, on: bool) -> None:
        known = {1, 7, 12, 25, 1000, 1002, 1003, 1004, 1006, 1015, 1047, 1048, 1049, 2004, 2026}
        if n not in known:
            raise UnknownSequence("private mode", f"?{n}{'h' if on else 'l'}".encode())
        self.modes[n] = on
        if n == 1:
            self.app_cursor = on
        elif n == 7:
            self.wrap = on
        elif n == 25:
            self.cursor_visible = on
        elif n == 2004:
            self.bracketed = on
        elif n in (1000, 1002, 1003):
            self.mouse = on
        elif n == 1006:
            self.mouse_sgr = on
        elif n == 1004:
            self.focus = on
        elif n == 1049:
            self._alt(on)
        elif n == 1048:
            if on:
                self.saved = (self.cx, self.cy)
            else:
                self.cx, self.cy = self.saved
        elif n == 1047:
            if on:
                self.alt = True
                self.grid = self.alt_grid
                self._erase_display(2)
            else:
                self.alt = False
                self.grid = self.main

    def _alt(self, on: bool) -> None:
        if on and not self.alt:
            self.saved = (self.cx, self.cy)
            self.alt = True
            self.grid = self.alt_grid
            self._erase_display(2)
            self.cx, self.cy = 0, 0
            self.pending_wrap = False
        elif not on and self.alt:
            self.alt = False
            self.grid = self.main
            self.cx, self.cy = self.saved
            self.pending_wrap = False

    @staticmethod
    def _nums(body: str) -> list[int]:
        if body == "":
            return []
        out = []
        for part in body.split(";"):
            head = part.split(":", 1)[0]
            if head == "":
                out.append(0)
            elif head.isdigit():
                out.append(int(head))
            else:
                raise UnknownSequence("csi param", body.encode())
        return out

    def _sgr(self, body: str) -> None:
        if body == "":
            self.pen = _pen()
            return
        parts = body.split(";")
        i = 0
        nums: list[tuple[str, list[int]]] = []
        while i < len(parts):
            piece = parts[i]
            if piece == "":
                nums.append(("0", []))
                i += 1
                continue
            head, *sub = piece.split(":")
            if not head.isdigit():
                raise UnknownSequence("sgr", body.encode())
            code = int(head)
            extra: list[int] = []
            for s in sub:
                if s.isdigit():
                    extra.append(int(s))
                elif s != "":
                    raise UnknownSequence("sgr", body.encode())
            if code in (38, 48, 58) and not extra:
                if i + 1 >= len(parts):
                    raise UnknownSequence("sgr colour", body.encode())
                kind = parts[i + 1]
                if kind == "5" and i + 2 < len(parts):
                    extra = [5, int(parts[i + 2] or 0)]
                    i += 3
                    nums.append((str(code), extra))
                    continue
                if kind == "2":
                    rgb = [int(parts[i + 2 + k] or 0) for k in range(3) if i + 2 + k < len(parts)]
                    if len(rgb) < 3:
                        raise UnknownSequence("sgr colour", body.encode())
                    extra = [2, *rgb[:3]]
                    i += 5
                    nums.append((str(code), extra))
                    continue
                raise UnknownSequence("sgr colour", body.encode())
            nums.append((str(code), extra))
            i += 1
        for code_s, extra in nums:
            self._sgr_one(int(code_s), extra, body)

    def _sgr_one(self, code: int, extra: list[int], body: str) -> None:
        if code == 0:
            self.pen = _pen()
        elif code == 1:
            self.pen["bold"] = True
            self.pen["dim"] = False
        elif code == 2:
            self.pen["dim"] = True
            self.pen["bold"] = False
        elif code == 3:
            self.pen["italic"] = True
        elif code == 4:
            self.pen["under"] = True
        elif code in (5, 6):
            self.pen["blink"] = True
        elif code == 7:
            self.pen["reverse"] = True
        elif code == 8:
            self.pen["hidden"] = True
        elif code == 9:
            self.pen["strike"] = True
        elif code == 22:
            self.pen["bold"] = False
            self.pen["dim"] = False
        elif code == 23:
            self.pen["italic"] = False
        elif code == 24:
            self.pen["under"] = False
        elif code == 25:
            self.pen["blink"] = False
        elif code == 27:
            self.pen["reverse"] = False
        elif code == 28:
            self.pen["hidden"] = False
        elif code == 29:
            self.pen["strike"] = False
        elif 30 <= code <= 37:
            self.pen["fg"] = ("ansi", code - 30)
        elif code == 39:
            self.pen["fg"] = ("default",)
        elif 40 <= code <= 47:
            self.pen["bg"] = ("ansi", code - 40)
        elif code == 49:
            self.pen["bg"] = ("default",)
        elif 90 <= code <= 97:
            self.pen["fg"] = ("ansi", code - 90 + 8)
        elif 100 <= code <= 107:
            self.pen["bg"] = ("ansi", code - 100 + 8)
        elif code in (38, 48):
            which = "fg" if code == 38 else "bg"
            self.pen[which] = self._colour(extra, body)
        elif code in (21, 53, 55, 58, 59):
            # 21 is "bold off" on some terminals. 53/55 overline. 58/59 underline colour.
            if code == 21:
                self.pen["bold"] = False
            elif code == 55:
                pass
            elif code == 53:
                pass
            else:
                pass
        else:
            raise UnknownSequence("sgr", body.encode())

    @staticmethod
    def _colour(extra: list[int], body: str) -> tuple:
        if not extra:
            raise UnknownSequence("sgr colour", body.encode())
        if extra[0] == 5 and len(extra) >= 2:
            n = extra[1]
            if n < 16:
                return ("ansi", n)
            return ("idx", n)
        if extra[0] == 2 and len(extra) >= 4:
            r, g, b = extra[-3:]
            return ("rgb", r, g, b)
        raise UnknownSequence("sgr colour", body.encode())

    def _move(self, way: str, n: int) -> None:
        n = max(1, n) if n != 0 else 1
        self.pending_wrap = False
        if way == "A":
            self.cy = max(0, self.cy - n)
        elif way == "B":
            self.cy = min(self.rows - 1, self.cy + n)
        elif way == "C":
            self.cx = min(self.cols - 1, self.cx + n)
        elif way == "D":
            self.cx = max(0, self.cx - n)

    def _index(self) -> None:
        self.pending_wrap = False
        if self.cy == self.scroll_bot:
            self._scroll(1)
        elif self.cy < self.rows - 1:
            self.cy += 1

    def _reverse_index(self) -> None:
        self.pending_wrap = False
        if self.cy == self.scroll_top:
            self._scroll(-1)
        elif self.cy > 0:
            self.cy -= 1

    def _scroll(self, n: int) -> None:
        top, bot = self.scroll_top, self.scroll_bot
        if n > 0:
            for _ in range(n):
                row = self.grid.pop(top)
                self.grid.insert(bot, [_blank_cell() for _ in range(self.cols)])
                del row
        elif n < 0:
            for _ in range(-n):
                self.grid.pop(bot)
                self.grid.insert(top, [_blank_cell() for _ in range(self.cols)])

    def _insert_lines(self, n: int) -> None:
        if self.cy < self.scroll_top or self.cy > self.scroll_bot:
            return
        if n > 0:
            for _ in range(n):
                self.grid.pop(self.scroll_bot)
                self.grid.insert(self.cy, [_blank_cell() for _ in range(self.cols)])
        else:
            for _ in range(-n):
                self.grid.pop(self.cy)
                self.grid.insert(self.scroll_bot, [_blank_cell() for _ in range(self.cols)])

    def _insert_chars(self, n: int) -> None:
        row = self.grid[self.cy]
        if n > 0:
            for _ in range(n):
                row.pop()
                row.insert(self.cx, _blank_cell())
        else:
            for _ in range(-n):
                row.pop(self.cx)
                row.append(_blank_cell())

    def _erase_display(self, mode: int) -> None:
        if mode == 2 or mode == 3:
            # 2J and 3J clear cells and leave the cursor where it is.
            for y in range(self.rows):
                for x in range(self.cols):
                    self.grid[y][x] = _blank_cell()
            return
        if mode == 0:
            self._erase_line(0)
            for y in range(self.cy + 1, self.rows):
                for x in range(self.cols):
                    self.grid[y][x] = _blank_cell()
            return
        if mode == 1:
            self._erase_line(1)
            for y in range(self.cy):
                for x in range(self.cols):
                    self.grid[y][x] = _blank_cell()
            return
        raise UnknownSequence("erase", str(mode).encode())

    def _erase_line(self, mode: int) -> None:
        if mode == 0:
            xs = range(self.cx, self.cols)
        elif mode == 1:
            xs = range(0, self.cx + 1)
        elif mode == 2:
            xs = range(self.cols)
        else:
            raise UnknownSequence("erase line", str(mode).encode())
        for x in xs:
            self.grid[self.cy][x] = _blank_cell()

    def _put(self, ch: str) -> None:
        w = _char_width(ch)
        if w == 0:
            self._attach(ch)
            return
        if self.pending_wrap and self.wrap:
            self.pending_wrap = False
            self.cx = 0
            self._index()
        if w == 2 and self.cx >= self.cols - 1 and self.wrap:
            self.cx = 0
            self._index()
        if self.insert:
            self._insert_chars(w)
        self._write_cell(ch, w)
        if w == 2 and self.cx + 1 < self.cols:
            skip = _blank_cell()
            skip["text"] = ""
            skip["w"] = 0
            skip["skip"] = True
            self.grid[self.cy][self.cx + 1] = skip
        nxt = self.cx + w
        if nxt >= self.cols:
            self.cx = self.cols - 1
            self.pending_wrap = True
        else:
            self.cx = nxt
            self.pending_wrap = False

    def _attach(self, ch: str) -> None:
        x = self.cx - 1
        y = self.cy
        if x < 0:
            return
        cell = self.grid[y][x]
        if cell["skip"] and x > 0:
            cell = self.grid[y][x - 1]
        cell["text"] += ch

    def _write_cell(self, ch: str, w: int) -> None:
        if self.cy < 0 or self.cy >= len(self.grid):
            return
        if self.cx < 0 or self.cx >= len(self.grid[self.cy]):
            return
        cell = _blank_cell()
        cell["text"] = ch
        cell["w"] = w
        for key, value in self.pen.items():
            cell[key] = value
        # A wide character must not leave the previous skip flag in place.
        if self.cx > 0 and self.grid[self.cy][self.cx]["skip"]:
            pass
        self.grid[self.cy][self.cx] = cell
        if self.cx + 1 < self.cols and w == 1 and self.grid[self.cy][self.cx + 1]["skip"]:
            self.grid[self.cy][self.cx + 1] = _blank_cell()

    def row_cells(self, y: int) -> list[dict]:
        return self.grid[y]

    def cursor_compare(self) -> tuple:
        # A hidden cursor has no cell on the screen. Visibility still counts.
        if not self.cursor_visible:
            return (False, None, None)
        return (True, self.cy, self.cx)

    def restored(self) -> dict:
        return {
            "cursor": self.cursor_visible,
            "alt": self.alt,
            "mouse": self.mouse,
            "bracketed": self.bracketed,
            "app_cursor": self.app_cursor,
            "focus": self.focus,
            "wrap": self.wrap,
        }

    def clone(self) -> "Term":
        """A copy of the screen as it is now. Later bytes must not change it."""
        other = Term(self.cols, self.rows)
        other.main = [ [dict(cell) for cell in row] for row in self.main ]
        other.alt_grid = [ [dict(cell) for cell in row] for row in self.alt_grid ]
        other.grid = other.alt_grid if self.alt else other.main
        other.cx, other.cy = self.cx, self.cy
        other.saved = self.saved
        other.pen = dict(self.pen)
        other.cursor_visible = self.cursor_visible
        other.alt = self.alt
        other.wrap = self.wrap
        other.pending_wrap = self.pending_wrap
        other.app_cursor = self.app_cursor
        other.bracketed = self.bracketed
        other.mouse = self.mouse
        other.mouse_sgr = self.mouse_sgr
        other.focus = self.focus
        other.insert = self.insert
        other.scroll_top = self.scroll_top
        other.scroll_bot = self.scroll_bot
        other.modes = dict(self.modes)
        return other

    def plain(self) -> str:
        lines = []
        for y in range(self.rows):
            chars = []
            x = 0
            while x < self.cols:
                cell = self.grid[y][x]
                if cell["skip"]:
                    x += 1
                    continue
                text = " " if cell["hidden"] else (cell["text"] or " ")
                if text in SPINNERS or (len(text) == 1 and text in SPINNERS):
                    text = "*"
                chars.append(text)
                x += max(1, cell["w"])
            lines.append("".join(chars))
        return "\n".join(lines)


def encode_key(kind: tuple, term: Term, cols: int, rows: int) -> bytes:
    """Bytes a terminal sends for this key. Empty when the program did not ask."""
    name, *rest = kind
    if name == "resize":
        return b""
    if name == "mouse":
        if not term.mouse:
            return b""
        button, x, y = rest
        x = max(1, min(cols, int(x)))
        y = max(1, min(rows, int(y)))
        if term.mouse_sgr:
            return f"\x1b[<{button};{x};{y}M".encode()
        return bytes([0x1B, ord("["), ord("M"), 32 + int(button), 32 + x, 32 + y])
    if name == "paste":
        raw = rest[0].encode()
        if term.bracketed:
            return b"\x1b[200~" + raw + b"\x1b[201~"
        return raw
    if name == "text":
        return rest[0].encode()
    if name != "key":
        raise UnknownSequence("key", name.encode())
    key = rest[0]
    arrows = {"up": "A", "down": "B", "right": "C", "left": "D"}
    if key in arrows:
        if term.app_cursor:
            return b"\x1bO" + arrows[key].encode()
        return b"\x1b[" + arrows[key].encode()
    table = {
        "home": b"\x1b[H", "end": b"\x1b[F", "pgup": b"\x1b[5~", "pgdn": b"\x1b[6~",
        "tab": b"\t", "btab": b"\x1b[Z", "enter": b"\r", "esc": b"\x1b", "bs": b"\x7f",
        "ctrl-c": b"\x03", "ctrl-d": b"\x04",
    }
    if key in table:
        return table[key]
    if key == "char":
        return rest[1].encode()
    raise UnknownSequence("key", str(kind).encode())


def key_label(kind: tuple) -> str:
    name, *rest = kind
    if name == "key" and rest and rest[0] == "char":
        return rest[1]
    if name == "text":
        return "type " + rest[0]
    if name == "paste":
        return "paste " + rest[0]
    if name == "resize":
        return f"resize {rest[0][0]}x{rest[0][1]}"
    if name == "mouse":
        return f"mouse {rest[0]}@{rest[1]},{rest[2]}"
    if name == "key":
        return rest[0]
    return str(kind)


class Session:
    """One build, on a pty, with its terminal."""

    def __init__(self, binary: Path, argv: list[str], env: dict, cwd: Path, cols: int, rows: int) -> None:
        self.binary = binary
        self.argv = argv
        self.cols = cols
        self.rows = rows
        self.term = Term(cols, rows)
        self.master = -1
        self.proc: diff.subprocess.Popen | None = None
        master, slave = pty.openpty()
        _set_size(slave, cols, rows)
        try:
            self.proc = diff.subprocess.Popen(
                [str(binary), *argv], cwd=cwd, env=env, stdin=slave, stdout=slave, stderr=slave,
                start_new_session=True, close_fds=True, preexec_fn=_controlling_tty)
        except Exception:
            os.close(master)
            os.close(slave)
            raise
        os.close(slave)
        self.master = master
        os.set_blocking(master, False)
        LIVE.append(self)

    def stop(self) -> None:
        proc = self.proc
        if proc is not None and proc.poll() is None:
            diff.kill_group(proc)
            try:
                proc.wait(timeout=2)
            except diff.subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=2)
        if self.master >= 0:
            try:
                os.close(self.master)
            except OSError:
                pass
            self.master = -1
        if self in LIVE:
            LIVE.remove(self)

    def exited(self) -> int | None:
        if self.proc is None:
            return None
        return self.proc.poll()

    def read_ready(self) -> None:
        if self.master < 0:
            return
        while True:
            try:
                data = os.read(self.master, 65536)
            except BlockingIOError:
                return
            except OSError as exc:
                if exc.errno in (errno.EIO, errno.EBADF):
                    return
                raise
            if not data:
                return
            self.term.feed(data)
            self._flush_replies()

    def _flush_replies(self) -> None:
        while self.term.replies and self.master >= 0:
            blob = self.term.replies.pop(0)
            self._write(blob)

    def _write(self, data: bytes) -> None:
        if not data or self.master < 0:
            return
        view = memoryview(data)
        while view:
            try:
                n = os.write(self.master, view)
            except BlockingIOError:
                time.sleep(0.01)
                continue
            except OSError as exc:
                if exc.errno in (errno.EIO, errno.EBADF):
                    return
                raise
            view = view[n:]

    def send(self, kind: tuple) -> None:
        if kind[0] == "resize":
            cols, rows = kind[1]
            self.cols, self.rows = cols, rows
            if self.master >= 0:
                _set_size(self.master, cols, rows)
            self.term.resize(cols, rows)
            if self.proc is not None and self.proc.poll() is None:
                try:
                    os.killpg(self.proc.pid, signal.SIGWINCH)
                except (ProcessLookupError, PermissionError, OSError):
                    pass
            return
        self._write(encode_key(kind, self.term, self.cols, self.rows))

    def settle(self, cap: float, need_output: bool, hold: float = 0.0) -> None:
        """Wait until the screen stops changing and the program is waiting, or `cap`.

        `hold` is how long to keep looking. A resize is noticed by Blood on its
        next wake, which can be a second later, so a resize step must not
        decide the screen is done before that wake.
        """
        start = time.monotonic()
        end = start + cap
        last_byte = start
        got = False
        seen = None
        stable_at = None
        while time.monotonic() < end:
            if self.exited() is not None:
                self.read_ready()
                try:
                    self.term.finish()
                except UnknownSequence:
                    raise
                return
            timeout = min(0.04, max(0.0, end - time.monotonic()))
            readable, _, _ = select.select([self.master], [], [], timeout)
            if readable:
                before = _still(self.term.plain())
                self.read_ready()
                picture = _still(self.term.plain())
                if picture != before:
                    got = True
                    last_byte = time.monotonic()
                # A spinner or a "connecting" line that is not changing is the
                # screen. Waiting out a dial that never finishes burns the cap.
                if picture == seen:
                    if stable_at is None:
                        stable_at = time.monotonic()
                    elif (
                        time.monotonic() - stable_at >= STABLE_S
                        and got
                        and time.monotonic() - start >= hold
                        and not _in_flight(picture)
                        and "loading" not in picture
                    ):
                        return
                else:
                    seen = picture
                    stable_at = time.monotonic()
                continue
            now = time.monotonic()
            held = now - start >= hold
            plain = self.term.plain()
            pending = _in_flight(plain) or "loading" in plain
            if pending:
                continue
            if got and now - last_byte >= QUIET_S and held and _waiting(self.proc.pid if self.proc else 0):
                return
            if got and now - last_byte >= QUIET_S * 3 and held:
                return
            if not need_output and not got and held and now - start >= QUIET_S and _waiting(self.proc.pid if self.proc else 0):
                return
        self.read_ready()


def _cursor(term: Term) -> tuple:
    """Cursor column after timer digits are stood in at a fixed width.

    A wider number pushes the cursor one column over. The words around it did
    not move, so the compared column must not either.
    """
    shown, y, x = term.cursor_compare()
    if not shown or y is None or x is None or y >= term.rows:
        return (shown, y, x)
    raw = []
    col_of = []
    for cx in range(term.cols):
        cell = term.grid[y][cx]
        if cell["skip"]:
            continue
        text = " " if cell["hidden"] else (cell["text"] or " ")
        for ch in text:
            raw.append(ch)
            col_of.append(cx)
    spans = _number_spans("".join(raw))
    # Map the cursor's column to an index in that string.
    index = 0
    for i, col in enumerate(col_of):
        if col >= x:
            index = i
            break
    else:
        index = len(col_of)
    delta = 0
    for start, end in spans:
        if end <= index:
            delta += NUMBER_WIDTH - (end - start)
        elif start < index:
            return (True, y, col_of[start] if start < len(col_of) else x)
    return (True, y, x + delta)


def _still(text: str) -> str:
    return "".join("*" if ch in SPINNERS else ch for ch in text)


def _in_flight(text: str) -> bool:
    """The relay draws 'connecting' and then sits still until the dial ends."""
    return " connecting" in text and "reconnecting" not in text


def _waiting(pid: int) -> bool:
    """True when the process is blocked in a read, not while it is drawing."""
    if pid <= 0:
        return False
    try:
        text = Path(f"/proc/{pid}/wchan").read_text().strip()
    except OSError:
        return False
    if text in ("0", ""):
        return False
    return text not in ("running",)


def _set_size(fd: int, cols: int, rows: int) -> None:
    packed = struct.pack("HHHH", rows, cols, 0, 0)
    fcntl_ioctl = __import__("fcntl").ioctl
    fcntl_ioctl(fd, termios.TIOCSWINSZ, packed)


def _spans(text: str, homes: list[str], bins: list[str], ports: list[int], versions: list[str]) -> list[tuple[int, int]]:
    found = []

    def add(a: int, b: int) -> None:
        if b > a:
            found.append((a, b))

    for pattern in (diff.TIME_RE, diff.UUID_RE, diff.BUILT_RE, diff.AT_RE, diff.KEY_RE, diff.AK_RE, diff.RK_RE, *VOLATILE):
        for match in pattern.finditer(text):
            add(match.start(), match.end())
    for token in versions:
        if not token:
            continue
        start = 0
        while True:
            at = text.find(token, start)
            if at < 0:
                break
            add(at, at + len(token))
            start = at + len(token)
    for home in homes:
        for value in diff.path_spellings(home, False):
            if len(value) < 2:
                continue
            start = 0
            while True:
                at = text.find(value, start)
                if at < 0:
                    break
                add(at, at + len(value))
                start = at + len(value)
    for binary in bins:
        for value in diff.path_spellings(binary, True):
            if len(value) < 2:
                continue
            start = 0
            while True:
                at = text.find(value, start)
                if at < 0:
                    break
                add(at, at + len(value))
                start = at + len(value)
    for port in ports:
        for needle in (f"127.0.0.1:{port}", f"localhost:{port}"):
            start = 0
            while True:
                at = text.find(needle, start)
                if at < 0:
                    break
                add(at, at + len(needle))
                start = at + len(needle)
    for i, ch in enumerate(text):
        if ch in SPINNERS:
            add(i, i + 1)
    return found


def _merge_spans(spans: list[tuple[int, int]]) -> list[tuple[int, int]]:
    if not spans:
        return []
    spans = sorted(spans)
    merged = [spans[0]]
    for start, end in spans[1:]:
        prev_s, prev_e = merged[-1]
        if start <= prev_e:
            merged[-1] = (prev_s, max(prev_e, end))
        else:
            merged.append((start, end))
    return merged


def _number_spans(raw: str) -> list[tuple[int, int]]:
    found = []
    for pattern in NUMBER_RES:
        for match in pattern.finditer(raw):
            found.append(match.span(1))
    return _merge_spans(found)


# Blood's `models --pick` asks which Claude model before these two GETs.
# Rust sends them first. Leaving at the question is that order, not a miss.
PREFETCH_GETS = (
    "/api/r/RUN/v1/models?privacy=0&sort=usage",
    "/api/r/RUN/v1/analytics/model-benchmarks",
)


def _is_prefetch(req: dict) -> bool:
    return req.get("method") == "GET" and req.get("path") in PREFETCH_GETS


def fold_prefetch(left: list, right: list) -> tuple:
    """Drop a prefetch GET the other side never sent. One both sent still counts.

    Returns (left, right, dropped).
    """
    def drop(side: list, other: list) -> list:
        seen = {r.get("path") for r in other if _is_prefetch(r)}
        return [r for r in side if not (_is_prefetch(r) and r.get("path") not in seen)]
    a, b = drop(left, right), drop(right, left)
    return a, b, len(a) != len(left) or len(b) != len(right)


def collapse_repeat_connects(side: list, other: list) -> list:
    """A reconnect is a clock. Keep one connect when both sides dialled at least once."""
    def is_conn(req: dict) -> bool:
        return req.get("method") == "GET" and "/v1/relay/connect?" in (req.get("path") or "")
    if not any(is_conn(req) for req in other):
        return side
    seen = False
    out = []
    for req in side:
        if is_conn(req):
            if seen:
                continue
            seen = True
        out.append(req)
    return out


def mask_device_names(reqs: list) -> list:
    """The relay names itself at random. The connect query carries that name."""
    out = []
    for req in reqs:
        path = diff.re.sub(r"name=[a-z]+-[a-z]+-\d+", "name=DEVICE", req.get("path") or "")
        if path != req.get("path"):
            req = dict(req)
            req["path"] = path
        out.append(req)
    return out


# Written when the model list is fetched. One-sided only because of the prefetch.
PREFETCH_FILES = (
    ".anyrouter/model-scores.json",
    ".anyrouter/models-cache.json",
)


def _home_piece_spans(raw: str, homes: list) -> list:
    """A wrapped path holds only part of the home, so the full-path span misses it."""
    found = []
    for home in homes:
        if len(home) < 8:
            continue
        # Longest prefix and longest suffix of the home that this row shows.
        for trim in (lambda s, n: s[:len(s) - n], lambda s, n: s[n:]):
            piece = home
            n = 0
            while len(piece) >= 8:
                at = raw.find(piece)
                if at >= 0:
                    found.append((at, at + len(piece)))
                    break
                n += 1
                piece = trim(home, n)
    return found


def _controlling_tty() -> None:
    """Make the pty the foreground, as a terminal emulator does.

    Without this, Ctrl-C is a byte. A cooked prompt never gets SIGINT, so one
    build dies and the other keeps reading.
    """
    try:
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)
    except OSError:
        pass


def _mask_row(raw: str) -> str:
    """Stand-ins for a cut device name, a cut run id, and a cut footer clock."""
    def device(match: diff.re.Match) -> str:
        word = match.group(1).rstrip(",.;")
        if word.lower() in ("foreground", "background", "none", "pid"):
            return match.group(0)
        # The full name is masked later, so its width still lines up.
        if diff.re.fullmatch(r"[a-z]+-[a-z]+-\d+", word):
            return match.group(0)
        if diff.re.fullmatch(r"[A-Za-z][A-Za-z.\-…]{0,16}", word):
            return match.group(0)[:match.start(1) - match.start(0)] + "DEVICE" + match.group(0)[match.end(1) - match.start(0):]
        return match.group(0)
    raw = diff.re.sub(r"Device\s+(\S+)", device, raw)
    raw = diff.re.sub(r"/api/r/[0-9a-f]{1,5}$", "/api/r/RUN", raw)
    # The name is random and a long one is cut before the closing quote, so the
    # usual stand-in never sees the end of the sentence.
    if "Picked the device name" in raw:
        return 'Picked the device name "DEVICE"'
    if diff.re.fullmatch(r"\s*first token \d+(?:\.\d+)?ms(?: ·\s*\d*m?)?\s*", raw):
        # The milliseconds and the minute beside them are how long the reply took.
        return "first token TIME"
    # The minute beside a finished token time is how long the reply has been up.
    # A full total such as "· 800ms" stays, so its width is still compared.
    raw = diff.re.sub(
        r"first token \d+(?:\.\d+)?ms · \d+m(?!s)",
        "first token TIME · TIME",
        raw,
    )
    # Which attempt the dial is on is the clock. The title beside it stays.
    raw = diff.re.sub(
        r"[◌○●]\s+(?:connecting|reconnecting in [\d.]+s(?: \(attempt \d+\))?|connected|connect failed)(?:\s*…|\s*\.{3})?",
        "STATUS",
        raw,
    )
    return raw


def _mask_numbers(raw: str, spans: list[tuple[int, int]]) -> str:
    if not spans:
        return raw
    parts = []
    at = 0
    for start, end in spans:
        parts.append(raw[at:start])
        parts.append("X" * NUMBER_WIDTH)
        at = end
    parts.append(raw[at:])
    return "".join(parts)


def picture(term: Term, homes, bins, ports, versions) -> tuple:
    """Text (masked), the style of every cell that is not masked, and the cursor."""
    texts = []
    styles = []
    for y in range(term.rows):
        cells = []
        x = 0
        row = term.grid[y]
        while x < term.cols:
            cell = row[x]
            if cell["skip"]:
                x += 1
                continue
            cells.append(cell)
            x += max(1, cell["w"])
        chars = []
        owners = []
        for index, cell in enumerate(cells):
            text = " " if cell["hidden"] else (cell["text"] or " ")
            for ch in text:
                chars.append("*" if ch in SPINNERS else ch)
                owners.append(index)
        raw = "".join(chars)
        shown = _mask_row(raw)
        # A stand-in replaced the whole row. Its old cells are the clock or the
        # random name, so their colour is not a difference.
        if shown != raw:
            texts.append(diff.normalise(shown.rstrip(), homes, bins, ports, versions))
            styles.append(tuple())
            continue
        raw = shown
        # Spans use the real text, so a clock's digits are not compared as colour.
        numbers = _number_spans(raw)
        masked = set()
        for a, b in _spans(raw, homes, bins, ports, versions):
            masked.update(owners[a:b])
        for a, b in _home_piece_spans(raw, homes):
            masked.update(owners[a:b])
        for a, b in numbers:
            masked.update(owners[a:b])
        # The run id differs per build. The text is rewritten; its cells are not a colour.
        for match in diff.RUN_RE.finditer(raw):
            masked.update(owners[match.start():match.end()])
        for pattern in VOLATILE:
            raw = pattern.sub(lambda m: "X" * len(m.group(0)), raw)
        raw = _mask_numbers(raw, numbers)
        # A longer device name shifts the rest of a padded line. One stand-in.
        device_line = "Device" in raw and "foreground" in raw
        raw = diff.re.sub(r"Device\s+X+\s+X+,\s+X+,", "Device DEVICE,", raw)
        # A narrow window cuts the name off, so the two stand-ins are different widths.
        if "Device" in raw and "…" in raw:
            raw = diff.re.sub(r"Device\s+X.*", "Device DEVICE", raw)
        raw = raw.rstrip()
        stripped = raw.strip()
        # One more retry means one more log line. That is how long the dial took.
        if stripped.startswith("X") and (
            "reconnecting" in stripped or "relay connect failed" in stripped
        ):
            continue
        style_row = []
        for index, cell in enumerate(cells):
            if index in masked:
                style_row.append(None)
            else:
                style_row.append((
                    cell["fg"], cell["bg"], cell["bold"], cell["dim"], cell["italic"],
                    cell["under"], cell["reverse"], cell["strike"],
                    " " if cell["hidden"] else (cell["text"] or " "),
                ))
        # A space's colour is padding. The words are what a person sees.
        # Drop masked cells. A longer device name would otherwise leave more
        # gaps, and the row would look like a colour change.
        style_row = [
            item for item in style_row
            if item is not None and item[-1] != " " and item[-1] != ""
        ]
        texts.append(diff.normalise(raw, homes, bins, ports, versions))
        if device_line:
            styles.append(tuple(None for _ in cells))
            continue
        styles.append(tuple(style_row))
    while len(texts) < term.rows:
        texts.append("")
        styles.append(tuple())
    return (tuple(texts), tuple(styles), _cursor(term))


def render_side(left: Term, right: Term, homes, bins, ports, versions) -> str:
    lt, ls, lc = picture(left, homes, bins, ports, versions)
    rt, rs, rc = picture(right, homes, bins, ports, versions)
    width = max((len(line) for line in lt), default=0)
    lines = [
        f"cursor rust={lc} blood={rc}",
        f"{'rust':<{width}} | blood",
    ]
    rows = max(len(lt), len(rt))
    for i in range(rows):
        a = lt[i] if i < len(lt) else ""
        b = rt[i] if i < len(rt) else ""
        mark = " " if a == b and (i >= len(ls) or i >= len(rs) or ls[i] == rs[i]) else "*"
        lines.append(f"{mark} {a.ljust(width)} | {b}")
        if mark == "*" and i < len(ls) and i < len(rs) and a == b and ls[i] != rs[i]:
            lines.append(f"  colour rust { _style_brief(ls[i]) }")
            lines.append(f"  colour blood { _style_brief(rs[i]) }")
    return "\n".join(lines)


def _style_brief(row: tuple) -> str:
    parts = []
    for item in row:
        if item is None or item[-1] == " ":
            continue
        fg, bg, bold, dim, italic, under, reverse, strike, text = item
        flags = []
        if bold:
            flags.append("bold")
        if dim:
            flags.append("dim")
        if italic:
            flags.append("italic")
        if under:
            flags.append("under")
        if reverse:
            flags.append("rev")
        if strike:
            flags.append("strike")
        parts.append(f"{text}:{fg}/{bg}{',' + ','.join(flags) if flags else ''}")
        if len(parts) > 8:
            break
    return " ".join(parts) if parts else "(same text, a blank cell's colour differs)"


def _first_delta(a: tuple, b: tuple) -> str:
    at, ast, ac = a
    bt, bst, bc = b
    if ac != bc:
        return f"cursor {ac} vs {bc}"
    for i, (left, right) in enumerate(zip(at, bt)):
        if left != right:
            return f"row {i} {left!r} vs {right!r}"
    if len(at) != len(bt):
        return f"rows {len(at)} vs {len(bt)}"
    for i, (left, right) in enumerate(zip(ast, bst)):
        if left != right:
            return f"colour row {i}"
    return "screen"


def make_keys(rng: diff.Rng, cols: int, rows: int) -> list[tuple]:
    n = 5 + rng.rand(21)
    keys = []
    for _ in range(n):
        roll = rng.rand(100)
        if roll < 30:
            keys.append(("key", rng.choice(NAV)))
        elif roll < 48:
            keys.append(("key", "char", rng.choice(LETTERS)))
        elif roll < 60:
            keys.append(("text", rng.choice(SEARCH)))
        elif roll < 70:
            keys.append(("paste", rng.choice(PASTES)))
        elif roll < 78:
            keys.append(("key", rng.choice(CONTROLS)))
        elif roll < 88:
            keys.append(("resize", rng.choice(SIZES)))
        elif roll < 94:
            keys.append(("mouse", rng.rand(3), 1 + rng.rand(max(1, cols)), 1 + rng.rand(max(1, rows))))
        else:
            keys.append(("key", "enter"))
    return keys


def make_case(index: int, rng: diff.Rng) -> dict:
    # The first pass walks every surface, size and TERM. Later ones are mixed.
    nsurf, nsize, nterm = len(SURFACES), len(SIZES), len(TERMS)
    span = nsurf * nsize * nterm
    if index < span:
        surface = SURFACES[index % nsurf]
        size = SIZES[(index // nsurf) % nsize]
        term = TERMS[(index // (nsurf * nsize)) % nterm]
    else:
        surface = rng.choice(SURFACES)
        size = rng.choice(SIZES)
        term = rng.choice(TERMS)
    name, argv = surface
    signed_out = name == "login"
    return {
        "i": index,
        "name": name,
        "argv": list(argv),
        "cols": size[0],
        "rows": size[1],
        "term": dict(term),
        "signed_out": signed_out,
        "keys": make_keys(rng, size[0], size[1]),
        "config": "missing" if signed_out else "good",
        "agent": {},
        "extra": {},
        "stdin": "",
        "reply": "good",
    }


def prepare_home(home: Path, case: dict, base: str) -> None:
    diff.write_config(home, "missing" if case["signed_out"] else case["config"], base)
    if case["signed_out"]:
        path = home / ".anyrouter" / "config.yaml"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(
            "active_profile: default\nprofiles:\n  default:\n"
            f"    base_url: {base}\n", encoding="utf-8")


def play(runner: diff.Runner, binary: Path, case: dict, run: str) -> dict:
    base = runner.base_for(run)
    parent = Path(TMP) / f"anyr-screen-{run}"
    diff.remove_tree(parent)
    home = parent / "home"
    home.mkdir(parents=True)
    prepare_home(home, case, base)
    store = runner.gateway.records  # type: ignore[attr-defined]
    with store["lock"]:
        store["mode"][run] = "good"
    extra = dict(case["term"])
    extra["COLUMNS"] = str(case["cols"])
    extra["LINES"] = str(case["rows"])
    env_case = {
        "argv": case["argv"], "config": case["config"], "agent": {},
        "extra": extra, "stdin": "", "reply": "good",
    }
    env = runner.command_env(home, base, env_case)
    session = Session(binary, case["argv"], env, home, case["cols"], case["rows"])
    frames = []
    error = None
    try:
        try:
            # The relay's first connect can take a few seconds. Wait it out, then keep steps short.
            open_cap = 8.0 if case["name"] == "relay" else OPEN_CAP_S
            session.settle(open_cap, need_output=True)
            frames.append(session.term.clone())
            for kind in case["keys"]:
                if session.exited() is not None:
                    frames.append(session.term.clone())
                    continue
                session.send(kind)
                cap = RESIZE_CAP_S if kind[0] == "resize" else STEP_CAP_S
                hold = 1.2 if kind[0] == "resize" else 0.0
                # The relay sleeps up to 250 ms between looks at the stop flag,
                # to spare the battery: a quiet moment is not the end there.
                if case["name"] == "relay":
                    hold = max(hold, 0.6)
                if case["name"] == "relay" and "connecting" in session.term.plain():
                    cap = max(cap, 8.0)
                session.settle(cap, need_output=False, hold=hold)
                frames.append(session.term.clone())
        except UnknownSequence as exc:
            error = str(exc)
        code = session.exited()
        # A program that is still waiting may hold the start of a sequence we
        # have not seen the end of. Only a process that has exited can be
        # missing the rest.
        if code is not None and error is None:
            try:
                session.term.finish()
            except UnknownSequence as exc:
                error = str(exc)
        restored = session.term.restored()
        terms = frames
        # A cache write can land just after the last paint.
        time.sleep(0.15)
        files = diff.snapshot(home)
        reqs = diff.take_records(runner.gateway, run)
        return {
            "error": error, "code": code, "restored": restored, "files": files,
            "reqs": reqs, "home": str(home), "base": base, "terms": terms,
        }
    finally:
        session.stop()
        diff.remove_tree(parent)


def mask_relay_files(files: dict) -> dict:
    """Pid, random device name and reconnect clock are not what the relay decided.

    last_error, models, pool and endpoints stay. Two snapshots taken a moment
    apart still have to agree on those.
    """
    out = {}
    for name, text in files.items():
        if name.endswith("relay/relay.pid"):
            head, _, _rest = text.partition("\n")
            text = (head + "\n" if head.startswith("mode:") else "") + "PID\n"
        elif name.endswith("relay/state.json"):
            text = diff.re.sub(r'"pid"\s*:\s*\d+', '"pid":PID', text)
            text = diff.re.sub(r'"(?:started_at|updated_at|retry_at)"\s*:\s*(?:TIME|\d+)',
                               lambda m: m.group(0).split(":")[0] + ":TIME", text)
            text = diff.re.sub(r'"attempt"\s*:\s*\d+', '"attempt":N', text)
            text = diff.re.sub(r'"device"\s*:\s*"[^"]*"', '"device":"DEVICE"', text)
        out[name] = text
    return out


def _term_is_relay_log(term: Term) -> bool:
    """The scrolling log, not the live full-screen status.

    A wrap or a scroll splits a phrase across rows, so the marker does not
    have to sit on one line.
    """
    if term.alt:
        return False
    text = term.plain()
    return (
        "relay connect" in text
        or "reconnecting" in text
        or "AnyRouter relay" in text
        or "Picked the device" in text
        or "relay start" in text
        or "Ctrl-C" in text
        or "Relay stopped" in text
        or "Foundation" in text
        or "pplx" in text
    )


def _relay_volatile_row(raw: str) -> bool:
    """A retry line, a wrapped piece of one, or a key the terminal echoed onto it.

    The banner's rows name a field or wrap a sentence, so they keep their spaces
    or a colon. A typed word on its own does not.
    """
    s = diff.re.sub(r"(\^.)+", "", raw.strip()).strip()
    if s == "":
        return True
    if (
        "reconnecting" in s
        or "connect failed" in s
        or "HTTP error:" in s
        or "(attempt" in s
    ):
        return True
    if diff.re.fullmatch(r"[0-9X.]*s(?: \(attempt X+\))?", s):
        return True
    if "://" in s or s.startswith("http") or "." in s or " " in s or ":" in s:
        low = s.lower()
        # A banner names the relay. A typed word or a wrapped "attempt 4)" does not.
        keep = (
            "anyrouter", "ctrl", "device", "server", "foreground", "background",
            "served", "stopped", "endpoint", "pool", "token", "request",
            "capacity", "localhost", "ollama",
        )
        if any(word in low for word in keep):
            return False
        return True
    return len(s) <= 48


def _scrub_relay(pic: tuple) -> tuple:
    texts, styles, cursor = pic
    kept_t, kept_s = [], []
    for text, style in zip(texts, styles):
        if _relay_volatile_row(text):
            continue
        kept_t.append(text)
        kept_s.append(style)
    shown = cursor[0] if cursor else False
    return (tuple(kept_t), tuple(kept_s), (shown, None, None))


def _aligned(at, bt, ast, bst) -> bool:
    if len(at) != len(bt) or at != bt:
        return False
    return ast[:len(at)] == bst[:len(bt)]


def _relay_residue(rows: tuple) -> str:
    """The log with wrap, echo caret-codes and retry lines taken out.

    Rows are pieces of the same lines, so they are joined with nothing between
    them. What remains is the sentences a person would still read.
    """
    raw = "".join(rows)
    raw = diff.re.sub(r"\^[A-Za-z@\[\]~]", "", raw)
    raw = diff.re.sub(r"\s+", "", raw).lower()
    # How many seconds the relay had been up when it stopped is the clock.
    raw = diff.re.sub(r"(?:re)?connectingin[x0-9.]+s\(attempt[x0-9]+\)", "", raw)
    raw = raw.replace("relayconnectfailed", "")
    raw = diff.re.sub(r"httperror:[a-z0-9]+", "", raw)
    raw = diff.re.sub(r"stoppedafter\d+s", "stoppedafterns", raw)
    # A colon left in front of a removed error is not a sentence.
    raw = diff.re.sub(r"[^a-z0-9]+", "", raw)
    # What is left is a typed word. The relay did not say it.
    said = (
        "relay", "device", "server", "stopped", "served", "pool", "dashboard",
        "foundation", "pplx", "ctrl", "error", "ollama", "localhost", "request",
    )
    if not any(word in raw for word in said):
        return ""
    return raw


def _relay_same(a: tuple, b: tuple) -> bool:
    """True if one view is the other scrolled, wrapped or echoed differently.

    A later retry pushes the top off, and a typed key lands in the middle of
    a line. One side's text is then a piece of the other's. A line only one
    side has, such as 'Relay stopped', is not a piece of a log that lacks it.
    """
    at, ast, ac = a
    bt, bst, bc = b
    if not ac or not bc or ac[0] != bc[0]:
        return False
    if _aligned(at, bt, ast, bst):
        return True
    for shift in range(1, 9):
        if _aligned(at[shift:], bt, ast[shift:], bst):
            return True
        if _aligned(bt[shift:], at, bst[shift:], ast):
            return True
    left, right = _relay_residue(at), _relay_residue(bt)
    # Both empty means the screen held only retries and echoes.
    if left == right:
        return True
    # Scrolling takes lines off the top or the bottom. A short echo is not a log.
    short, long = (left, right) if len(left) <= len(right) else (right, left)
    if len(short) >= 24 and (long.startswith(short) or long.endswith(short)):
        return True
    # A typed letter glued to a retry line adds at most a few characters.
    if short and 0 < len(long) - len(short) <= 4:
        at = 0
        for ch in long:
            if at < len(short) and short[at] == ch:
                at += 1
        if at == len(short):
            return True
    # A scrolled window drops a banner line. It must not drop 'stopped' or 'served'.
    # The shorter text is then the letters of the longer one, in order.
    sticky = ("stopped", "served", "paired")
    for word in sticky:
        if (word in left) != (word in right):
            return False
    if len(short) < 24:
        return False
    at = 0
    for ch in long:
        if at < len(short) and short[at] == ch:
            at += 1
    if at == len(short):
        return True
    # The same banner, scrolled so each window has a line the other already
    # lost. A different account is not that: the word after "account" changes.
    def account(text: str) -> str:
        i = text.find("account")
        return "" if i < 0 else text[i:i + 16]
    if account(left) != account(right):
        return False
    window = 18
    if len(short) < window:
        return False
    for i in range(0, len(short) - window + 1):
        if short[i:i + window] in long:
            return True
    return False


def _live_relay(term: Term) -> bool:
    """The full-screen status, cursor hidden, not the scrolling log."""
    if term.cursor_compare()[0]:
        return False
    return "AnyRouter relay" in term.plain()


def _drop_live_events(pic: tuple) -> tuple:
    """Event lines are a time plus a sentence. Which of them fit is the clock.

    The status rows and the help line stay.
    """
    texts, styles, cursor = pic
    kept_t, kept_s = [], []
    for text, style in zip(texts, styles):
        # Blank rows move when an event line is inserted above them.
        if not text.strip() or diff.re.match(r"\s*X{4,}\s+\S", text):
            continue
        kept_t.append(text)
        kept_s.append(style)
    return (tuple(kept_t), tuple(kept_s), cursor)


def compare_pair(rust: dict, blood: dict, homes, bins, ports, versions) -> dict | None:
    if rust["error"] or blood["error"]:
        return {
            "kind": "emulator",
            "brief": " ".join(
                part for part in (
                    f"rust {rust['error']}" if rust["error"] else "",
                    f"blood {blood['error']}" if blood["error"] else "",
                ) if part
            ),
            "rust": rust, "blood": blood,
        }
    rh, bh = rust["terms"], blood["terms"]
    n = min(len(rh), len(bh))
    for i in range(n):
        left = picture(rh[i], homes, bins, ports, versions)
        right = picture(bh[i], homes, bins, ports, versions)
        if _term_is_relay_log(rh[i]) and _term_is_relay_log(bh[i]):
            if _relay_same(left, right):
                continue
        if _live_relay(rh[i]) and _live_relay(bh[i]):
            left, right = _drop_live_events(left), _drop_live_events(right)
        if left != right:
            return {
                "kind": "screen", "step": i,
                "brief": _first_delta(left, right),
                "rust": rust, "blood": blood,
            }
    if len(rh) != len(bh):
        return {
            "kind": "screen", "step": n,
            "brief": f"frames {len(rh)} vs {len(bh)}",
            "rust": rust, "blood": blood,
        }
    if rust["code"] != blood["code"]:
        return {
            "kind": "exit", "step": None,
            "brief": f"{rust['code']} vs {blood['code']}",
            "rust": rust, "blood": blood,
        }
    if rust["restored"] != blood["restored"]:
        return {
            "kind": "restore", "step": None,
            "brief": f"{rust['restored']} vs {blood['restored']}",
            "rust": rust, "blood": blood,
        }
    rust["files"] = _fold_cache_keys(rust["files"], rust.get("base", ""))
    blood["files"] = _fold_cache_keys(blood["files"], blood.get("base", ""))
    rq = diff.norm_requests(rust["reqs"], homes, bins, ports, versions)
    bq = diff.norm_requests(blood["reqs"], homes, bins, ports, versions)
    rq, bq, dropped_prefetch = fold_prefetch(rq, bq)
    rq, bq = mask_device_names(rq), mask_device_names(bq)
    rq, bq = collapse_repeat_connects(rq, bq), collapse_repeat_connects(bq, rq)
    if rq != bq:
        return {
            "kind": "requests", "step": None,
            "brief": f"{len(rq)} vs {len(bq)}",
            "rust": rust, "blood": blood, "rq": rq, "bq": bq,
        }
    rf = mask_relay_files(diff.norm_files(rust["files"], homes, bins, ports, versions))
    bf = mask_relay_files(diff.norm_files(blood["files"], homes, bins, ports, versions))
    # A menu fetch writes the cache when it finishes. One side can still be
    # writing when the snapshot is taken. The bytes are the catalog either way.
    late_cache = False
    for name in PREFETCH_FILES:
        if dropped_prefetch or (name in rf) != (name in bf):
            late_cache = True
            rf.pop(name, None)
            bf.pop(name, None)
    if late_cache:
        # Writing the cache chmods this directory to 0700. The side that did
        # not fetch leaves the mode the test created.
        rf.pop(".anyrouter/", None)
        bf.pop(".anyrouter/", None)
    if rf != bf:
        names = sorted(set(rf) ^ set(bf) or {k for k in rf if rf[k] != bf.get(k)})
        return {
            "kind": "files", "step": None,
            "brief": ", ".join(names[:4]) or "files",
            "rust": rust, "blood": blood,
        }
    return None


def _fold_cache_keys(files: dict, base: str) -> dict:
    """The cache row name is a hash of the base URL, which differs per run."""
    if not base:
        return files
    out = {}
    for name, text in files.items():
        for key in (diff.KEY, ""):
            digest = hashlib.sha256(f"{base}\n{key}".encode()).hexdigest()[:24]
            token = "CACHEKEY" if key else "CACHEKEY0"
            text = text.replace(digest, token)
        out[name] = text
    return out


def cause_of(found: dict) -> str:
    return f"{found['kind']}: {found['brief']}"[:240]


def side_text(found: dict, homes, bins, ports, versions) -> str:
    if found["kind"] == "emulator":
        return found["brief"]
    if found["kind"] != "screen":
        lines = [found["brief"]]
        if found["kind"] == "requests":
            lines.append(json.dumps(found.get("rq"), ensure_ascii=False)[:800])
            lines.append(json.dumps(found.get("bq"), ensure_ascii=False)[:800])
        if found["kind"] == "restore":
            lines.append("restored means: cursor shown, alternate screen left, mouse off,")
            lines.append("bracketed paste off, application cursor off, focus events off, wrap on.")
        return "\n".join(lines)
    step = found["step"]
    rh, bh = found["rust"]["terms"], found["blood"]["terms"]
    if step >= len(rh) or step >= len(bh):
        return found["brief"]
    return render_side(rh[step], bh[step], homes, bins, ports, versions)


def run_case(runner: diff.Runner, case: dict) -> dict | None:
    # Different run ids so the two builds can talk to the gateway at once.
    # norm_requests folds the id back to /api/r/RUN.
    # Hex only: the gateway and the normaliser keep /api/r/<hex>.
    run_r = f"a{case['i']:07x}{runner.port:04x}"
    run_b = f"c{case['i']:07x}{runner.port:04x}"
    homes_holder = []
    with diff.ThreadPoolExecutor(2) as pool:
        rust_job = pool.submit(play, runner, runner.rust, case, run_r)
        blood_job = pool.submit(play, runner, runner.blood, case, run_b)
        rust = rust_job.result()
        blood = blood_job.result()
    # Both homes, so each throwaway path is masked. They differ because the
    # two builds run at the same time.
    homes = [rust["home"], blood["home"]]
    bins = runner.bins
    ports = [runner.port, runner.proxy]
    versions = runner.versions
    found = compare_pair(rust, blood, homes, bins, ports, versions)
    if found is None:
        return None
    found["case"] = case
    found["cause"] = cause_of(found)
    homes_holder.append(homes)
    return found


def shorten(runner: diff.Runner, case: dict, cause: str) -> list:
    """The fewest keys that still show this difference. The empty prefix counts."""
    keys = list(case["keys"])

    def differs(prefix: list) -> bool:
        trial = dict(case)
        trial["keys"] = prefix
        found = run_case(runner, trial)
        return found is not None and found["cause"] == cause

    if not differs(keys):
        return keys
    # Drop keys the difference does not need. A prefix search first, then one
    # pass that deletes any single key that is not required.
    lo = 0
    hi = len(keys)
    best = keys
    while lo < hi:
        mid = (lo + hi) // 2
        if differs(keys[:mid]):
            best = keys[:mid]
            hi = mid
        else:
            lo = mid + 1
    if differs([]):
        best = []
    reduced = list(best)
    i = 0
    while i < len(reduced):
        trial = reduced[:i] + reduced[i + 1:]
        if differs(trial):
            reduced = trial
        else:
            i += 1
    return reduced


def print_masks() -> None:
    print("masks:")
    for line in MASKS:
        print(f"  {line}")


def self_check() -> None:
    term = Term(10, 4)
    term.feed(b"Hi")
    if term.plain().splitlines()[0][:2] != "Hi":
        die(f"plain text: {term.plain()!r}")
    term.feed(b"\x1b[2;1H\x1b[31mZ\x1b[0m")
    if term.grid[1][0]["text"] != "Z" or term.grid[1][0]["fg"] != ("ansi", 1):
        die(f"cup/sgr: {term.grid[1][0]}")
    term.feed(b"\x1b[92mQ")
    if term.grid[1][1]["fg"] != ("ansi", 10):
        die(f"bright: {term.grid[1][1]['fg']}")
    wide = Term(6, 2)
    wide.feed("你".encode())
    if wide.grid[0][0]["w"] != 2 or not wide.grid[0][1]["skip"] or wide.cx != 2:
        die(f"wide: {wide.grid[0][0]} {wide.grid[0][1]} cx={wide.cx}")
    comb = Term(6, 2)
    comb.feed("a\u0301".encode())
    if comb.grid[0][0]["text"] != "a\u0301" or comb.cx != 1:
        die(f"combining: {comb.grid[0][0]} cx={comb.cx}")
    alt = Term(8, 3)
    alt.feed(b"A\x1b[?1049h\x1b[?25lB\x1b[?25h\x1b[?1049l")
    if alt.alt or not alt.cursor_visible or alt.grid[0][0]["text"] != "A":
        die(f"alt restore: alt={alt.alt} vis={alt.cursor_visible} {alt.plain()!r}")
    try:
        bad = Term(4, 2)
        bad.feed(b"\x1b[?9999z")
    except UnknownSequence:
        pass
    else:
        die("unknown sequence was accepted")
    hidden = Term(4, 2)
    hidden.feed(b"\x1b[?25l")
    if hidden.cursor_compare() != (False, None, None):
        die(f"hidden cursor: {hidden.cursor_compare()}")
    twice = Term(4, 2)
    twice.feed(b"\x1b\x1b[31mZ")
    if twice.grid[0][0]["text"] != "Z" or twice.grid[0][0]["fg"] != ("ansi", 1):
        die(f"esc esc: {twice.grid[0][0]}")
    if _mask_row('Picked the device name "calm-lynx-17"') != 'Picked the device name "DEVICE"':
        die("picked name")
    if _mask_row('Picked the device name "calm-ly') != 'Picked the device name "DEVICE"':
        die("cut picked name")
    if _mask_row("Device swif") != "Device DEVICE":
        die(f"cut device: {_mask_row('Device swif')!r}")
    if _mask_row("Device bris…") != "Device DEVICE":
        die(f"cut device ellipsis: {_mask_row('Device bris…')!r}")
    if _mask_row("Device foreground") != "Device foreground":
        die("foreground was masked")
    if _mask_row("GET /api/r/a") != "GET /api/r/RUN":
        die(f"cut run: {_mask_row('GET /api/r/a')!r}")
    if _mask_row("GET /api/r/abcde/v1") != "GET /api/r/abcde/v1":
        die("a short id in the middle of a path was masked")
    if _mask_row("first token 5ms · 1") != "first token TIME":
        die("cut footer")
    if _mask_row("first token 15ms ·") != "first token TIME":
        die("cut footer tail")
    if _mask_row("first token 5ms · 800ms") == "first token TIME":
        die("a full total time was thrown away")
    one = [{"method": "GET", "path": PREFETCH_GETS[0]}, {"method": "GET", "path": PREFETCH_GETS[1]}]
    post = [{"method": "POST", "path": "/api/r/RUN/v1/chat/completions"}]
    folded, other, dropped = fold_prefetch(one + post, post)
    if folded != post or other != post or not dropped:
        die(f"prefetch: {folded} {other} {dropped}")
    kept, also, dropped_both = fold_prefetch(one, one)
    if kept != one or also != one or dropped_both:
        die("a prefetch both sides sent was dropped")
    extra = one + [{"method": "GET", "path": "/api/r/RUN/v1/relay/connect"}]
    left, right, _dropped = fold_prefetch(extra, [])
    if left == right:
        die("a relay connect was treated as a prefetch")
    one_conn = [{"method": "GET", "path": "/api/r/RUN/v1/relay/connect?name=DEVICE&fresh=1"}]
    two = collapse_repeat_connects(one_conn + one_conn, one_conn)
    if two != one_conn:
        die(f"repeat connect: {two}")
    kept_only = collapse_repeat_connects(one_conn, [])
    if kept_only != one_conn:
        die("a connect the other side never sent was dropped")
    named = mask_device_names([{"method": "GET", "path": "/api/r/RUN/v1/relay/connect?name=calm-lynx-17&fresh=1"}])
    if named[0]["path"] != "/api/r/RUN/v1/relay/connect?name=DEVICE&fresh=1":
        die(f"device query: {named}")
    piece = _home_piece_spans("/tmp/anyr-screen-abc/hom", ["/tmp/anyr-screen-abc/home"])
    if not piece:
        die("a wrapped home was not masked")
    one_state = (
        '{"pid":1,"device":"calm-lynx-1","connection":{"attempt":2,"retry_at":9,'
        '"state":"reconnecting"},"started_at":3,"updated_at":4,"last_error":"HTTP error: 200 OK"}'
    )
    other_state = (
        '{"pid":8,"device":"bold-otter-2","connection":{"attempt":5,"retry_at":1,'
        '"state":"reconnecting"},"started_at":7,"updated_at":TIME,"last_error":"HTTP error: 200 OK"}'
    )
    same = mask_relay_files({
        ".anyrouter/relay/relay.pid": "mode:664\n123\n",
        ".anyrouter/relay/state.json": one_state,
    })
    also = mask_relay_files({
        ".anyrouter/relay/relay.pid": "mode:664\n999\n",
        ".anyrouter/relay/state.json": other_state,
    })
    if same != also:
        die(f"relay files: {same} {also}")
    changed_text = other_state.replace("200 OK", "404 Not Found")
    if mask_relay_files({".anyrouter/relay/state.json": changed_text}) == also:
        die("a different relay error was masked")
    if not _relay_volatile_row("^Creconnecting in XXXXXXs (attempt XXXXXX)"):
        die("echoed retry row was kept")
    if not _relay_volatile_row("freemodel"):
        die("a typed word on its own row was kept")
    if _relay_volatile_row("  Pool: on. Donating idle capacity"):
        die("the pool line was treated as a retry")
    if not _relay_volatile_row("mpt 4)"):
        die("a wrapped attempt tail was kept")
    if not _relay_volatile_row("^[[F^[[Cclaude reco"):
        die("a wrapped echo was kept")
    connecting = _mask_row("AnyRouter relay  ◌ connecting")
    retrying = _mask_row("AnyRouter relay  ○ reconnecting in 1.50s (attempt 4)")
    if connecting != retrying or "STATUS" not in connecting or "AnyRouter relay" not in connecting:
        die(f"relay status clock: {connecting!r} {retrying!r}")
    banner = ("AnyRouter relay", "  Account:   default", "  Pool: on")
    scrolled = banner[1:]
    if not _relay_same(
        (banner, ((), (), ()), (True, None, None)),
        (scrolled, ((), ()), (True, None, None)),
    ):
        die("a relay log scrolled by one row did not match")
    if _relay_same(
        (banner, ((), (), ()), (True, None, None)),
        (("AnyRouter relay", "  Account:   other", "  Pool: on"), ((), (), ()), (True, None, None)),
    ):
        die("a different account was treated as scrolling")
    stopped_a = ("qireconnecting in XXXXXXs (attempt XXXXXX)", "^CRelay stopped afte", "r 1s. Served 0 request(s).")
    stopped_b = ("qreconnecting in XXXXXXs (attempt XXXXXX)", "i^CRelay stopped aft", "er 1s. Served 0 request(s).")
    if not _relay_same(
        (stopped_a, ((), (), ()), (True, None, None)),
        (stopped_b, ((), (), ()), (True, None, None)),
    ):
        die("a wrapped relay stop line did not match")
    if _relay_same(
        (stopped_a, ((), (), ()), (True, None, None)),
        (("reconnecting in XXXXXXs (attempt XXXXXX)",), ((),), (True, None, None)),
    ):
        die("a relay that stopped matched one that is still retrying")
    fast = ("^CRelay stopped after ", "1s. Served 0 request(s).")
    slow = ("^CRelay stopped after ", "6s. Served 0 request(s).")
    if not _relay_same((fast, ((), ()), (True, None, None)), (slow, ((), ()), (True, None, None))):
        die("the relay uptime was treated as behaviour")
    echoed = ("banner relay device", "a\u0301reconnecting in XXXXXXs (attempt XXXXXX)")
    plain = ("banner relay device", "reconnecting in XXXXXXs (attempt XXXXXX)")
    if not _relay_same((echoed, ((), ()), (True, None, None)), (plain, ((), ()), (True, None, None))):
        die("a letter glued to a retry line did not match")
    print("self-check ok")


def shutdown() -> None:
    for session in list(LIVE):
        session.stop()


def main() -> None:
    if os.name != "posix":
        die("screens.py drives a pseudo-terminal and is unix only")
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--rust", type=Path)
    parser.add_argument("--blood", type=Path)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--count", type=int, default=300)
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--only", help="comma separated case indexes")
    parser.add_argument("--no-shorten", action="store_true")
    parser.add_argument("--no-fail", action="store_true")
    parser.add_argument("--self-check", action="store_true")
    args = parser.parse_args()
    diff.configure_stdio()
    atexit.register(shutdown)
    if args.self_check:
        self_check()
        return
    if args.jobs < 1 or args.jobs > 2:
        die("--jobs is 1 or 2 (2 jobs is 4 processes, rust and blood in each)")
    rust = diff.program(args.rust or diff.default_bin("rust")).resolve()
    blood = diff.program(args.blood or diff.default_bin("blood")).resolve()
    for binary in (rust, blood):
        if not binary.is_file():
            die(f"no binary at {binary}")
    rng = diff.Rng(args.seed)
    cases = [make_case(i, rng) for i in range(args.count)]
    if args.only:
        wanted = {int(part) for part in args.only.split(",") if part}
        cases = [c for c in cases if c["i"] in wanted]
        if not cases:
            die(f"no case with index {sorted(wanted)} in the first {args.count} of seed {args.seed}")
    versions = [diff.version_of(rust), diff.version_of(blood)]
    gateway, port = diff.start_gateway()
    proxy_sock = diff.closed_port()
    fakes = diff.fake_path()
    runner = diff.Runner(rust, blood, gateway, port, proxy_sock.getsockname()[1], fakes, versions, 20.0)
    print_masks()
    diffs = []
    unknown = []
    try:
        # One case is two processes. jobs=2 keeps the host at four.
        with diff.ThreadPoolExecutor(max(1, args.jobs)) as pool:
            for found in pool.map(lambda case: run_case(runner, case), cases):
                if found and found["kind"] == "emulator":
                    unknown.append(found)
                elif found:
                    diffs.append(found)
        groups: dict[str, dict] = {}
        for found in diffs:
            group = groups.get(found["cause"])
            if group is None:
                groups[found["cause"]] = {**found, "count": 1}
            else:
                group["count"] += 1
        ordered = sorted(groups.values(), key=lambda g: (-g["count"], g["case"]["i"]))
        print(f"{len(diffs)} differences in {len(ordered)} causes ({len(cases)} sequences, seed {args.seed})")
        shown = diffs[:SHOW]
        if not args.no_shorten:
            for found in shown:
                if found["kind"] == "emulator":
                    continue
                found["short"] = shorten(runner, found["case"], found["cause"])
        homes = [""]
        bins = runner.bins
        ports = [runner.port, runner.proxy]
        for found in shown:
            case = found["case"]
            labels = " ".join(key_label(k) for k in found.get("short", case["keys"]))
            print(f"case {case['i']} {case['name']} {case['cols']}x{case['rows']} TERM={case['term'].get('TERM')}"
                  f"{' NO_COLOR' if case['term'].get('NO_COLOR') else ''}")
            print(f"keys: {labels}")
            print(f"cause: {found['cause']} step={found.get('step')}")
            print(side_text(found, homes, bins, ports, versions))
            print()
        hidden = len(diffs) - len(shown)
        if hidden > 0:
            print(f"{hidden} more differences not shown")
        print("count per cause:")
        if not ordered:
            print("  (none)")
        for group in ordered:
            print(f"  {group['count']}  {group['cause']}")
        if unknown:
            print(f"{len(unknown)} sequences wrote a sequence the emulator does not know:")
            for found in unknown[:8]:
                print(f"  case {found['case']['i']}: {found['brief']}")
            sys.exit(2)
        if diffs and not args.no_fail:
            sys.exit(1)
    finally:
        shutdown()
        gateway.shutdown()
        gateway.server_close()
        proxy_sock.close()
        diff.remove_tree(fakes)


if __name__ == "__main__":
    main()
