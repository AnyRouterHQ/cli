#!/usr/bin/env python3
"""Build, test, bench and compare the implementations in compare/langs.json.

Standard library only. Run `run.py <command> --help` for the options.
"""
from __future__ import annotations

import base64
import argparse
import datetime
import json
import math
import os
import platform
import re
import statistics
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
COMPARE = ROOT / "compare"
NOT_BINARY = COMPARE / "not-binary-tests.json"
PARITY = COMPARE / "parity.json"
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
# On macOS /tmp is a link, and Blood reports the path behind it.
TMP = os.path.realpath(tempfile.gettempdir() if WINDOWS else "/tmp")
# Variables a test run inherits. Everything else (keys, tokens, ANYR*, agent
# settings) is dropped, so a run does not depend on the shell that started it.
KEEP_ENV = ("PATH", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "USER", "LOGNAME", "SHELL",
            "CI", "ANYR_PTY_REQUIRE_SHELLS", "ANYR_TEST_IMPL",
            # Windows programs do not start, or find no shell, without these.
            "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "PATHEXT", "PROGRAMFILES",
            "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS")


def die(message: str) -> None:
    sys.exit(f"run.py: {message}")


def load_langs() -> dict:
    return {lang["id"]: lang for lang in json.loads((COMPARE / "langs.json").read_text())}


def get_lang(name: str) -> dict:
    langs = load_langs()
    if name not in langs:
        die(f"unknown language {name!r}; known: {', '.join(langs)}")
    return langs[name]


def write_json(path: Path, data: object) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2) + "\n")


def strip_debug(path: Path) -> None:
    if WINDOWS:
        return  # the debug info is in a .pdb beside the program
    flag = "-S" if sys.platform == "darwin" else "--strip-debug"
    subprocess.run(["strip", flag, str(path)], check=True)


def codesign(path: Path) -> None:
    if sys.platform == "darwin":
        subprocess.run(["codesign", "--force", "--sign", "-", str(path)], check=True)


# ---------------------------------------------------------------- prepare

# A test file that reaches the binary through env! or the shared runner.
USES_BINARY = re.compile(r"CARGO_BIN_EXE_anyr|common::(run\b|run_with_env|\{[^}]*\brun)")


def cargo_test_artifacts() -> tuple[str, list[dict]]:
    """Build the tests; return the baked binary path and the test targets."""
    cmd = ["cargo", "test", "--locked", "--no-run", "--message-format=json"]
    out = subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True).stdout
    binary, tests = None, []
    for line in out.splitlines():
        msg = json.loads(line)
        if msg.get("reason") != "compiler-artifact" or not msg.get("executable"):
            continue
        kind = msg["target"]["kind"]
        if kind == ["test"]:
            tests.append(msg)
        elif kind == ["bin"] and msg["target"]["name"] == "anyr" and not msg["profile"]["test"]:
            binary = msg["executable"]
    if not binary or not tests:
        die("cargo test --no-run reported no anyr binary or no test executables")
    return binary, tests


def prepare(out: Path) -> None:
    """Copy the integration test executables into `out`, with a manifest."""
    binary, tests = cargo_test_artifacts()
    out.mkdir(parents=True, exist_ok=True)
    entries = []
    for msg in sorted(tests, key=lambda m: m["target"]["name"]):
        name, source = msg["target"]["name"], Path(msg["target"]["src_path"])
        exe = out / (name + EXE)
        shutil.copyfile(msg["executable"], exe)
        exe.chmod(0o755)
        strip_debug(exe)
        codesign(exe)
        uses = bool(USES_BINARY.search(source.read_text()))
        baked = binary.encode() in exe.read_bytes()
        # Whole files of tests are compiled out on Windows.
        if uses and not baked and not WINDOWS:
            die(f"{name} uses the anyr binary but its executable does not hold {binary}")
        entries.append({"name": name, "source": str(source.relative_to(ROOT)), "patch": baked})
    if not any(entry["patch"] for entry in entries):
        die(f"no test executable holds {binary}")
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, stdout=subprocess.PIPE,
                            text=True).stdout.strip()
    write_json(out / "manifest.json",
               {"binary": binary, "root": str(ROOT), "commit": commit, "tests": entries})
    print(f"prepared {len(entries)} test executables in {out}")


# ---------------------------------------------------------------- test

def same_length_path(baked: str) -> Path:
    """A new /tmp/anyr-<random>/anyr exactly as long as `baked`."""
    head, tail = "/tmp/anyr-", "/anyr"
    if WINDOWS:
        head, tail = Path(baked).drive + "\\anyr-", "\\anyr.exe"
    size = len(baked) - len(head) - len(tail)
    if size < 6:
        die(f"baked path {baked} is too short to replace")
    token = (secrets.token_hex(8) + "_" * size)[:min(size, 200)]
    if len(token) != size:
        die(f"baked path {baked} is too long to replace")
    return Path(head + token + tail)


def patch_copy(source: Path, dest: Path, old: str, new: str) -> None:
    data = source.read_bytes()
    dest.write_bytes(data.replace(old.encode(), new.encode()))
    dest.chmod(0o755)
    codesign(dest)


