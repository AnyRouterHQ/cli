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
import gzip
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
import time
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
# `publish demo` checks this schema, then posts the document.
APP_SCHEMA = json.dumps({
    "app": "demo", "version": "1",
    "json_schema": {"type": "object", "additionalProperties": True},
})
APP_CREATED = json.dumps({
    "id": "k3f9a2", "url": "https://anyrouter.dev/apps/demo/s/k3f9a2",
    "status": "accepted", "visibility": "unlisted",
})
DECISION_BODY = json.dumps({"answers": {"q": {"type": "noul", "value": True}}})
DEVICES = json.dumps({"data": []})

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
    listed = json.loads(commands_text)
    entries = {}
    for entry in schema.get("commands") or []:
        name = entry.get("name")
        if isinstance(name, str) and name:
            entries[name] = entry
    verbs = []
    subs = {}
    flag_names = {}
    for row in listed.get("commands") or []:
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
    commands = []
    alias_of = {}
    for row in listed.get("commands") or []:
        name = row.get("name")
        if not isinstance(name, str) or not name or name in BANNED_VERBS:
            continue
        commands.append(name)
        alias_of[name] = name
        for alias in row.get("aliases") or []:
            if isinstance(alias, str) and alias:
                alias_of[alias] = name
    return {"verbs": verbs, "subs": subs, "entries": entries, "typed": typed,
            "globals": globals_, "flag_names": {k: sorted(v) for k, v in flag_names.items()},
            "commands": commands, "alias_of": alias_of}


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
    commands = list(dict.fromkeys(a["commands"] + b["commands"]))
    alias_of = dict(a["alias_of"])
    alias_of.update(b["alias_of"])
    return {"verbs": verbs, "subs": subs, "typed": typed, "globals": globals_, "flag_names": flag_names,
            "commands": commands, "alias_of": alias_of}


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


LAUNCHERS = (
    "claude", "codex", "opencode", "pi", "fx", "grok", "pool", "qwen", "goose",
    "aider", "crush", "kilo", "acp", "t3",
)
# Read-only relay verbs. `start` and `up` stay banned: they keep running.
# `doctor` is here only because every run points it at the fake gateway.
RELAY_RO = (
    ["relay", "status", "--json"],
    ["relay", "devices", "--json"],
    ["relay", "models", "--json"],
    ["relay", "models", "--devices", "--json"],
    ["relay", "logs", "--lines", "20"],
    ["relay", "pool"],
    ["relay", "doctor", "--json"],
    ["relay"],
)
# Commands that reach the gateway when the config and the key are good.
NETWORK = (
    ["whoami", "--json"],
    ["status", "--json"],
    ["models", "--json"],
    ["models", "list", "--json"],
    ["models", "--free"],
    ["models", "show", "z-ai/glm-4.7"],
    ["models", "use", "z-ai/glm-4.7"],
    ["keys", "list", "--json"],
    ["keys", "create", "--name", "demo", "--yes"],
    ["usage", "--json"],
    ["credits", "--json"],
    ["credits", "balance", "--json"],
    ["stats", "--json"],
    ["stats", "summary", "--json"],
    ["logs", "--json"],
    ["logs", "sessions", "--json"],
    ["presets", "--json"],
    ["presets", "list", "--json"],
    ["embed", "hello"],
    ["api", "me", "get", "--json"],
    ["api", "credits", "get", "--json"],
    ["api", "models", "list", "--json"],
    ["api", "keys", "list", "--json"],
    ["transactions", "--json"],
    ["byok", "list", "--json"],
    ["byok", "providers", "--json"],
    ["generation", "gen_diff", "--json"],
    ["prompt", "search", "hello", "--json"],
    ["apps", "schema", "explain", "--json"],
    ["artifact", "ls", "--json"],
    ["account", "list", "--json"],
    ["auth", "status", "--json"],
    ["telemetry", "status", "--json"],
)
SKIP_FLAGS = {"detach", "follow", "install", "fixture", "force", "edit", "open"}


def error_styles() -> list[str]:
    """Every bad reply the gateway can give. `good` is chosen separately, half the time."""
    styles = []
    bodies = ("ours", "openai", "anthropic", "html", "empty")
    for status in (400, 401, 402, 403, 404, 409, 422, 500, 502, 503, 504):
        for body in bodies:
            styles.append(f"{status}-{body}")
    for body in bodies:
        styles.append(f"429-{body}")
        styles.append(f"429-{body}-retry")
    for name in ("empty", "broken", "list", "nulls", "textnums", "missing", "huge", "extra", "controls"):
        styles.append(f"200-{name}")
    for name in ("nodone", "errorevent", "crlf", "comments", "multidata", "splitchar"):
        styles.append(f"stream-{name}")
    styles.extend(["chunked-cut", "redirect", "gzip"])
    return styles


BAD_REPLIES = error_styles()


def choose_reply(rng: Rng) -> str:
    # Half the cases are a normal reply. The rest share the bad modes.
    if rng.chance(50):
        return "good"
    return rng.choice(BAD_REPLIES)


