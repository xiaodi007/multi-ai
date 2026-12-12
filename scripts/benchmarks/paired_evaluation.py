#!/usr/bin/env python3
"""Offline only. Replay synthetic reports or score locally adjudicated A/B/C trials."""

import argparse
from collections import Counter, defaultdict
import inspect
import json
import math
from pathlib import Path
import re
import subprocess
import tempfile

from keel_review_replay import READBACK_BUDGETS, digest, replay_reports, require, show


# These four faulty, self-contained functions ARE the synthetic source tree.
def stale(old, new):
    return new or old


def boundary(start, count):
    return list(range(start, start + count - 1))


def duplicate(values):
    return list(set(values))


def omitted(limit):
    return limit or 10


def replay(binary):
    """Measure bytes presented to the host. Inventory/hash checks are harness-only."""
    require(stale(7, 0) == 7 and boundary(5, 1) == [] and duplicate([3, 3]) == [3]
            and omitted(0) == 10, "synthetic counterexamples changed")
    source = {f"src/{fn.__name__}.py": inspect.getsource(fn).encode()
              for fn in (stale, boundary, duplicate, omitted)}
    # Each expected issue has primary evidence (the failure) and a secondary trigger.
    expected = {
        "stale": ("零值被旧值覆盖", "输入七和零应返回零"),
        "boundary": ("少取最后一项", "从五取一项应得到五"),
        "duplicate": ("相同记录被去重", "两笔同额交易应保留两条"),
        "omitted": ("零上限变成十", "零上限应原样保留"),
    }

    def claim(issue, verdict="CONFIRMED", filler=""):
        failure, trigger = expected[issue]
        return f"### [P1] {verdict}\n\n位置 src/{issue}.py:2。{failure}。{filler}{trigger}。"

    # False rebuttal, two reports of stale(), one unique finding, one absent critical issue.
    reports = {
        "seat-a": "\n\n".join([claim("stale"), claim("boundary")]).encode(),
        "seat-b": "\n\n".join([claim("stale"), claim("boundary", "REFUTED"),
                                claim("duplicate", filler="逐项检查列表的多重性。"*145)]).encode(),
    }

    def coverage(text, size):
        return {"bytes": size, "critical_misses": sorted(k for k, (p, _) in expected.items() if p not in text),
                "secondary_missing": sorted(k for k, (p, s) in expected.items() if p in text and s not in text)}

    with tempfile.TemporaryDirectory(prefix="multi-ai-paired-") as temp:
        root = Path(temp).resolve() / "replay"
        generation, brief_size, env = replay_reports(binary, root, reports, source)
        opposed = []
        grouped = Counter()
        mixed = 0
        for _, row in generation.entries():
            bodies = [generation.original(a) for a in row["anchors"]]
            keys = {k for k, (marker, _) in expected.items() if any(marker in text for text in bodies)}
            mixed += int(len(keys) != 1)
            grouped.update(keys)
            if row.get("kind") == "结论相反":
                opposed.extend(keys)

        brief = generation.brief
        exposed = brief["top_findings"] + brief["top_unaligned"]
        excerpts = []
        sizes = Counter()
        truncated = Counter()
        for entry in exposed:
            for budget in READBACK_BUDGETS:
                result = show(binary, generation.handoff, entry["finding_id"], budget, root, env)
                require(result.returncode == 0 and len(result.stdout) <= budget, "failed or oversized readback")
                reply = json.loads(result.stdout)
                require(reply["ok"] and reply["finding_id"] == entry["finding_id"]
                        and reply["run_id"] == brief["run_id"], "wrong generation or finding")
                sizes[budget] += len(result.stdout)
                for span in reply["excerpts"]:
                    require(generation.original(span).startswith(span["excerpt"]), "excerpt not in source")
                    excerpts.append(span["excerpt"])
                if not reply["truncated"]:
                    break
                truncated[budget] += 1
        raw = b"\n".join(reports.values()).decode()
        adaptive = coverage("\n".join(excerpts), brief_size + sum(sizes.values()))
        adaptive.update(readback_bytes=dict(sizes), truncations=dict(truncated),
                        omitted=brief["omitted_findings"] + brief["omitted_unaligned"])
        return {"synthetic": True, "snapshot_sha256": {k: digest(v) for k, v in {**source, **reports}.items()},
                "full": coverage(raw, sum(map(len, reports.values()))),
                "brief_bytes": brief_size, "adaptive": adaptive, "opposed": sorted(opposed),
                "wrong_groups": mixed + sum(n - 1 for n in grouped.values()),
                "missed_by_index": sorted(k for k, (p, _) in expected.items() if p in raw and not grouped[k])}


VERDICTS = {"defect", "test", "docs", "design", "false_positive", "duplicate", "pending"}
TIMES = ("screen_min", "rework_min", "takeover_min")
TOKENS = ("input_tokens", "output_tokens", "cached_input_tokens", "uncached_input_tokens", "total_tokens")