def test_env(home: Path, manifest_dir: str) -> dict:
    env = {k: os.environ[k] for k in KEEP_ENV if k in os.environ}
    # Drop PATH entries under the real home: installed agents would change results.
    real_home = os.path.expanduser("~") + os.sep
    env["PATH"] = os.pathsep.join(p for p in env.get("PATH", "").split(os.pathsep)
                                  if not p.startswith(real_home))
    env.update(HOME=str(home), USERPROFILE=str(home), ANYROUTER_HOME=str(home / ".anyrouter"),
               TMPDIR=str(home.parent), ANYR_NO_UPDATE="1", CARGO_MANIFEST_DIR=manifest_dir)
    if WINDOWS:
        env.update(TEMP=str(home.parent), TMP=str(home.parent),
                   APPDATA=str(home / "AppData" / "Roaming"),
                   LOCALAPPDATA=str(home / "AppData" / "Local"))
    return env


def run_process(argv: list[str], env: dict, cwd: str, log: Path, timeout: float) -> int | None:
    """Run in its own process group; None on timeout. The group is always killed."""
    with open(log, "wb") as out:
        proc = subprocess.Popen(argv, env=env, cwd=cwd, stdin=subprocess.DEVNULL, stdout=out,
                                stderr=subprocess.STDOUT, start_new_session=True)
        try:
            return proc.wait(timeout)
        except subprocess.TimeoutExpired:
            return None
        finally:
            if WINDOWS:
                subprocess.run(["taskkill", "/T", "/F", "/PID", str(proc.pid)],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            else:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except (ProcessLookupError, PermissionError):
                    pass
            proc.wait()


def list_tests(exe: Path, env: dict, cwd: str) -> list[tuple[str, bool]]:
    """(test name, ignored) for every test in `exe`."""
    def names(*extra: str) -> list[str]:
        out = subprocess.run([str(exe), "--list", "--format", "terse", *extra], env=env, cwd=cwd,
                             check=True, stdout=subprocess.PIPE, text=True, timeout=60).stdout
        return [line[:-len(": test")] for line in out.splitlines() if line.endswith(": test")]
    ignored = set(names("--ignored"))
    return [(name, name in ignored) for name in names()]


def run_one(job: tuple, manifest_dir: str, timeout: float) -> dict:
    exe, suite, name = job
    with tempfile.TemporaryDirectory(prefix="anyr-t-", dir=TMP,
                                     ignore_cleanup_errors=True) as tmp:
        home = Path(tmp) / "home"
        home.mkdir()
        log = Path(tmp) / "log"
        code = run_process([str(exe), "--exact", name, "--test-threads=1", "--nocapture"],
                           test_env(home, manifest_dir), manifest_dir, log, timeout)
        output = log.read_bytes().decode(errors="replace")
    if code is None:
        status = "timeout"
    elif code == 0 and "test result: ok. 1 passed" in output:
        status = "pass"
    else:
        status = "fail"
    result = {"id": f"{suite}::{name}", "status": status}
    if status != "pass":
        result["output"] = output[-3000:]
    return result


def run_suite(binary: Path, exes: Path, work: Path, only: set, jobs: int,
              timeout: float) -> list[dict]:
    """Run the prepared tests against `binary`; one result per test."""
    manifest = json.loads((exes / "manifest.json").read_text())
    baked, manifest_dir = manifest["binary"], manifest["root"]
    wanted = [t for t in manifest["tests"] if not only or t["name"] in only]
    unknown = only - {t["name"] for t in manifest["tests"]}
    if unknown:
        die(f"no test executable named {', '.join(sorted(unknown))}")
    target = same_length_path(baked)
    work.mkdir(parents=True, exist_ok=True)
    try:
        target.parent.mkdir(mode=0o700)
        # A copy, not a symlink: the binary may be rebuilt during the run.
        shutil.copyfile(binary, target)
        target.chmod(0o755)
        codesign(target)
        queue, results = [], []
        for test in wanted:
            exe = exes / (test["name"] + EXE)
            if test["patch"]:
                exe = work / exe.name
                patch_copy(exes / exe.name, exe, baked, str(target))
            with tempfile.TemporaryDirectory(prefix="anyr-t-", dir=TMP) as tmp:
                listed = list_tests(exe, test_env(Path(tmp) / "home", manifest_dir), manifest_dir)
            for name, ignored in listed:
                if ignored:
                    results.append({"id": f"{test['name']}::{name}", "status": "ignored"})
                else:
                    queue.append((exe, test["name"], name))
        with ThreadPoolExecutor(jobs) as pool:
            results += pool.map(lambda job: run_one(job, manifest_dir, timeout), queue)
    finally:
        shutil.rmtree(target.parent, ignore_errors=True)
        for test in wanted:
            (work / (test["name"] + EXE)).unlink(missing_ok=True)
    return sorted(results, key=lambda r: r["id"])


def score(lang_id: str, results: list[dict], not_binary: set) -> dict:
    ran = [r for r in results if r["status"] != "ignored"]
    applicable = [r for r in ran if r["id"] not in not_binary]
    failed = [r for r in applicable if r["status"] != "pass"]
    suites: dict = {}
    for r in applicable:
        suite = suites.setdefault(r["id"].split("::")[0], {"passed": 0, "applicable": 0})
        suite["applicable"] += 1
        suite["passed"] += r["status"] == "pass"
    return {"kind": "test", "lang": lang_id, "total": len(results),
            "ignored": len(results) - len(ran), "not_binary": len(ran) - len(applicable),
            "applicable": len(applicable), "passed": len(applicable) - len(failed), "suites": suites,
            "failed": [{"id": r["id"], "status": r["status"], "output": r["output"]}
                       for r in failed]}


def stub_binary(dest: Path) -> Path:
    """The control: prints nothing, exits 97."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    if WINDOWS:
        source = dest.with_suffix(".rs")
        source.write_text("fn main() { std::process::exit(97) }\n")
        subprocess.run(["rustc", "-o", str(dest), str(source)], check=True)
        return dest
    dest.write_text("#!/bin/sh\nexit 97\n")
    dest.chmod(0o755)
    return dest


def check_parity(lang: dict, record: dict) -> None:
    if lang["status"] == "shipping" and record["passed"] != record["applicable"]:
        die(f"{lang['id']} must pass every applicable test: "
            f"{record['passed']}/{record['applicable']}")
    # A fixed number per system, as each compiles its own set of tests. Never
    # taken from the run itself: a run that lost tests must fail.
    expected = json.loads(PARITY.read_text()).get(lang["id"], {}).get(sys.platform)
    if expected is None:
        die(f"compare/parity.json has no number for {lang['id']} on {sys.platform}")
    if record["passed"] < expected:
        die(f"parity dropped: {lang['id']} passes {record['passed']}, "
            f"compare/parity.json expects {expected}")
    if record["passed"] > expected:
        print(f"parity rose: raise {lang['id']} on {sys.platform} in compare/parity.json to {record['passed']}")


def pretend_agent() -> None:
    """Build the stand-in agent the tests copy (tests/common/pretend.rs). A test
    cannot: its PATH and home hold no rustc."""
    out = ROOT / "target" / ("anyr-pretend" + EXE)
    subprocess.run(["rustc", "--edition=2021", "-O", "-Cstrip=symbols", "-o", str(out),
                    str(ROOT / "tests" / "common" / "pretend_agent.rs")], check=True)


def cmd_test(args: argparse.Namespace) -> None:
    lang = None if args.control else get_lang(args.lang or die("test needs a language"))
    label = "control" if args.control else lang["id"]
    name = args.name or f"{label}-{os.getpid()}"
    work = ROOT / "target" / "conformance" / name
    only = {n for n in (args.only or "").split(",") if n}
    if args.control:
        binary = stub_binary(work / ("stub" + EXE))
    else:
        if not (args.bin or lang["test_bin"]):
            die(f"{lang['id']} has no binary")
        binary = Path(args.bin) if args.bin else ROOT / (lang["test_bin"] + EXE)
    if not binary.is_file():
        die(f"no binary at {binary}; build it first or pass --bin")
    exes = args.exes or os.environ.get("ANYR_TEST_EXES")
    if exes:
        exes = Path(exes).resolve()
    else:
        exes = work / "exes"
        prepare(exes)
    if not (exes / "manifest.json").is_file():
        die(f"{exes} has no manifest.json; make it with `run.py prepare --out {exes}`")
    # The updater tests serve each build its own release file names.
    os.environ["ANYR_TEST_IMPL"] = label
    pretend_agent()
    try:
        results = run_suite(binary.resolve(), exes, work, only, args.jobs, args.timeout)
    finally:
        # 136 MB a run: only a folder the caller prepared is worth keeping.
        if exes == work / "exes":
            shutil.rmtree(exes, ignore_errors=True)
    if args.control:
        passing = [r["id"] for r in results if r["status"] == "pass"]
        ran = sum(r["status"] != "ignored" for r in results)
        print(f"control: {len(passing)} of {ran} tests pass without a real binary")
        if not only:
            write_json(NOT_BINARY, {"generated_by": "compare/run.py test --control",
                                    "tests": passing})
        return
    if not NOT_BINARY.is_file():
        die("compare/not-binary-tests.json is missing; run `run.py test --control` first")
    record = score(lang["id"], results, set(json.loads(NOT_BINARY.read_text())["tests"]))
    for failure in record["failed"]:
        print(f"{failure['status'].upper():8}{failure['id']}")
        print("".join(f"        {line[:300]}\n" for line in (failure["output"] or "").splitlines()[-15:]), end="")
    print(f"{lang['id']}: {record['passed']}/{record['applicable']} applicable tests pass "
          f"({record['not_binary']} do not use the binary, {record['ignored']} ignored)")
    write_json(Path(args.out) if args.out else work / "test.json", record)
    if args.check_parity:
        check_parity(lang, record)


# ---------------------------------------------------------------- build

def cpu_name() -> str:
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    if sys.platform == "darwin":
        return command_line(["sysctl", "-n", "machdep.cpu.brand_string"], ROOT)
    return platform.processor() or platform.machine()


def machine() -> dict:
    return {"os": f"{platform.system()} {platform.machine()}", "cpu": cpu_name(),
            "cores": os.cpu_count()}


def command_line(argv: list[str], cwd: Path) -> str:
    """First line of a command's output, or "unknown"."""
    try:
        out = subprocess.run(argv, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True, check=True).stdout
    except (OSError, subprocess.CalledProcessError):
        return "unknown"
    return out.strip().splitlines()[0] if out.strip() else "unknown"


def measured_run(command: str, cwd: Path, env: dict) -> dict:
    """Wall time, CPU time and peak RSS of a command and its children."""
    start = time.perf_counter()
    proc = subprocess.Popen(command, shell=True, cwd=cwd, env=env)
    cpu_ms = rss = None
    if hasattr(os, "wait4"):
        _, status, usage = os.wait4(proc.pid, 0)
        proc.returncode = os.waitstatus_to_exitcode(status)
        cpu_ms = round((usage.ru_utime + usage.ru_stime) * 1000)
        # The largest single process of the build, not the sum.
        rss = usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024)
    else:
        proc.wait()
    if proc.returncode != 0:
        die(f"`{command}` failed with exit {proc.returncode}")
    return {"wall_ms": round((time.perf_counter() - start) * 1000), "cpu_ms": cpu_ms,
            "peak_rss_bytes": rss}


