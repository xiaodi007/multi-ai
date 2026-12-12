#!/usr/bin/env python3
"""Offline replay of the first Keel review and paired handoff parser cases."""

import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


FROZEN_RUN = "60d21668-aaa1-4a14-9cb7-5b7974562adf"
FROZEN_CHECKSUM = "1e47a1fc92f15d724842cd17afcb299d368ed3e15d66908e75e9d12c2c766ddc"
READBACK_BUDGETS = (1536, 4096, 16384)
QUERY_SOURCE = b"// Fixture\n\n// Query state\nconst enabled = false;\n"
ARRIVAL_PATH = "apps/ui/PurchaseArrivalsPanel.tsx"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read_json(path):
    return json.loads(path.read_bytes())


def run(argv, cwd, env):
    return subprocess.run(argv, cwd=cwd, env=env, capture_output=True, timeout=30)


def anchor_key(anchor):
    return anchor["seat"], anchor["byte_start"], anchor["byte_end"]


@dataclass
class Generation:
    handoff: Path
    index: dict
    reports: dict
    brief: dict = None

    @classmethod
    def load(cls, handoff):
        folder = handoff.parent
        manifest = read_json(handoff)
        require(
            manifest["status"] == "complete"
            and manifest["run_id"] == folder.name
            and manifest["complete_seats"] == manifest["target_seats"] == 2,
            "expected one complete two-seat generation",
        )
        expected_files = manifest["artifacts"]
        for name, info in expected_files.items():
            require(digest((folder / name).read_bytes()) == info["sha256"], f"artifact mismatch: {name}")
        reports = {}
        for seat in manifest["seats"]:
            report = folder / "reports" / f'{seat["route"]}.md'
            body = report.read_bytes()
            require(
                seat["status"] == "ok"
                and seat["report"] == f"runs/{folder.name}/reports/{report.name}"
                and digest(body) == seat["report_sha256"],
                f"report mismatch: {report.name}",
            )
            reports[seat["route"]] = body
        require(len(reports) == 2, "expected two distinct reports")
        index = read_json(folder / "findings.json")
        require(
            index["run_id"] == folder.name and index["status"] == "complete" and index["anchor_schema"] == 1,
            "finding index does not match the generation",
        )
        result = cls(handoff, index, reports)
        ids = set()
        for _, row in result.entries():
            finding = row["finding_id"]
            require(finding not in ids and row["anchors"], f"duplicate ID or missing anchors: {finding}")
            ids.add(finding)
            for anchor in row["anchors"]:
                result.original(anchor)
        return result

    def entries(self):
        for key, kind in (("rows", "located"), ("unaligned", "unaligned")):
            for row in self.index[key]:
                yield kind, row

    def original(self, anchor):
        seat, start, end = anchor_key(anchor)
        body = self.reports[seat]
        require(0 <= start < end <= len(body), f"invalid report span: {seat}:{start}-{end}")
        return body[start:end].decode("utf-8")


def replay_reports(binary, root, reports, sources):
    """Run review with only local cat adapters and a private Git snapshot."""
    root.mkdir()
    tree = root / "source"
    tree.mkdir()
    config = root / "config"
    config.mkdir()
    env = {
        "HOME": str(root),
        "PATH": "/usr/bin:/bin",
        "MULTI_AI_CONFIG_DIR": str(config),
        "MULTI_AI_STATE_DIR": str(root / "state"),
        "AI_LEDGER_FILE": "off",
        "GIT_CONFIG_NOSYSTEM": "1",
    }
    for name, contents in sources.items():
        path = tree / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(contents)
    for args in (["init", "-q", "--template="], ["add", "--", "."]):
        require(run(["git", *args], tree, env).returncode == 0, f"isolated git {args[0]} failed")

    routes = []
    for seat, body in reports.items():
        report = root / f"{seat}.md"
        report.write_bytes(body)
        routes.append({
            "id": seat, "legacy_id": seat, "pool": seat, "family": seat, "label": seat,
            "agentic": True, "cost": "sub", "rank": 1, "argv": ["/bin/cat", str(report)],
            "extract": "stdout", "default_timeout": 10,
        })
    (config / "routes.json").write_text(json.dumps(routes), encoding="utf-8")
    output = root / "review"
    args = [binary, "review", "Replay local reports.", "--cwd", ".", "--format", "brief",
            "--no-quota", "--seats", "2", "--outdir", str(output)]
    for seat in reports:
        args.extend(["--only", seat])
    result = run(args, tree, env)
    require(result.returncode == 0 and len(result.stdout) <= 4096, "offline brief failed or exceeded 4096 bytes")
    brief = json.loads(result.stdout)
    require(brief["workspace_protections"]["source_grounding"] == "checked", "replay lacks Git source grounding")
    generation = Generation.load(output / "runs" / brief["run_id"] / "handoff.json")
    require(generation.reports == reports, f"offline review changed report bytes: {root.name}")
    generation.brief = brief
    return generation, len(result.stdout), env