def known(text):
    return isinstance(text, str) and text.strip().lower() not in {"", "unknown", "mixed"}


def issue_id(key):
    return known(key) and key not in {".", ".."} and re.fullmatch(r"[-a-zA-Z0-9_.]+", key)


def sha(value):
    return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value) is not None


def number(value, integer=False):
    if value is not None:
        require(type(value) in ((int,) if integer else (int, float)) and math.isfinite(value) and value >= 0,
                "invalid token count, time or cost")
    return value


def total(values):
    values = list(values)
    return sum(values) if values and None not in values else None


def usage(data):
    incoming, outgoing, cached = (number(data.get(k), True) for k in TOKENS[:3])
    require(cached is None or incoming is None or cached <= incoming, "cached input exceeds input")
    return dict(zip(TOKENS, [incoming, outgoing, cached,
                             None if None in (incoming, cached) else incoming - cached,
                             total([incoming, outgoing])]))


def stage(data, direct=False):
    findings = data["findings"]
    require(isinstance(findings, list), "findings must be an array")
    verified, accepted = {}, {}
    by_verdict = {kind: set() for kind in sorted(VERDICTS)}
    for row in findings:
        require(issue_id(row["issue_id"]) and row["verdict"] in VERDICTS and known(row.get("evidence")),
                "unverified adjudication")
        key, verdict = row["issue_id"], row["verdict"]
        by_verdict[verdict].add(key)
        if verdict in {"defect", "test", "docs"}:
            require(verified.setdefault(key, verdict) == verdict, "conflicting issue classifications")
            decision = row.get("accepted")
            if decision is not None:
                require(type(decision) is bool and accepted.setdefault(key, decision) == decision,
                        "conflicting or invalid acceptance")
        else:
            require(row.get("accepted") is None, "acceptance needs a useful, verified issue")
    attempts = data.get("attempts", [])
    require(isinstance(attempts, list) and not (direct and attempts), "unexpected calls in A")
    require(data.get("quality") in ("pass", "partial", "fail", None)
            and data.get("technical") in ("passed", "failed", None)
            and data.get("adoption") in ("adopted", "partial", "discarded", "deferred", None),
            "invalid assessment")
    require(data.get("quality") != "pass" or known(data.get("evidence")), "pass needs evidence")
    calls = []
    for attempt in attempts:
        require(known(attempt.get("status")) and known(attempt.get("route")), "missing attempt")
        calls.append({k: attempt.get(k) for k in ("route", "model", "family", "status")}
                     | {"wait_s": number(attempt.get("wait_s")), "usage": usage(attempt)})
    return {"verified": sorted(verified), "accepted": accepted,
            "by_verdict": {kind: sorted(ids) for kind, ids in by_verdict.items()},
            "defects": sorted(k for k, v in verified.items() if v == "defect"),
            "host": usage(data.get("host") or {}),
            "quality": data.get("quality"), "technical": data.get("technical"), "adoption": data.get("adoption"),
            "attempts": calls, "fallback_count": sum(x["route"] != y["route"] for x, y in zip(calls, calls[1:])),
            "failures": [call["status"] for call in calls if call["status"] != "ok"],
            "external": {k: total(c["usage"][k] for c in calls) for k in TOKENS},
            "wait_s": total(c["wait_s"] for c in calls), **{k: number(data.get(k)) for k in TIMES}}