def copy_sources(dest: Path) -> None:
    """The working tree without ignored files, so a build starts from nothing."""
    out = subprocess.run(["git", "ls-files", "-z", "-co", "--exclude-standard"], cwd=ROOT,
                         check=True, stdout=subprocess.PIPE).stdout
    for name in out.decode().split("\0"):
        if name and (ROOT / name).is_file():
            (dest / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, dest / name)


def find_target(lang: dict, name: str | None) -> dict:
    if not name:
        return {}
    for target in lang["targets"]:
        if target["target"] == name:
            return target
    die(f"{lang['id']} has no target {name}")


def check_glibc(binary: Path) -> None:
    """A build on a newer system than users have starts there and nowhere else."""
    newest = max((tuple(map(int, v)) for v in
                  re.findall(rb"GLIBC_(\d+)\.(\d+)", binary.read_bytes())), default=(0, 0))
    baseline = re.search(r'^GLIBC_BASELINE="(\d+)\.(\d+)"', (ROOT / "setup.sh").read_text(), re.M)
    if newest > tuple(map(int, baseline.groups())):
        die(f"{binary.name} needs glibc {newest[0]}.{newest[1]}, setup.sh promises {'.'.join(baseline.groups())}")


HELP_LINE = b"point any coding agent at AnyRouter"


