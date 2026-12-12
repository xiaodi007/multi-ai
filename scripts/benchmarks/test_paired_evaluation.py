"""Deterministic cases for the offline paired evaluation. No provider clients."""
from copy import deepcopy
import json
from pathlib import Path
import unittest

import paired_evaluation as paired

EXAMPLE = Path(__file__).with_name("paired_example.json")


def sample():
    return json.loads(EXAMPLE.read_text(encoding="utf-8"))[0]


class PairedEvaluation(unittest.TestCase):
    def test_class_breakdown_and_incomplete_challenge_identity(self):
        case = sample()
        for kind in ("pending", "false_positive", "duplicate", "design"):
            case["C"]["findings"].append({"issue_id": kind, "verdict": kind, "evidence": "fixture"})
        result = paired.score([case])["tasks"][0]
        self.assertEqual(result["C"]["by_verdict"]["defect"], ["boundary", "stale"])
        self.assertEqual(result["C"]["by_verdict"]["design"], ["design"])
        self.assertEqual(result["C"]["by_verdict"]["pending"], ["pending"])
        self.assertEqual(result["B_to_C"]["new_issues"], ["boundary"])
        case["C"]["attempts"].append({"route":"unresolved", "family":"another", "status":"ok"})
        challenge = paired.score([case])["tasks"][0]["B_to_C"]
        self.assertIsNone(challenge["new_issues"])
        self.assertIn("identity", challenge["reasons"])

    def test_repeated_claims_and_disagreements_need_adjudication(self):
        case = sample()
        result = paired.score([case])
        row = result["tasks"][0]
        self.assertEqual(row["B"]["verified"], ["stale"])
        self.assertEqual(row["C"]["verified"], ["boundary", "stale"])
        self.assertEqual(row["B_to_C"]["new_issues"], ["boundary"])
        self.assertEqual(row["B_to_C"]["host_min_per_new"], 6)
        self.assertEqual(result["groups"][0]["host_min_per_new"], 6)
        self.assertEqual(row["B_to_C"]["incremental_wait_s"], 37)
        self.assertEqual(row["A_to_B"]["host_token_savings"], 0.25)
        self.assertEqual(row["A"]["host"]["uncached_input_tokens"], 70)
        self.assertEqual(row["A"]["host"]["total_tokens"], 120)

    def test_critical_miss_and_failure_costs_are_not_dropped(self):
        case = sample()
        case["critical"].append("boundary")
        case["B"]["attempts"].insert(0, {"route":"first", "model":"fallback-test",
            "family":"other", "status":"timeout", "wait_s":301})
        case["B"]["takeover_min"] = 7
        case["B"]["host"].pop("cached_input_tokens")
        result = paired.score([case])
        row = result["tasks"][0]
        self.assertEqual(row["B"]["critical_misses"], ["boundary"])
        self.assertEqual(row["C"]["critical_misses"], [])
        self.assertIn("critical_miss", row["A_to_B"]["reasons"])
        self.assertIsNone(row["A_to_B"]["host_token_savings"])
        self.assertEqual(row["B"]["failures"], ["timeout"])
        self.assertEqual(row["B"]["fallback_count"], 1)
        self.assertEqual(row["B"]["wait_s"], 341)
        self.assertEqual(row["B"]["takeover_min"], 7)
        self.assertIsNone(row["B"]["external"]["total_tokens"])
        self.assertIsNone(row["B"]["host"]["uncached_input_tokens"])
        self.assertEqual(result["groups"][0]["eligible_pairs"], 0)
        self.assertEqual(result["groups"][0]["B"]["wait_s"], 341)

    def test_no_gain_and_missing_data_are_not_zero_cost(self):
        case = sample()
        case["C"]["findings"] = case["C"]["findings"][:1]
        case["B"]["host"] = {}
        case["B"]["technical"] = "failed"
        case["B"]["adoption"] = "partial"
        row = paired.score([case])["tasks"][0]
        self.assertEqual(row["B_to_C"]["new_issues"], [])
        self.assertIsNone(row["B_to_C"]["host_min_per_new"])
        self.assertEqual(row["B_to_C"]["incremental_wait_s"], 37)
        self.assertIsNone(row["A_to_B"]["host_token_savings"])
        self.assertIn("technical", row["A_to_B"]["reasons"])
        self.assertEqual(row["B"]["adoption"], "partial")
        self.assertIsNone(row["B"]["host"]["total_tokens"])

    def test_only_explicit_accepted_unique_issues_lower_unit_cost(self):
        case = sample()
        for claim in case["C"]["findings"]:
            claim.pop("accepted", None)
        row = paired.score([case])["tasks"][0]
        self.assertEqual(row["B_to_C"]["new_defects"], ["boundary"])
        self.assertIsNone(row["B_to_C"]["new_accepted"])
        self.assertIsNone(row["B_to_C"]["host_min_per_new"])
        for claim in case["C"]["findings"]:
            claim["accepted"] = False
        row = paired.score([case])["tasks"][0]
        self.assertEqual(row["B_to_C"]["new_accepted"], [])
        self.assertIsNone(row["B_to_C"]["host_min_per_new"])
        case["C"]["findings"][1]["accepted"] = True
        with self.assertRaises(ValueError):
            paired.score([case])

    def test_equivalence_identity_and_strata(self):
        first = sample()
        more = deepcopy(first)
        more["task"] = "another"
        more["A"]["host"]["input_tokens"] += 60
        rows = paired.score([first, more])["groups"]
        self.assertEqual(rows[0]["n"], 2)
        self.assertAlmostEqual(rows[0]["host_token_savings"], 1 - 180 / 300)
        more["B"]["attempts"][0]["model"] = "different"
        self.assertEqual(len(paired.score([first, more])["groups"]), 2)
        more["A_B_equivalent"] = False
        more["C"]["attempts"][0]["family"] = more["B"]["author_family"]
        row = paired.score([more])["tasks"][0]
        self.assertIsNone(row["A_to_B"]["host_token_savings"])
        self.assertIn("quality", row["A_to_B"]["reasons"])
        self.assertIn("family", row["B_to_C"]["reasons"])
        self.assertIsNone(row["B_to_C"]["new_issues"])
        more["C"]["artifact_sha256"] = "0" * 64
        self.assertIn("artifact", paired.score([more])["tasks"][0]["B_to_C"]["reasons"])

    def test_alternate_spelling_cannot_bypass_independence_or_issue_keys(self):
        case = sample()
        case["C"]["attempts"][0]["family"] = "  IMPLEMENTER "
        self.assertIn("family", paired.score([case])["tasks"][0]["B_to_C"]["reasons"])
        case["C"]["findings"][0]["issue_id"] += " "
        with self.assertRaises(ValueError):
            paired.score([case])

    def test_no_unverified_credit_bad_counts_or_duplicate_pairs(self):
        with self.assertRaises(ValueError):
            paired.score([sample(), sample()])
        for key, value in [("rework_min", -1), ("screen_min", True), ("screen_min", float("nan"))]:
            case = sample()
            case["C"][key] = value
            with self.assertRaises(ValueError):
                paired.score([case])
        for value in (True, -1, 101, 1.2):
            case = sample()
            case["A"]["host"]["cached_input_tokens"] = value
            with self.assertRaises(ValueError):
                paired.score([case])
        case = sample()
        del case["C"]["findings"][-1]["evidence"]
        with self.assertRaises(ValueError):
            paired.score([case])

    def test_offline_replay(self):
        root = Path(__file__).resolve().parents[2]
        binary = root / ("target/debug/multi-ai" if (root / "Cargo.toml").exists() else "bin/multi-ai")
        result = paired.replay(str(binary))
        self.assertGreater(result["full"]["bytes"], 0)
        self.assertGreater(result["adaptive"]["bytes"], result["brief_bytes"])
        self.assertEqual(result["full"]["critical_misses"], ["omitted"])
        self.assertEqual(result["adaptive"]["critical_misses"], ["omitted"])
        self.assertTrue(result["adaptive"]["truncations"])
        self.assertFalse(result["adaptive"]["secondary_missing"])
        self.assertEqual(result["missed_by_index"], [])
        self.assertEqual(result["wrong_groups"], 0)
        self.assertEqual(result["opposed"], ["boundary"])


if __name__ == "__main__":
    unittest.main()