def sensible_value(flag: dict) -> str | None:
    """A value the flag accepts. None means the flag takes no value."""
    name = flag.get("name") or ""
    kind = flag.get("type") or "string"
    enums = flag.get("enum") or []
    if kind == "bool":
        return None
    if enums:
        return str(enums[0])
    if name in ("base-url", "url"):
        return "@BASE@"
    if name in ("key", "token"):
        return "@KEY@"
    if name in ("model", "haiku", "sonnet", "opus", "fable"):
        return "z-ai/glm-4.7"
    if name in ("config",):
        return "@CONFIG@"
    if name in ("to", "provider", "agent"):
        return "claude"
    if name in ("name", "label", "profile"):
        return "demo"
    if kind == "int" or name in ("limit", "page", "timeout", "lines", "days", "max-hours"):
        return "10"
    if name in ("file", "schema", "data"):
        return "@FILE@"
    return "hello"


def add_sensible(argv: list[str], flag: dict) -> None:
    name = flag.get("name") or ""
    if not name or name in SKIP_FLAGS:
        return
    argv.append(f"--{name}")
    value = sensible_value(flag)
    if value is not None:
        argv.append(value)


def agent_fate(rng: Rng) -> str:
    """How the fake agent ends. Most runs exit 0. The rest are a code, a signal, missing, or not executable."""
    n = rng.rand(20)
    if n < 12:
        return "ok"
    if n < 15:
        return "exit:3"
    if n < 17:
        return "signal:TERM"
    if n < 19:
        return "missing"
    return "nox"


def prepared(verb: str, rng: Rng) -> tuple[list[str], str, dict]:
    """A command that gets past usage: the files and stdin these verbs actually need."""
    if verb == "publish":
        kind = rng.rand(3)
        if kind == 0:
            return ["publish", "demo", "-"], '{"title":"Lock","steps":[1,2]}\n', {}
        if kind == 1:
            return ["publish", "demo", "@DOC@", "--visibility", "unlisted", "--yes"], "", {}
        return ["publish", "demo", "@DOC@", "--json"], "", {}
    if verb == "decision":
        if rng.chance(50):
            return ["decision", "--json", "--model", "typesafe/jev", "--state", "s",
                    "--questions", '{"q":{"type":"noul"}}'], "", {}
        body = '{"model":"typesafe/jev","state":"s","questions":{"q":{"type":"noul"}}}\n'
        return ["decision", "--stdin", "--json"], body, {}
    if verb == "delegate":
        tool = rng.choice(("claude", "codex", "opencode"))
        return (["delegate", "--to", tool, "fix the bug", "--yes", "--model", "z-ai/glm-4.7"],
                "", {"name": tool, "mode": agent_fate(rng)})
    if verb == "eval":
        kind = rng.rand(3)
        if kind == 0:
            return ["eval", "hello", "--model", "z-ai/glm-4.7", "--max-tokens", "20", "--concurrency", "1"], "", {}
        if kind == 1:
            return ["eval", "--file", "@PROMPT@", "--model", "z-ai/glm-4.7", "--json"], "", {}
        return ["eval", "--prompts", "@JSONL@", "--model", "z-ai/glm-4.7", "--concurrency", "1"], "", {}
    return list(rng.choice(RELAY_RO)), "", {}