def cmd_build(args: argparse.Namespace) -> None:
    lang = get_lang(args.lang)
    if not lang["build"]:
        die(f"{lang['id']} has nothing to build")
    target = find_target(lang, args.target)
    values = {"triple": target.get("triple", ""),
              "exe": ".exe" if target.get("target", "").startswith("windows") else ""}
    cross = target.get("cross", False)
    command = (lang["build_target"] if cross else lang["build"]).format(**values)
    bin_rel = (lang["bin_target"] if cross else lang["bin"]).format(**values)
    if os.name == "nt" and not bin_rel.endswith(".exe"):
        bin_rel += ".exe"
    with tempfile.TemporaryDirectory(prefix="anyr-build-", ignore_cleanup_errors=True) as tmp:
        scratch = Path(tmp)
        src = scratch / "src"
        copy_sources(src)
        env = dict(os.environ)
        env.pop("CARGO_TARGET_DIR", None)
        env.update(lang["env"])
        env.update(target.get("env", {}))
        env.update({k: v.format(scratch=scratch) for k, v in lang["scratch_env"].items()})
        cwd = src / lang["cwd"]
        if lang["fetch"]:
            # Blood's version comes from Cargo.toml, which a release bumps on its own.
            fetch = lang["fetch"].replace("{python}", f'"{sys.executable}"')
            subprocess.run(fetch, shell=True, cwd=cwd, env=env, check=True)
        clean = measured_run(command, cwd, env)
        # A real edit: Blood skips the work when only a comment changed.
        probed = src / lang["touch"]
        original = probed.read_bytes()
        changed = original.replace(HELP_LINE, HELP_LINE + b"!", 1)
        if changed == original:
            die(f"{lang['touch']} does not hold the help line to edit")
        probed.write_bytes(changed)
        edit = measured_run(command, cwd, env)
        # The probe must not stay in the published binary. A plain write gives a
        # new mtime, so cargo sees the change back.
        probed.write_bytes(original)
        measured_run(command, cwd, env)
        dest = ROOT / bin_rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src / bin_rel, dest)
    if os.name != "nt":
        subprocess.run(["strip", str(dest)], check=False)
        codesign(dest)
    if target.get("triple", "").endswith("-linux-gnu"):
        check_glibc(dest)
    if args.dist:
        if not target:
            die("--dist needs --target: the asset name comes from the target")
        dist = Path(args.dist)
        dist.mkdir(parents=True, exist_ok=True)
        shutil.copy2(dest, dist / target["asset"])
    record = {"kind": "build", "lang": lang["id"], "target": args.target or "local",
              "clean": clean, "edit": edit, "bytes": dest.stat().st_size,
              "compiler": command_line(lang["version_cmd"].split(), ROOT), "command": command,
              **machine()}
    write_json(Path(args.out) if args.out else
               ROOT / "target" / "compare" / "results" / f"build-{lang['id']}-{record['target']}.json",
               record)
    print(json.dumps(record, indent=2))
    print(f"binary: {dest}")


def cmd_matrix(args: argparse.Namespace) -> None:
    """GitHub Actions outputs: every build target, and every language with a binary.

    A pull request builds nothing for macOS here: its macOS tests build both
    languages already, and those machines are scarce. A release copies the files
    of the shipping language, which release-binaries has just built."""
    langs = [lang for lang in load_langs().values()
             if lang["build"] and not (args.released and lang["status"] in ("partial", "shipping"))]
    build = [{"lang": lang["id"], "experimental": lang["status"] != "shipping",
              **{k: t[k] for k in ("target", "triple", "runner", "asset", "blocking", "run")}}
             for lang in langs for t in lang["targets"]
             if not (args.pull_request and "darwin" in t["triple"])]
    print(f"build={json.dumps(build)}")
    print(f"langs={json.dumps([lang['id'] for lang in langs])}")


# ---------------------------------------------------------------- bench

