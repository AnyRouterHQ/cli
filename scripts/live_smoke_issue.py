#!/usr/bin/env python3
"""Open, update or close the cli-regression issue for .github/workflows/live-smoke.yml.

Reads what the workflow's jobs uploaded (DIR/<job>/report.json written by
tests/e2e_live.rs, DIR/<job>/live.log) and the jobs' results (RESULTS, e.g.
"linux=failure macos=success"). A failure opens the issue or updates the open
one; a run where every job passed comments on it and closes it.

The issue body is public, so every log tail is stripped of anything shaped
like an AnyRouter key (sk-ar-...) or relay token (rk_...) first.
"""
import argparse
import json
import os
import re
import subprocess
import sys

MARKER = "<!-- cli-regression:case=live-smoke -->"
LABEL = "cli-regression"
TITLE = "cli-regression: live smoke fails against prod"
TOKEN = re.compile(r"(sk-ar-|rk_)[A-Za-z0-9_-]*")
FAILED_TEST = re.compile(r"^test (\S+) \.\.\. FAILED", re.M)


def redact(text):
    return TOKEN.sub("<token>", text)


def tail(text, lines=40, chars=3000):
    return redact("\n".join(text.splitlines()[-lines:]))[-chars:]


def read(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def failures(artifacts, results):
    """One (name, detail, tail) per failing agent, plus one per job that failed without naming one."""
    found = []
    for job, result in results.items():
        if result != "failure":
            continue
        rows = []
        try:
            rows = json.loads(read(os.path.join(artifacts, f"live-{job}", "report.json")) or "[]")
        except ValueError:
            pass
        bad = [r for r in rows if r.get("status") == "FAIL"]
        for r in bad:
            found.append((r["agent"], f"{r.get('tool', '')} on {r.get('model', '')}: {r.get('note', '')}", r.get("tail", "")))
        if not bad:
            log = read(os.path.join(artifacts, f"live-{job}", "live.log"))
            tests = ", ".join(FAILED_TEST.findall(log)) or "no test named in the log"
            found.append((f"{job} job", f"failing tests: {tests}", tail(log)))
    return found


def body(found, args):
    names = ",".join(sorted(n for n, _, _ in found))
    out = [
        MARKER,
        f"<!-- failing: {names} -->",
        f"Found by the scheduled `live-smoke` workflow against prod with `anyr {args.version}` at `{args.sha[:7]}`.",
        "",
        "## Failing",
    ]
    for name, detail, log in found:
        out += ["", f"### {name}", detail]
        if log:
            out += ["", "```", redact(log)[-1500:], "```"]
    out += [
        "",
        "## Repro",
        "```bash",
        "ANYROUTER_E2E_API_KEY=sk-ar-v1-…   # an inference key",
        "cargo test --test e2e_live -- --test-threads=1 --nocapture",
        "```",
        "",
        f"Last failing run: {args.run_url}",
        "",
        "## Done when",
        "The next scheduled `live-smoke` run passes; it comments here and closes this issue.",
    ]
    return "\n".join(out)


def gh(*cmd, stdin=None):
    done = subprocess.run(["gh", *cmd], input=stdin, capture_output=True, text=True)
    if done.returncode != 0:
        sys.exit(f"gh {' '.join(cmd[:2])} failed: {redact(done.stderr.strip())}")
    return done.stdout


def open_issue(repo):
    listed = gh("issue", "list", "--repo", repo, "--label", LABEL, "--state", "open",
                "--json", "number,body", "--limit", "100")
    for issue in json.loads(listed or "[]"):
        if MARKER in (issue.get("body") or ""):
            return issue
    return None


def main(argv=None):
    p = argparse.ArgumentParser()
    p.add_argument("--artifacts", default="live")
    p.add_argument("--results", default=os.environ.get("RESULTS", ""))
    p.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", "AnyRouterHQ/cli"))
    p.add_argument("--run-url", default=os.environ.get("RUN_URL", ""))
    p.add_argument("--sha", default=os.environ.get("GITHUB_SHA", "unknown"))
    p.add_argument("--version", default="")
    args = p.parse_args(argv)
    if not args.version:
        m = re.search(r'^version = "([^"]+)"', read("Cargo.toml"), re.M)
        args.version = m.group(1) if m else "unknown"
    results = dict(kv.split("=", 1) for kv in args.results.split() if "=" in kv)
    if not results:
        sys.exit("no job results given (RESULTS=linux=success macos=failure)")

    issue = open_issue(args.repo)
    if any(r == "failure" for r in results.values()):
        found = failures(args.artifacts, results)
        if not found:
            found = [(", ".join(j for j, r in results.items() if r == "failure") + " job", "failed before the tests ran (see the run)", "")]
        text = body(found, args)
        if issue is None:
            gh("label", "create", LABEL, "--repo", args.repo, "--color", "d73a4a",
               "--description", "A shipped anyr build failed a live check against prod", "--force")
            url = gh("issue", "create", "--repo", args.repo, "--title", TITLE, "--label", LABEL,
                     "--body-file", "-", stdin=text).strip()
            print(f"opened {url}")
            return
        number = str(issue["number"])
        before = re.search(r"<!-- failing: (.*?) -->", issue["body"])
        gh("issue", "edit", number, "--repo", args.repo, "--body-file", "-", stdin=text)
        now = ",".join(sorted(n for n, _, _ in found))
        if not before or before.group(1) != now:
            gh("issue", "comment", number, "--repo", args.repo, "--body-file", "-",
               stdin=f"Failing set changed to: {now}.\n\n{args.run_url}")
        print(f"updated #{number}")
    elif all(r == "success" for r in results.values()):
        if issue is None:
            print("passing, no open live-smoke issue")
            return
        number = str(issue["number"])
        gh("issue", "comment", number, "--repo", args.repo, "--body-file", "-",
           stdin=f"Passing again on {args.run_url}. Closing.")
        gh("issue", "close", number, "--repo", args.repo)
        print(f"closed #{number}")
    else:
        print(f"neither passing nor failing ({args.results}); leaving the issue alone")


if __name__ == "__main__":
    main()
