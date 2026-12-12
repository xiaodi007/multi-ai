"""Coverage checks use only made-up reports and isolated local adapters."""
from pathlib import Path
import json
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from keel_review_replay import Generation
import replay_coverage as replay


class Coverage(unittest.TestCase):
    def test_commit_tree_detects_ambiguity_invisible_in_packet(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            def git(*args):
                return subprocess.check_output(["git", *args], cwd=tmp, env={
                    "HOME": tmp, "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
                }).decode().strip()
            git("init", "--template=", "-q")
            files = {"a/page.py": b"x\n", "a/item.py": b"y"}
            for name, body in {**files, "b/page.py": b"z"}.items():
                (root / name).parent.mkdir(exist_ok=True)
                (root / name).write_bytes(body)
            git("add", "--", ".")
            tree = git("write-tree")
            (root / "b/page.py").unlink()
            names = replay.tree_inventory(root, tree, files)
            sizes = replay.list_tree(root, tree, {"a/page.py", "b/page.py"})
            self.assertEqual({path: info[3] for path, info in sizes.items()}, {"a/page.py": b"2", "b/page.py": b"1"})
            rows = [{"path": "page.py", "start_line": 1}, {"path": "item.py", "start_line": 1},
                    {"path": "item.py", "start_line": None}, {"path": "missing.py", "start_line": 1}]
            self.assertEqual(replay.tree_candidates(rows, files, names),
                             {"multiple": 1, "in_range": 1, "file_only": 1, "absent": 1})
            with self.assertRaises(ValueError):
                replay.tree_inventory(root, tree, {"a/item.py": b"changed"})
            with self.assertRaises(ValueError):
                replay.tree_inventory(root, "HEAD", files)

    def test_gaps_union_per_seat_with_overlaps_unaligned_utf8_and_crlf(self):
        left = "# 开头\r\n甲乙丙\n建议检查 `page.py`\n丁\n---\n".encode()
        anchor = lambda a, b: {"seat": "left", "byte_start": left.index(a.encode()),
                               "byte_end": left.index(b.encode()) + len(b.encode())}
        a, b, c = anchor("甲", "乙"), anchor("乙", "丙"), anchor("丁", "丁")
        sample = Generation(None, {"rows": [{"anchors": [a, a, b]}], "unaligned": [{"anchors": [c]}]},
                            {"left": left, "right": b"no index"})
        gaps = replay.uncovered(sample, {"page.py"})
        self.assertEqual(gaps["indexed_bytes"], 12)
        self.assertEqual(gaps["outside_bytes"], len(left) + len(b"no index") - 12)
        self.assertEqual(gaps["nonblank_positions"], {"entire": 1, "prefix": 1, "between": 1, "suffix": 1})
        self.assertEqual(gaps["distinct_spans"], 3)
        self.assertEqual(gaps["either_hint_lines"], 1)
        self.assertEqual(gaps["gaps_mentioning_ambiguous_name"], 1)
        self.assertEqual(gaps["gaps_with_hints"], 1)
        self.assertNotIn("page.py", json.dumps(gaps))
        a["byte_start"] += 1
        self.assertRaises(UnicodeDecodeError, replay.uncovered, sample)

    def test_token_support_and_size_bound_stay_separate_from_identity(self):
        body = b"page.py:2 `marker`"
        anchor = {"seat": "one", "byte_start": 0, "byte_end": len(body)}
        row = {"path": "page.py", "start_line": 2, "anchors": [anchor], "ungrounded": True}
        sample = Generation(None, {"rows": [row]}, {"one": body})
        source = {"a/page.py": b"first\nmarker"}
        tree = {"a/page.py": [b"100644", b"blob", b"x", b"12"], "b/page.py": [b"100644", b"blob", b"y", b"1"]}
        stats = replay.ambiguous_evidence(sample, source, tree)
        self.assertEqual(stats["in_range_with_token"], 1)
        self.assertEqual(stats["links_with_size_exclusions"], 1)
        self.assertEqual(stats["candidate_paths"], 2)
        self.assertFalse(replay.matching_token("`mark`", row, source["a/page.py"]))
        self.assertFalse(replay.matching_token("`first`", row, source["a/page.py"]))
        self.assertNotIn("marker", json.dumps(stats))

    def test_commit_token_search_never_resolves_by_name_or_current_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            def git(*args):
                return subprocess.check_output(["/usr/bin/git", *args], cwd=root, env={
                    "HOME": tmp, "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1",
                }).decode().strip()
            git("init", "--template=", "-q")
            pinned = {"a/page.tsx": b"first\nshared uniqueHit\nfrozenOnly\n"}
            other = root / "b/page.tsx"
            for name, body in {**pinned, "b/page.tsx": b"uniqueHit\nshared uniqueHitExtra\notherOnly\n"}.items():
                (root / name).parent.mkdir()
                (root / name).write_bytes(body)
            git("add", "--", ".")
            commit = git("write-tree")
            other.write_text("first\nuniqueHit\nfrozenOnly")
            names = replay.list_tree(root, commit, {"a/page.tsx", "b/page.tsx"})
            reports, rows = {}, []
            for line, text in [(2, "`uniqueHit`"), (None, "`uniqueHit`"), (2, "`shared`"),
                               (None, "`frozenOnly`"), (1, "`shared`"), (None, "`otherOnly`"), (None, "plain")]:
                key = "s" + str(len(rows))
                reports[key] = text.encode()
                rows.append({"path": "page.tsx", "ungrounded": True, "start_line": line,
                             "anchors": [{"seat": key, "byte_start": 0, "byte_end": len(reports[key])}]})
            sample = Generation(None, {"rows": rows}, reports)
            stats = replay.compare_identifiers(root, commit, sample, pinned, names)
            self.assertEqual(stats, {"no_tokens": 1, "no_match": 1, "multiple": 2, "only_outside": 1,
                                     "only_frozen_file": 1, "only_frozen_range": 1})
            self.assertNotIn("uniqueHit", json.dumps(stats))
            names["b/page.tsx"][0] = b"120000"
            self.assertRaises(ValueError, replay.compare_identifiers, root, commit, sample, pinned, names)
            self.assertRaises(ValueError, replay.compare_identifiers, root, "HEAD", sample, pinned, names)

    def test_original_index_is_hash_bound_and_needs_no_replay(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            base = "runs/" + replay.FROZEN_RUN + "/"
            raw = json.dumps({"run_id": replay.FROZEN_RUN, "status": "complete",
                              "anchor_schema": 1, "rows": [], "unaligned": []}).encode()
            seats = [{"route": seat, "report": base + f"reports/{seat}.md", "status": "ok",
                      "report_sha256": replay.digest(b"test")} for seat in ("one", "two")]
            envelope = {"run_id": replay.FROZEN_RUN, "status": "complete", "seats": seats,
                        "artifacts": {"findings.json": {"sha256": replay.digest(raw)}}}
            files = {base + "findings.json": raw, base + "handoff.json": json.dumps(envelope).encode(),
                     "provenance.json": b'{"snapshot_source_sha256":{},"source_commit":"na"}',
                     **{s["report"]: b"test" for s in seats}}
            for name, data in files.items():
                (root / name).parent.mkdir(exist_ok=True, parents=True)
                (root / name).write_bytes(data)
            inventory = "".join(f"{replay.digest(data)}  {name}\n" for name, data in files.items()).encode()
            (root / "SHA256SUMS").write_bytes(inventory)
            with patch.object(replay, "FROZEN_CHECKSUM", replay.digest(inventory)), patch.object(
                    replay, "replay_reports", side_effect=AssertionError("unexpected replay")):
                result = replay.inspect_index(root, None)
                self.assertEqual(result["coverage"]["outside_bytes"], 8)
                (root / (base + "findings.json")).write_bytes(raw + b" ")
                self.assertRaises(ValueError, replay.inspect_index, root, None)

    def test_only_a_matching_explicit_path_can_have_a_direct_line_error(self):
        files = {"src/one.py": b"a\r\nb\n", "other/one.py": b"\n", "lib/two.py": b"c"}
        row = {"path": "two.py", "start_line": None, "citations": [{"path": "two.py"}]}
        self.assertEqual(replay.reason(row, files), ("unique_suffix_only", "file_only"))
        row["start_line"] = 2
        self.assertEqual(replay.reason(row, files), ("unique_suffix_only", "invalid_range"))
        row["citations"].append({"path": "lib/two.py"})
        self.assertEqual(replay.reason(row, files), ("other", None))
        row["path"] = "one.py"
        self.assertEqual(replay.reason(row, files), ("ambiguous_suffix", None))
        row.update(path="src/one.py", end_line=3)
        self.assertEqual(replay.reason(row, files), ("invalid_range", None))
        row["end_line"] = 2
        self.assertEqual(replay.reason(row, files), ("other", None))

    def test_template_identity_and_utf8_for_every_seat(self):
        anchor = {"seat": "left", "byte_start": 0, "byte_end": 3}
        right = {**anchor, "seat": "right"}
        sample = Generation(None, {"rows": [{"finding_id": "x", "anchors": [anchor, right]}],
                                   "unaligned": [{"finding_id": "y", "anchors": [anchor]}]},
                            {"left": "甲".encode(), "right": b"abc"})
        header = "finding_id\tseat\tbyte_start\tbyte_end\tissue_id\tverdict\tevidence\tscreen_min\n"
        final = "y\tleft\t0\t3\t\t\t\t\n"
        sheet = header + "x\tleft\t0\t3\t\t\t\t\nx\tright\t0\t3\t\t\t\t\n" + final
        self.assertEqual(replay.validate_sheet(sample, sheet), (3, 2))
        for bad in (sheet + final, sheet.removesuffix(final), sheet.replace("x\tleft", "z\tleft"),
                    sheet.replace("y\tleft", "y\tright"), sheet.rstrip("\n") + "7"):
            self.assertRaises(ValueError, replay.validate_sheet, sample, bad)
        anchor["byte_end"] = 2
        self.assertRaises(UnicodeDecodeError, replay.validate_sheet, sample, sheet)

    def test_reject_unpinned_private_input_without_exposing_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "private-name"
            path.mkdir()
            (path / "SHA256SUMS").write_bytes(b"secret-marker")
            result = subprocess.run([sys.executable, "-B", replay.__file__, "--binary", "unused",
                                     "--frozen-root", tmp], env={"HOME": tmp}, capture_output=True)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, b"")
            self.assertEqual(result.stderr, b"offline coverage could not be verified\n")

    def test_synthetic_cli_readback_and_preview(self):
        binary = Path(__file__).resolve().parents[2] / "target/debug/multi-ai"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve() / "replay"
            result = replay.coverage(str(binary), root, *replay.synthetic_inputs())
            self.assertFalse(list(root.rglob("finding-verdicts.jsonl")))
            self.assertFalse(list(root.rglob("feedback.jsonl")))
        self.assertEqual(result["reasons"], {"ambiguous_suffix": 1, "unique_suffix_only": 1,
                                            "no_snapshot_match": 1, "invalid_range": 1, "other": 0})
        self.assertEqual(result["unique_suffix_line_check"]["in_range"], 1)
        self.assertEqual(result["grounded"], 1)
        self.assertEqual(result["template_rows"], 5)
        self.assertEqual(result["unreviewed"], 5)
        self.assertEqual(result["readbacks"], 5)
        self.assertEqual(result["truncated_at_max"], 0)
        self.assertNotIn(".rs", json.dumps(result))


if __name__ == "__main__":
    unittest.main()
