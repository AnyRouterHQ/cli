#!/usr/bin/env python3
"""Send the same generated relay traffic through two anyr builds.

Standard library only. One case is a fake cloud (websocket on 127.0.0.1), a
fake local model server (HTTP on 127.0.0.1), and one `anyr relay start` in a
throwaway home. The script is rebuilt from `--seed`, so a run can be repeated.

    python3 compare/relay.py --seed 1 --count 100

The gateway, the throwaway home and the normaliser come from compare/diff.py.
Nothing here contacts a real host. The only key is a fake `sk-ar-v1-…`.

What is compared, per request id: the frames the cloud got back, in order
inside that id (never the order between ids); the joined body bytes, not the
way they were cut into frames; status, content type, the end or error frame,
and usage numbers; what the local server received (method, path, headers,
body, and whether it saw a close after a cancel); the exit code; the files
left in the home.

What is masked, and why it is not a behaviour difference:

- The throwaway home, ports, versions, timestamps, uuids and the run id.
  Same stand-ins as compare/diff.py.
- User-Agent, Accept, Accept-Encoding, Accept-Language, Host, Connection,
  Content-Length and Transfer-Encoding on the request the local server
  sees. Those are the HTTP stack, not the relay protocol. The tests name
  Content-Type and the body, not the stack's own headers. Body bytes are
  compared on their own, so the length is the same fact twice.
- Repeat GETs of /v1/models when both sides asked at least once. The model
  watch is a clock; a longer run fits in one more probe.
- pid, started_at and retry_at in a state file. The process and the clock.
"""
from __future__ import annotations

import argparse
import atexit
import base64
import hashlib
import json
import os
import queue
import secrets
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
import traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import diff  # noqa: E402
from run import TMP, die  # noqa: E402

KEY = "sk-ar-v1-relaydiff0123456789abcd"
DEVICE = "desk"
DEVICE_ID = "dev-1"
SHOW = 15
GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
# Headers the HTTP stack adds. The relay protocol does not.
STACK_HEADERS = (
    "user-agent", "accept", "accept-encoding", "accept-language",
    "host", "connection", "content-length", "transfer-encoding",
)
MASKS = (
    "Throwaway home, ports, versions, timestamps, uuids and the run id: same stand-ins as compare/diff.py.",
    "User-Agent, Accept, Accept-Encoding, Accept-Language, Host, Connection, Content-Length and Transfer-Encoding on the local request: the HTTP stack, not the relay protocol. The tests name Content-Type and the body. Body bytes are compared on their own.",
    "Repeat GETs of /v1/models when both sides asked at least once: the model watch is a clock.",
    "pid, started_at and retry_at in a state file: the process and the clock.",
)
# A library default the report must not dump in full.
BODY_SHOWN = 180
LIVE: list = []
LIVE_LOCK = threading.Lock()
SERVERS: list = []


def track(proc: subprocess.Popen) -> None:
    with LIVE_LOCK:
        LIVE.append(proc)


def forget(proc: subprocess.Popen) -> None:
    with LIVE_LOCK:
        if proc in LIVE:
            LIVE.remove(proc)


def stop_proc(proc: subprocess.Popen, sig: int = signal.SIGTERM) -> int | None:
    """Ask `proc` to stop, then kill the group if it is still there."""
    if proc.poll() is not None:
        return proc.returncode
    try:
        os.killpg(proc.pid, sig)
    except (ProcessLookupError, PermissionError, OSError):
        pass
    try:
        return proc.wait(timeout=3)
    except subprocess.TimeoutExpired:
        diff.kill_group(proc)
        try:
            return proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            return None


def shutdown() -> None:
    for server in list(SERVERS):
        server.close()
    for proc in list(LIVE):
        stop_proc(proc, signal.SIGKILL)
        forget(proc)


# ---------------------------------------------------------------- frames


def accept_key(key: str) -> str:
    digest = hashlib.sha1((key + GUID).encode()).digest()
    return base64.b64encode(digest).decode()


def encode_frame(opcode: int, payload: bytes, fin: bool = True, mask: bytes | None = None) -> bytes:
    """One websocket frame. `mask` is the 4 client mask bytes, or none for a server."""
    head = bytes([(0x80 if fin else 0) | (opcode & 0x0F)])
    length = len(payload)
    bit = 0x80 if mask is not None else 0
    if length < 126:
        head += bytes([bit | length])
    elif length < 65536:
        head += bytes([bit | 126]) + struct.pack("!H", length)
    else:
        head += bytes([bit | 127]) + struct.pack("!Q", length)
    if mask is None:
        return head + payload
    masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
    return head + mask + masked


def read_frames(buf: bytearray) -> list[tuple[bool, int, bytes]]:
    """Take every complete frame off the front of `buf`."""
    out = []
    while True:
        if len(buf) < 2:
            return out
        first = buf[0]
        length = buf[1] & 0x7F
        offset = 2
        if length == 126:
            if len(buf) < 4:
                return out
            length = struct.unpack("!H", buf[2:4])[0]
            offset = 4
        elif length == 127:
            if len(buf) < 10:
                return out
            length = struct.unpack("!Q", buf[2:10])[0]
            offset = 10
        masked = bool(buf[1] & 0x80)
        if len(buf) < offset + (4 if masked else 0) + length:
            return out
        mask = b""
        if masked:
            mask = bytes(buf[offset:offset + 4])
            offset += 4
        payload = bytes(buf[offset:offset + length])
        del buf[:offset + length]
        if mask:
            payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        out.append((bool(first & 0x80), first & 0x0F, payload))
    return out