def valid_command(bucket: int, rng: Rng, surface: dict) -> tuple[list[str], str, dict]:
    """A command with the right words. Chat, task, a real launch, and a piped answer each get a turn."""
    if bucket == 0:
        kind = rng.rand(4)
        if kind == 0:
            return ["chat", "--no-tools", "--no-stream", "hello"], "", {}
        if kind == 1:
            return ["chat", "--no-tools", "hello"], "", {}
        if kind == 2:
            return ["chat", "--no-tools", "--no-stream", "-"], "hello\n", {}
        return ["chat", "--json", "--no-tools", "--no-stream", "hello"], "", {}
    if bucket == 1:
        if rng.chance(50):
            return ["task", "say hi", "--yes", "--plan-model", "z-ai/glm-4.7", "--do-model", "z-ai/glm-4.7"], "", {}
        return ["task", "--yes", "--plan-model", "z-ai/glm-4.7", "--do-model", "z-ai/glm-4.7"], "say hi\n", {}
    if bucket == 2:
        tool = LAUNCHERS[rng.rand(len(LAUNCHERS))]
        argv = [tool, "--model", "z-ai/glm-4.7"]
        if rng.chance(60):
            argv.append("hello")
        return argv, "", {"name": tool, "mode": agent_fate(rng)}
    if bucket == 3:
        kind = rng.rand(3)
        if kind == 0:
            return ["login", "--key", "-"], KEY + "\n", {}
        if kind == 1:
            return ["account", "add", "work", "--yes", "--key", "-"], KEY + "\n", {}
        return ["config", "set", "launcher.agent", "claude"], "", {}
    if bucket in (4, 5, 6, 7, 8):
        return prepared(("publish", "decision", "delegate", "eval", "relay")[bucket - 4], rng)
    if rng.chance(45):
        return list(rng.choice(NETWORK)), "", {}
    commands = surface.get("commands") or ["models"]
    verb = rng.choice(commands)
    if verb in BANNED_VERBS:
        verb = "models"
    if verb in ("publish", "decision", "delegate", "eval", "relay") and rng.chance(80):
        return prepared(verb, rng)
    argv = [verb]
    subs = [s for s in surface["subs"].get(verb, []) if not (verb == "relay" and s in BANNED_RELAY)]
    if subs:
        argv.append(rng.choice(subs))
    flags = typed_flags(surface, verb, argv[1] if len(argv) > 1 else None)
    added = 0
    for flag in flags:
        if added >= 3:
            break
        if rng.chance(40):
            before = len(argv)
            add_sensible(argv, flag)
            if len(argv) != before:
                added += 1
    names = {f.get("name") for f in flags}
    if "json" in names and "--json" not in argv:
        argv.append("--json")
    if "yes" in names and "--yes" not in argv:
        argv.append("--yes")
    agent: dict = {}
    if verb in LAUNCHERS and "--dry-run" not in argv:
        agent = {"name": verb, "mode": agent_fate(rng)}
    if verb in ("chat", "embed", "task", "extract") and not any(
            a and not a.startswith("-") and a != verb and a not in surface["subs"].get(verb, []) for a in argv):
        argv.append("hello")
    stdin = ""
    if verb == "login":
        stdin = KEY + "\n"
    elif verb == "chat" and "-" in argv:
        stdin = "hello\n"
    return argv, stdin, agent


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
    reply = choose_reply(rng)
    # Most commands are valid. One in ten is missing, repeated, or misspelt.
    if index % 10 != 9:
        argv, stdin, agent = valid_command(index % 20, rng, surface)
        if banned(argv):
            argv, stdin, agent = ["models", "--json"], "", {}
        extra = {"ANYROUTER_API_KEY": "@KEY@", "ANYROUTER_MANAGEMENT_KEY": AK, "NO_COLOR": "1"}
        names = set()
        if argv:
            names = {f.get("name") for f in typed_flags(surface, argv[0], None)}
            names |= set(surface["flag_names"].get(argv[0], []))
        use_flag = "base-url" in names
        if use_flag and "--base-url" not in argv:
            argv = argv + ["--base-url", "@BASE@"]
        return {"i": index, "argv": argv, "stdin": stdin, "config": "good", "extra": extra,
                "base_via": "flag" if use_flag else "config", "reply": reply, "agent": agent}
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
    agent = {}
    if argv and argv[0] in LAUNCHERS and "--dry-run" not in argv:
        agent = {"name": argv[0], "mode": "ok"}
    return {"i": index, "argv": argv, "stdin": stdin, "config": config, "extra": extra,
            "base_via": "flag" if use_flag else "config", "reply": reply, "agent": agent}


def step(argv: list[str], stdin: str = "", agent: dict | None = None) -> dict:
    return {
        "argv": list(argv), "stdin": stdin, "agent": agent or {}, "reply": "good",
        "extra": {"ANYROUTER_API_KEY": "@KEY@", "ANYROUTER_MANAGEMENT_KEY": AK, "NO_COLOR": "1"},
        "config": "good", "base_via": "flag",
    }


def with_base(argv: list[str], surface: dict) -> list[str]:
    if not argv:
        return argv
    names = set(surface["flag_names"].get(argv[0], []))
    if "base-url" in names and "--base-url" not in argv:
        return argv + ["--base-url", "@BASE@"]
    return argv