API_KEY = "sk-ar-v1-benchbenchbenchbenchbench0000"
MGMT_KEY = "ak_benchbenchbenchbenchbench0000"
BENCH_COMMANDS = (["--version"], ["--help"], ["schema"], ["account", "--json"],
                  ["claude", "--dry-run", "--json"], ["whoami", "--json"],
                  ["keys", "list", "--json"], ["usage", "--json"], ["logs", "--json"],
                  ["credits", "--json"], ["stats", "--json"])
# A gateway that waits before each answer. Kept out of `commands`, so the speed
# score and its history stay the 11 above.
DELAYED_COMMANDS = (["claude", "--model", "owner/slow"], ["claude", "--preset", "hello"],
                    ["whoami"], ["opencode"])


def start_mock(work: Path, env: dict) -> tuple[subprocess.Popen, int]:
    port_file = work / "port"
    with open(work / "mock.log", "wb") as log:
        proc = subprocess.Popen([sys.executable, str(ROOT / "scripts" / "smoke_mock.py"),
                                 str(port_file)], env=env, stdout=log, stderr=log)
    for _ in range(200):
        if port_file.exists() and port_file.read_text():
            return proc, int(port_file.read_text())
        if proc.poll() is not None:
            break
        time.sleep(0.1)
    proc.kill()
    die("the mock API did not start")