def show(binary, generation, finding, budget, cwd, env):
    return run([binary, "handoff", "show", str(generation), "--finding", finding,
                "--max-bytes", str(budget), "--json"], cwd, env)


def check_budget(binary, sample, budget, cwd, env):
    truncated = []
    sizes = []
    for kind, row in sample.entries():
        finding = row["finding_id"]
        result = show(binary, sample.handoff, finding, budget, cwd, env)
        require(result.returncode == 0 and len(result.stdout) <= budget, f"readback failed or over budget: {finding}")
        response = json.loads(result.stdout)
        require(
            response["ok"] and response["finding_id"] == finding and response["entry_type"] == kind
            and response["run_id"] == sample.index["run_id"] and response["generation_status"] == "complete",
            f"readback identity mismatch: {finding}",
        )
        remaining = Counter(map(anchor_key, row["anchors"]))
        excerpts = response["excerpts"]
        require(excerpts, f"missing readback excerpts: {finding}")
        for excerpt in excerpts:
            key = anchor_key(excerpt)
            require(remaining[key] > 0 and excerpt["report"] == f"reports/{key[0]}.md", f"unexpected anchor: {finding}")
            remaining[key] -= 1
            original = sample.original(excerpt)
            text = excerpt["excerpt"]
            require(
                text and original.startswith(text) and excerpt["truncated"] == (text != original),
                f"readback is not the reported original or prefix: {finding}",
            )
        omitted = sum(remaining.values())
        shortened = omitted > 0 or any(e["truncated"] for e in excerpts)
        require(response["omitted_excerpts"] == omitted and response["truncated"] == shortened, f"bad truncation metadata: {finding}")
        if shortened:
            truncated.append(finding)
        sizes.append(len(result.stdout))
    return {"budget": budget, "readbacks": len(sizes), "peak_bytes": max(sizes, default=0),
            "total_bytes": sum(sizes),
            "truncated_ids": truncated}