def make_sequence(index: int, rng: Rng, surface: dict) -> dict:
    """3 to 6 commands in one home. The last one is also run on the other build's home."""
    kind = ("config", "account", "keys", "alias", "model", "launch", "preset", "repair")[index % 8]
    tool = LAUNCHERS[rng.rand(len(LAUNCHERS))]
    if kind == "config":
        steps = [
            step(["config", "set", "launcher.agent", "claude"]),
            step(["config", "get", "launcher.agent"]),
            step(["config", "set", "launcher.claude.model", "z-ai/glm-4.7"]),
            step(["config", "get", "launcher.claude.model"]),
            step(["config", "unset", "launcher.agent"]),
            step(["config", "get", "launcher.agent"]),
        ]
        config = "good"
    elif kind == "account":
        steps = [
            step(["account", "add", "work", "--yes", "--key", "-"], KEY + "\n"),
            step(["account", "list", "--json"]),
            step(["account", "use", "work"]),
            step(["auth", "status", "--json"]),
            step(["account", "remove", "work", "--yes"]),
            step(["account", "list", "--json"]),
        ]
        config = "good"
    elif kind == "keys":
        steps = [
            step(["keys", "set", "--agent", "claude", "-"], KEY + "\n"),
            step(["auth", "status", "--json"]),
            step(["keys", "unset", "--agent", "claude"]),
            step(["auth", "status", "--json"]),
        ]
        config = "good"
    elif kind == "alias":
        steps = [
            step(["config", "set", "launcher.claude.haiku", "z-ai/glm-4.7"]),
            step(["config", "get", "launcher.claude.haiku"]),
            step(["config", "set", "launcher.claude.sonnet", "z-ai/glm-4.7"]),
            step(["config", "unset", "launcher.claude.haiku"]),
            step(["config", "get", "launcher.claude.sonnet"]),
        ]
        config = "good"
    elif kind == "model":
        steps = [
            step(["models", "use", "z-ai/glm-4.7"]),
            step(["config", "get", "--json"]),
            step(["models", "show", "z-ai/glm-4.7"]),
            step([tool, "--dry-run", "--model", "z-ai/glm-4.7"]),
        ]
        config = "good"
    elif kind == "launch":
        steps = [
            step([tool, "--model", "z-ai/glm-4.7", "hello"], agent={"name": tool, "mode": "ok"}),
            step(["config", "get", "--json"]),
            step([tool, "--dry-run", "--model", "z-ai/glm-4.7"], agent={"name": tool, "mode": "ok"}),
            step(["auth", "status", "--json"]),
        ]
        config = "good"
    elif kind == "preset":
        steps = [
            step(["presets", "create", "demo", "--model", "z-ai/glm-4.7,z-ai/glm-4.7", "--yes"]),
            step(["presets", "list", "--json"]),
            step(["presets", "show", "demo", "--json"]),
            step(["presets", "rm", "demo", "--yes"]),
        ]
        config = "good"
    else:
        # An old or missing file, rewritten by one command and read by the next.
        steps = [
            step(["config", "set", "launcher.agent", "qwen"]),
            step(["config", "get", "launcher.agent"]),
            step(["config", "get", "--json"]),
            step(["whoami", "--json"]),
        ]
        config = "old" if index % 2 == 0 else "missing"
    n = 3 + (index % 4)
    steps = steps[:n]
    for one in steps:
        one["argv"] = with_base(one["argv"], surface)
        one["config"] = config
    return {"i": index, "steps": steps, "config": config}


def write_config(home: Path, kind: str, base: str) -> None:
    """The throwaway config. `missing` writes nothing. The base URL is the fake gateway."""
    path = home / ".anyrouter" / "config.yaml"
    path.parent.mkdir(parents=True, exist_ok=True)
    (home / "note.txt").write_text("hello\n", encoding="utf-8")
    (home / "broken.yaml").write_text("{ this is not yaml\n:::\n", encoding="utf-8")
    (home / "doc.json").write_text('{"title":"Lock","steps":[1,2]}\n', encoding="utf-8")
    (home / "prompt.md").write_text("hello\n", encoding="utf-8")
    (home / "cases.jsonl").write_text('{"prompt":"p1"}\n{"prompt":"p2"}\n', encoding="utf-8")
    (home / "page.html").write_text("<p>hi</p>\n", encoding="utf-8")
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
            .replace("@FILE@", str(home / "note.txt"))
            .replace("@DOC@", str(home / "doc.json"))
            .replace("@PROMPT@", str(home / "prompt.md"))
            .replace("@JSONL@", str(home / "cases.jsonl"))
            .replace("@PAGE@", str(home / "page.html")))


