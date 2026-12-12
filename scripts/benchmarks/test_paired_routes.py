"""Use only throwaway state, fictional routes' local executables and the debug build."""
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import paired_routes as routes
import paired_tasks as kit


class OfflineRoutes(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.called = self.root / "called"
        for name in ("codex", "kimi", "claude"):
            path = self.bin / name
            path.write_text(f'#!/bin/sh\n: > "{self.called}"\nexit 1\n')
            path.chmod(0o700)
        self.environment = patch.dict(os.environ, {"HOME": str(self.root), "PATH": str(self.bin)}, clear=True)
        self.environment.start()
        self.addCleanup(self.environment.stop)
        self.binary = routes.ROUTES.parents[1] / "target/debug/multi-ai"
        self.active = self.root / "routes.json"
        self.active.write_bytes(routes.ROUTES.read_bytes())
        self.state = self.root / "state.json"
        self.state.write_text('{"pools":{}}')
        (self.root / "private").mkdir()
        (self.root / "private/plan.json").write_bytes(kit.canonical(kit.plan()))
        for arm in ("A", "B"):
            (self.root / arm).mkdir()
            for name, task in kit.TASKS.items():
                kit.export(self.root / arm / name, kit.snapshot(task))

    def tearDown(self):
        self.assertFalse(self.called.exists())
        self.assertFalse((self.root / ".local").exists())

    def inspect(self):
        before = self.state.read_bytes()
        result = routes.check(self.binary, self.root, self.active, self.state)
        self.assertEqual(self.state.read_bytes(), before)
        self.assertNotIn(str(self.root), json.dumps(result))
        return result

    def test_all_modes_and_family_exclusion(self):
        with patch.object(routes.subprocess, "run", wraps=routes.subprocess.run) as calls:
            output = self.inspect()
        self.assertEqual(len(calls.call_args_list), 9)
        for call in calls.call_args_list:
            command, = call.args
            self.assertEqual(command[0], self.binary.resolve())
            if command[1] == "review":
                self.assertTrue({"--dry-run", "--no-quota", "--no-metered", "--strict-blind"} <= set(command))
                self.assertEqual(call.kwargs["env"]["PATH"], call.kwargs["env"]["HOME"])
            else:
                self.assertEqual(command[1], "recommend")
        self.assertTrue(output["local_checks_passed"])
        self.assertEqual(output["authorized_starts"], 0)
        self.assertEqual(output["snapshots_checked"], 12)
        self.assertEqual({t for t, row in output["B"].items() if row["role"] == "lookup"}, {"ticket", "relay"})
        self.assertEqual(sum(t["role"] == "implement" for t in output["B"].values()), 4)
        self.assertIs(output["C"]["same_family_excluded"], True)

    def test_missing_client_cannot_fall_back(self):
        (self.bin / "codex").unlink()
        output = self.inspect()
        self.assertFalse(output["local_checks_passed"])
        self.assertFalse(any(t["assigned"] for t in output["B"].values()))
        self.assertTrue(output["C"]["cross_family_seat"])

    def test_seat_without_executable_is_insufficient(self):
        (self.bin / "kimi").unlink()
        output = self.inspect()
        self.assertFalse(output["local_checks_passed"])
        self.assertTrue(output["C"]["cross_family_seat"])
        self.assertFalse(output["C"]["client_available_and_not_cooled"])

    def test_cooldown_is_not_proof_of_exclusion(self):
        self.state.write_text('{"pools":{"kimi-code":{"until":4102444800,"detail":"unrelated"}}}')
        output = self.inspect()
        self.assertFalse(output["local_checks_passed"])
        self.assertFalse(output["C"]["cross_family_seat"])
        self.assertIsNone(output["C"]["same_family_excluded"])
        self.assertNotIn("unrelated", json.dumps(output))
        self.state.write_text('{"pools":{"openai":{"until":4102444800}}}')
        output = self.inspect()
        self.assertFalse(output["local_checks_passed"])
        self.assertFalse(any(row["assigned"] for row in output["B"].values()))
        self.assertTrue(output["C"]["same_family_excluded"])

    def test_drift_before_scheduling(self):
        with patch.object(routes.subprocess, "run") as command:
            for arm in ("A", "B"):
                contract = self.root / arm / "beacon/CONTRACT.md"
                before = contract.read_bytes()
                contract.write_bytes(before + b" ")
                with self.assertRaises(ValueError):
                    self.inspect()
                contract.write_bytes(before)
            config = routes.read_json(self.active)
            next(row for row in config if row["id"] == "codex-cli")["argv"][0] = "other"
            self.active.write_bytes(kit.canonical(config))
            with self.assertRaises(ValueError):
                self.inspect()
            # Even a simultaneous edit of the local reference and user route must stop.
            next(row for row in config if row["id"] == "codex-cli")["argv"][0] = "codex"
            next(row for row in config if row["id"] == "codex-cli")["rank"] += 1
            self.active.write_bytes(kit.canonical(config))
            with patch.object(routes, "ROUTES", self.active), self.assertRaises(ValueError):
                self.inspect()
            self.active.write_bytes(routes.ROUTES.read_bytes())
            self.state.write_text('{"pools":{"openai":{"until":"tomorrow"}}}')
            with self.assertRaises(ValueError):
                self.inspect()
            self.state.write_text('{"pools":{}}')
            (self.root / "private/plan.json").write_text('{"authorized_starts":1}')
            with self.assertRaises(ValueError):
                self.inspect()
            command.assert_not_called()


if __name__ == "__main__":
    unittest.main()
