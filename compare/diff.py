#!/usr/bin/env python3
"""Find commands where two anyr builds behave differently.

Standard library only. From one seed it builds command lines out of the verbs
and flags `anyr schema` and `anyr commands` report, runs each line in both
binaries, and prints the ones that do not match. Exit 1 when any differ.

    python3 compare/diff.py --seed 1 --count 2000

Nothing here contacts a real host. Every run gets the fake gateway on
127.0.0.1 (as --base-url or in the throwaway config), HTTP(S)_PROXY points at
a closed local port, and PATH holds only fake agents.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from run import COMPARE, ROOT, TMP, die, load_langs

TIMEOUT = 20.0
# Commands that change the machine or keep running. `relay start` is the
# long-running form of "relay up".
BANNED_VERBS = {"upgrade", "update", "uninstall", "service"}
BANNED_RELAY = {"start", "up"}
FAKE_NAMES = (
    "claude", "codex", "opencode", "pi", "fx", "grok", "pool", "poolside",
    "qwen", "goose", "aider", "crush", "kilo", "brew", "npm", "npx", "open",
    "xdg-open", "gio", "sensible-browser", "gh", "rundll32",
)
# Headers that decide what the CLI asked for. User-Agent carries the build
# name and version; Host carries the port. Both are normalised away.
MATTER = ("accept", "authorization", "content-type", "idempotency-key")
CONFIG_KINDS = ("good", "good", "good", "missing", "old", "odd", "broken")
MODES = (
    "bare", "help", "version", "command", "command_help", "command_json",
    "sub", "flags", "flags", "missing", "repeat", "eq", "unknown", "misspell",
    "empty", "unicode", "long", "range", "stdin", "config_flag", "anchor",
)
KEY = "sk-ar-v1-difftool0123456789"
AK = "ak_difftool0123456789"
BUILT_RE = re.compile(r"\(built [^)]*\)")
BUILT_JSON_RE = re.compile(r'("built"\s*:\s*")[^"]*"')
TIME_RE = re.compile(r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?Z?")
# Unix seconds on a cache row. A run a moment later must not count as a difference.
AT_RE = re.compile(
    r'("(?:at|fetched_at|updated_at|created_at|ts|timestamp|saved_at)"\s*:\s*)\d{9,}')
UUID_RE = re.compile(
    r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b")
KEY_RE = re.compile(r"sk-ar-v1-[A-Za-z0-9_-]+")
AK_RE = re.compile(r"\bak_[A-Za-z0-9_-]+")
RK_RE = re.compile(r"\brk_[A-Za-z0-9_-]+")
RUN_RE = re.compile(r"/api/r/([0-9a-f]{6,})")

# Fixed replies. scripts/smoke_mock.py is the model; this one also records
# the request and answers the paths the CLI actually calls.
CATALOG = json.dumps({
    "object": "list",
    "data": [
        {"id": "nvidia/free-a", "owned_by": "nvidia", "name": "Free A", "category": "text",
         "capabilities": ["chat"], "created": 300, "context_length": 128000,
         "pricing": {"input_per_1m": 0, "output_per_1m": 0, "billing": "free"}},
        {"id": "z-ai/glm-4.7", "owned_by": "zhipu ai", "name": "GLM", "category": "text",
         "capabilities": ["chat"], "created": 100, "context_length": 204800,
         "pricing": {"input_per_1m": 0.14, "output_per_1m": 0.28}},
        {"id": "baai/bge", "owned_by": "baai", "name": "BGE", "category": "embedding",
         "capabilities": ["embedding"], "created": 50, "context_length": 512,
         "pricing": {"input_per_1m": 0.005, "output_per_1m": 0}},
    ],
})
MODEL = json.dumps({
    "id": "z-ai/glm-4.7", "name": "GLM-4.7", "owned_by": "zhipu ai", "category": "text",
    "capabilities": ["chat"], "context_length": 204800,
    "architecture": {"input_modalities": ["text"], "output_modalities": ["text"]},
    "pricing": {"input_per_1m": 0.14, "output_per_1m": 0.28},
    "per_upstream": [{"backend": "deepinfra", "pricing": {"input_per_1m": 0.1, "output_per_1m": 0.2}}],
})
CHAT = json.dumps({
    "id": "chatcmpl-diff",
    "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
})
SSE = (
    'data: {"id":"chatcmpl-diff","choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}]}\n\n'
    "data: [DONE]\n\n"
)
EMBED = json.dumps({
    "data": [{"embedding": [0.1, 0.2], "index": 0}],
    "model": "baai/bge",
    "usage": {"prompt_tokens": 1, "total_tokens": 1},
})
ME = json.dumps({"data": {"email": "diff@example.com", "username": "diff", "balance": 12.5, "id": "usr_diff"}})
KEY_INFO = json.dumps({"data": {"label": "diff", "limit": None, "usage": 0}})
KEYS = json.dumps({"data": [{
    "hash": "0123456789abcdef0123456789abcdef", "id": "key_diff", "name": "diff",
    "masked": "sk-ar-v1-dif…ool9", "disabled": False, "created_at": "2026-01-01T00:00:00Z",
}]})
CREATED = json.dumps({"data": {
    "hash": "0123456789abcdef0123456789abcdef", "id": "key_diff", "name": "diff",
    "key": "sk-ar-v1-created0123456789", "masked": "sk-ar-v1-cre…789",
}})
CREDITS = json.dumps({"data": {"balance": 12.5, "total_credits": 20, "total_usage": 7.5}})
SUMMARY = json.dumps({
    "total_requests": 3, "total_tokens": 120, "total_cost": 0.01, "avg_latency_ms": 900,
    "cache_hit_rate": 0, "cost_savings": 0,
    "period": {"start": "2026-01-01T00:00:00Z", "end": "2026-01-31T00:00:00Z"},
})
LOGS = json.dumps({"data": [], "has_more": False})
PRESETS = json.dumps({"data": [{"slug": "coding-stack", "name": "Coding"}]})
EMPTY = json.dumps({"data": [], "object": "list"})
OK = json.dumps({"ok": True, "data": {"ok": True, "id": "diff"}})

# A few commands that exercise a real path, mixed into the random stream.
ANCHORS = (
    ["whoami", "--json"],
    ["status", "--json"],
    ["models", "--json"],
    ["models", "--free"],
    ["models", "show", "z-ai/glm-4.7"],
    ["keys", "list", "--json"],
    ["keys", "create", "--name", "demo", "--yes"],
    ["usage", "--json"],
    ["credits", "--json"],
    ["stats", "--json"],
    ["logs", "--json"],
    ["config"],
    ["config", "--json"],
    ["presets", "--json"],
    ["agents"],
    ["completion", "bash"],
    ["schema"],
    ["schema", "keys"],
    ["commands"],
    ["commands", "--json"],
    ["help"],
    ["help", "keys"],
    ["--help"],
    ["--version"],
    ["version", "--json"],
    ["chat", "--no-tools", "--no-stream", "hello"],
    ["chat", "--json", "--no-tools", "hello"],
    ["embed", "hello"],
    ["api", "me", "get", "--json"],
    ["api", "models", "list", "--json"],
    ["api", "GET", "/v1/models"],
    ["relay", "status", "--json"],
    ["relay", "doctor", "--json"],
    ["telemetry", "status"],
    ["report"],
    ["login", "--help"],
    ["byok", "--help"],
    ["artifact", "--help"],
    ["publish", "--help"],
    ["decision", "--help"],
    ["mcp", "--help"],
    ["account"],
    ["logs", "failures"],
    ["generation", "gen_diff"],
)


class Rng:
    """A tiny xorshift so a seed always rebuilds the same commands."""

    def __init__(self, seed: int) -> None:
        self.s = (seed & 0xFFFFFFFFFFFFFFFF) or 1

    def next(self) -> int:
        x = self.s
        x ^= (x << 13) & 0xFFFFFFFFFFFFFFFF
        x ^= x >> 7
        x ^= (x << 17) & 0xFFFFFFFFFFFFFFFF
        self.s = x or 1
        return self.s

    def rand(self, n: int) -> int:
        return self.next() % n if n else 0

    def choice(self, items):
        return items[self.rand(len(items))]

    def chance(self, percent: int) -> bool:
        return self.rand(100) < percent


def mask(text: str) -> str:
    text = KEY_RE.sub("sk-ar-v1-…", text)
    text = AK_RE.sub("ak_…", text)
    text = RK_RE.sub("rk_…", text)
    return text


def capture(binary: Path, argv: list[str], env: dict) -> tuple[int, str]:
    proc = subprocess.run([str(binary), *argv], env=env, cwd=TMP, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=30)
    return proc.returncode, proc.stdout


def safe_probe_env(home: Path) -> dict:
    return {
        "PATH": "/usr/bin:/bin",
        "HOME": str(home),
        "USERPROFILE": str(home),
        "ANYROUTER_HOME": str(home / ".anyrouter"),
        "ANYR_NO_UPDATE": "1",
        "ANYR_TELEMETRY": "0",
        "LANG": "C.UTF-8",
        "LC_ALL": "C.UTF-8",
    }


def load_surface(binary: Path) -> dict:
    """Verbs, subcommands and typed flags from `schema` and `commands`."""
    with tempfile.TemporaryDirectory(prefix="anyr-diff-probe-", dir=TMP) as tmp:
        env = safe_probe_env(Path(tmp))
        code, schema_text = capture(binary, ["schema"], env)
        if code != 0 or not schema_text.strip():
            die(f"{binary} schema failed ({code})")
        code, commands_text = capture(binary, ["commands", "--json"], env)
        if code != 0 or not commands_text.strip():
            die(f"{binary} commands --json failed ({code})")
    schema = json.loads(schema_text)
    commands = json.loads(commands_text)
    entries = {}
    for entry in schema.get("commands") or []:
        name = entry.get("name")
        if isinstance(name, str) and name:
            entries[name] = entry
    verbs = []
    subs = {}
    flag_names = {}
    for row in commands.get("commands") or []:
        name = row.get("name")
        if not isinstance(name, str) or not name:
            continue
        verbs.append(name)
        subs[name] = [s for s in row.get("subcommands") or [] if isinstance(s, str)]
        names = [f for f in row.get("flags") or [] if isinstance(f, str)]
        flag_names.setdefault(name, set()).update(names)
        for alias in row.get("aliases") or []:
            if isinstance(alias, str) and alias:
                verbs.append(alias)
                subs.setdefault(alias, subs[name])
    for name, entry in entries.items():
        head = name.split()[0]
        for flag in entry.get("flags") or []:
            if isinstance(flag, dict) and isinstance(flag.get("name"), str):
                flag_names.setdefault(head, set()).add(flag["name"])
                flag_names.setdefault(name, set()).add(flag["name"])
    globals_ = []
    for flag in schema.get("global_flags") or []:
        if isinstance(flag, dict) and isinstance(flag.get("name"), str):
            globals_.append(flag)
    typed = {}
    for name, entry in entries.items():
        typed[name] = [f for f in entry.get("flags") or [] if isinstance(f, dict)]
    # Drop the banned verbs here so a generated line never starts one.
    verbs = [v for v in dict.fromkeys(verbs) if v not in BANNED_VERBS]
    return {"verbs": verbs, "subs": subs, "entries": entries, "typed": typed,
            "globals": globals_, "flag_names": {k: sorted(v) for k, v in flag_names.items()}}


def merge_surface(a: dict, b: dict) -> dict:
    verbs = list(dict.fromkeys(a["verbs"] + b["verbs"]))
    subs = {k: list(dict.fromkeys((a["subs"].get(k) or []) + (b["subs"].get(k) or [])))
            for k in set(a["subs"]) | set(b["subs"])}
    typed = dict(a["typed"])
    for name, flags in b["typed"].items():
        have = {f.get("name") for f in typed.get(name, [])}
        typed.setdefault(name, [])
        typed[name].extend(f for f in flags if f.get("name") not in have)
    flag_names = dict(a["flag_names"])
    for name, names in b["flag_names"].items():
        flag_names[name] = sorted(set(flag_names.get(name, [])) | set(names))
    globals_ = a["globals"] or b["globals"]
    return {"verbs": verbs, "subs": subs, "typed": typed, "globals": globals_, "flag_names": flag_names}


def typed_flags(surface: dict, command: str, sub: str | None) -> list[dict]:
    path = f"{command} {sub}" if sub else command
    flags = surface["typed"].get(path) or surface["typed"].get(command) or []
    if flags:
        return flags
    names = surface["flag_names"].get(path) or surface["flag_names"].get(command) or []
    return [{"name": n, "type": "string"} for n in names]


def misspell(word: str, rng: Rng) -> str:
    if len(word) < 2:
        return word + "x"
    chars = list(word)
    kind = rng.rand(3)
    i = rng.rand(len(chars))
    if kind == 0:
        del chars[i]
    elif kind == 1:
        j = min(i + 1, len(chars) - 1)
        chars[i], chars[j] = chars[j], chars[i]
    else:
        chars.insert(i, rng.choice("aeiou"))
    return "".join(chars) or "x"


def flag_value(flag: dict, rng: Rng) -> str:
    name = flag.get("name") or ""
    kind = flag.get("type") or "string"
    enums = flag.get("enum") or []
    if kind == "enum" and enums and rng.chance(60):
        return str(rng.choice(enums))
    if name in ("base-url", "url"):
        return rng.choice(["@BASE@", "http://127.0.0.1:1", "not a url", ""])
    if name in ("key", "token"):
        return rng.choice(["@KEY@", "", "sk-ar-v1-", "nope"])
    if name == "config":
        return rng.choice(["@CONFIG@", "@MISSING@", "@BROKEN@", ""])
    if name in ("file", "schema", "data"):
        return rng.choice(["@FILE@", "@MISSING@", ""])
    if name in ("model", "haiku", "sonnet", "opus"):
        return rng.choice(["anyrouter/auto", "z-ai/glm-4.7", "nope/nope", ""])
    if kind == "int" or name in ("limit", "page", "timeout", "lines", "days"):
        return rng.choice(["1", "0", "-1", "99999999999999999999", "nope", ""])
    if kind == "bool":
        return rng.choice(["true", "false", "yes", "no", "1", ""])
    return rng.choice([
        "hello", "", " ", "你好", "héllo", "a" * 4000, "-1", "0", "../x", "id-diff", "@FILE@",
    ])


def add_flag(argv: list[str], flag: dict, rng: Rng, form: str) -> None:
    name = flag.get("name") or "flag"
    kind = flag.get("type") or "string"
    if kind == "bool" and form != "eq":
        argv.append(f"--{name}")
        if form == "repeat":
            argv.append(f"--{name}")
        return
    value = flag_value(flag, rng)
    if form == "eq":
        argv.append(f"--{name}={value}")
    elif form == "missing":
        argv.append(f"--{name}")
    else:
        argv.append(f"--{name}")
        if value != "" or rng.chance(50):
            argv.append(value)
    if form == "repeat":
        argv.append(f"--{name}")
        argv.append(flag_value(flag, rng))


def banned(argv: list[str]) -> bool:
    words = [a for a in argv if a and not a.startswith("-")]
    if not words:
        return False
    if words[0] in BANNED_VERBS:
        return True
    if words[0] == "relay" and any(w in BANNED_RELAY for w in words[1:]):
        return True
    if "--detach" in argv or "--follow" in argv:
        return True
    return False


def make_case(index: int, rng: Rng, surface: dict) -> dict:
    verbs = surface["verbs"] or ["help"]
    command = rng.choice(verbs)
    sub = None
    subs = [s for s in surface["subs"].get(command, []) if s not in BANNED_RELAY or command != "relay"]
    mode = MODES[index % len(MODES)] if rng.chance(55) else rng.choice(MODES)
    argv: list[str] = []
    stdin = ""
    if mode == "bare":
        argv = []
    elif mode == "help":
        argv = rng.choice([["--help"], ["-h"], ["help"], ["help", "--all"], ["help", rng.choice(verbs)]])
    elif mode == "version":
        argv = rng.choice([["--version"], ["-V"], ["version"], ["version", "--json"]])
    elif mode == "anchor":
        argv = list(ANCHORS[rng.rand(len(ANCHORS))])
    elif mode == "unknown":
        argv = [rng.choice(["not-a-command", "xyzzy", "keysies", "--not-a-flag"]), rng.choice(["", "hello", "--json"])]
    elif mode == "misspell":
        argv = [misspell(command, rng)]
        if rng.chance(40):
            argv.append("--json")
    elif mode == "empty":
        argv = [command, ""]
    elif mode == "unicode":
        # A NUL cannot be an argument on Linux (the kernel rejects it). It is
        # sent on stdin instead, where a pipe can carry it.
        argv = [command, rng.choice(["你好", "héllo\u0301", "line\nbreak", "❄️", "a\u0001b"])]
    elif mode == "long":
        argv = [command, "a" * rng.choice([1000, 4000, 8000])]
    elif mode == "range":
        argv = [command, "--limit", rng.choice(["-1", "0", "99999999999999999999", "1.5", "nope"])]
    else:
        argv = [command]
        if subs and mode in ("sub", "flags", "missing", "repeat", "eq", "stdin", "config_flag"):
            sub = rng.choice(subs)
            argv.append(sub)
        flags = typed_flags(surface, command, sub) or surface["globals"]
        if mode == "command_help":
            argv.append("--help")
        elif mode == "command_json":
            argv.append("--json")
        elif mode == "command":
            if rng.chance(50):
                argv.append(rng.choice(["hello", "@FILE@", "z-ai/glm-4.7", ""]))
        elif flags:
            form = {"missing": "missing", "repeat": "repeat", "eq": "eq"}.get(mode, "plain")
            add_flag(argv, rng.choice(flags), rng, form)
            if rng.chance(40):
                add_flag(argv, rng.choice(flags), rng, "plain")
            if rng.chance(30):
                argv.append("--json")
        if mode == "stdin":
            stdin = rng.choice(["", "hello\n", "你好\n", "{\"a\":1}\n", "a" * 8000, "\n\n", "line1\nline2\n", "a\u0000b"])
        if mode == "config_flag":
            argv.extend(["--config", rng.choice(["@CONFIG@", "@MISSING@", "@BROKEN@"])])
    if rng.chance(25) and "--json" not in argv and mode not in ("version", "help"):
        argv.append("--json")
    if rng.chance(15):
        argv.append(rng.choice(["--quiet", "--help"]))
    if not stdin and rng.chance(20):
        stdin = rng.choice(["hello\n", "{\"prompt\":\"hi\"}\n", ""])
    if banned(argv):
        argv = ["help"]
    config = CONFIG_KINDS[rng.rand(len(CONFIG_KINDS))]
    extra = {}
    if rng.chance(8):
        extra["ANYR_OUTPUT"] = "json"
    if rng.chance(8):
        extra["ANYR_QUIET"] = "1"
    if rng.chance(8):
        extra["NO_COLOR"] = "1"
    if rng.chance(70):
        extra["ANYROUTER_API_KEY"] = "@KEY@"
    if rng.chance(40):
        extra["ANYROUTER_MANAGEMENT_KEY"] = AK
    # A command that accepts --base-url gets it, unless this case is about the
    # config file carrying the gateway instead.
    names = {f.get("name") for f in typed_flags(surface, argv[0] if argv else "", None)}
    names |= set(surface["flag_names"].get(argv[0], [])) if argv else set()
    use_flag = "base-url" in names and rng.chance(70)
    if use_flag:
        argv = argv + ["--base-url", "@BASE@"]
    return {"i": index, "argv": argv, "stdin": stdin, "config": config, "extra": extra,
            "base_via": "flag" if use_flag else "config"}


def write_config(home: Path, kind: str, base: str) -> None:
    """The throwaway config. `missing` writes nothing. The base URL is the fake gateway."""
    path = home / ".anyrouter" / "config.yaml"
    path.parent.mkdir(parents=True, exist_ok=True)
    (home / "note.txt").write_text("hello\n", encoding="utf-8")
    (home / "broken.yaml").write_text("{ this is not yaml\n:::\n", encoding="utf-8")
    if kind == "missing":
        return
    if kind == "broken":
        path.write_text("::::\n{ this is not yaml\nprofiles: [\n", encoding="utf-8")
        return
    if kind == "old":
        path.write_text(
            f"api_key: {KEY}\nbaseUrl: {base}\ntimeout: 3000\n", encoding="utf-8")
        return
    if kind == "odd":
        path.write_text(
            "active_profile: default\n"
            "ts_only_field: keep-me\n"
            "ts_flag: true\n"
            "profiles:\n"
            "  default:\n"
            f"    api_key: {KEY}\n"
            f"    management_key: {AK}\n"
            f"    base_url: {base}\n"
            "    timeout_ms: not-a-number\n"
            "    note: \"你好\"\n"
            "  other:\n"
            "    api_key: 1\n",
            encoding="utf-8")
        return
    path.write_text(
        "active_profile: default\n"
        "update:\n"
        "  auto: false\n"
        "profiles:\n"
        "  default:\n"
        f"    api_key: {KEY}\n"
        f"    management_key: {AK}\n"
        f"    base_url: {base}\n"
        "    default_model: anyrouter/auto\n"
        "    timeout_ms: 3000\n",
        encoding="utf-8")


def subst(text: str, base: str, home: Path) -> str:
    return (text
            .replace("@BASE@", base)
            .replace("@KEY@", KEY)
            .replace("@CONFIG@", str(home / ".anyrouter" / "config.yaml"))
            .replace("@MISSING@", str(home / "missing.yaml"))
            .replace("@BROKEN@", str(home / "broken.yaml"))
            .replace("@FILE@", str(home / "note.txt")))


class Recorder(BaseHTTPRequestHandler):
    """One fake gateway. The run id in the path buckets the request."""

    server_version = "anyr-diff"

    def log_message(self, fmt: str, *args: object) -> None:
        return

    def do_GET(self) -> None:  # noqa: N802
        self.answer()

    do_POST = do_PUT = do_PATCH = do_DELETE = do_HEAD = do_GET

    def answer(self) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else b""
        run = ""
        match = RUN_RE.search(self.path.split("?", 1)[0])
        if match:
            run = match.group(1)
        headers = {}
        for name in MATTER:
            value = self.headers.get(name)
            if value:
                headers[name] = value
        record = {
            "method": self.command,
            "path": self.path,
            "headers": headers,
            "body": body[:65536].decode("utf-8", "replace"),
        }
        store = self.server.records  # type: ignore[attr-defined]
        with store["lock"]:
            store["by_run"].setdefault(run, []).append(record)
        self.reply(body)

    def reply(self, body: bytes) -> None:
        path = self.path.split("?", 1)[0]
        path = RUN_RE.sub("", path)
        if path.startswith("/v1/"):
            path = "/api" + path
        status, payload, kind = 200, OK, "json"
        if "/status/" in path:
            try:
                status = int(path.rstrip("/").rsplit("/", 1)[1])
            except ValueError:
                status = 400
            payload = json.dumps({"error": {"message": f"diff status {status}"}})
        elif path.rstrip("/") in ("/api/v1/chat/completions", "/api/v1/completions") or path.endswith("/chat/completions"):
            if b'"stream":true' in body.replace(b" ", b"") or b'"stream": true' in body:
                payload, kind = SSE, "sse"
            else:
                payload = CHAT
        elif path.endswith("/embeddings"):
            payload = EMBED
        elif path.rstrip("/") in ("/api/v1/models", "/v1/models"):
            payload = CATALOG
        elif "/models/" in path:
            payload = MODEL
        elif path.rstrip("/").endswith("/v1/me"):
            payload = ME
        elif path.rstrip("/").endswith("/v1/key"):
            payload = KEY_INFO
        elif path.rstrip("/").endswith("/v1/keys"):
            payload = CREATED if self.command in ("POST", "PUT", "PATCH") else KEYS
        elif path.rstrip("/").endswith("/v1/credits"):
            payload = CREDITS
        elif "analytics" in path or path.rstrip("/").endswith("/stats"):
            payload = SUMMARY
        elif "/logs" in path:
            payload = LOGS
        elif "preset" in path:
            payload = PRESETS
        elif path.rstrip("/").endswith(("/v1/providers", "/v1/transactions")):
            payload = EMPTY
        data = payload.encode()
        self.send_response(status)
        if kind == "sse":
            self.send_header("Content-Type", "text/event-stream")
        else:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("X-Request-Id", "req_diff")
        self.send_header("Connection", "close")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)


class Gateway(ThreadingHTTPServer):
    def server_bind(self) -> None:
        super().server_bind()
        self.server_name = "127.0.0.1"


def start_gateway() -> tuple[Gateway, int]:
    records: dict = {"lock": threading.Lock(), "by_run": {}}
    server = Gateway(("127.0.0.1", 0), Recorder)
    server.records = records  # type: ignore[attr-defined]
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, name="anyr-diff-gateway", daemon=True)
    thread.start()
    return server, port


def take_records(server: Gateway, run: str) -> list[dict]:
    store = server.records  # type: ignore[attr-defined]
    with store["lock"]:
        return list(store["by_run"].pop(run, []))


def fake_path() -> Path:
    path = Path(tempfile.mkdtemp(prefix="anyr-diff-path-", dir=TMP))
    script = path / "fake-agent"
    script.write_text(
        "#!/bin/sh\n"
        "printf 'fake %s\\n' \"$0\"\n"
        "printf 'argc %s\\n' \"$#\"\n"
        "i=1\n"
        "for a in \"$@\"; do\n"
        "  printf 'arg %s=%s\\n' \"$i\" \"$a\"\n"
        "  i=$((i + 1))\n"
        "done\n"
        "exit 0\n",
        encoding="utf-8")
    script.chmod(0o755)
    for name in FAKE_NAMES:
        os.symlink(script, path / name)
    return path


def closed_port() -> socket.socket:
    """A bound socket that never listens: connect to it is refused, and it is not a real host."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.bind(("127.0.0.1", 0))
    return sock