def check_frozen(binary, frozen, root):
    checksum = (frozen / "SHA256SUMS").read_bytes()
    require(digest(checksum) == FROZEN_CHECKSUM, "Keel frozen checksum file differs from the pinned digest")
    for line in checksum.decode("utf-8").splitlines():
        expected, name = line.split("  ", 1)
        path = (frozen / name).resolve()
        require(path.is_relative_to(frozen) and digest(path.read_bytes()) == expected, f"frozen file mismatch: {name}")

    sample = Generation.load(frozen / "runs" / FROZEN_RUN / "handoff.json")
    frozen_brief = (frozen / "brief.json").read_bytes()
    require(len(frozen_brief) <= 4096 and json.loads(frozen_brief)["run_id"] == FROZEN_RUN,
            "frozen brief has the wrong generation or exceeds 4096 bytes")
    entries = list(sample.entries())
    anchors = [anchor_key(a) for _, row in entries for a in row["anchors"]]
    require((len(entries), len(anchors), len(set(anchors))) == (31, 62, 30), "frozen index inventory changed")
    sources = {
        name: (frozen / "source" / name).read_bytes()
        for name in read_json(frozen / "provenance.json")["snapshot_source_sha256"]
    }
    replay, brief_bytes, env = replay_reports(binary, root, sample.reports, sources)
    reparsed_spans = {anchor_key(a) for _, row in replay.entries() for a in row["anchors"]}
    missing_spans = sum(not any(seat == new_seat and lo <= start and end <= hi
                                for new_seat, lo, hi in reparsed_spans)
                        for seat, start, end in set(anchors))
    # New rows can split a previously aggregated entry. Compare original
    # citations separately so a changed denominator cannot hide lost evidence.
    def representatives(generation):
        locations = {(row["path"], row["start_line"]) for row in generation.index["rows"]}
        grounded = {(row["path"], row["start_line"]) for row in generation.index["rows"]
                    if row["ungrounded"] is False}
        return locations, grounded

    previous, before = representatives(sample)
    current, after = representatives(replay)
    recovered = lost = missing_locations = 0
    for location in previous:
        matches = [new for new in replay.index["rows"]
                   if any((c["path"], c["line"]) == location for c in new["citations"])]
        missing_locations += not matches
        verified = any(new["ungrounded"] is False for new in matches)
        recovered += location not in before and verified
        lost += location in before and not verified
    budgets = [check_budget(binary, sample, budget, root, env) for budget in READBACK_BUDGETS]
    require(not budgets[-1]["truncated_ids"], "maximum budget no longer contains the complete frozen spans")

    altered = root / "tampered" / "runs" / FROZEN_RUN
    shutil.copytree(sample.handoff.parent, altered)
    for path in [altered, *altered.rglob("*")]:
        path.chmod(0o700 if path.is_dir() else 0o600)
    first = entries[0][1]
    seat = first["anchors"][0]["seat"]
    report = altered / "reports" / f"{seat}.md"
    body = sample.reports[seat]
    report.write_bytes(bytes([body[0] ^ 1]) + body[1:])
    mismatch = show(binary, altered / "handoff.json", first["finding_id"], READBACK_BUDGETS[0], root, env)
    require(mismatch.returncode == 1 and json.loads(mismatch.stdout)["error"]["code"] == "REPORT_HASH_MISMATCH",
            "equal-length one-byte report change was not rejected")
    return {
        "run_id": FROZEN_RUN,
        "checksum_file_sha256": FROZEN_CHECKSUM,
        "report_sha256": {seat: digest(body) for seat, body in sample.reports.items()},
        "frozen_brief_bytes": len(frozen_brief),
        "frozen_entries": len(entries), "anchor_links": len(anchors), "unique_spans": len(set(anchors)),
        "budgets": budgets, "modified_report": "REPORT_HASH_MISMATCH",
        "parser_replay": {
            "brief_bytes": brief_bytes,
            "located": len(replay.index["rows"]),
            "unaligned": len(replay.index["unaligned"]),
            "conflicts": sum(row["kind"] == "结论相反" for row in replay.index["rows"]),
            "ungrounded": sum(row["ungrounded"] is True for row in replay.index["rows"]),
            "unique_spans": len(reparsed_spans),
            "distinct_citations": len({(c["path"], c["line"]) for row in replay.index["rows"]
                                       for c in row["citations"]}),
            "previous_distinct_locations": len(previous),
            "previous_distinct_grounded": len(before),
            "current_distinct_locations": len(current),
            "current_distinct_grounded": len(after),
            "previous_spans_not_contained": missing_spans,
            "previous_locations_missing": missing_locations,
            "previous_grounding_lost": lost,
            "previous_grounding_gained": recovered,
        },
    }