def timed(argv: list[str], env: dict, cwd: str) -> tuple[float, int]:
    """Wall time in ms and exit code of one command."""
    start = time.perf_counter()
    proc = subprocess.Popen(argv, env=env, cwd=cwd, stdin=subprocess.DEVNULL,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    # A wait with a timeout polls with growing sleeps (1, 2, 4, 8 ms), which would
    # round every sample up to a step. Block, and let a timer kill a hang.
    guard = threading.Timer(30, proc.kill)
    guard.start()
    code = proc.wait()
    elapsed = (time.perf_counter() - start) * 1000
    guard.cancel()
    return elapsed, code


def peak_rss(argv: list[str], env: dict, work: Path) -> int | None:
    """Via /usr/bin/time: a child of Python would inherit Python's own peak."""
    if not os.path.exists("/usr/bin/time"):
        return None
    log = work / "rss"
    flags = ["-l"] if sys.platform == "darwin" else ["-f", "%M"]
    with open(log, "wb") as err:
        subprocess.run(["/usr/bin/time", *flags, *argv], env=env, cwd=work, stderr=err,
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, timeout=60)
    text = log.read_text(errors="replace")
    if sys.platform == "darwin":
        found = re.search(r"(\d+)\s+maximum resident set size", text)
        return int(found.group(1)) if found else None
    lines = text.split()
    return int(lines[-1]) * 1024 if lines and lines[-1].isdigit() else None


def summarize(samples: list[float], rss: list) -> dict:
    ordered = sorted(samples)
    p95 = ordered[max(0, math.ceil(0.95 * len(ordered)) - 1)]
    known = [r for r in rss if r]
    return {"median_ms": round(statistics.median(ordered), 2), "min_ms": round(ordered[0], 2),
            "p95_ms": round(p95, 2),
            "peak_rss_bytes": int(statistics.median(known)) if known else None}


def bench_commands(bins: dict, env: dict, work: Path, rounds: int,
                   commands: tuple = BENCH_COMMANDS) -> list[dict]:
    rows, live = [], []
    for command in commands:
        codes = {lang: timed([path, *command], env, str(work))[1] for lang, path in bins.items()}
        row = {"command": " ".join(command)}
        rows.append(row)
        failed = [f"{lang} exits {code}" for lang, code in codes.items() if code != 0]
        if failed:
            row["skipped"] = ", ".join(failed)
        else:
            live.append((row, command))
    samples = {(row["command"], lang): [] for row, _ in live for lang in bins}
    rss = {key: [] for key in samples}
    for number in range(rounds):
        # Alternate who goes first, so neither side always runs on a warm cache.
        order = list(bins) if number % 2 == 0 else list(bins)[::-1]
        for row, command in live:
            for lang in order:
                ms, code = timed([bins[lang], *command], env, str(work))
                if code != 0:
                    die(f"{lang} `{row['command']}` exited {code} in round {number}")
                samples[(row["command"], lang)].append(ms)
                if number < 3:
                    rss[(row["command"], lang)].append(
                        peak_rss([bins[lang], *command], env, work))
    first, second = bins
    for row, _ in live:
        for lang in bins:
            row[lang] = summarize(samples[(row["command"], lang)], rss[(row["command"], lang)])
        row["ratio"] = round(row[second]["median_ms"] / row[first]["median_ms"], 2)
    return rows


def cmd_bench(args: argparse.Namespace) -> None:
    bins = {}
    for name, override in ((args.a, args.bin_a), (args.b, args.bin_b)):
        lang = get_lang(name)
        path = Path(override) if override else ROOT / (lang["bin"] or "none")
        if not path.is_file():
            die(f"no {name} binary at {path}")
        bins[name] = str(path.resolve())
    if len(bins) != 2:
        die("bench needs two different languages")
    with tempfile.TemporaryDirectory(prefix="anyr-bench-") as tmp:
        work = Path(tmp)
        env = test_env(work / "home", str(ROOT))
        env.update(TMPDIR=tmp, ANYR_NO_CATALOG="1", ANYR_TELEMETRY="0", ANYR_NO_TELEMETRY="1",
                   DO_NOT_TRACK="1", NO_COLOR="1")
        config = work / "home" / ".anyrouter"
        config.mkdir(parents=True)
        # The mock gets the real environment: a python shim may read HOME.
        mock, port = start_mock(work, dict(os.environ))
        try:
            (config / "config.yaml").write_text(
                f"active_profile: default\nprofiles:\n  default:\n    api_key: {API_KEY}\n"
                f"    base_url: http://127.0.0.1:{port}/api\n    management_key: {MGMT_KEY}\n")
            rows = bench_commands(bins, env, work, args.rounds)
            delayed = delayed_commands(bins, env, work, config, args.rounds)
        finally:
            mock.kill()
            mock.wait()
    record = {"kind": "bench", "langs": list(bins), "rounds": args.rounds, "commands": rows,
              "delayed": delayed, **machine()}
    write_json(Path(args.out) if args.out else
               ROOT / "target" / "compare" / "results" / "bench.json", record)
    print("\n".join(bench_table(record)))


# ---------------------------------------------------------------- report

def count_loc(lang: dict) -> int:
    """Non-blank lines of the sources without unit tests; comments count."""
    files = {p for pattern in lang["sources"] for p in ROOT.glob(pattern) if p.is_file()}
    files -= {p for pattern in lang["exclude"] for p in ROOT.glob(pattern)}
    # Rust keeps unit tests inside the source file; other languages exclude theirs above.
    tests = re.compile(r"^#\[cfg\((?:test|all\(test\b.*)\)\]\n(?:#\[.*\]\n)*(?:pub(?:\(\w+\))? )?mod \w+ \{\n.*?^\}\n", re.M | re.S)
    return sum(1 for f in files for line in tests.sub("", f.read_text(errors="replace")).splitlines()
               if line.strip())


def mib(n: int | None) -> str:
    return "-" if n is None else f"{n / 1048576:.2f} MiB"


def seconds(ms: int | None) -> str:
    return "-" if ms is None else f"{ms / 1000:.1f} s"


def table(head: list[str], rows: list[list]) -> list[str]:
    return ["| " + " | ".join(head) + " |", "|" + " --- |" * len(head),
            *("| " + " | ".join(str(c) for c in row) + " |" for row in rows)]


def command_rows(bench: dict, commands: list[dict]) -> tuple[list[list], list[str]]:
    first, second = bench["langs"]
    rows, skipped = [], []
    for row in commands:
        if "skipped" in row:
            skipped.append(f"- `{row['command']}` skipped: {row['skipped']}")
            continue
        a, b = row[first], row[second]
        rows.append([f"`{row['command']}`", f"{a['median_ms']} / {a['p95_ms']}",
                     f"{b['median_ms']} / {b['p95_ms']}", f"{row['ratio']}x",
                     mib(a["peak_rss_bytes"]), mib(b["peak_rss_bytes"])])
    return rows, skipped


def bench_head(bench: dict) -> list[str]:
    first, second = bench["langs"]
    return ["Command", f"{first} median / p95 ms", f"{second} median / p95 ms",
            f"{second}/{first}", f"{first} RSS", f"{second} RSS"]


def bench_table(bench: dict) -> list[str]:
    rows, skipped = command_rows(bench, bench["commands"])
    lines = [f"{bench['rounds']} interleaved rounds on {bench['cpu']}. Runner times are noisy: "
             "read the ratio.", ""]
    if rows:
        lines += table(bench_head(bench), rows) + [""]
    lines += skipped
    # Absent on a record from before this table existed.
    delayed = bench.get("delayed") or []
    if delayed:
        extra, missed = command_rows(bench, delayed)
        lines += ["", "Lookups against a gateway that waits 50 ms. Not part of the speed score.", ""]
        if extra:
            lines += table(bench_head(bench), extra) + [""]
        lines += missed
    return lines


def delayed_commands(bins: dict, env: dict, work: Path, config: Path, rounds: int) -> list[dict]:
    """The four launches, on a gateway that waits 50 ms. Not part of `commands`."""
    if WINDOWS:
        return []
    bindir = work / "bin"
    bindir.mkdir()
    for name in ("claude", "opencode"):
        path = bindir / name
        path.write_text("#!/bin/sh\nexit 0\n")
        path.chmod(0o755)
    slow = work / "slow"
    slow.mkdir()
    mock_env = dict(os.environ)
    mock_env["SMOKE_DELAY_MS"] = "50"
    mock_env["SMOKE_LAUNCH"] = "1"
    mock, port = start_mock(slow, mock_env)
    try:
        (config / "config.yaml").write_text(
            f"active_profile: default\nprofiles:\n  default:\n    api_key: {API_KEY}\n"
            f"    base_url: http://127.0.0.1:{port}/api\n    management_key: {MGMT_KEY}\n")
        run_env = dict(env)
        run_env.pop("ANYR_NO_CATALOG", None)
        run_env["PATH"] = str(bindir) + os.pathsep + run_env.get("PATH", "")
        return bench_commands(bins, run_env, work, rounds, DELAYED_COMMANDS)
    finally:
        mock.kill()
        mock.wait()


def markdown(record: dict) -> str:
    langs = record["langs"]
    summary, builds = [], []
    for lang_id, lang in langs.items():
        test = lang.get("test")
        # A local run has one "local" build instead of named targets.
        builds_of = lang["builds"]
        size = (builds_of.get("linux-x86_64") or builds_of.get("local") or {}).get("bytes")
        passed = f"{test['passed']}/{test['applicable']}" if test else "-"
        summary.append([lang["name"], lang["status"], mib(size), passed, lang["loc"],
                        lang["notes"]])
        for target, b in sorted(lang["builds"].items()):
            builds.append([lang["name"], target, mib(b["bytes"]), seconds(b["clean"]["wall_ms"]),
                           seconds(b["clean"]["cpu_ms"]), seconds(b.get("edit", {}).get("wall_ms")),
                           mib(b["clean"]["peak_rss_bytes"]), b["compiler"]])
    lines = ["## anyr by language", "", f"Commit {record['commit'][:9]}, {record['date']}.", "",
             "Size is next to parity on purpose: a smaller binary that does less is not a win.",
             "Size is the stripped linux x86_64 release binary. Tests are the Rust integration",
             "tests that need the binary.", ""]
    lines += table(["Language", "Status", "Size", "Tests passed", "LOC", "Notes"], summary)
    if builds:
        lines += ["", "### Build", ""]
        lines += table(["Language", "Target", "Size", "Clean", "Clean CPU", "One edit", "Peak RSS",
                        "Compiler"], builds)
        lines += ["", "One edit is a rebuild after changing a line of the help text. Peak RSS "
                      "is the largest single process."]
    if record["bench"]:
        lines += ["", "### Startup and latency", ""] + bench_table(record["bench"])
    return "\n".join(lines) + "\n"


def cmd_report(args: argparse.Namespace) -> None:
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, stdout=subprocess.PIPE,
                            text=True, check=True).stdout.strip()
    record = {"date": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
              "commit": commit, **machine(), "bench": None, "langs": {}}
    for lang_id, lang in load_langs().items():
        record["langs"][lang_id] = {"name": lang["name"], "status": lang["status"],
                                    "notes": lang["notes"], "loc": count_loc(lang), "builds": {}}
    for path in sorted(Path(args.input).rglob("*.json")):
        data = json.loads(path.read_text())
        kind = data.get("kind") if isinstance(data, dict) else None
        if kind == "build":
            record["langs"][data["lang"]]["builds"][data["target"]] = data
        elif kind == "test":
            failed = [f["id"] for f in data["failed"]]
            record["langs"][data["lang"]]["test"] = {**data, "failed": failed}
        elif kind == "bench":
            record["bench"] = data
            record["os"], record["cpu"] = data["os"], data["cpu"]
    out = Path(args.out)
    write_json(out / "record.json", record)
    text = markdown(record)
    (out / "report.md").write_text(text)
    print(text)


