"""Synthetic local Git and state only. Build target/debug/multi-ai before running."""

from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from uuid import uuid4

import reconcile_cohort as cohort


class Reconciliation(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        isolation = patch.dict(os.environ, {
            "HOME": str(self.root), "PATH": "/usr/bin:/bin",
            "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null",
            "GIT_AUTHOR_NAME": "fixture", "GIT_COMMITTER_NAME": "fixture",
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid", "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
        }, clear=True)
        isolation.start()
        self.addCleanup(isolation.stop)
        self.repo = self.root / "repo"
        self.repo.mkdir()
        self.git("init", "--template=", "-b", "integration")
        self.git("commit", "--allow-empty", "-m", "base")
        self.state = self.root / "state"
        (self.state / "runs").mkdir(parents=True)
        self.args = [Path(__file__).resolve().parents[2] / "target/debug/multi-ai",
                     self.state, self.repo, "refs/heads/integration",
                     cohort.timestamp("2026-12-01T00:00:00+08:00"), cohort.timestamp("2026-12-01T01:00:00+08:00"),
                     [self.repo, self.repo / "subtree"]]

    def git(self, *args):
        return subprocess.check_output(["/usr/bin/git", *args], cwd=self.repo, stderr=subprocess.PIPE).decode().strip()

    def fixture(self, cwd, when="2026-11-30T16:00:00Z", report=False):
        run = str(uuid4())
        directory = self.state / "runs" / run
        directory.mkdir()
        status = {"attempt_id": "sample", "cwd": str(cwd), "complete": report}
        rows = []
        if report:
            path = self.root / f"run-{run}" / "sample" / "report.md"
            path.parent.mkdir(parents=True)
            status["output"] = "private fixture text"
            digest = sha256(status["output"].encode()).hexdigest()
            rows.append({"run_id": run, "attempt_id": "sample", "path": str(path), "report_sha256": digest,
                         "result": status})
            event = {"source": "agent", "run_id": run, "attempt_id": "sample", "report_sha256": digest,
                     "implementation": {"outcome": "merged"}}
            (directory / "feedback.jsonl").write_text(json.dumps(event) + "\n")
        data = {"command": "implement", "run_id": run, "started_at": when, "current_status": status,
                "reports": rows}
        (directory / "manifest.json").write_text(json.dumps(data))
        return directory

    def test_scope_counts_and_read_only_native(self):
        self.fixture(self.repo)
        self.fixture(self.repo / "subtree", report=True)
        removed = self.fixture(self.repo / "gone", report=True) / "manifest.json"
        report = json.loads(removed.read_bytes())["reports"][0]
        Path(report["path"]).write_text(report["result"]["output"])
        self.fixture(self.root / "repo-other")
        self.fixture(self.repo, when="2026-11-30T17:00:00Z")
        self.fixture(self.repo, when="2026-11-30T15:59:59Z")
        before = {f: f.read_bytes() for f in self.state.rglob("*") if f.is_file()}
        summary = cohort.summarize(*self.args)
        self.assertEqual(summary["attempts"], 3)
        self.assertEqual(summary["selected_runs"], 3)
        self.assertEqual(summary["report_evidence"], {"unregistered": 1, "missing_exact_copy": 1, "intact": 1})
        self.assertEqual(summary["assessment"], {"insufficient_evidence": 3})
        self.assertEqual(summary["legacy_outcome"], {"merged": 1})
        self.assertEqual(summary["reasons"]["git_or_worktree_unavailable"], 1)
        self.assertEqual(summary["target_commit"], self.git("rev-parse", "HEAD"))
        self.assertNotIn("private fixture", json.dumps(summary))
        self.assertNotIn(str(self.root), json.dumps(summary))
        self.assertEqual(before, {f: f.read_bytes() for f in self.state.rglob("*") if f.is_file()})

    def test_invalid_and_moved_targets(self):
        with self.assertRaises(ValueError):
            cohort.timestamp("2026-12-01T00:00:00")
        with self.assertRaises(ValueError):
            cohort.branch_tip(self.repo, "integration")
        with patch.object(cohort, "branch_tip", side_effect=["a", "b"]), self.assertRaises(ValueError):
            cohort.summarize(*self.args)

    def test_consistent_only_for_pinned_commit_and_intact_evidence(self):
        before = self.git("rev-parse", "HEAD")
        self.git("checkout", "-b", "trial")
        (self.repo / "change").write_text("fixture")
        self.git("add", "change")
        self.git("commit", "-m", "trial")
        self.git("checkout", "integration")
        self.git("merge", "--ff-only", "trial")
        path = self.fixture(self.repo, when="2000-01-01T12:00:00Z", report=True) / "manifest.json"
        manifest = json.loads(path.read_bytes())
        report = manifest["reports"][0]
        report["result"].update(git_before={"branch": "trial", "head": before},
                                git_after={"branch": "trial", "head": before}, changed_files=["change"])
        Path(report["path"]).write_text(report["result"]["output"])
        path.write_text(json.dumps(manifest))
        self.args[4] = cohort.timestamp("2000-01-01T00:00:00Z")
        summary = cohort.summarize(*self.args)
        self.assertEqual(summary["assessment"], {"consistent": 1})
        with patch.object(cohort, "branch_tip", return_value=before), self.assertRaises(ValueError):
            cohort.summarize(*self.args)
        Path(report["path"]).write_text("changed")
        summary = cohort.summarize(*self.args)
        self.assertEqual(summary["assessment"], {"insufficient_evidence": 1})
        self.assertEqual(summary["legacy_outcome"], {})

    def test_damaged_or_ambiguous_runs_counted_separately(self):
        path = self.fixture(self.repo, report=True) / "manifest.json"
        manifest = json.loads(path.read_bytes())
        manifest["reports"] *= 2
        path.write_text(json.dumps(manifest))
        (self.fixture(self.repo) / "manifest.json").write_text("{")
        summary = cohort.summarize(*self.args)
        self.assertEqual(summary["attempts"], 0)
        self.assertEqual(summary["unscoped_invalid_runs"], 2)

    def sequence(self):
        head = self.git("rev-parse", "HEAD")
        self.git("checkout", "-b", "trial")
        (self.repo / "change").write_text("different content on the same path")
        self.git("add", "change")
        self.git("commit", "-m", "unrelated change")
        self.git("checkout", "integration")
        self.git("merge", "--ff-only", "trial")
        for idx in range(2):
            start = f"2026-11-30T16:0{idx * 2}:00Z"
            path = self.fixture(self.repo, when=start, report=not idx) / "manifest.json"
            data = json.loads(path.read_bytes())
            data.update(status="error" if idx else "complete", finished_at=f"2026-11-30T16:0{idx * 2 + 1}:00Z")
            status = data["current_status"]
            status.update(run_id=data["run_id"], status="timeout" if idx else "ok",
                          execution_status="timeout" if idx else "ok", changed_files=["change"],
                          git_before={"head": head, "branch": "trial", "files_sha256": str(idx) * 64},
                          git_after={"head": head, "branch": "trial", "files_sha256": str(idx + 1) * 64})
            if not idx:
                data["reports"][0]["result"] = status
                Path(data["reports"][0]["path"]).write_text(status["output"])
            path.write_text(json.dumps(data))
        return path

    def test_timeout_sequence_is_only_a_hint(self):
        path = self.sequence()
        before = cohort.summarize(*self.args)
        after = cohort.summarize(*self.args, timeout_chains=True)
        chain = after.pop("timeout_chains")
        self.assertEqual(before, after)
        self.assertEqual(chain["previous"], {"report_same_snapshot": 1})
        self.assertEqual(chain["overlapping_paths"], {"previous": 1})
        self.assertEqual(chain["target_paths"], {"all": 1})
        self.assertNotIn(str(self.root), json.dumps(chain))
        self.assertNotIn(path.parent.name, json.dumps(chain))
        self.assertEqual(chain, cohort.summarize(*self.args, timeout_chains=True)["timeout_chains"])
        data = json.loads(path.read_bytes())
        data["current_status"]["git_before"]["files_sha256"] = "e" * 64
        path.write_text(json.dumps(data))
        changed = cohort.summarize(*self.args, timeout_chains=True)["timeout_chains"]
        self.assertEqual(changed["previous"], {"report_different_snapshot": 1})
        self.assertNotEqual(changed["evidence_sha256"], chain["evidence_sha256"])
        self.assertNotEqual(changed["timeout_sha256"], chain["timeout_sha256"])
        self.args[4] = cohort.timestamp("2026-11-30T16:02:00Z")
        standalone = cohort.summarize(*self.args, timeout_chains=True)["timeout_chains"]
        self.assertEqual(standalone["previous"], {"none_in_window": 1})
        self.assertEqual(standalone["timeout_sha256"], changed["timeout_sha256"])
        self.assertIsNone(standalone["evidence_sha256"])

    def test_intervening_hook_and_later_cancellation(self):
        data = json.loads(self.sequence().read_bytes())
        for kind, start, end in [("hook_blocked", "01:10", "01:30"), ("cancelled", "04:00", "05:00")]:
            path = self.fixture(self.repo, when=f"2026-11-30T16:{start}Z") / "manifest.json"
            record = json.loads(path.read_bytes())
            record.update(status="error", finished_at=f"2026-11-30T16:{end}Z")
            status = record["current_status"]
            status.update(run_id=record["run_id"], status=kind, changed_files=[],
                          git_before=data["current_status"]["git_before"])
            if kind == "cancelled":
                status.update(execution_status=kind, changed_files=["change"],
                              git_before=data["current_status"]["git_after"],
                              git_after={**data["current_status"]["git_after"], "files_sha256": "3" * 64})
            path.write_text(json.dumps(record))
        chain = cohort.summarize(*self.args, timeout_chains=True)["timeout_chains"]
        self.assertEqual(chain["previous"], {"hook_blocked": 1})
        self.assertEqual(chain["following"], {"cancelled_same_snapshot": 1})
        self.assertEqual(chain["overlapping_paths"], {"following": 1})

    def test_missing_or_conflicting_chain_data(self):
        path = self.sequence()
        original = path.read_bytes()
        for field, value, reason in [
            ("files_sha256", None, "missing_snapshot"),
            ("branch", "elsewhere", "unstable_identity"),
            ("head", "a" * 40, "unstable_identity"),
            ("started_at", "2026-11-30T16:00:30Z", "ambiguous_time"),
            ("changed_files", [""], "invalid_delta"),
        ]:
            with self.subTest(field=field):
                data = json.loads(original)
                status = data["current_status"]
                source = data if field == "started_at" else status if field == "changed_files" else status["git_before"]
                source[field] = value
                path.write_text(json.dumps(data))
                chain = cohort.summarize(*self.args, timeout_chains=True)["timeout_chains"]
                self.assertEqual(chain["previous"], {reason: 1})
                self.assertFalse(chain["overlapping_paths"])
                self.assertIsNone(chain["evidence_sha256"])
                # Overlapping runs each have a valid snapshot, but cannot form a sequence.
                self.assertEqual(chain["timeout_sha256"] is not None, field == "started_at")


if __name__ == "__main__":
    unittest.main()