def paired_cases(binary, root):
    def review(name, left, right, sources):
        reports = {"seat-a": left.encode("utf-8"), "seat-b": right.encode("utf-8")}
        generation, _, _ = replay_reports(binary, root / name, reports, sources)
        return generation.index["rows"]

    def summarize(rows):
        return [{key: r[key] for key in ("location", "kind", "verdicts", "ungrounded")} for r in rows]

    real = review("explicit-conflict",
                  "### [P1] CONFIRMED\n\n位置 src/query.ts:4。",
                  "### [P1] REFUTED\n\n位置 src/query.ts:4。",
                  {"src/query.ts": QUERY_SOURCE})
    require(any(r["location"] == "src/query.ts:4" and r["kind"] == "结论相反"
                and r["verdicts"] == {"seat-a": True, "seat-b": False} for r in real),
            "control failed: explicit opposed verdicts must remain visible")
    incidental = review("incidental-words",
                        "src/query.ts:4 的参数为 `enabled: false`；禁用时 isLoading 为 false。",
                        "src/query.ts:4 通读后确认组件只消费查询状态。",
                        {"src/query.ts": QUERY_SOURCE})
    neutral = all(r["kind"] != "结论相反" and all(v is None for v in r["verdicts"].values()) for r in incidental)

    ambiguous = review("ambiguous-path", "核查 drawers.tsx:4。", "检查 drawers.tsx:4。",
                       {name: QUERY_SOURCE for name in ("apps/purchase/drawers.tsx", "apps/inventory/drawers.tsx")})
    require(ambiguous and all(r["location"] == "drawers.tsx:4" and r["ungrounded"] is True
                              and r["source_span_sha256"] is None for r in ambiguous),
            "control failed: an ambiguous bare filename must stay ungrounded")
    paired = review("full-and-short-path",
                    "核查 PurchaseArrivalsPanel.tsx:4 的查询调用。",
                    f"核查 {ARRIVAL_PATH}:4 的查询调用。",
                    {ARRIVAL_PATH: QUERY_SOURCE})
    canonical = len(paired) == 1 and any(
        r["location"] == f"{ARRIVAL_PATH}:4" and set(r["seats"]) == {"seat-a", "seat-b"}
        and r["ungrounded"] is False and r["source_span_sha256"] == digest(QUERY_SOURCE.splitlines()[3])
        for r in paired
    )
    mixed = review("ambiguous-and-full", "CONFIRMED drawers.tsx:4",
                   "REFUTED apps/purchase/drawers.tsx:4",
                   {name: QUERY_SOURCE for name in ("apps/purchase/drawers.tsx", "apps/inventory/drawers.tsx")})
    require(len(mixed) == 2 and not any(r["kind"] == "结论相反" for r in mixed)
            and any(r["location"] == "drawers.tsx:4" and r["ungrounded"] is True for r in mixed),
            "control failed: explicit path absorbed an ambiguous basename")
    distinct = review("different-claims", "### [P1] CONFIRMED duplicate request\n\nsrc/query.ts:4",
                      "### [P1] REFUTED invalid cookie\n\nsrc/query.ts:4",
                      {"src/query.ts": QUERY_SOURCE})
    require(len(distinct) == 2 and all(len(r["anchors"]) == 1 for r in distinct),
            "control failed: different claims at the same location must retain separate evidence")
    contradictory = review("one-seat-conflict",
                           "| src/query.ts:4 | CONFIRMED | lock leak |\n| src/query.ts:4 | REFUTED | lock leak |",
                           "无关联发现。", {"src/query.ts": QUERY_SOURCE})
    require(len(contradictory) == 2 and {r["verdicts"]["seat-a"] for r in contradictory} == {True, False},
            "control failed: same seat overwritten its earlier verdict")
    source = "### [P1] 复现\r\n\r\n```text\r\nsrc/query.ts:4 REFUTED\r\n```\r\n\r\n判定：CONFIRMED\r\n"
    long_report = (source + '🧪证据 "引号"\r\n' * 250 + "完整尾段。").encode("utf-8")
    sample, _, env = replay_reports(binary, root / "unicode",
                                    {"seat-a": long_report, "seat-b": b"Other."},
                                    {"src/query.ts": QUERY_SOURCE})
    require(len(sample.index["rows"]) == 1 and sample.index["rows"][0]["verdicts"]["seat-a"] is True,
            "control failed: fenced verdict changed an explicit decision")
    reads = [check_budget(binary, sample, budget, root, env) for budget in READBACK_BUDGETS]
    require(reads[0]["truncated_ids"] and not reads[-1]["truncated_ids"],
            "control failed: expected a truncated preview and a complete Unicode readback")
    return {
        "controls": {"explicit_conflict": summarize(real), "ambiguous_path": summarize(ambiguous),
                     "ambiguous_and_full": summarize(mixed), "different_claims": summarize(distinct),
                     "one_seat_conflict": summarize(contradictory), "unicode_budgets": reads},
        "targets": {
            "no_verdict_from_incidental_words": {"met": neutral, "observed": summarize(incidental)},
            "canonical_path_from_same_cluster": {"met": canonical, "observed": summarize(paired)},
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--frozen", type=Path, help="optional private Keel frozen directory")
    parser.add_argument("--strict-candidates", action="store_true", help="exit 2 for any unmet candidate target")
    args = parser.parse_args()
    binary = str(args.binary.resolve())
    try:
        with tempfile.TemporaryDirectory(prefix="multi-ai-keel-replay-") as directory:
            root = Path(directory).resolve()
            result = {}
            if args.frozen is not None:
                result["keel"] = check_frozen(binary, args.frozen.resolve(), root / "keel")
            result.update(paired_cases(binary, root))
    except (OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        parser.exit(1, f"offline replay failed: {error}\n")
    print(json.dumps(result, ensure_ascii=False, indent=2))
    unmet = any(not item["met"] for item in result["targets"].values())
    return 2 if args.strict_candidates and unmet else 0


if __name__ == "__main__":
    raise SystemExit(main())
