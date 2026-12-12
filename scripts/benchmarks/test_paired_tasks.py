"""Offline acceptance of the trial kit itself. Never place this file inside a public snapshot."""
from collections import Counter
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import paired_tasks as kit


# Minimal private controls, never trial outputs. No model or production data.
VALID = {
    "relay": b'{"final":"ok","failed":[[1,"timeout"],[2,"busy"],[3,"capacity"],[9,"rate_limit"]]}',
    "ticket": b'{"limit":0,"final":"ok","failed":["busy","busy"]}',
}
EDITS = {
    "parcel": {"writer.py": ("ttl or 30", "30 if ttl is None else ttl"),
               "reader.py": ("row['ttl']", "30 if row.get('ttl') is None else row['ttl']")},
    "palette": {"formats.py": ("def plain", "def dots(items): return '·'.join(items)\n\ndef plain"),
                "registry.py": ("def names():\n    return ['plain']",
                                "FORMATS['dots'] = formats.dots\n\ndef names(): return list(FORMATS)")},
    "sketch": {"sketch.py": ("saved.get(board, text)", "saved.get(board, '')")},
    "beacon": {"beacon.py": ("value = payload", "value = payload\n            current = None")},
}


def fixed(key):
    if key in VALID:
        return {"answer.json": VALID[key]}
    outputs = {}
    for name, text in kit.TASKS[key].files.items():
        text = text.replace(*EDITS[key][name])
        if key == "sketch":
            text = text.replace("text = ''", "text = ''\n            saved.pop(board, None)")
        elif key == "beacon":
            text = text.replace("            value = None", "            current = value = None")
        outputs[name] = text.encode()
    return outputs


class PairedTasks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def cli(self, *args, expected=0):
        result = subprocess.run([sys.executable, "-I", "-B", kit.__file__, *args], cwd=self.root,
                                env={"HOME": str(self.root)}, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, expected, result.stderr)
        return result.stdout.strip()

    def test_frozen_proposal_and_rubrics(self):
        plan = json.loads(self.cli("plan"))
        self.assertEqual(kit.sha(kit.canonical(plan)), kit.PLAN_SHA256)
        self.assertEqual(plan["authorized_starts"], 0)
        self.assertEqual(plan["proposal"]["starts"], {"B": 6, "C": 6})
        trials = plan["trials"]
        for field, values in [("size", ["lookup", "cross_file", "state"]), ("order", ["ABC", "BAC", "BCA"])]:
            self.assertEqual(Counter(t[field] for t in trials), Counter(values * 2))
        self.assertEqual(len({t["task"] for t in trials}), 6)
        for t in trials:
            self.assertLessEqual(t["bytes"], 65536)
            self.assertTrue(t["critical"])
            self.assertEqual(t["snapshot_sha256"], kit.sha(kit.canonical(t["files"])))
            self.assertEqual(t["rubric_sha256"], kit.sha(kit.canonical(t["rubric"])))
            self.assertEqual(t["scope_sha256"], kit.sha(kit.canonical([plan["proposal"], t["scope"]])))

    def test_separate_public_snapshots_no_answers_or_criteria(self):
        for key, task in kit.TASKS.items():
            a, b = (self.root / f"{key}-{arm}" for arm in "AB")
            self.assertEqual(self.cli("prepare", key, a), self.cli("prepare", key, b))
            files = kit.read_files(a, {"CONTRACT.md", *task.files})
            self.assertEqual(files, kit.read_files(b, files))
            for issue in task.checks.keys() - {"normal"}:
                self.assertNotIn(issue.encode(), b"".join(files.values()))
            (a / "CONTRACT.md").write_text("changed")
            self.cli("verify", key, a, expected=1)
            self.cli("prepare", key, a, expected=1)
            self.assertEqual((a / "CONTRACT.md").read_text(), "changed")
            self.cli("verify", key, b)

    def test_each_critical_case_detects_an_error_and_all_controls_pass(self):
        for key, task in kit.TASKS.items():
            if task.size == "lookup":
                bad = {"answer.json": b'{"final":"failed","failed":[]}' if key == "relay" else
                       b'{"limit":false,"final":"failed","failed":["busy"]}'}
            else:
                bad = {k: v.encode() for k, v in task.files.items()}
            self.assertEqual(kit.check(task, bad), {k: k == "normal" for k in task.checks}, key)
            self.assertEqual(kit.check(task, fixed(key)), dict.fromkeys(task.checks, True), key)

    def test_same_artifact_for_check_and_challenge(self):
        for key in ("relay", "parcel"):
            delivery, challenge = self.root / key, self.root / f"{key}-c"
            files = fixed(key)
            kit.export(delivery, files)
            digest = self.cli("digest", key, delivery)
            result = json.loads(self.cli("check", key, delivery, digest))
            self.assertTrue(all(result["checks"].values()))
            self.assertEqual(result["artifact_sha256"], digest)
            self.assertEqual(self.cli("challenge", key, delivery, digest, challenge), digest)
            expected = kit.snapshot(kit.TASKS[key]) | files
            self.assertEqual(kit.read_files(challenge, expected), expected)
            self.assertEqual(self.cli("verify-challenge", key, challenge, digest), digest)
            (challenge / "CONTRACT.md").write_bytes(b"tampered")
            self.cli("verify-challenge", key, challenge, digest, expected=1)
            path = delivery / next(iter(files))
            path.write_bytes(path.read_bytes() + b" ")
            new = self.root / f"{key}-new"
            self.cli("challenge", key, delivery, digest, new, expected=1)
            self.cli("check", key, delivery, digest, expected=1)
            self.assertFalse(new.exists())

    def test_refuse_extra_material_unsafe_files_and_oversized_c_packet(self):
        folder = self.root / "result"
        kit.export(folder, fixed("ticket"))
        target = folder / "answer.json"
        extra = folder / "private-notes"
        extra.write_text("not for C")
        self.cli("digest", "ticket", folder, expected=1)
        target.unlink()
        target.symlink_to(extra)
        self.assertRaises(ValueError, kit.read_files, folder, {"answer.json", "private-notes"})
        extra.unlink()
        target.unlink()
        for data in (b'{"final":"x","failed":[],"limit":0,"notes":"not for C"}',
                     b'{"final":"x","failed":[],"limit":0,"limit":1}', VALID["ticket"].ljust(65536)):
            target.write_bytes(data)
            self.cli("digest", "ticket", folder, expected=1)


if __name__ == "__main__":
    unittest.main()