class Recorder(BaseHTTPRequestHandler):
    """One fake gateway. The run id in the path buckets the request."""

    server_version = "anyr-diff"
    # Chunked bodies are only defined for HTTP/1.1. 1.0 makes the client treat
    # the chunk sizes as the body.
    protocol_version = "HTTP/1.1"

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
            mode = store["mode"].get(run, "good")
        self.reply(body, run, mode)

    def reply(self, body: bytes, run: str, mode: str) -> None:
        if mode != "good":
            self.reply_mode(body, run, mode)
            return
        self.reply_good(body)

    def reply_good(self, body: bytes) -> None:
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
        elif "/apps/" in path and path.rstrip("/").endswith("/schema"):
            payload = APP_SCHEMA
        elif "/apps/" in path and path.rstrip("/").endswith("/submissions"):
            status, payload = 201, APP_CREATED
        elif path.rstrip("/").endswith("/decisions"):
            payload = DECISION_BODY
        elif "/relay/devices" in path:
            payload = DEVICES
        elif path.rstrip("/").endswith("/health"):
            payload = OK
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
            self.write_quiet(data)

    def write_quiet(self, data: bytes) -> None:
        try:
            self.wfile.write(data)
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            return

    def send_bytes(self, status: int, data: bytes, content_type: str, extra: list[tuple[str, str]] | None = None) -> None:
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("X-Request-Id", "req_diff")
        self.send_header("Connection", "close")
        for name, value in extra or []:
            self.send_header(name, value)
        self.end_headers()
        if self.command != "HEAD":
            self.write_quiet(data)

    def reply_mode(self, body: bytes, run: str, mode: str) -> None:
        """One reply shape for this case. Both builds share it, because the case does."""
        query = self.path.split("?", 1)[1] if "?" in self.path else ""
        if "bounced=1" in query:
            # The 307 came back to this same gateway. Answer it, or it loops.
            self.reply_good(body)
            return
        if mode == "redirect":
            port = self.server.server_address[1]
            path = self.path.split("?", 1)[0]
            join = "&" if query else "?"
            location = f"http://127.0.0.1:{port}{path}{('?' + query) if query else ''}{join}bounced=1"
            self.send_response(307)
            self.send_header("Location", location)
            self.send_header("Content-Length", "0")
            self.send_header("Connection", "close")
            self.end_headers()
            return
        if mode == "gzip":
            accept = (self.headers.get("Accept-Encoding") or "").lower()
            if "gzip" not in accept:
                self.reply_good(body)
                return
            # Build the normal body, then compress it. The client asked for gzip.
            raw = self.good_payload(body)
            packed = gzip.compress(raw)
            self.send_bytes(200, packed, "application/json", [("Content-Encoding", "gzip")])
            return
        if mode == "chunked-cut":
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Transfer-Encoding", "chunked")
            self.send_header("Connection", "close")
            self.end_headers()
            if self.command != "HEAD":
                # A chunk, then the connection closes with no last chunk.
                self.write_quiet(b"5\r\nhello\r\n")
            return
        if mode.startswith("stream-"):
            self.reply_stream(mode)
            return
        if mode.startswith("200-"):
            data, content_type = shaped_body(mode)
            self.send_bytes(200, data, content_type)
            return
        status, style, retry = parse_status_mode(mode)
        data, content_type = error_body(style)
        extra = [("Retry-After", "1")] if retry else None
        self.send_bytes(status, data, content_type, extra)

    def good_payload(self, body: bytes) -> bytes:
        """The bytes reply_good would send, without writing them."""
        path = self.path.split("?", 1)[0]
        path = RUN_RE.sub("", path)
        if path.startswith("/v1/"):
            path = "/api" + path
        payload = OK
        if path.rstrip("/") in ("/api/v1/chat/completions", "/api/v1/completions") or path.endswith("/chat/completions"):
            if b'"stream":true' in body.replace(b" ", b"") or b'"stream": true' in body:
                payload = SSE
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
        elif "/apps/" in path and path.rstrip("/").endswith("/schema"):
            payload = APP_SCHEMA
        elif "/apps/" in path and path.rstrip("/").endswith("/submissions"):
            payload = APP_CREATED
        elif path.rstrip("/").endswith("/decisions"):
            payload = DECISION_BODY
        elif "/relay/devices" in path:
            payload = DEVICES
        elif path.rstrip("/").endswith("/health"):
            payload = OK
        return payload.encode()

    def reply_stream(self, mode: str) -> None:
        kind = mode.split("-", 1)[1]
        if kind == "nodone":
            text = 'data: {"id":"chatcmpl-diff","choices":[{"index":0,"delta":{"content":"ok"}}]}\n\n'
        elif kind == "errorevent":
            text = 'event: error\ndata: {"error":{"message":"boom"}}\n\n'
        elif kind == "crlf":
            text = 'data: {"id":"chatcmpl-diff","choices":[{"index":0,"delta":{"content":"ok"}}]}\r\n\r\ndata: [DONE]\r\n\r\n'
        elif kind == "comments":
            text = ': keep-alive\n\ndata: {"id":"chatcmpl-diff","choices":[{"index":0,"delta":{"content":"ok"}}]}\n\ndata: [DONE]\n\n'
        elif kind == "multidata":
            text = (
                'data: {"id":"chatcmpl-diff","choices":[{"index":0,"delta":{"content":"a"}}]}\n'
                'data: {"id":"chatcmpl-diff","choices":[{"index":0,"delta":{"content":"b"}}]}\n\n'
                "data: [DONE]\n\n"
            )
        else:
            text = ""
        if kind == "splitchar":
            first = b'data: {"id":"chatcmpl-diff","choices":[{"index":0,"delta":{"content":"o'
            second = b'k"}}]}\n\ndata: [DONE]\n\n'
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Transfer-Encoding", "chunked")
            self.send_header("Connection", "close")
            self.end_headers()
            if self.command != "HEAD":
                for part in (first, second):
                    self.write_quiet(f"{len(part):x}\r\n".encode())
                    self.write_quiet(part + b"\r\n")
                self.write_quiet(b"0\r\n\r\n")
            return
        self.send_bytes(200, text.encode(), "text/event-stream")


def error_body(style: str) -> tuple[bytes, str]:
    if style == "openai":
        payload = {"error": {"message": "nope", "type": "invalid_request_error", "param": None, "code": "nope"}}
        return json.dumps(payload).encode(), "application/json"
    if style == "anthropic":
        payload = {"type": "error", "error": {"type": "invalid_request_error", "message": "nope"}}
        return json.dumps(payload).encode(), "application/json"
    if style == "html":
        return b"<html><body><h1>nope</h1></body></html>", "text/html"
    if style == "empty":
        return b"", "application/json"
    payload = {"error": {"message": "nope", "type": "invalid_request", "code": "nope"}}
    return json.dumps(payload).encode(), "application/json"