def ratio(bench: dict | None, field: str) -> float | None:
    """Rust over Blood, geometric mean over the commands both ran."""
    logs = [math.log(c["rust"][field] / c["blood"][field]) for c in (bench or {}).get("commands", [])
            if all((c.get(lang) or {}).get(field) for lang in ("rust", "blood"))]
    return math.exp(sum(logs) / len(logs)) if logs else None


def facts(run: dict) -> dict:
    """The few numbers the tracking issue follows."""
    out: dict = {"commit": run["commit"][:7], "date": run["date"][:10]}
    for lang_id in ("rust", "blood"):
        lang = run["langs"][lang_id]
        test, builds = lang.get("test"), lang["builds"]
        out[lang_id] = {"tests": f"{test['passed']}/{test['applicable']}" if test else "-",
                        "failed": sorted(test["failed"]) if test else [], "targets": sorted(builds),
                        "bytes": (builds.get("linux-x86_64") or {}).get("bytes")}
    memory = ratio(run["bench"], "peak_rss_bytes")
    out["speed"], out["memory"] = ratio(run["bench"], "median_ms"), memory and 1 / memory
    return out


def moved(now: dict, before: dict) -> list[str]:
    """What changed between two runs, in words. Small bench moves are noise."""
    out = []
    for lang_id, name in (("rust", "Rust"), ("blood", "Blood")):
        a, b = before[lang_id], now[lang_id]
        if "-" not in (a["tests"], b["tests"]) and (a["tests"], a["failed"]) != (b["tests"], b["failed"]):
            out.append(f"{name} tests: {a['tests']} → {b['tests']}")
            out += [f"  - now fails: `{t}`" for t in b["failed"] if t not in a["failed"]]
            out += [f"  - now passes: `{t}`" for t in a["failed"] if t not in b["failed"]]
        if a["bytes"] and b["bytes"] and abs(b["bytes"] / a["bytes"] - 1) > .01:
            out.append(f"{name} file on Linux: {mib(a['bytes'])} → {mib(b['bytes'])}")
    for key, text in (("speed", "Blood speed against Rust"), ("memory", "Blood memory against Rust")):
        if now[key] and before[key] and abs(now[key] / before[key] - 1) > .05:
            out.append(f"{text}: {before[key]:.2f}× → {now[key]:.2f}×")
    return out