def run_argv(binary: Path, argv: list[str], stdin: bytes, env: dict, cwd: Path, timeout: float):
    proc = subprocess.Popen(
        [str(binary), *argv], cwd=cwd, env=env, stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
    try:
        out, err = proc.communicate(stdin, timeout=timeout)
        return proc.returncode, out, err
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        out, err = proc.communicate()
        return None, out, err


def snapshot(root: Path) -> dict[str, str]:
    found = {}
    if not root.exists():
        return found
    for path in sorted(root.rglob("*")):
        rel = path.relative_to(root).as_posix()
        if path.is_symlink():
            found[rel] = "link:" + os.readlink(path)
        elif path.is_dir():
            found.setdefault(rel + "/", "dir")
        elif path.is_file():
            data = path.read_bytes()[:32768]
            found[rel] = data.decode("utf-8", "replace")
    return found


def normalise(text: str, homes: list[str], bins: list[str], ports: list[int], versions: list[str]) -> str:
    for home in homes:
        if home:
            text = text.replace(home, "HOME")
    for binary in bins:
        if binary:
            text = text.replace(binary, "BIN")
    for port in ports:
        text = text.replace(f"127.0.0.1:{port}", "127.0.0.1:PORT")
        text = text.replace(f"localhost:{port}", "localhost:PORT")
    for version in versions:
        if version:
            text = text.replace(version, "VERSION")
    text = RUN_RE.sub("/api/r/RUN", text)
    text = BUILT_RE.sub("(built TIME)", text)
    text = BUILT_JSON_RE.sub(r'\1TIME"', text)
    text = TIME_RE.sub("TIME", text)
    text = AT_RE.sub(r"\1TIME", text)
    text = UUID_RE.sub("UUID", text)
    # A relay with no saved name picks one at random. The sentence and the
    # saved field are the same; only the name changes.
    text = re.sub(r'(Picked the device name ")[^"]+(")', r"\1DEVICE\2", text)
    text = re.sub(r"(relay_device_name: )[^\n]+", r"\1DEVICE", text)
    # A launch writes its files under the process id.
    text = re.sub(r"/run/\d+/", "/run/PID/", text)
    # The client times the reply. The mock's body is fixed; this field is not.
    text = re.sub(r'("total_ms"\s*:\s*)\d+', r"\1TIME", text)
    return text


def norm_requests(records: list[dict], homes, bins, ports, versions) -> list[dict]:
    out = []
    for record in records:
        path = normalise(record["path"], homes, bins, ports, versions)
        path = RUN_RE.sub("/api/r/RUN", path)
        headers = {k: normalise(v, homes, bins, ports, versions) for k, v in sorted(record["headers"].items())}
        # The run key and the gateway port are the same on both sides; drop the
        # run id that only exists so the gateway can tell runs apart.
        if "authorization" in headers:
            headers["authorization"] = KEY_RE.sub("sk-ar-v1-…", headers["authorization"])
            headers["authorization"] = AK_RE.sub("ak_…", headers["authorization"])
        body = normalise(record["body"], homes, bins, ports, versions)
        out.append({"method": record["method"], "path": path, "headers": headers, "body": body})
    # `status` and a launch start two calls at once, so the gateway can see
    # either first. The set is what the command asked for.
    out.sort(key=lambda r: (r["method"], r["path"], json.dumps(r["headers"], sort_keys=True), r["body"]))
    return out


def norm_files(files: dict, homes, bins, ports, versions) -> dict:
    return {name: normalise(text, homes, bins, ports, versions) for name, text in files.items()}


class Runner:
    def __init__(self, rust: Path, blood: Path, gateway: Gateway, port: int, proxy: int,
                 fakes: Path, versions: list[str], timeout: float) -> None:
        self.rust = rust
        self.blood = blood
        self.gateway = gateway
        self.port = port
        self.proxy = proxy
        self.fakes = fakes
        self.versions = [v for v in versions if v]
        self.timeout = timeout
        self.bins = [str(rust), str(blood)]

    def base_for(self, run: str) -> str:
        return f"http://127.0.0.1:{self.port}/api/r/{run}"

    def execute(self, binary: Path, case: dict, run: str) -> dict:
        base = self.base_for(run)
        # The same path for both builds. A fresh copy, but the path string has
        # to match: lock files and caches are named by a hash of it.
        parent = Path(TMP) / f"anyr-diff-{run}"
        shutil.rmtree(parent, ignore_errors=True)
        home = parent / "home"
        home.mkdir(parents=True)
        try:
            write_config(home, case["config"], base)
            # A missing config still has to name the fake gateway. The flag does
            # that when the command accepts it; otherwise the env does, which is
            # the same channel as ANYROUTER_BASE_URL in the config resolver.
            argv = [subst(a, base, home) for a in case["argv"]]
            if case["config"] == "missing" and case["base_via"] != "flag":
                pass
            env = {
                "PATH": str(self.fakes),
                "HOME": str(home),
                "USERPROFILE": str(home),
                "ANYROUTER_HOME": str(home / ".anyrouter"),
                "ANYR_NO_UPDATE": "1",
                "ANYR_TELEMETRY": "0",
                "ANYROUTER_BASE_URL": base,
                "LANG": "C.UTF-8",
                "LC_ALL": "C.UTF-8",
                "TERM": "dumb",
                "NO_PROXY": "127.0.0.1,localhost",
                "no_proxy": "127.0.0.1,localhost",
                "HTTP_PROXY": f"http://127.0.0.1:{self.proxy}",
                "HTTPS_PROXY": f"http://127.0.0.1:{self.proxy}",
                "http_proxy": f"http://127.0.0.1:{self.proxy}",
                "https_proxy": f"http://127.0.0.1:{self.proxy}",
                "ALL_PROXY": f"http://127.0.0.1:{self.proxy}",
                "all_proxy": f"http://127.0.0.1:{self.proxy}",
            }
            for key, value in case["extra"].items():
                env[key] = subst(value, base, home)
            code, out, err = run_argv(binary, argv, case["stdin"].encode(), env, home, self.timeout)
            files = snapshot(home)
            reqs = take_records(self.gateway, run)
            return {"code": code, "out": out.decode("utf-8", "replace"),
                    "err": err.decode("utf-8", "replace"), "files": files, "reqs": reqs, "home": str(home)}
        finally:
            shutil.rmtree(parent, ignore_errors=True)

    def diff_case(self, case: dict) -> dict | None:
        # One id for both builds. They run one after the other, and the gateway
        # hands the requests back at the end of each, so the buckets do not mix.
        # The base URL has to be the same: a cache file is keyed by it.
        run = f"{case['i']:08x}{self.port:04x}"
        rust = self.execute(self.rust, case, run)
        blood = self.execute(self.blood, case, run)
        return self.compare(case, rust, blood)

    def compare(self, case: dict, rust: dict, blood: dict) -> dict | None:
        homes = [rust["home"], blood["home"]]
        ports = [self.port, self.proxy]
        rust_n = {
            "code": rust["code"],
            "out": normalise(rust["out"], homes, self.bins, ports, self.versions),
            "err": normalise(rust["err"], homes, self.bins, ports, self.versions),
            "reqs": norm_requests(rust["reqs"], homes, self.bins, ports, self.versions),
            "files": norm_files(rust["files"], homes, self.bins, ports, self.versions),
        }
        blood_n = {
            "code": blood["code"],
            "out": normalise(blood["out"], homes, self.bins, ports, self.versions),
            "err": normalise(blood["err"], homes, self.bins, ports, self.versions),
            "reqs": norm_requests(blood["reqs"], homes, self.bins, ports, self.versions),
            "files": norm_files(blood["files"], homes, self.bins, ports, self.versions),
        }
        if rust_n == blood_n:
            return None
        cause = hashlib.sha256(json.dumps(
            {"r": rust_n, "b": blood_n}, sort_keys=True, ensure_ascii=False).encode()).hexdigest()
        return {"case": case, "cause": cause, "rust": rust_n, "blood": blood_n}


def shorten(runner: Runner, case: dict, cause: str) -> list[str]:
    """Fewest words that still produce this same difference."""
    argv = list(case["argv"])

    def same(trial: list[str]) -> bool:
        if banned(trial):
            return False
        trial_case = dict(case)
        trial_case["argv"] = trial
        # A new index would change the run id only; compare does not care.
        found = runner.diff_case(trial_case)
        return found is not None and found["cause"] == cause

    n = 2
    while len(argv) >= 2:
        size = max(1, len(argv) // n)
        chunks = [argv[i:i + size] for i in range(0, len(argv), size)]
        moved = False
        for i in range(len(chunks)):
            trial = [word for j, chunk in enumerate(chunks) if j != i for word in chunk]
            if same(trial):
                argv = trial
                n = max(n - 1, 2)
                moved = True
                break
        if not moved:
            if n >= len(argv):
                break
            n = min(len(argv), n * 2)
    i = 0
    while i < len(argv):
        trial = argv[:i] + argv[i + 1:]
        if same(trial):
            argv = trial
        else:
            i += 1
    return argv


def clip(text: str, limit: int = 1200) -> str:
    text = mask(text).replace("\r", "")
    if len(text) <= limit:
        return text
    return text[:limit] + f"\n… ({len(text) - limit} more characters)"


def show_side(title: str, left, right) -> list[str]:
    if left == right:
        return []
    return [f"  {title}:", f"    rust:  {clip(repr(left))}", f"    blood: {clip(repr(right))}"]


def render_group(group: dict, total_cases: int) -> str:
    case = group["case"]
    rust, blood = group["rust"], group["blood"]
    lines = [
        f"cause ({group['count']} of {total_cases})",
        f"  repeat: python3 compare/diff.py --seed {group['seed']} --count {group['ran']} --only {case['i']}",
        f"  short:  anyr {' '.join(group['short']) if group['short'] else '(no words)'}",
        f"  config: {case['config']}  stdin: {clip(repr(case['stdin']), 80)}",
        f"  exit: rust={rust['code']} blood={blood['code']}",
    ]
    lines += show_side("stdout", rust["out"], blood["out"])
    lines += show_side("stderr", rust["err"], blood["err"])
    if rust["reqs"] != blood["reqs"]:
        lines.append("  requests differ:")
        lines.append("    rust:  " + clip(json.dumps(rust["reqs"], ensure_ascii=False)))
        lines.append("    blood: " + clip(json.dumps(blood["reqs"], ensure_ascii=False)))
    if rust["files"] != blood["files"]:
        only_r = sorted(set(rust["files"]) - set(blood["files"]))
        only_b = sorted(set(blood["files"]) - set(rust["files"]))
        if only_r:
            lines.append("  files only rust: " + ", ".join(only_r[:20]))
        if only_b:
            lines.append("  files only blood: " + ", ".join(only_b[:20]))
        for name in sorted(set(rust["files"]) & set(blood["files"])):
            if rust["files"][name] != blood["files"][name]:
                lines.append(f"  file {name} differs")
                lines += show_side(name, rust["files"][name], blood["files"][name])
                break
    return "\n".join(lines)


def version_of(binary: Path) -> str:
    with tempfile.TemporaryDirectory(prefix="anyr-diff-ver-", dir=TMP) as tmp:
        code, out = capture(binary, ["--version"], safe_probe_env(Path(tmp)))
    if code != 0:
        return ""
    return out.strip().split()[0] if out.strip() else ""


def default_bin(lang_id: str) -> Path:
    lang = load_langs()[lang_id]
    if not lang.get("bin"):
        die(f"{lang_id} has no bin in compare/langs.json")
    return ROOT / lang["bin"]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--rust", type=Path, help="rust binary (default: langs.json bin)")
    parser.add_argument("--blood", type=Path, help="blood binary (default: langs.json bin)")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--count", type=int, default=2000)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--timeout", type=float, default=TIMEOUT)
    parser.add_argument("--only", help="comma separated case indexes (repeat a printed command)")
    parser.add_argument("--out", type=Path, help="write the grouped differences as JSON")
    parser.add_argument("--no-shorten", action="store_true", help="skip the search for a shorter command")
    args = parser.parse_args()
    if args.count < 1:
        die("--count must be at least 1")
    rust = (args.rust or default_bin("rust")).resolve()
    blood = (args.blood or default_bin("blood")).resolve()
    for binary in (rust, blood):
        if not binary.is_file():
            die(f"no binary at {binary}")
    surface = merge_surface(load_surface(rust), load_surface(blood))
    rng = Rng(args.seed)
    cases = [make_case(i, rng, surface) for i in range(args.count)]
    if args.only:
        wanted = {int(part) for part in args.only.split(",") if part}
        cases = [c for c in cases if c["i"] in wanted]
        missing = wanted - {c["i"] for c in cases}
        if missing:
            die(f"no case with index {sorted(missing)} in the first {args.count} of seed {args.seed}")
    versions = [version_of(rust), version_of(blood)]
    gateway, port = start_gateway()
    proxy_sock = closed_port()
    fakes = fake_path()
    runner = Runner(rust, blood, gateway, port, proxy_sock.getsockname()[1], fakes, versions, args.timeout)
    done = {"n": 0}
    lock = threading.Lock()
    diffs = []

    def one(case: dict):
        found = runner.diff_case(case)
        with lock:
            done["n"] += 1
            if done["n"] % 100 == 0 or done["n"] == len(cases):
                print(f"compared {done['n']}/{len(cases)}", file=sys.stderr)
        return found

    try:
        with ThreadPoolExecutor(max(1, args.jobs)) as pool:
            for found in pool.map(one, cases):
                if found:
                    diffs.append(found)
        groups: dict[str, dict] = {}
        for found in diffs:
            group = groups.get(found["cause"])
            if group is None:
                groups[found["cause"]] = {
                    **found, "count": 1, "seed": args.seed, "ran": args.count,
                    "short": found["case"]["argv"],
                }
            else:
                group["count"] += 1
                if len(found["case"]["argv"]) < len(group["case"]["argv"]):
                    group["case"] = found["case"]
                    group["rust"] = found["rust"]
                    group["blood"] = found["blood"]
                    group["short"] = found["case"]["argv"]
        ordered = sorted(groups.values(), key=lambda g: (-g["count"], g["case"]["i"]))
        if not args.no_shorten:
            for group in ordered:
                group["short"] = shorten(runner, group["case"], group["cause"])
        for group in ordered:
            print(render_group(group, len(cases)))
            print()
        print(f"{len(diffs)} differences in {len(ordered)} causes "
              f"({len(cases)} commands, seed {args.seed})")
        if args.out:
            payload = {
                "seed": args.seed,
                "count": len(cases),
                "differences": len(diffs),
                "causes": [{
                    "count": g["count"],
                    "index": g["case"]["i"],
                    "short": g["short"],
                    "argv": g["case"]["argv"],
                    "config": g["case"]["config"],
                    "exit": [g["rust"]["code"], g["blood"]["code"]],
                } for g in ordered],
            }
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
        if ordered:
            sys.exit(1)
    finally:
        gateway.shutdown()
        gateway.server_close()
        proxy_sock.close()
        shutil.rmtree(fakes, ignore_errors=True)


if __name__ == "__main__":
    main()
