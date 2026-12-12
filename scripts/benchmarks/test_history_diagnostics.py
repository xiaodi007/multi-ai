"""Only synthetic states and a local offline build of the CLI."""
from hashlib import sha256
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import history_diagnostics as history


BINARY = Path(__file__).resolve().parents[2] / "target/debug/multi-ai"
BODY = "synthetic private text"
DIGEST = sha256(BODY.encode()).hexdigest()


class HistoryDiagnostics(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name).resolve()
        (self.state / "runs").mkdir()

    def fixture(self, run, *, copies=0, body=None, current=None):
        folder = self.state / "runs" / run
        folder.mkdir()
        progress = self.state / "outputs" / run / "progress" / ("run-" + run)
        attempt = progress / "sample"
        manifest = {
            "run_id": run, "command": "implement", "status": "complete", "exitCode": 0,
            "outputs": {"progress": str(progress)}, "reports": [], "current_status": current,
        }
        if copies:
            link = {"attempt_id": "sample", "run_id": run, "report_sha256": DIGEST}
            result = {"complete": True, "status": "ok", "output": body, "route": "private-route"}
            manifest["reports"].append(dict(link, path=str(attempt / "report.md"), result=result))
            event = dict(link, source="agent", counts={"accepted": 1, "false-positive": 0}, evidence=BODY)
            (folder / "feedback.jsonl").write_text((json.dumps(event) + "\n") * copies)
        (folder / "manifest.json").write_text(json.dumps(manifest))
        return attempt

    def snapshot(self):
        return {p: p.read_bytes() if p.is_file() else None for p in self.state.rglob("*")}

    def test_missing_levels_and_nested_status(self):
        self.fixture("tree", copies=2, body=BODY)
        parent = self.fixture("base", current={"results": [{"attempts": [{"attemptId": "nested"}]}]})
        parent.parents[2].mkdir(parents=True)
        run = self.fixture("only")
        run.parents[1].mkdir(parents=True)
        result = history.inspect(self.state)
        self.assertEqual(result["progress_gaps"], {
            "grandparent_absent": 1, "parent_absent": 1, "run_directory_absent": 1,
        })
        self.assertEqual(result["manifest_coverage_in_gaps"], {
            "registered_reports": 1, "status_ids_only": 1, "neither": 1,
        })
        self.assertEqual(result["missing_original_events"], {"progress_absent": 2})
        self.assertEqual(result["missing_original_reports"], {"progress_absent": 1})

    def test_metadata_and_report_gaps_are_separate(self):
        attempt = self.fixture("run1", copies=2, current={"attempt_id": "status"})
        attempt.mkdir(parents=True)
        (attempt.parent / "status").mkdir()
        (attempt.parent / "unknown").mkdir()
        self.fixture("run2", copies=1).parent.mkdir(parents=True)
        other = self.fixture("run3", copies=1)
        other.mkdir(parents=True)
        (other / "metadata.json").write_text("{}")
        result = history.inspect(self.state)
        self.assertEqual(result["missing_metadata"], {
            "registered_report": 1, "status_only": 1, "unmatched": 1,
        })
        self.assertEqual(result["runs_missing_metadata"], 1)
        self.assertEqual(result["missing_original_events"], {
            "metadata_also_absent": 2, "attempt_absent": 1, "report_absent": 1,
        })
        self.assertEqual(result["no_body_field_events"], {"implement": 4})
        self.assertEqual(result["no_body_field_reports"], {"implement": 3})

    def test_linked_progress_stops_before_native_scan(self):
        progress = self.fixture("linked").parent
        progress.parent.mkdir(parents=True)
        progress.symlink_to(self.state)
        with patch.object(history, "native") as native:
            with self.assertRaises(ValueError):
                history.diagnose(BINARY, self.state)
            native.assert_not_called()

    def test_inconsistent_counts_are_refused(self):
        self.fixture("run1")
        stats = {"runs": 1, "invalid_records": 0, "missing_progress_runs": 0}
        with patch.object(history, "native", return_value=stats):
            with self.assertRaises(ValueError):
                history.diagnose(BINARY, self.state)

    def test_native_hash_policy_privacy_and_repeatability(self):
        self.fixture("private-id", copies=2, body=BODY)
        self.fixture("mismatched", copies=1, body="different")
        self.fixture("absent", copies=1)
        intact = self.fixture("intact", copies=1, body=BODY)
        intact.mkdir(parents=True)
        (intact / "report.md").write_text(BODY)
        damaged = self.fixture("damaged")
        damaged.mkdir(parents=True)
        (damaged / "metadata.json").write_text("not json")
        (self.state / "runs" / "incomplete").mkdir()
        before = self.snapshot()
        result = history.diagnose(BINARY, self.state)
        self.assertEqual(result, history.diagnose(BINARY, self.state))
        self.assertEqual(before, self.snapshot())
        for forbidden in (str(self.state), "private-id", "private-route", BODY, DIGEST, "sample"):
            self.assertNotIn(json.dumps(forbidden), json.dumps(result))
        self.assertEqual(result["stats"]["invalid_records"], 3)
        self.assertEqual(result["invalid_manifests"], 1)
        self.assertEqual(result["other_invalid_records"], 1)
        self.assertEqual(result["audit"]["intact"], {"events": 1, "reports": 1})
        self.assertEqual(result["audit"]["missing_exact_copy"], {"events": 2, "reports": 1})
        self.assertEqual(result["audit"]["missing_unverified"], {"events": 2, "reports": 2})
        self.assertEqual(result["no_body_field_reports"], {"implement": 1})


if __name__ == "__main__":
    unittest.main()