def shaped_body(mode: str) -> tuple[bytes, str]:
    kind = mode.split("-", 1)[1]
    if kind == "empty":
        return b"", "application/json"
    if kind == "broken":
        return b"{", "application/json"
    if kind == "list":
        return b"[1, 2]", "application/json"
    if kind == "nulls":
        return b'{"data": null, "id": null, "object": null}', "application/json"
    if kind == "textnums":
        return b'{"data": {"balance": "12.5", "total_tokens": "3"}}', "application/json"
    if kind == "missing":
        return b"{}", "application/json"
    if kind == "huge":
        return b'{"data": {"balance": 1e309, "n": -999999999999999999}}', "application/json"
    if kind == "extra":
        return b'{"ok": true, "data": {"id": "diff"}, "unknown_field": {"a": 1}}', "application/json"
    # A name that contains a control character and an escape code, once parsed.
    return json.dumps({"data": [{"id": "bad\u0001name\u001b[31m", "name": "line\nbreak"}]}).encode(), "application/json"


def parse_status_mode(mode: str) -> tuple[int, str, bool]:
    retry = mode.endswith("-retry")
    text = mode[: -len("-retry")] if retry else mode
    status_text, style = text.split("-", 1)
    return int(status_text), style, retry


class Gateway(ThreadingHTTPServer):
    def server_bind(self) -> None:
        super().server_bind()
        self.server_name = "127.0.0.1"