class Sock:
    """One accepted websocket. The reader thread answers pings."""

    def __init__(self, sock: socket.socket, target: str, headers: dict[str, str], leftover: bytes) -> None:
        self.sock = sock
        self.target = target
        self.headers = headers
        self.lock = threading.Lock()
        self.send_lock = threading.Lock()
        self.texts: list[str] = []
        self.pongs: list[bytes] = []
        self.dead = False
        self.pause_until = 0.0
        self.stop = False
        self._buf = bytearray(leftover)
        self._frag_op = 0
        self._frag = bytearray()
        sock.settimeout(0.2)
        try:
            sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        except OSError:
            pass
        self.thread = threading.Thread(target=self._read, daemon=True)
        self.thread.start()

    def _read(self) -> None:
        while not self.stop and not self.dead:
            while time.monotonic() < self.pause_until and not self.stop:
                time.sleep(0.02)
            try:
                data = self.sock.recv(65536)
            except socket.timeout:
                continue
            except OSError:
                self.dead = True
                return
            if not data:
                self.dead = True
                return
            self._buf.extend(data)
            for fin, opcode, payload in read_frames(self._buf):
                self._on(fin, opcode, payload)

    def _on(self, fin: bool, opcode: int, payload: bytes) -> None:
        if opcode == 0x9:
            self.send_frame(0xA, payload)
            return
        if opcode == 0xA:
            with self.lock:
                self.pongs.append(payload)
            return
        if opcode == 0x8:
            self.dead = True
            return
        if opcode in (0x1, 0x2):
            self._frag_op = opcode
            self._frag = bytearray(payload)
        elif opcode == 0:
            self._frag.extend(payload)
        else:
            return
        if fin and self._frag_op:
            blob = bytes(self._frag)
            kind = self._frag_op
            self._frag = bytearray()
            self._frag_op = 0
            # Binary frames are not relay JSON. Text is what the cloud sent.
            if kind != 0x1:
                return
            text = blob.decode("utf-8", "replace")
            with self.lock:
                self.texts.append(text)

    def send_frame(self, opcode: int, payload: bytes, fin: bool = True) -> None:
        try:
            with self.send_lock:
                self.sock.sendall(encode_frame(opcode, payload, fin=fin))
        except OSError:
            self.dead = True

    def send_text(self, text: str, parts: int = 1) -> None:
        data = text.encode()
        parts = max(1, min(parts, max(1, len(data))))
        if parts == 1 or len(data) < 2:
            self.send_frame(0x1, data)
            return
        # Equal slices, then nudge the first cut by one byte so a split can
        # land inside a code point. The joined message is what either build sees.
        step = max(1, len(data) // parts)
        cuts = list(range(0, len(data), step))[:parts]
        if cuts[-1] != 0 and cuts[0] == 0 and len(data) > 2:
            cuts[1] = min(len(data) - 1, cuts[1] + 1) if len(cuts) > 1 else cuts[0]
        cuts = sorted(set(cuts))
        cuts.append(len(data))
        for i in range(len(cuts) - 1):
            piece = data[cuts[i]:cuts[i + 1]]
            if not piece:
                continue
            last = i == len(cuts) - 2
            self.send_frame(0x1 if i == 0 else 0x0, piece, fin=last)

    def send_json(self, obj: dict, parts: int = 1) -> None:
        self.send_text(json.dumps(obj, ensure_ascii=False, separators=(",", ":")), parts)

    def close(self) -> None:
        self.stop = True
        try:
            self.send_frame(0x8, b"")
        except OSError:
            pass
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        try:
            self.sock.close()
        except OSError:
            pass
        self.dead = True


def header_map(raw: bytes) -> tuple[str, dict[str, str]]:
    text = raw.decode("iso-8859-1", "replace")
    lines = text.split("\r\n")
    target = ""
    if lines:
        bits = lines[0].split(" ")
        if len(bits) >= 2:
            target = bits[1]
    headers = {}
    for line in lines[1:]:
        if ":" in line:
            name, value = line.split(":", 1)
            headers[name.strip().lower()] = value.strip()
    return target, headers


def read_http_head(sock: socket.socket) -> tuple[bytes, bytes]:
    """Bytes up to and including the header break, and anything after it."""
    buf = bytearray()
    while b"\r\n\r\n" not in buf:
        try:
            data = sock.recv(4096)
        except socket.timeout:
            continue
        if not data:
            break
        buf.extend(data)
        if len(buf) > 1024 * 1024:
            break
    mark = buf.find(b"\r\n\r\n")
    if mark < 0:
        return bytes(buf), b""
    return bytes(buf[:mark]), bytes(buf[mark + 4:])


class Cloud:
    """Websocket peer on 127.0.0.1. Each connection is handed to the script."""

    def __init__(self) -> None:
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(16)
        self.sock.settimeout(0.2)
        self.port = self.sock.getsockname()[1]
        self.url = f"ws://127.0.0.1:{self.port}/api/v1/relay/connect"
        self._q: queue.Queue[Sock] = queue.Queue()
        self._stop = False
        self._socks: list[Sock] = []
        self.thread = threading.Thread(target=self._accept, daemon=True)
        self.thread.start()
        SERVERS.append(self)

    def _accept(self) -> None:
        while not self._stop:
            try:
                conn, _addr = self.sock.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            conn.settimeout(2)
            try:
                head, leftover = read_http_head(conn)
                target, headers = header_map(head)
                key = headers.get("sec-websocket-key", "")
                if not key:
                    conn.close()
                    continue
                body = (
                    "HTTP/1.1 101 Switching Protocols\r\n"
                    "Upgrade: websocket\r\n"
                    "Connection: Upgrade\r\n"
                    f"Sec-WebSocket-Accept: {accept_key(key)}\r\n"
                    "\r\n"
                )
                conn.sendall(body.encode())
                wrapped = Sock(conn, target, headers, leftover)
                self._socks.append(wrapped)
                self._q.put(wrapped)
            except OSError:
                try:
                    conn.close()
                except OSError:
                    pass

    def next_conn(self, timeout: float) -> Sock | None:
        try:
            return self._q.get(timeout=timeout)
        except queue.Empty:
            return None

    def close(self) -> None:
        self._stop = True
        for sock in self._socks:
            sock.close()
        try:
            self.sock.close()
        except OSError:
            pass
        if self in SERVERS:
            SERVERS.remove(self)


# ---------------------------------------------------------------- local HTTP


class Note:
    def __init__(self) -> None:
        self.got_body = threading.Event()
        self.got_head = threading.Event()
        self.saw_close = threading.Event()
        self.cancel_at = 0.0
        self.closed_at = 0.0
        self.record: dict = {}


class Local:
    """The model server. GET /v1/models lists stub-model. POSTs follow the plan."""

    def __init__(self, plans: dict[int, dict]) -> None:
        self.plans = plans
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(32)
        self.sock.settimeout(0.2)
        self.port = self.sock.getsockname()[1]
        self.base = f"http://127.0.0.1:{self.port}/v1"
        self.notes: dict[int, Note] = {}
        self.calls: list[dict] = []
        self.lock = threading.Lock()
        self._stop = False
        self.thread = threading.Thread(target=self._accept, daemon=True)
        self.thread.start()
        SERVERS.append(self)

    def _accept(self) -> None:
        while not self._stop:
            try:
                conn, _addr = self.sock.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            threading.Thread(target=self._serve, args=(conn,), daemon=True).start()

    def _serve(self, conn: socket.socket) -> None:
        try:
            conn.settimeout(5)
            self._one(conn)
        except OSError:
            pass
        finally:
            try:
                conn.close()
            except OSError:
                pass

    def _one(self, conn: socket.socket) -> None:
        head, leftover = read_http_head(conn)
        if not head:
            return
        text = head.decode("iso-8859-1", "replace")
        lines = text.split("\r\n")
        bits = lines[0].split(" ")
        method = bits[0] if bits else ""
        path = bits[1] if len(bits) > 1 else ""
        headers = {}
        for line in lines[1:]:
            if ":" in line:
                name, value = line.split(":", 1)
                headers[name.strip().lower()] = value.strip()
        body = self._read_body(conn, headers, leftover)
        record = {"method": method, "path": path.split("?", 1)[0], "headers": headers, "body": body}
        with self.lock:
            self.calls.append(record)
        if method == "GET" and record["path"].rstrip("/").endswith("/models"):
            payload = b'{"data":[{"id":"stub-model"}]}'
            self._write(conn, 200, "application/json", payload, "length")
            return
        plan = self._plan_for(body)
        if plan is None:
            self._write(conn, 200, "application/json", b"{}", "length")
            return
        note = Note()
        note.record = record
        with self.lock:
            self.notes[plan["n"]] = note
        note.got_body.set()
        mode = plan["mode"]
        if plan.get("delay_ms"):
            time.sleep(plan["delay_ms"] / 1000)
        if mode == "never":
            self._watch(conn, note, 2.0)
            return
        payload = plan["body"].encode()
        status = plan["status"]
        ctype = plan["ctype"]
        if mode == "hold":
            # One complete chunk, then silence. The relay can forward that
            # chunk and still be blocked on the next read when the cancel lands.
            self._write_open_chunk(conn, status, ctype, b"data: hi")
            note.got_head.set()
            self._watch(conn, note, 2.0)
            return
        if mode == "cut":
            self._write_partial(conn, status, ctype, payload, 1000)
            note.got_head.set()
            try:
                conn.shutdown(socket.SHUT_WR)
            except OSError:
                pass
            return
        if mode == "empty":
            self._write(conn, status, ctype, b"", "length")
            note.got_head.set()
            return
        if mode == "nolen":
            self._write(conn, status, ctype, payload, "close")
            note.got_head.set()
            return
        if mode == "chunks":
            self._write_chunks(conn, status, ctype, payload, plan.get("parts") or 4, plan.get("gap_ms") or 0)
            note.got_head.set()
            return
        self._write(conn, status, ctype, payload, "length")
        note.got_head.set()

    def _plan_for(self, body: bytes) -> dict | None:
        try:
            parsed = json.loads(body.decode("utf-8", "replace"))
        except (json.JSONDecodeError, UnicodeError):
            return None
        if not isinstance(parsed, dict) or "n" not in parsed:
            return None
        try:
            n = int(parsed["n"])
        except (TypeError, ValueError):
            return None
        plan = self.plans.get(n)
        return plan

    def _read_body(self, conn: socket.socket, headers: dict, leftover: bytes) -> bytes:
        if "chunked" in headers.get("transfer-encoding", ""):
            return read_chunked(conn, bytearray(leftover))
        length = int(headers.get("content-length") or "0")
        buf = bytearray(leftover)
        while len(buf) < length:
            data = conn.recv(min(65536, length - len(buf)))
            if not data:
                break
            buf.extend(data)
        return bytes(buf[:length])

    def _write(self, conn: socket.socket, status: int, ctype: str, payload: bytes, how: str) -> None:
        reason = {200: "OK", 400: "Bad Request", 404: "Not Found", 429: "Too Many Requests",
                  500: "Internal Server Error", 503: "Service Unavailable"}.get(status, "OK")
        odd = "X-Odd: cafe\r\n"
        if how == "close":
            head = (
                f"HTTP/1.0 {status} {reason}\r\n"
                f"Content-Type: {ctype}\r\n"
                "Connection: close\r\n"
                f"{odd}\r\n"
            )
            conn.sendall(head.encode() + payload)
            try:
                conn.shutdown(socket.SHUT_WR)
            except OSError:
                pass
            return
        head = (
            f"HTTP/1.1 {status} {reason}\r\n"
            f"Content-Type: {ctype}\r\n"
            f"Content-Length: {len(payload)}\r\n"
            "Connection: close\r\n"
            f"{odd}\r\n"
        )
        conn.sendall(head.encode() + payload)

    def _write_open_chunk(self, conn: socket.socket, status: int, ctype: str, payload: bytes) -> None:
        head = (
            f"HTTP/1.1 {status} OK\r\n"
            f"Content-Type: {ctype}\r\n"
            "Transfer-Encoding: chunked\r\n"
            "\r\n"
        )
        conn.sendall(head.encode() + f"{len(payload):x}\r\n".encode() + payload + b"\r\n")

    def _write_partial(self, conn: socket.socket, status: int, ctype: str, payload: bytes, claimed: int) -> None:
        head = (
            f"HTTP/1.1 {status} OK\r\n"
            f"Content-Type: {ctype}\r\n"
            f"Content-Length: {claimed}\r\n"
            "Connection: close\r\n"
            "\r\n"
        )
        conn.sendall(head.encode() + payload)

    def _write_chunks(self, conn: socket.socket, status: int, ctype: str, payload: bytes, parts: int, gap_ms: int) -> None:
        head = (
            f"HTTP/1.1 {status} OK\r\n"
            f"Content-Type: {ctype}\r\n"
            "Transfer-Encoding: chunked\r\n"
            "Connection: close\r\n"
            "\r\n"
        )
        conn.sendall(head.encode())
        parts = max(1, parts)
        step = max(1, len(payload) // parts) if payload else 1
        view = payload or b""
        pieces = [view[i:i + step] for i in range(0, len(view), step)] or [b""]
        for piece in pieces:
            if gap_ms:
                time.sleep(gap_ms / 1000)
            conn.sendall(f"{len(piece):x}\r\n".encode() + piece + b"\r\n")
        conn.sendall(b"0\r\n\r\n")

    def _watch(self, conn: socket.socket, note: Note, seconds: float) -> None:
        """Block until the relay hangs up, or `seconds` pass."""
        deadline = time.monotonic() + seconds
        conn.settimeout(0.05)
        while time.monotonic() < deadline:
            try:
                data = conn.recv(1)
            except socket.timeout:
                continue
            except OSError:
                note.closed_at = time.monotonic()
                note.saw_close.set()
                return
            if not data:
                note.closed_at = time.monotonic()
                note.saw_close.set()
                return

    def close(self) -> None:
        self._stop = True
        try:
            self.sock.close()
        except OSError:
            pass
        if self in SERVERS:
            SERVERS.remove(self)


def read_chunked(conn: socket.socket, buf: bytearray) -> bytes:
    out = bytearray()

    def take(n: int) -> bytes:
        while len(buf) < n:
            data = conn.recv(65536)
            if not data:
                break
            buf.extend(data)
        got = bytes(buf[:n])
        del buf[:n]
        return got

    while True:
        while b"\r\n" not in buf:
            data = conn.recv(4096)
            if not data:
                return bytes(out)
            buf.extend(data)
        line, _, rest = bytes(buf).partition(b"\r\n")
        buf[:] = rest
        size = int(line.split(b";", 1)[0] or b"0", 16)
        if size == 0:
            return bytes(out)
        out.extend(take(size))
        take(2)


# ---------------------------------------------------------------- cases


def response_body(kind: str, n: int, status: int) -> str:
    usage = {"prompt_tokens": 2, "completion_tokens": 3, "total_tokens": 5 + n}
    if status >= 400:
        return json.dumps({"error": {"message": "nope", "type": "server_error"}})
    if kind == "stream":
        return (
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n"
            + "data: " + json.dumps({"usage": usage}) + "\n\n"
            + "data: [DONE]\n\n"
        )
    if kind == "embeddings":
        return json.dumps({"data": [{"embedding": [0.1, 0.2], "index": 0}], "usage": usage})
    if kind == "models":
        return json.dumps({"data": [{"id": "stub-model"}]})
    return json.dumps({
        "id": "c",
        "choices": [{"message": {"role": "assistant", "content": "ok"}}],
        "usage": usage,
    })


def request_body(rng: diff.Rng, n: int, kind: str, big: bool) -> str:
    if rng.chance(25):
        text = "你好"
    elif rng.chance(15):
        text = "a\u0301"
    else:
        text = "hi"
    if big:
        text = "x" * (2 * 1024 * 1024)
    elif rng.chance(20):
        text = "y" * rng.choice([64, 1000, 8000])
    if kind == "embeddings":
        obj: dict = {"model": "stub-model", "input": text, "n": n}
    elif kind == "models":
        obj = {"model": "stub-model", "n": n}
    else:
        obj = {"model": "stub-model", "messages": [{"role": "user", "content": text}], "n": n}
    if kind == "stream":
        obj["stream"] = True
    # The protocol has no header field. A build that forwards this is wrong.
    if rng.chance(40):
        obj["headers"] = {"X-Odd": "café", "Accept": "text/plain"}
    return json.dumps(obj, ensure_ascii=False)


PATHS = {
    "chat": "/chat/completions",
    "stream": "/chat/completions",
    "embeddings": "/embeddings",
    "models": "/models",
}


def make_request(rng: diff.Rng, n: int, kind: str, mode: str, big: bool) -> dict:
    status = 200
    if mode == "status":
        status = rng.choice([400, 404, 429, 500, 503])
    ctype = "text/event-stream" if kind == "stream" or mode == "chunks" else "application/json"
    if rng.chance(30) and mode not in ("chunks", "hold"):
        ctype = "application/json; charset=utf-8"
    delay = 150 if mode == "slow" else 0
    return {
        "n": n,
        "id": f"r{n}",
        "kind": kind,
        "path": PATHS[kind],
        "body": request_body(rng, n, kind, big),
        "split": 3 if rng.chance(35) else 1,
        "plan": {
            "n": n,
            "mode": mode,
            "status": status,
            "ctype": ctype,
            "body": response_body(kind, n, status),
            "delay_ms": delay,
            "parts": 6 if mode == "chunks" else 1,
            "gap_ms": 8 if mode == "chunks" else 0,
        },
    }


def make_case(i: int, rng: diff.Rng) -> dict:
    """One script. The bucket of `i` forces every shape; the seed fills the rest."""
    bucket = i % 11
    kinds = ["chat", "stream", "embeddings", "models"]
    reqs: list[dict] = []

    def add(kind: str, mode: str, big: bool = False, id_of: int | None = None) -> dict:
        req = make_request(rng, len(reqs), kind, mode, big)
        if id_of is not None:
            req["id"] = reqs[id_of]["id"]
        reqs.append(req)
        return req

    if bucket == 0:
        add("chat", "fast", big=True)
        add(rng.choice(kinds), "fast")
    elif bucket == 1:
        add("chat", "fast")
        add("stream", "never")
    elif bucket == 2:
        add("chat", "fast")
        add("embeddings", "fast")
    elif bucket == 3:
        add("stream", "chunks")
        add("chat", "fast")
    elif bucket == 4:
        add("chat", "never")
        add("models", "fast")
    elif bucket == 5:
        add("stream", "hold")
    elif bucket == 6:
        add("chat", "fast")
        add("embeddings", "status")
    elif bucket == 7:
        add("chat", "cut")
        add("stream", "status")
    elif bucket == 8:
        add("chat", "fast")
        add("chat", "fast", id_of=0)
    elif bucket == 9:
        for kind in kinds:
            add(kind, "fast")
    else:
        add("chat", "slow")
        add("stream", "empty")
        add("embeddings", "nolen")
        add("models", "fast")
    # A few more, still at most 8, so a case stays short.
    while len(reqs) < 1 + rng.rand(4) and len(reqs) < 8 and bucket not in (0, 1, 5):
        add(rng.choice(kinds), rng.choice(["fast", "fast", "status", "empty"]))
    steps = add_cancel_after(steps_for(bucket, reqs), bucket)
    return {"i": i, "bucket": bucket, "requests": reqs, "steps": steps}


def steps_for(bucket: int, reqs: list[dict]) -> list[dict]:
    """The script. Waits name an event, so two builds are not compared on the clock."""
    # Stop while the second request is sitting on the local server, unread.
    if bucket == 1:
        return [
            {"op": "send", "ns": [0]},
            {"op": "wait_done", "n": 0, "need": 1},
            {"op": "send", "ns": [1]},
            {"op": "wait_body", "n": 1},
            {"op": "signal"},
        ]
    steps: list[dict] = []
    if bucket == 8:
        steps.append({"op": "ping"})
        steps.append({"op": "garbage"})
        steps.append({"op": "broken"})
    if bucket == 9:
        steps.append({"op": "send", "ns": [r["n"] for r in reqs]})
        for req in reqs:
            steps.append({"op": "wait_done", "n": req["n"], "need": 1})
        steps.append({"op": "stop"})
        return steps
    # Repeat shares an id: send the first, finish it, then the copy.
    repeat_from = reqs[-1]["n"] if bucket == 8 else None
    for req in reqs:
        if req["n"] == repeat_from:
            continue
        steps.extend(steps_one(req))
        if bucket == 2 and req["n"] == 0:
            steps.append({"op": "reconnect"})
    if repeat_from is not None:
        steps.append({"op": "send", "ns": [repeat_from]})
        steps.append({"op": "wait_done", "n": repeat_from, "need": 2})
    if bucket == 3:
        # Pause while the chunked body is moving, then let it finish.
        # steps_one already waited for done. Insert the pause before that wait.
        steps = pause_before_done(steps)
    if bucket == 1:
        steps.append({"op": "signal"})
    else:
        steps.append({"op": "stop"})
    return steps


def steps_one(req: dict) -> list[dict]:
    n = req["n"]
    mode = req["plan"]["mode"]
    if mode == "never":
        return [
            {"op": "send", "ns": [n]},
            {"op": "wait_body", "n": n},
            {"op": "cancel", "n": n},
            {"op": "wait_close", "n": n},
        ]
    if mode == "hold":
        # Cancel only once a chunk has reached the cloud, so a slow read is not
        # scored as a missing body.
        return [
            {"op": "send", "ns": [n]},
            {"op": "wait_chunk", "n": n},
            {"op": "cancel", "n": n},
            {"op": "wait_close", "n": n},
        ]
    out = [{"op": "send", "ns": [n]}, {"op": "wait_done", "n": n, "need": 1}]
    if mode == "fast" and req["kind"] == "chat" and n == 0:
        # Cancel after a finished answer. The id is already settled.
        pass
    return out


def pause_before_done(steps: list[dict]) -> list[dict]:
    out = []
    done = False
    for step in steps:
        if step["op"] == "wait_done" and not done:
            out.append({"op": "pause"})
            done = True
        out.append(step)
    return out


def add_cancel_after(steps: list[dict], bucket: int) -> list[dict]:
    if bucket != 6:
        return steps
    out = []
    inserted = False
    for step in steps:
        out.append(step)
        if not inserted and step["op"] == "wait_done":
            out.append({"op": "cancel", "n": step["n"]})
            inserted = True
    return out


# ---------------------------------------------------------------- one run


def total_tokens(text: str) -> int | None:
    """Largest `"total_tokens": N` in `text`, the same rule as the relay."""
    key = '"total_tokens"'
    best = None
    rest = text
    while True:
        at = rest.find(key)
        if at < 0:
            return best
        rest = rest[at + len(key):]
        j = 0
        while j < len(rest) and rest[j] in " \t\r\n":
            j += 1
        if j >= len(rest) or rest[j] != ":":
            continue
        j += 1
        while j < len(rest) and rest[j] in " \t\r\n":
            j += 1
        k = j
        while k < len(rest) and rest[k].isdigit():
            k += 1
        if k > j:
            n = int(rest[j:k])
            best = n if best is None else max(best, n)


def logical(frames: list[dict]) -> list[dict]:
    """Frame types in order, with consecutive chunks joined into one body."""
    out: list[dict] = []
    body: list[str] = []

    def flush() -> None:
        if body:
            out.append({"type": "body", "data": "".join(body)})
            body.clear()

    for frame in frames:
        kind = frame.get("type")
        if kind == "chunk":
            data = frame.get("data")
            body.append(data if isinstance(data, str) else "")
            continue
        flush()
        item = {"type": kind}
        if kind == "head":
            item["status"] = frame.get("status")
            item["contentType"] = frame.get("contentType")
        elif kind == "error":
            item["message"] = frame.get("message") if isinstance(frame.get("message"), str) else ""
        elif kind == "hello":
            models = frame.get("models") if isinstance(frame.get("models"), list) else []
            item["models"] = models
            if "pool" in frame:
                item["pool"] = frame.get("pool")
            if "maxConcurrency" in frame:
                item["maxConcurrency"] = frame.get("maxConcurrency")
        else:
            # Unknown types are still part of the order. Keep the keys.
            for key in sorted(frame):
                if key != "type":
                    item[key] = frame[key]
        out.append(item)
    flush()
    return out


def parse_frames(texts: list[str]) -> list[dict]:
    out = []
    for text in texts:
        try:
            parsed = json.loads(text)
        except json.JSONDecodeError:
            out.append({"type": "non-json", "data": text[:200]})
            continue
        if isinstance(parsed, dict):
            out.append(parsed)
        else:
            out.append({"type": "non-object"})
    return out


class Play:
    def __init__(self, runner: diff.Runner, binary: Path, case: dict, side: str) -> None:
        self.runner = runner
        self.binary = binary
        self.case = case
        self.side = side
        self.by_n = {req["n"]: req for req in case["requests"]}
        self.plans = {req["n"]: req["plan"] for req in case["requests"]}
        self.conn: Sock | None = None
        self.cloud: Cloud | None = None
        self.local: Local | None = None
        self.proc: subprocess.Popen | None = None
        self.home: Path | None = None
        self.texts: list[str] = []
        self.urls: list[str] = []
        self.auths: list[str] = []
        self.pongs = 0
        self.pings_sent = 0
        self.fail = ""
        self.code: int | None = None
        self.out = ""
        self.err = ""
        self.files: dict = {}
        self.gateway: list = []
        self.run_id = ""
        self.home_path = ""
        self.ports: list[int] = []

    def result(self) -> dict:
        frames = parse_frames(self.texts)
        grouped: dict[str, list[dict]] = {}
        hellos = []
        for frame in frames:
            if frame.get("type") == "hello":
                hellos.append(frame)
                continue
            rid = frame.get("id")
            if not isinstance(rid, str):
                rid = ""
            grouped.setdefault(rid, []).append(frame)
        by_id = {}
        for rid, group in grouped.items():
            logic = logical(group)
            joined = "".join(item.get("data", "") for item in logic if item.get("type") == "body")
            by_id[rid] = {"frames": logic, "usage": total_tokens(joined)}
        return {
            "code": self.code,
            "fail": self.fail,
            "hellos": logical(hellos),
            "urls": self.urls,
            "auths": self.auths,
            "pong": self.pongs > 0 if self.pings_sent else None,
            "by_id": by_id,
            "local": list(self.local.calls) if self.local else [],
            "notes": self._closes(),
            "gateway": self.gateway,
            "files": self.files,
            "out": self.out,
            "err": self.err,
            "home": self.home_path,
            "ports": self.ports,
        }

    def _closes(self) -> dict[str, bool | None]:
        found: dict[str, bool | None] = {}
        if not self.local:
            return found
        for req in self.case["requests"]:
            mode = req["plan"]["mode"]
            if mode not in ("never", "hold"):
                # Cancel-after still asks. The note may not have been watched.
                if not any(step["op"] == "cancel" and step.get("n") == req["n"] for step in self.case["steps"]):
                    continue
            note = self.local.notes.get(req["n"])
            if note is None or not note.cancel_at:
                found[str(req["n"])] = None
                continue
            if not note.closed_at:
                found[str(req["n"])] = False
                continue
            found[str(req["n"])] = 0 <= (note.closed_at - note.cancel_at) <= 1.5
        return found

    def run(self) -> dict:
        home = Path(diff.tempfile.mkdtemp(prefix="anyr-relay-", dir=TMP))
        self.home = home
        self.home_path = str(home)
        # Hex only: compare/diff.py buckets a call by /api/r/([0-9a-f]{6,}).
        mark = "a" if self.side == "rust" else "b"
        self.run_id = f"{self.case['i']:04x}{mark}{secrets.token_hex(3)}"
        try:
            self.cloud = Cloud()
            self.local = Local(self.plans)
            self.ports = [self.cloud.port, self.local.port]
            self._spawn(home)
            self._script()
        except Exception as exc:  # a fault in the tool, not a build
            self.fail = self.fail or f"tool: {exc}"
            traceback.print_exc()
        finally:
            self._finish(home)
        return self.result()

    def _spawn(self, home: Path) -> None:
        assert self.cloud and self.local and self.runner
        base = self.runner.base_for(self.run_id)
        env = self.runner.command_env(home, base, {})
        env["ANYR_NO_CATALOG"] = "1"
        env["NO_COLOR"] = "1"
        argv = [
            "relay", "start",
            "--no-pool", "--no-launch", "--quiet",
            "--name", DEVICE,
            "--key", KEY,
            "--base-url", base,
            "--url", self.cloud.url,
            "--target", self.local.base,
        ]
        self.proc = subprocess.Popen(
            [str(self.binary), *argv], cwd=home, env=env,
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            start_new_session=True,
        )
        track(self.proc)

    def _script(self) -> None:
        assert self.cloud is not None
        deadline = time.monotonic() + 12
        conn = self.cloud.next_conn(6)
        if conn is None:
            self.fail = "no websocket"
            return
        self._take(conn)
        if not self._wait_hello(1, min(6, deadline - time.monotonic())):
            self.fail = "no hello"
            return
        self._device()
        for step in self.case["steps"]:
            if time.monotonic() > deadline:
                self.fail = self.fail or "deadline"
                return
            if not self._step(step, deadline):
                return

    def _take(self, conn: Sock) -> None:
        self.conn = conn
        self.urls.append(conn.target)
        self.auths.append(conn.headers.get("authorization", ""))

    def _wait_hello(self, need: int, timeout: float) -> bool:
        deadline = time.monotonic() + max(0.1, timeout)
        while time.monotonic() < deadline:
            self._drain()
            hellos = [f for f in parse_frames(self.texts) if f.get("type") == "hello"]
            if len(hellos) >= need:
                return True
            time.sleep(0.02)
        return False

    def _drain(self) -> None:
        if self.conn is None:
            return
        with self.conn.lock:
            if self.conn.texts:
                self.texts.extend(self.conn.texts)
                self.conn.texts.clear()
            self.pongs += len(self.conn.pongs)
            self.conn.pongs.clear()

    def _device(self) -> None:
        if self.conn is None:
            return
        self.conn.send_json({"type": "device", "id": DEVICE_ID, "name": "Desk"})

    def _step(self, step: dict, deadline: float) -> bool:
        op = step["op"]
        if op == "send":
            for n in step["ns"]:
                req = self.by_n[n]
                if self.conn is None or self.conn.dead:
                    self.fail = "socket died before send"
                    return False
                self.conn.send_json(
                    {"type": "request", "id": req["id"], "path": req["path"], "body": req["body"]},
                    parts=req["split"],
                )
            return True
        if op == "wait_body":
            return self._wait_note(step["n"], "got_body", 4, deadline)
        if op == "wait_head":
            return self._wait_note(step["n"], "got_head", 4, deadline)
        if op == "wait_chunk":
            return self._wait_type(step["n"], "chunk", 1, deadline)
        if op == "wait_done":
            return self._wait_frames(step["n"], step["need"], deadline)
        if op == "wait_close":
            return self._wait_note(step["n"], "saw_close", 1.5, deadline, soft=True)
        if op == "cancel":
            req = self.by_n[step["n"]]
            note = self.local.notes.get(step["n"]) if self.local else None
            if note is not None:
                note.cancel_at = time.monotonic()
            if self.conn is not None:
                self.conn.send_json({"type": "cancel", "id": req["id"]})
            return True
        if op == "pause":
            if self.conn is not None:
                self.conn.pause_until = time.monotonic() + 0.3
            time.sleep(0.3)
            return True
        if op == "ping":
            self.pings_sent += 1
            if self.conn is not None:
                self.conn.send_frame(0x9, b"cloud")
            self._await_pong(deadline)
            return True
        if op == "garbage":
            if self.conn is not None:
                self.conn.send_text('{"type":"wat","id":"z"}')
            return True
        if op == "broken":
            if self.conn is not None:
                self.conn.send_text('{"type":"request","id":')
                self.conn.send_text('{"type":"request","path":"/chat/completions"}')
            return True
        if op == "reconnect":
            return self._reconnect(deadline)
        if op == "signal":
            self._signal()
            return False
        if op == "stop":
            return False
        self.fail = f"unknown step {op}"
        return False

    def _wait_note(self, n: int, kind: str, timeout: float, deadline: float, soft: bool = False) -> bool:
        limit = min(timeout, max(0.2, deadline - time.monotonic()))
        end = time.monotonic() + limit
        while time.monotonic() < end:
            note = self.local.notes.get(n) if self.local else None
            if note is not None and getattr(note, kind).is_set():
                return True
            time.sleep(0.02)
        if soft:
            return True
        self.fail = self.fail or f"timeout waiting {kind} for n={n}"
        return True

    def _wait_type(self, n: int, kind: str, need: int, deadline: float) -> bool:
        req = self.by_n[n]
        end = time.monotonic() + min(4, max(0.2, deadline - time.monotonic()))
        while time.monotonic() < end:
            self._drain()
            frames = parse_frames(self.texts)
            got = sum(1 for f in frames if f.get("id") == req["id"] and f.get("type") == kind)
            if got >= need:
                return True
            time.sleep(0.02)
        self.fail = self.fail or f"timeout waiting {kind} for {req['id']}"
        return True

    def _wait_frames(self, n: int, need: int, deadline: float) -> bool:
        req = self.by_n[n]
        big = len(req["body"]) > 100_000
        limit = 8 if big else 4
        end = time.monotonic() + min(limit, max(0.2, deadline - time.monotonic()))
        want = {"done", "error"}
        while time.monotonic() < end:
            self._drain()
            frames = [f for f in parse_frames(self.texts) if f.get("id") == req["id"]]
            got = sum(1 for f in frames if f.get("type") in want)
            if got >= need:
                return True
            # A cut reply ends in an error. A hold that we are not cancelling
            # here still finishes. never/hold are not waited on this way.
            time.sleep(0.02)
        self.fail = self.fail or f"timeout waiting frames for {req['id']}"
        return True

    def _await_pong(self, deadline: float) -> None:
        end = time.monotonic() + min(2, max(0.2, deadline - time.monotonic()))
        while time.monotonic() < end:
            self._drain()
            if self.pongs:
                return
            time.sleep(0.02)

    def _reconnect(self, deadline: float) -> bool:
        assert self.cloud is not None
        self._drain()
        # Only a hello on the new socket counts. The first one is already stored.
        mark = len(self.texts)
        if self.conn is not None:
            self.conn.close()
        conn = self.cloud.next_conn(min(4, max(0.2, deadline - time.monotonic())))
        if conn is None:
            self.fail = "no reconnect"
            return False
        self._take(conn)
        end = time.monotonic() + min(4, max(0.2, deadline - time.monotonic()))
        while time.monotonic() < end:
            self._drain()
            fresh = parse_frames(self.texts[mark:])
            if any(f.get("type") == "hello" for f in fresh):
                self._device()
                return True
            time.sleep(0.02)
        self.fail = "no hello after reconnect"
        return False

    def _signal(self) -> None:
        if self.proc is not None and self.proc.poll() is None:
            self.code = stop_proc(self.proc, signal.SIGTERM)

    def _finish(self, home: Path) -> None:
        # A last beat so a frame already sent is collected before the stop.
        time.sleep(0.05)
        self._drain()
        if self.proc is not None and self.proc.poll() is None:
            self.code = stop_proc(self.proc, signal.SIGTERM)
        elif self.proc is not None and self.code is None:
            self.code = self.proc.returncode
        if self.proc is not None:
            try:
                out, err = self.proc.communicate(timeout=2)
            except subprocess.TimeoutExpired:
                diff.kill_group(self.proc)
                out, err = self.proc.communicate()
            self.out = (out or b"")[:4000].decode("utf-8", "replace")
            self.err = (err or b"")[:8000].decode("utf-8", "replace")
            forget(self.proc)
        if self.local:
            self.local.close()
        if self.cloud:
            self.cloud.close()
        self.files = diff.snapshot(home / ".anyrouter") if (home / ".anyrouter").exists() else diff.snapshot(home)
        if self.runner is not None and self.run_id:
            self.gateway = diff.take_records(self.runner.gateway, self.run_id)
        diff.remove_tree(home)


# ---------------------------------------------------------------- compare


def brief(text: str) -> str:
    if len(text) <= BODY_SHOWN:
        return text
    digest = hashlib.sha256(text.encode("utf-8", "replace")).hexdigest()[:16]
    return f"len={len(text)} sha256={digest} head={text[:60]!r}"


def scrub(text: str, homes: list[str], bins: list[str], ports: list[int], versions: list[str]) -> str:
    text = diff.normalise(text, homes, bins, ports, versions)
    text = diff.mask(text)
    text = diff.re.sub(r'("pid"\s*:\s*)\d+', r"\1PID", text)
    text = diff.re.sub(r'("started_at"\s*:\s*)\d+', r"\1TIME", text)
    text = diff.re.sub(r'("retry_at"\s*:\s*)\d+', r"\1TIME", text)
    return text


def fold_models(calls: list[dict]) -> list[dict]:
    """One GET /v1/models stands for every repeat. The watch interval is a clock."""
    models = []
    rest = []
    for call in calls:
        path = call["path"].rstrip("/")
        if call["method"] == "GET" and path.endswith("/models"):
            models.append(call)
        else:
            rest.append(call)
    if models:
        rest.append(models[0])
    return rest


def local_view(calls: list[dict], homes, bins, ports, versions) -> list[dict]:
    out = []
    for call in fold_models(calls):
        headers = {}
        for name, value in call["headers"].items():
            if name in STACK_HEADERS:
                continue
            headers[name] = scrub(value, homes, bins, ports, versions)
        body = call["body"]
        if isinstance(body, bytes):
            body = body.decode("utf-8", "replace")
        out.append({
            "method": call["method"],
            "path": scrub(call["path"], homes, bins, ports, versions),
            "headers": headers,
            "body": body,
        })
    out.sort(key=lambda item: (item["method"], item["path"], item["body"], json.dumps(item["headers"], sort_keys=True)))
    return out


def urls_view(urls: list[str]) -> list[str]:
    """Keep the query keys that choose a device. The port is gone."""
    out = []
    for url in urls:
        query = url.split("?", 1)[1] if "?" in url else ""
        keys = sorted(part.split("=", 1)[0] + "=" + part.split("=", 1)[-1] for part in query.split("&") if part)
        out.append("&".join(keys))
    return out


def view_of(raw: dict, homes, bins, ports, versions) -> dict:
    by_id = {}
    for rid, item in sorted(raw["by_id"].items()):
        frames = []
        for frame in item["frames"]:
            copy = dict(frame)
            if copy.get("type") == "error":
                copy["message"] = scrub(copy.get("message") or "", homes, bins, ports, versions)
            if copy.get("type") == "body":
                copy["data"] = copy.get("data") or ""
            frames.append(copy)
        by_id[rid] = {"frames": frames, "usage": item["usage"]}
    hellos = []
    for frame in raw["hellos"]:
        copy = dict(frame)
        hellos.append(copy)
    auths = [diff.mask(a) for a in raw["auths"]]
    return {
        "code": raw["code"],
        "fail": scrub(raw["fail"], homes, bins, ports, versions),
        "hellos": hellos,
        "urls": urls_view(raw["urls"]),
        "auths": auths,
        "pong": raw["pong"],
        "by_id": by_id,
        "local": local_view(raw["local"], homes, bins, ports, versions),
        "closed": raw["notes"],
        "gateway": diff.norm_requests(raw["gateway"], homes, bins, ports, versions),
        "files": diff.norm_files(
            {name: scrub(text, homes, bins, ports, versions) for name, text in raw["files"].items()},
            homes, bins, ports, versions,
        ),
    }


def cause_of(left: dict, right: dict) -> str:
    if left["code"] != right["code"] or left["fail"] != right["fail"]:
        return f"exit rust={left['code']} blood={right['code']} fail"
    if left["hellos"] != right["hellos"]:
        return "hello"
    if left["urls"] != right["urls"] or left["auths"] != right["auths"]:
        return "connect"
    if left["pong"] != right["pong"]:
        return "pong"
    if left["by_id"] != right["by_id"]:
        ids = sorted(set(left["by_id"]) | set(right["by_id"]))
        for rid in ids:
            a = left["by_id"].get(rid)
            b = right["by_id"].get(rid)
            if a == b:
                continue
            if a is None or b is None or [f.get("type") for f in a["frames"]] != [f.get("type") for f in b["frames"]]:
                return f"frames {rid or '(none)'}"
            if a["usage"] != b["usage"]:
                return f"usage {rid}"
            return f"body {rid}"
    if left["local"] != right["local"]:
        return "local"
    if left["closed"] != right["closed"]:
        return "close after cancel"
    if left["gateway"] != right["gateway"]:
        return "gateway"
    if left["files"] != right["files"]:
        return "files"
    return "differs"


def shown(value: dict) -> dict:
    """The same view, with long bodies replaced so a log can hold the diff."""
    out = json.loads(json.dumps(value))
    for item in out["by_id"].values():
        for frame in item["frames"]:
            if frame.get("type") == "body":
                frame["data"] = brief(frame.get("data") or "")
    for call in out["local"]:
        call["body"] = brief(call.get("body") or "")
    for call in out["gateway"]:
        call["body"] = brief(call.get("body") or "")
    for name, text in list(out["files"].items()):
        out["files"][name] = brief(text)
    return out


def run_both(runner: diff.Runner, case: dict) -> tuple[dict, dict]:
    holder: dict[str, dict] = {}

    def one(side: str, binary: Path) -> None:
        holder[side] = Play(runner, binary, case, side).run()

    threads = [
        threading.Thread(target=one, args=("rust", runner.rust)),
        threading.Thread(target=one, args=("blood", runner.blood)),
    ]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    return holder.get("rust") or {}, holder.get("blood") or {}


def compare_case(runner: diff.Runner, case: dict) -> dict | None:
    raw_r, raw_b = run_both(runner, case)
    homes = [raw_r.get("home") or "", raw_b.get("home") or ""]
    bins = runner.bins
    ports = [runner.port, runner.proxy, *(raw_r.get("ports") or []), *(raw_b.get("ports") or [])]
    left = view_of(raw_r, homes, bins, ports, runner.versions)
    right = view_of(raw_b, homes, bins, ports, runner.versions)
    if left == right:
        return None
    return {
        "case": case,
        "cause": cause_of(left, right),
        "rust": left,
        "blood": right,
        "rust_err": scrub(raw_r.get("err") or "", homes, bins, ports, runner.versions),
        "blood_err": scrub(raw_b.get("err") or "", homes, bins, ports, runner.versions),
    }


def shorten(runner: diff.Runner, case: dict, cause: str) -> list[dict]:
    """The fewest steps that still show `cause`. Requests those steps name stay."""
    steps = list(case["steps"])

    def differs(trial_steps: list[dict]) -> bool:
        if not trial_steps:
            return False
        trial = dict(case)
        trial["steps"] = trial_steps
        # A request the script no longer sends can go, so a big body is not paid twice.
        used = {n for step in trial_steps for n in step.get("ns", [])}
        used.update(step["n"] for step in trial_steps if "n" in step)
        trial["requests"] = [req for req in case["requests"] if req["n"] in used] or case["requests"][:1]
        found = compare_case(runner, trial)
        return found is not None and found["cause"] == cause

    if not differs(steps):
        return steps
    kept = list(steps)
    i = 0
    # Cap the search. Each try is a full pair of relays.
    budget = 8
    while i < len(kept) and budget:
        trial = kept[:i] + kept[i + 1:]
        budget -= 1
        if trial and differs(trial):
            kept = trial
        else:
            i += 1
    return kept


def print_masks() -> None:
    print("masks:")
    for line in MASKS:
        print(f"  {line}")


def render(found: dict) -> str:
    case = found["case"]
    lines = [
        f"case {case['i']} bucket {case['bucket']}",
        "steps: " + json.dumps(found.get("short") or case["steps"], ensure_ascii=False),
        f"cause: {found['cause']}",
        f"exit: rust={found['rust']['code']} blood={found['blood']['code']}",
    ]
    if found["rust"]["fail"] or found["blood"]["fail"]:
        lines.append(f"fail: rust={found['rust']['fail']!r} blood={found['blood']['fail']!r}")
    left = json.dumps(shown(found["rust"]), ensure_ascii=False, indent=2, sort_keys=True)
    right = json.dumps(shown(found["blood"]), ensure_ascii=False, indent=2, sort_keys=True)
    lines.extend(diff.side_diff("relay", left, right))
    err_l = diff.clip(found.get("rust_err") or "")
    err_r = diff.clip(found.get("blood_err") or "")
    lines.extend(diff.side_diff("stderr", err_l, err_r))
    return "\n".join(lines)


# ---------------------------------------------------------------- self-check


def self_check() -> None:
    sample = 'dGhlIHNhbXBsZSBub25jZQ=='
    if accept_key(sample) != "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=":
        die("websocket accept key")
    payload = "hello".encode()
    masked = encode_frame(0x1, payload, mask=b"\x01\x02\x03\x04")
    buf = bytearray(masked)
    frames = read_frames(buf)
    if frames != [(True, 0x1, payload)] or buf:
        die(f"masked frame: {frames!r} left={buf!r}")
    # A body split over three frames is one message.
    whole = "a\u0301你好".encode()
    parts = [encode_frame(0x1, whole[:2], fin=False), encode_frame(0x0, whole[2:5], fin=False),
             encode_frame(0x0, whole[5:], fin=True)]
    buf = bytearray(b"".join(parts))
    got = read_frames(buf)
    if got != [(False, 0x1, whole[:2]), (False, 0x0, whole[2:5]), (True, 0x0, whole[5:])]:
        die(f"fragments: {got!r}")
    reader_frames = []
    frag_op = 0
    frag = bytearray()
    for fin, opcode, data in got:
        if opcode in (0x1, 0x2):
            frag_op = opcode
            frag = bytearray(data)
        else:
            frag.extend(data)
        if fin:
            reader_frames.append(bytes(frag))
            frag = bytearray()
    if reader_frames != [whole]:
        die("fragment join")
    ping = encode_frame(0x9, b"cloud")
    if read_frames(bytearray(ping)) != [(True, 0x9, b"cloud")]:
        die("ping")
    left = logical([
        {"type": "head", "id": "r0", "status": 200, "contentType": "application/json"},
        {"type": "chunk", "id": "r0", "data": "ab"},
        {"type": "chunk", "id": "r0", "data": "c"},
        {"type": "done", "id": "r0"},
    ])
    right = logical([
        {"type": "head", "id": "r0", "status": 200, "contentType": "application/json"},
        {"type": "chunk", "id": "r0", "data": "abc"},
        {"type": "done", "id": "r0"},
    ])
    if left != right or left[1]["data"] != "abc":
        die(f"chunk join: {left} vs {right}")
    if total_tokens('{"usage":{"total_tokens": 12}} tail "total_tokens": 4') != 12:
        die("usage")
    if total_tokens("no usage here") is not None:
        die("usage absent")
    # The same seed rebuilds the same scripts, and eleven cases cover the shapes.
    first = [make_case(i, diff.Rng(1)) for i in range(11)]
    second = [make_case(i, diff.Rng(1)) for i in range(11)]
    a = json.dumps([{k: c[k] for k in ("bucket", "steps")} | {"modes": [r["plan"]["mode"] for r in c["requests"]],
                     "kinds": [r["kind"] for r in c["requests"]]} for c in first])
    b = json.dumps([{k: c[k] for k in ("bucket", "steps")} | {"modes": [r["plan"]["mode"] for r in c["requests"]],
                     "kinds": [r["kind"] for r in c["requests"]]} for c in second])
    if a != b:
        die("seed is not stable")
    modes = {r["plan"]["mode"] for c in first for r in c["requests"]}
    kinds = {r["kind"] for c in first for r in c["requests"]}
    ops = {step["op"] for c in first for step in c["steps"]}
    for need in ("fast", "slow", "chunks", "status", "cut", "never", "empty", "nolen", "hold"):
        if need not in modes:
            die(f"missing mode {need}")
    for need in ("chat", "stream", "embeddings", "models"):
        if need not in kinds:
            die(f"missing kind {need}")
    for need in ("cancel", "pause", "ping", "garbage", "broken", "reconnect", "signal"):
        if need not in ops:
            die(f"missing step {need}")
    big = max(len(r["body"]) for c in first for r in c["requests"])
    if big < 2 * 1024 * 1024:
        die(f"no 2 MB body ({big})")
    # A split of a real script body round-trips through the cloud.
    cloud = Cloud()
    try:
        client = socket.create_connection(("127.0.0.1", cloud.port), timeout=2)
        key = base64.b64encode(b"0123456789abcdef").decode()
        client.sendall((
            "GET /api/v1/relay/connect?name=desk&fresh=1 HTTP/1.1\r\n"
            f"Host: 127.0.0.1:{cloud.port}\r\n"
            "Upgrade: websocket\r\n"
            "Connection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            "Sec-WebSocket-Version: 13\r\n"
            f"Authorization: Bearer {KEY}\r\n\r\n"
        ).encode())
        client.settimeout(2)
        head = b""
        while b"\r\n\r\n" not in head:
            head += client.recv(1024)
        if b"101" not in head.split(b"\r\n", 1)[0]:
            die(f"handshake: {head[:120]!r}")
        sock = cloud.next_conn(2)
        if sock is None:
            die("cloud did not accept")
        sock.send_text("a\u0301", parts=3)
        buf = bytearray()
        client.settimeout(2)
        while True:
            buf.extend(client.recv(1024))
            frames = read_frames(buf)
            if frames:
                break
        # The server does not mask. Join the fragments.
        if b"".join(payload for _fin, _op, payload in frames) != "a\u0301".encode():
            die(f"split text: {frames!r}")
        sock.send_frame(0x9, b"cloud")
        client.sendall(encode_frame(0xA, b"cloud", mask=b"\x05\x06\x07\x08"))
        client.sendall(encode_frame(0x9, b"back", mask=b"\x05\x06\x07\x08"))
        end = time.monotonic() + 2
        while time.monotonic() < end and not sock.pongs:
            time.sleep(0.02)
        if sock.pongs != [b"cloud"]:
            die(f"pong: {sock.pongs!r}")
        # The server's pong of our ping comes back unmasked.
        buf = bytearray()
        while True:
            got = read_frames(buf)
            if any(op == 0xA and payload == b"back" for _fin, op, payload in got):
                break
            buf.extend(client.recv(1024))
    finally:
        try:
            client.close()
        except OSError:
            pass
        cloud.close()
    # Chunked body and a body with no length.
    plans = {
        1: {"n": 1, "mode": "chunks", "status": 200, "ctype": "text/event-stream", "body": "data: hi\n\n", "parts": 2, "gap_ms": 0},
        2: {"n": 2, "mode": "nolen", "status": 200, "ctype": "application/json", "body": "{\"ok\":true}"},
    }
    local = Local(plans)
    try:
        def post(n: int) -> bytes:
            conn = socket.create_connection(("127.0.0.1", local.port), timeout=2)
            raw = json.dumps({"n": n}).encode()
            conn.sendall(
                f"POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {len(raw)}\r\n"
                f"Content-Type: application/json\r\nConnection: close\r\n\r\n".encode() + raw
            )
            buf = bytearray()
            while True:
                data = conn.recv(4096)
                if not data:
                    break
                buf.extend(data)
            conn.close()
            return bytes(buf)

        chunked = post(1)
        if b"data:" not in chunked or b"hi" not in chunked:
            die(f"chunked: {chunked!r}")
        closed = post(2)
        if b'{"ok":true}' not in closed or b"Content-Length" in closed.split(b"\r\n\r\n", 1)[0]:
            die(f"no length: {closed!r}")
        calls = local_view(local.calls, [], [], [], [])
        if any(name in STACK_HEADERS for call in calls for name in call["headers"]):
            die(f"stack header kept: {calls}")
        if {call["path"] for call in calls} != {"/v1/chat/completions"}:
            die(f"paths: {calls}")
    finally:
        local.close()
    folded = fold_models([
        {"method": "GET", "path": "/v1/models", "headers": {}, "body": b""},
        {"method": "GET", "path": "/v1/models", "headers": {}, "body": b""},
        {"method": "POST", "path": "/v1/chat/completions", "headers": {}, "body": b"{}"},
    ])
    if len(folded) != 2:
        die(f"model gets: {folded}")
    same = view_of({
        "code": 0, "fail": "", "hellos": [], "urls": ["/api/v1/relay/connect?name=desk&fresh=1"],
        "auths": [f"Bearer {KEY}"], "pong": None, "by_id": {}, "local": [], "notes": {},
        "gateway": [], "files": {},
    }, [], [], [9], [])
    if "sk-ar-v1-relaydiff" in json.dumps(same):
        die("key was not masked")
    if urls_view(["/api/v1/relay/connect?fresh=1&name=desk"]) != ["fresh=1&name=desk"]:
        die("query order")
    print("self-check ok")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--rust", type=Path)
    parser.add_argument("--blood", type=Path)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--count", type=int, default=100)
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
    if args.count < 1:
        die("--count must be at least 1")
    if args.jobs < 1 or args.jobs > 2:
        die("--jobs is 1 or 2 (2 jobs is 4 relays, rust and blood in each)")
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
    diffs: list[dict] = []
    done = {"n": 0}
    lock = threading.Lock()

    def one(case: dict) -> dict | None:
        found = compare_case(runner, case)
        with lock:
            done["n"] += 1
            if done["n"] % 10 == 0 or done["n"] == len(cases):
                print(f"compared {done['n']}/{len(cases)}", file=sys.stderr)
        return found

    try:
        started = time.perf_counter()
        with diff.ThreadPoolExecutor(max(1, args.jobs)) as pool:
            for found in pool.map(one, cases):
                if found:
                    diffs.append(found)
        elapsed = time.perf_counter() - started
        groups: dict[str, dict] = {}
        for found in diffs:
            group = groups.get(found["cause"])
            if group is None:
                groups[found["cause"]] = {**found, "count": 1}
            else:
                group["count"] += 1
        ordered = sorted(groups.values(), key=lambda g: (-g["count"], g["case"]["i"]))
        print(f"{len(diffs)} differences in {len(ordered)} causes ({len(cases)} cases, seed {args.seed}, {elapsed:.1f}s)")
        shown_diffs = diffs[:SHOW]
        if not args.no_shorten:
            for found in shown_diffs:
                found["short"] = shorten(runner, found["case"], found["cause"])
        for found in shown_diffs:
            print(render(found))
            print()
        hidden = len(diffs) - len(shown_diffs)
        if hidden:
            print(f"{hidden} more differences not shown")
        print("count per cause:")
        if not ordered:
            print("  (none)")
        for group in ordered:
            print(f"  {group['count']}  {group['cause']}")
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