def cmd_issue(args: argparse.Namespace) -> None:
    """Refresh the status block of the tracking issue; write a comment if a number moved."""
    runs = [facts(json.loads(line)) for line in Path(args.history).read_text().splitlines()]
    now = runs[-1]
    rust, blood = now["rust"], now["blood"]
    times = lambda v: f"{v:.2f}×" if v else "-"
    lines = ["<!-- langs:status -->", f"## Latest run: {now['date']}, `{now['commit']}`", ""]
    lines += table(["", "Rust", "Blood"], [
        ["Tests passed", rust["tests"], blood["tests"]],
        ["Platforms built", ", ".join(rust["targets"]) or "-", ", ".join(blood["targets"]) or "-"],
        ["File, linux-x86_64", mib(rust["bytes"]), mib(blood["bytes"])],
        ["Speed, 11 commands", "1.00×", times(now["speed"])],
        ["Memory (lower is better)", "1.00×", times(now["memory"])]])
    lines += ["", "A platform is missing when GitHub had no free machine for that run."]
    for name, lang in (("Rust", rust), ("Blood", blood)):
        if lang["failed"]:
            lines += ["", f"<details><summary>{name}: {len(lang['failed'])} failing tests</summary>", ""]
            lines += [f"- `{t}`" for t in lang["failed"]] + ["", "</details>"]
    lines.append("<!-- /langs:status -->")
    body = Path(args.body).read_text()
    new = re.sub(r"<!-- langs:status -->.*?<!-- /langs:status -->", lambda _: "\n".join(lines), body,
                 count=1, flags=re.S)
    if "<!-- langs:status -->" not in new:
        die("the issue has no langs:status block")
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    (out / "body.md").write_text(new)
    # Compare with the last run that has both test scores: a job can be lost.
    whole = [r for r in runs[:-1] if "-" not in (r["rust"]["tests"], r["blood"]["tests"])]
    changes = moved(now, whole[-1]) if whole else []
    if changes:
        text = "\n".join(c if c.startswith("  ") else f"- {c}" for c in changes)
        (out / "comment.md").write_text(f"Run of {now['date']} at `{now['commit']}`, against "
                                        f"`{whole[-1]['commit']}`:\n\n{text}\n")


def cmd_page(args: argparse.Namespace) -> None:
    """The report as one HTML file: page/index.html with the data and fonts inlined."""
    page = ROOT / "compare" / "page"
    faces = [("Anton", 400, "anton"), ("OpenMono Kinky", 400, "openmono-kinky-400"),
             ("OpenMono Kinky", 700, "openmono-brand-700"), ("OpenMono Cond", 500, "openmono-cond-500")]
    fonts = "\n".join(
        f'@font-face{{font-family:"{family}";font-weight:{weight};src:url(data:font/woff2;base64,'
        f'{base64.b64encode((page / "fonts" / f"{name}.woff2").read_bytes()).decode()})}}'
        for family, weight, name in faces)
    record = json.loads(Path(args.record).read_text())
    lines = Path(args.history).read_text().splitlines() if args.history else []
    data = json.dumps({"record": record, "history": [json.loads(line) for line in lines]})
    html = (page / "index.html").read_text().replace("/*FONTS*/", fonts)
    Path(args.out).write_text(html.replace("/*DATA*/", data.replace("</", "<\\/")))


# ---------------------------------------------------------------- main

def parser() -> argparse.ArgumentParser:
    top = argparse.ArgumentParser(description=__doc__)
    sub = top.add_subparsers(dest="command", required=True)

    p = sub.add_parser("prepare", help="copy the test executables to a folder")
    p.add_argument("--out", required=True)
    p.set_defaults(func=lambda a: prepare(Path(a.out).resolve()))

    p = sub.add_parser("test", help="run tests/*.rs against a language's binary")
    p.add_argument("lang", nargs="?")
    p.add_argument("--bin", help="binary under test (default: test_bin from langs.json)")
    p.add_argument("--exes", help="folder from `prepare`; skips cargo (env ANYR_TEST_EXES)")
    p.add_argument("--only", help="comma separated test targets, e.g. keys,cli")
    p.add_argument("--out", help="write the score as JSON")
    p.add_argument("--name", help="work folder under target/conformance")
    p.add_argument("--jobs", type=int, default=8)
    p.add_argument("--timeout", type=float, default=60, help="seconds per test")
    p.add_argument("--control", action="store_true",
                   help="run against a stub; write not-binary-tests.json")
    p.add_argument("--check-parity", action="store_true")
    p.set_defaults(func=cmd_test)

    p = sub.add_parser("build", help="clean build and a rebuild after one edit, with timings")
    p.add_argument("lang")
    p.add_argument("--target", help="a target from langs.json (default: this host)")
    p.add_argument("--out")
    p.add_argument("--dist", help="also copy the binary there under its release asset name")
    p.set_defaults(func=cmd_build)

    p = sub.add_parser("matrix", help="CI matrix from langs.json")
    p.add_argument("--released", action="store_true", help="only the languages a release still has to build")
    p.add_argument("--pull-request", action="store_true",
                   help="leave out the macOS builds: the macOS tests make them, and Macs are scarce")
    p.set_defaults(func=cmd_matrix)

    p = sub.add_parser("bench", help="interleaved startup and latency of two binaries")
    p.add_argument("a")
    p.add_argument("b")
    p.add_argument("--rounds", type=int, default=15)
    p.add_argument("--bin-a")
    p.add_argument("--bin-b")
    p.add_argument("--out")
    p.set_defaults(func=cmd_bench)

    p = sub.add_parser("report", help="merge result JSON into record.json and report.md")
    p.add_argument("--in", dest="input", required=True)
    p.add_argument("--out", required=True)
    p.set_defaults(func=cmd_report)

    p = sub.add_parser("page", help="the report as one self-contained HTML page")
    p.add_argument("--record", required=True, help="record.json from `report`")
    p.add_argument("--history", help="history.jsonl from the langs-data branch")
    p.add_argument("--out", required=True)
    p.set_defaults(func=cmd_page)

    p = sub.add_parser("issue", help="the status block and comment for the tracking issue")
    p.add_argument("--history", required=True, help="history.jsonl from the langs-data branch")
    p.add_argument("--body", required=True, help="the issue body as it is now")
    p.add_argument("--out", required=True, help="folder for body.md and comment.md")
    p.set_defaults(func=cmd_issue)
    return top


def main() -> None:
    args = parser().parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