def start_gateway() -> tuple[Gateway, int]:
    records: dict = {"lock": threading.Lock(), "by_run": {}, "mode": {}}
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
    # Tools by absolute path: the child's PATH is only this directory.
    script.write_text(
        "#!/bin/sh\n"
        "trace=\"$HOME/agent-trace.txt\"\n"
        "tmp=\"$HOME/agent-trace.tmp\"\n"
        "dump() {\n"
        "  if [ -f \"$1\" ]; then\n"
        "    printf 'file %s\\n' \"$1\"\n"
        "    /bin/cat \"$1\"\n"
        "    echo\n"
        "  fi\n"
        "}\n"
        "{\n"
        "  printf 'argv0 %s\\n' \"$0\"\n"
        "  printf 'argc %s\\n' \"$#\"\n"
        "  i=1\n"
        "  for a in \"$@\"; do\n"
        "    printf 'arg %s=%s\\n' \"$i\" \"$a\"\n"
        "    i=$((i + 1))\n"
        "    case \"$a\" in\n"
        "      --*=/*) dump \"${a#*=}\" ;;\n"
        "      /*) dump \"$a\" ;;\n"
        "    esac\n"
        "  done\n"
        "  echo stdin:\n"
        "  /bin/cat\n"
        "  echo env:\n"
        "  /usr/bin/env | /usr/bin/awk -F= 'BEGIN{OFS=\"=\"} $1!=\"_\" && $1!=\"SHLVL\" && $1!=\"PWD\" && $1!=\"OLDPWD\" {print}' | /usr/bin/sort\n"
        "  echo files:\n"
        "  /usr/bin/env | /usr/bin/awk -F= 'NF>1{print substr($0, index($0,\"=\")+1)}' | while IFS= read -r v; do\n"
        "    case \"$v\" in\n"
        "      /*) dump \"$v\" ;;\n"
        "    esac\n"
        "  done\n"
        "} > \"$tmp\"\n"
        "/bin/mv \"$tmp\" \"$trace\"\n"
        "mode=${ANYR_FAKE_MODE:-ok}\n"
        "case \"$mode\" in\n"
        "  exit:*) exit \"${mode#exit:}\" ;;\n"
        "  signal:*) kill -s \"${mode#signal:}\" $$ ;;\n"
        "esac\n"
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
    text = re.sub(r'("latency_ms"\s*:\s*)\d+', r"\1TIME", text)
    # An eval row times the call in a column of its own. 0ms and 1ms are the
    # same wait.
    text = re.sub(r"(?<=\t)\d+ms(?=\t)", "TIME", text)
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
        self.path_cache: dict = {}
        self.versions = [v for v in versions if v]
        self.timeout = timeout
        self.bins = [str(rust), str(blood)]

    def base_for(self, run: str) -> str:
        return f"http://127.0.0.1:{self.port}/api/r/{run}"

    def path_for(self, agent: dict) -> Path:
        """PATH for this case. `missing` drops the agent. `nox` leaves it, without the execute bit."""
        mode = agent.get("mode") or ""
        name = agent.get("name") or ""
        if mode not in ("missing", "nox") or not name:
            return self.fakes
        key = (mode, name)
        cached = self.path_cache.get(key)
        if cached:
            return cached
        dest = Path(tempfile.mkdtemp(prefix="anyr-diff-path-", dir=TMP))
        script = self.fakes / "fake-agent"
        for fake in FAKE_NAMES:
            if mode == "missing" and fake == name:
                continue
            target = dest / fake
            if mode == "nox" and fake == name:
                shutil.copy(script, target)
                target.chmod(0o644)
            else:
                os.symlink(script, target)
        self.path_cache[key] = dest
        return dest

    def execute(self, binary: Path, case: dict, run: str) -> dict:
        base = self.base_for(run)
        # The same path for both builds. A fresh copy, but the path string has
        # to match: lock files and caches are named by a hash of it.
        parent = Path(TMP) / f"anyr-diff-{run}"
        shutil.rmtree(parent, ignore_errors=True)
        home = parent / "home"
        home.mkdir(parents=True)
        try:
            return self.once(binary, case, run, home, init=True)
        finally:
            shutil.rmtree(parent, ignore_errors=True)

    def once(self, binary: Path, case: dict, run: str, home: Path, init: bool) -> dict:
        """One command in `home`. `init` writes the starting config; a sequence leaves it."""
        base = self.base_for(run)
        if init:
            write_config(home, case["config"], base)
        store = self.gateway.records  # type: ignore[attr-defined]
        with store["lock"]:
            store["mode"][run] = case.get("reply", "good")
        before = snapshot(home)
        # A missing config still has to name the fake gateway. The flag does
        # that when the command accepts it; otherwise the env does, which is
        # the same channel as ANYROUTER_BASE_URL in the config resolver.
        argv = [subst(a, base, home) for a in case["argv"]]
        if case["config"] == "missing" and case["base_via"] != "flag":
            pass
        env = {
            "PATH": str(self.path_for(case.get("agent") or {})),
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
        mode = (case.get("agent") or {}).get("mode") or ""
        if mode.startswith(("exit:", "signal:")):
            env["ANYR_FAKE_MODE"] = mode
        code, out, err = run_argv(binary, argv, case["stdin"].encode(), env, home, self.timeout)
        files = snapshot(home)
        reqs = take_records(self.gateway, run)
        return {"code": code, "out": out.decode("utf-8", "replace"),
                "err": err.decode("utf-8", "replace"), "files": files, "reqs": reqs,
                "home": str(home), "wrote": files != before}

    def diff_case(self, case: dict) -> dict | None:
        # One id for both builds. They run one after the other, and the gateway
        # hands the requests back at the end of each, so the buckets do not mix.
        # The base URL has to be the same: a cache file is keyed by it.
        run = f"{case['i']:08x}{self.port:04x}"
        rust = self.execute(self.rust, case, run)
        blood = self.execute(self.blood, case, run)
        return self.compare(case, rust, blood), rust_stats(case, rust)

    def play(self, binary: Path, seq: dict, run: str) -> tuple[list[dict], Path | None]:
        """Run every step in one home. Returns each result, and the home before the last step."""
        parent = Path(TMP) / f"anyr-diff-{run}"
        shutil.rmtree(parent, ignore_errors=True)
        home = parent / "home"
        home.mkdir(parents=True)
        tag = "rust" if Path(binary).resolve() == Path(self.rust).resolve() else "blood"
        saved = Path(TMP) / f"anyr-diff-save-{run}-{tag}"
        shutil.rmtree(saved, ignore_errors=True)
        results = []
        try:
            first = dict(seq["steps"][0])
            first["config"] = seq["config"]
            results.append(self.once(binary, first, run, home, init=True))
            for nth, one in enumerate(seq["steps"][1:], start=1):
                if nth == len(seq["steps"]) - 1:
                    shutil.copytree(home, saved)
                results.append(self.once(binary, one, run, home, init=False))
            return results, saved if saved.exists() else None
        finally:
            shutil.rmtree(parent, ignore_errors=True)

    def cross(self, saved: Path, step: dict, run: str) -> dict | None:
        """The same home, then the other build. Both must do the same thing."""
        parent = Path(TMP) / f"anyr-diff-{run}"

        def run_one(binary: Path) -> dict:
            shutil.rmtree(parent, ignore_errors=True)
            home = parent / "home"
            shutil.copytree(saved, home)
            try:
                return self.once(binary, step, run, home, init=False)
            finally:
                shutil.rmtree(parent, ignore_errors=True)

        rust = run_one(self.rust)
        blood = run_one(self.blood)
        return self.compare(step, rust, blood)

    def diff_sequence(self, seq: dict) -> list[dict]:
        run = f"s{seq['i']:08x}{self.port:04x}"
        rust_steps, rust_saved = self.play(self.rust, seq, run)
        blood_steps, blood_saved = self.play(self.blood, seq, run)
        found = []
        for nth, (rust, blood) in enumerate(zip(rust_steps, blood_steps)):
            case = dict(seq["steps"][nth])
            case["i"] = seq["i"]
            case["argv"] = ["seq", str(seq["i"]), str(nth), *case["argv"]]
            diff = self.compare(case, rust, blood)
            if diff:
                found.append(diff)
        last = seq["steps"][-1]
        for label, saved in (("r", rust_saved), ("b", blood_saved)):
            if saved is None:
                continue
            diff = self.cross(saved, last, run)
            shutil.rmtree(saved, ignore_errors=True)
            if diff:
                case = dict(last)
                case["i"] = seq["i"]
                case["argv"] = ["cross", label, str(seq["i"]), *last["argv"]]
                diff["case"] = case
                found.append(diff)
        return found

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
        found, _stats = runner.diff_case(trial_case)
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
        f"  config: {case['config']}  reply: {case.get('reply', 'good')}  stdin: {clip(repr(case['stdin']), 80)}",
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


def rust_stats(case: dict, rust: dict) -> dict:
    verb = ""
    for word in case["argv"]:
        if word and not word.startswith("-"):
            verb = word
            break
    paths = []
    for record in rust["reqs"]:
        path = record["path"].split("?", 1)[0]
        path = RUN_RE.sub("/api/r/RUN", path)
        paths.append(f"{record['method']} {path}")
    return {"code": rust["code"], "reqs": len(rust["reqs"]), "wrote": rust["wrote"],
            "verb": verb, "paths": paths}


def print_summary(cases: list[dict], stats: list[dict], surface: dict, elapsed: float) -> bool:
    """How the Rust build ended. Returns False when too few commands did any work."""
    codes: dict[str, int] = {}
    asked = 0
    wrote = 0
    either = 0
    paths: set[str] = set()
    past: set[str] = set()
    alias_of = surface.get("alias_of") or {}
    for row in stats:
        code = row["code"]
        label = "timeout" if code is None else str(code)
        codes[label] = codes.get(label, 0) + 1
        if row["reqs"]:
            asked += 1
        if row["wrote"]:
            wrote += 1
        if row["reqs"] or row["wrote"]:
            either += 1
        paths.update(row["paths"])
        canon = alias_of.get(row["verb"], row["verb"])
        if code not in (None, 2):
            past.add(canon)
    order = sorted(codes, key=lambda item: (item == "timeout", item))
    print("rust exits: " + " ".join(f"{label}={codes[label]}" for label in order))
    print(f"rust sent a request: {asked}/{len(cases)}")
    print(f"rust wrote a file: {wrote}/{len(cases)}")
    print(f"rust request or file: {either}/{len(cases)}")
    print(f"rust methods: {len(paths)}")
    for pair in sorted(paths):
        print(f"  {pair}")
    commands = [name for name in surface.get("commands") or [] if name not in BANNED_VERBS]
    never = [name for name in commands if name not in past]
    print("verbs that never got past a usage error: " + (", ".join(never) if never else "(none)"))
    print(f"{len(cases)} commands took {elapsed:.1f}s")
    if cases and either * 2 < len(cases):
        print("too few commands reached the gateway or wrote a file")
        return False
    return True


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
    parser.add_argument("--sequences", type=int, default=0,
                        help="also run this many 3 to 6 command sequences, including the cross-home check")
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
    stats = []

    def one(case: dict):
        found, row = runner.diff_case(case)
        with lock:
            done["n"] += 1
            if done["n"] % 100 == 0 or done["n"] == len(cases):
                print(f"compared {done['n']}/{len(cases)}", file=sys.stderr)
        return found, row

    try:
        started = time.perf_counter()
        with ThreadPoolExecutor(max(1, args.jobs)) as pool:
            for found, row in pool.map(one, cases):
                stats.append(row)
                if found:
                    diffs.append(found)
        elapsed = time.perf_counter() - started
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
        covered = print_summary(cases, stats, surface, elapsed)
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
        if args.sequences:
            seq_rng = Rng(args.seed + 9176)
            sequences = [make_sequence(i, seq_rng, surface) for i in range(args.sequences)]
            seq_diffs = []
            seq_done = {"n": 0}

            def one_seq(seq: dict):
                found = runner.diff_sequence(seq)
                with lock:
                    seq_done["n"] += 1
                    if seq_done["n"] % 100 == 0 or seq_done["n"] == len(sequences):
                        print(f"sequences {seq_done['n']}/{len(sequences)}", file=sys.stderr)
                return found

            seq_started = time.perf_counter()
            with ThreadPoolExecutor(max(1, args.jobs)) as pool:
                for found in pool.map(one_seq, sequences):
                    seq_diffs.extend(found)
            seq_elapsed = time.perf_counter() - seq_started
            seq_groups: dict[str, dict] = {}
            for found in seq_diffs:
                group = seq_groups.get(found["cause"])
                if group is None:
                    seq_groups[found["cause"]] = {**found, "count": 1, "seed": args.seed, "ran": args.sequences}
                else:
                    group["count"] += 1
            seq_ordered = sorted(seq_groups.values(), key=lambda g: (-g["count"], g["case"]["i"]))
            for group in seq_ordered:
                print(render_group(group, len(sequences)))
                print()
            print(f"{len(seq_diffs)} sequence differences in {len(seq_ordered)} causes "
                  f"({len(sequences)} sequences, seed {args.seed}, {seq_elapsed:.1f}s)")
            if seq_ordered:
                ordered = seq_ordered
        if ordered or not covered:
            sys.exit(1)
    finally:
        gateway.shutdown()
        gateway.server_close()
        proxy_sock.close()
        shutil.rmtree(fakes, ignore_errors=True)


if __name__ == "__main__":
    main()