def evaluate(case):
    require(case["size"] in ("lookup", "cross_file", "state") and case["order"] in ("ABC", "BAC", "BCA")
            and known(case["task"]) and known(case["version"])
            and all(sha(case[f"{name}_sha256"]) for name in ("snapshot", "scope", "rubric")),
            "missing frozen task, scope, order, version or rubric")
    require(isinstance(case["critical"], list) and all(map(issue_id, case["critical"])), "invalid critical issues")
    a, b, c = (stage(case[key], key == "A") for key in "ABC")
    critical = set(case["critical"])
    b_issues, c_issues = set(b["verified"]), set(c["verified"])
    for arm in (a, b):
        arm["critical_misses"] = sorted(critical - set(arm["verified"]))
    reasons = []
    if case.get("A_B_equivalent") is not True or any(v["quality"] != "pass" for v in (a, b)):
        reasons.append("quality")
    if any(v["technical"] != "passed" for v in (a, b)):
        reasons.append("technical")
    if any(v["critical_misses"] for v in (a, b)):
        reasons.append("critical_miss")
    if not known(case.get("host_model")) or not b["attempts"] or any(not known(v["model"]) for v in b["attempts"]):
        reasons.append("identity")
    if not a["host"]["total_tokens"] or b["host"]["total_tokens"] is None:
        reasons.append("usage")
    ab = {"reasons": reasons,
          "host_token_savings": None if reasons else 1 - b["host"]["total_tokens"] / a["host"]["total_tokens"]}

    reasons = []
    artifact = case["B"].get("artifact_sha256")
    if not sha(artifact) or artifact != case["C"].get("artifact_sha256"):
        reasons.append("artifact")
    author = case["B"].get("author_family")
    authors = [author] + [call["family"] for call in b["attempts"] if call["status"] == "ok"]
    families = {family.strip().lower() for family in authors if known(family)}
    if not all(map(known, authors)) or any(not known(call["family"]) or call["family"].strip().lower() in families
                                          for call in c["attempts"]):
        reasons.append("family")
    completed = [call for call in c["attempts"] if call["status"] == "ok"]
    if not completed:
        reasons.append("no_completed_challenge")
    elif any(not known(call["model"]) for call in completed):
        reasons.append("identity")
    new = None if reasons else sorted(c_issues - b_issues)
    accepted = None
    if new is not None and all(key in c["accepted"] for key in new):
        accepted = [key for key in new if c["accepted"][key]]
    minutes = total(c[k] for k in TIMES)
    bc = {"reasons": reasons, "new_issues": new, "new_accepted": accepted,
          "new_defects": None if reasons else sorted(set(c["defects"]) - b_issues),
          "incremental_wait_s": c["wait_s"],
          "host_min_per_new": minutes / len(accepted) if accepted and minutes is not None else None}
    c["critical_misses"] = None if reasons else sorted(critical - b_issues - c_issues)
    return {k: case.get(k) for k in ("task", "version", "size", "order", "host_model",
                                     "snapshot_sha256", "rubric_sha256", "scope_sha256")} | {
        "A": a, "B": b, "C": c, "A_to_B": ab, "B_to_C": bc}


def aggregate(rows):
    eligible = [r for r in rows if not r["A_to_B"]["reasons"]]
    ratio = (sum(r["B"]["host"]["total_tokens"] for r in eligible)
             / sum(r["A"]["host"]["total_tokens"] for r in eligible)) if eligible else None
    gain = [r["B_to_C"]["new_issues"] for r in rows if r["B_to_C"]["new_issues"] is not None]
    accepted = [r["B_to_C"]["new_accepted"] for r in rows if r["B_to_C"]["new_accepted"] is not None]
    out = {"n": len(rows), "known_acceptance_pairs": len(accepted),
           "new_accepted": sum(map(len, accepted)) if accepted else None,
           "eligible_pairs": len(eligible), "eligible_challenges": len(gain),
           "host_token_savings": None if ratio is None else 1 - ratio,
           "new_issues": sum(map(len, gain)) if gain else None}
    for arm in "ABC":
        data = [row[arm] for row in rows]
        out[arm] = {k: total(r[k] for r in data) for k in (*TIMES, "wait_s", "fallback_count")}
        out[arm]["failures"] = dict(Counter(status for r in data for status in r["failures"]))
        out[arm]["critical_misses"] = total(
            len(r["critical_misses"]) if r["critical_misses"] is not None else None for r in data)
        for key in ("host", "external"):
            out[arm][key] = {k: total(r[key][k] for r in data) for k in TOKENS}
    minutes = total(out["C"][k] for k in TIMES)
    out["host_min_per_new"] = (minutes / out["new_accepted"]
                               if (minutes is not None and len(accepted) == len(rows)
                                   and out["new_accepted"]) else None)
    return out


def score(cases):
    require(isinstance(cases, list) and cases, "expected a nonempty trial array")
    tasks = [evaluate(case) for case in cases]
    require(len({(v["task"], v["version"]) for v in tasks}) == len(tasks), "duplicate trial")
    groups = defaultdict(list)
    for task in tasks:
        identities = [tuple((a["route"], a["model"], a["family"]) for a in task[key]["attempts"]) for key in "BC"]
        groups[(task["size"], task["host_model"], *identities)].append(task)
    return {"tasks": tasks, "groups": [
        {"size": size, "host_model": host, "B_models": b, "C_models": c, **aggregate(rows)}
        for (size, host, b, c), rows in groups.items()]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--binary", type=Path, help="run the synthetic offline replay")
    mode.add_argument("--pairs", type=Path, help="score local A/B/C records, no execution")
    args = parser.parse_args()
    try:
        result = replay(str(args.binary.resolve())) if args.binary else score(json.loads(args.pairs.read_bytes()))
        print(json.dumps(result, ensure_ascii=False, indent=2, allow_nan=False))
    except (ValueError, KeyError, TypeError, AttributeError, OverflowError, OSError, subprocess.TimeoutExpired) as error:
        parser.exit(1, f"offline evaluation failed: {error}\n")


if __name__ == "__main__":
    main()
