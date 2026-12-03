"""scripts/live_smoke_issue.py against a fake `gh`: what it opens, edits, comments on and closes."""
import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPT = os.path.join(ROOT, "scripts", "live_smoke_issue.py")
KEY = "sk-ar-v1-" + "a" * 40
MARKER = "<!-- cli-regression:case=live-smoke -->"

FAKE_GH = """#!/bin/sh
# Log every call and its stdin; answer `issue list` from $FAKE_ISSUES.
{ printf '%s\\n' "$*"; case "$*" in *"--body-file -"*) cat; printf '\\n';; esac; printf '%s\\n' '--'; } >> "$FAKE_LOG"
case "$1 $2" in
  "issue list") cat "$FAKE_ISSUES" ;;
  "issue create") echo "https://github.com/x/y/issues/9" ;;
esac
"""


class LiveSmokeIssue(unittest.TestCase):
    def run_script(self, results, rows=None, issues=(), log=""):
        tmp = tempfile.mkdtemp()
        gh = os.path.join(tmp, "gh")
        with open(gh, "w") as f:
            f.write(FAKE_GH)
        os.chmod(gh, os.stat(gh).st_mode | stat.S_IXUSR)
        art = os.path.join(tmp, "live", "live-linux")
        os.makedirs(art)
        if rows is not None:
            with open(os.path.join(art, "report.json"), "w") as f:
                json.dump(rows, f)
        with open(os.path.join(art, "live.log"), "w") as f:
            f.write(log)
        with open(os.path.join(tmp, "issues.json"), "w") as f:
            json.dump(list(issues), f)
        env = dict(os.environ, PATH=tmp + os.pathsep + os.environ["PATH"],
                   FAKE_LOG=os.path.join(tmp, "calls.log"), FAKE_ISSUES=os.path.join(tmp, "issues.json"))
        done = subprocess.run(
            [sys.executable, SCRIPT, "--artifacts", os.path.join(tmp, "live"), "--results", results,
             "--repo", "x/y", "--run-url", "https://example.invalid/run/1", "--sha", "0123456789", "--version", "0.1.99"],
            env=env, capture_output=True, text=True,
        )
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        if not os.path.exists(env["FAKE_LOG"]):
            return ""
        with open(env["FAKE_LOG"]) as f:
            return f.read()

    def test_failure_opens_an_issue_naming_the_agent_and_hiding_the_key(self):
        rows = [
            {"agent": "grok", "tool": "grok", "model": "m/free", "status": "FAIL", "note": "add.py was not created", "tail": "oops " + KEY},
            {"agent": "pi-new", "tool": "pi", "model": "m/free", "status": "pass", "note": "", "tail": ""},
        ]
        calls = self.run_script("linux=failure macos=success", rows)
        self.assertIn("label create cli-regression", calls)
        self.assertIn("issue create --repo x/y --title cli-regression: live smoke fails against prod --label cli-regression", calls)
        self.assertIn(MARKER, calls)
        self.assertIn("### grok", calls)
        self.assertNotIn("pi-new", calls)
        self.assertIn("oops <token>", calls)
        self.assertNotIn(KEY, calls)

    def test_failure_with_the_same_agents_edits_without_a_comment(self):
        rows = [{"agent": "grok", "tool": "grok", "model": "m", "status": "FAIL", "note": "n", "tail": ""}]
        issue = {"number": 7, "body": MARKER + "\n<!-- failing: grok -->"}
        calls = self.run_script("linux=failure macos=success", rows, [issue])
        self.assertIn("issue edit 7", calls)
        self.assertNotIn("issue comment", calls)
        self.assertNotIn("issue create", calls)

    def test_failure_with_new_agents_comments(self):
        rows = [{"agent": "qwen", "tool": "qwen", "model": "m", "status": "FAIL", "note": "n", "tail": ""}]
        issue = {"number": 7, "body": MARKER + "\n<!-- failing: grok -->"}
        calls = self.run_script("linux=failure macos=success", rows, [issue])
        self.assertIn("issue edit 7", calls)
        self.assertIn("issue comment 7", calls)
        self.assertIn("Failing set changed to: qwen", calls)

    def test_a_failed_job_without_agent_rows_still_gets_its_log_tail(self):
        log = "test live_account_whoami_json_has_account_and_numeric_credits ... FAILED\nlast line " + KEY
        calls = self.run_script("linux=success macos=failure", None, log=log)
        self.assertIn("issue create", calls)
        self.assertNotIn(KEY, calls)

    def test_success_comments_and_closes_only_its_own_issue(self):
        other = {"number": 435, "body": "<!-- cli-regression:case=launcher-grok -->"}
        ours = {"number": 7, "body": MARKER}
        calls = self.run_script("linux=success macos=success", None, [other, ours])
        self.assertIn("issue comment 7", calls)
        self.assertIn("issue close 7", calls)
        self.assertNotIn("435", calls)

    def test_success_with_no_open_issue_does_nothing(self):
        calls = self.run_script("linux=success macos=success", None, [])
        self.assertNotIn("issue create", calls)
        self.assertNotIn("issue close", calls)

    def test_cancelled_run_leaves_the_issue_alone(self):
        calls = self.run_script("linux=cancelled macos=success", None, [{"number": 7, "body": MARKER}])
        self.assertNotIn("issue close", calls)
        self.assertNotIn("issue edit", calls)


if __name__ == "__main__":
    unittest.main()
