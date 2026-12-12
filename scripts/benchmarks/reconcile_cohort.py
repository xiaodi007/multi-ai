#!/usr/bin/env python3
"""Read-only implementation counts for one target branch and explicit worktree roots."""

import argparse
from collections import Counter
from dataclasses import dataclass
from datetime import datetime
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess
from typing import Optional
from uuid import UUID


def timestamp(value):
    instant = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if instant.tzinfo is None:
        raise ValueError("a UTC offset is required")
    return instant


def local_git(repository, *args):
    return subprocess.run(
        ["/usr/bin/git", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", *args],
        cwd=repository, capture_output=True,
        env={"PATH": "/usr/bin:/bin", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null",
             "GIT_OPTIONAL_LOCKS": "0", "GIT_NO_LAZY_FETCH": "1", "GIT_ALLOW_PROTOCOL": "",
             "GIT_NO_REPLACE_OBJECTS": "1"}, check=True, timeout=15).stdout


def branch_tip(repository, ref):
    if not ref.startswith("refs/heads/"):
        raise ValueError("expected refs/heads/branch")
    return local_git(repository, "show-ref", "--verify", "--hash", ref).decode("ascii").strip()


def attempts(directory, since, until, roots):
    # Scope only. Leave report integrity, decisions and Git inference to the Rust command.
    path = directory / "manifest.json"
    if directory.is_symlink() or path.is_symlink() or not path.is_file():
        raise ValueError("missing or invalid manifest")
    data = json.loads(path.read_bytes())
    if data["command"] != "implement" or not since <= timestamp(data["started_at"]) < until:
        return []
    run = data["run_id"]
    if str(UUID(run)) != run or run != directory.name:
        raise ValueError("run mismatch")
    records = {r["attempt_id"]: r["result"] for r in data["reports"]}
    if len(records) != len(data["reports"]):
        raise ValueError("duplicate attempt")
    current = data.get("current_status") or {}
    if current.get("attempt_id"):
        records.setdefault(current["attempt_id"], current)
    if not records:
        raise ValueError("no attempt")
    selected = []
    for attempt, status in records.items():
        cwd = Path(status["cwd"])
        if (not cwd.is_absolute() or ".." in cwd.parts or attempt in (".", "..")
                or not re.fullmatch(r"[-0-9A-Za-z_.]+", attempt)):
            raise ValueError("invalid scope or attempt")
        if any(cwd.is_relative_to(root) and cwd.resolve().is_relative_to(root.resolve()) for root in roots):
            selected.append((run, attempt, data, status))
    return selected


def inspect(binary, state, run, attempt, ref, tip):
    result = subprocess.run(
        [binary, "outcome", "reconcile", "--run", run, "--report", attempt, "--into", ref, "--json"],
        capture_output=True, check=True, timeout=60,
        env={"PATH": "/usr/bin:/bin", "HOME": str(Path.home()), "MULTI_AI_STATE_DIR": str(state),
             "AI_LEDGER_FILE": "off"})
    row, = json.loads(result.stdout)
    evidence = row["evidence"]
    if (row["run_id"] != run or row["attempt_id"] != attempt or row["applied"] is not False
            or evidence["ref"] != ref or evidence.get("target_commit", tip) != tip
            or (row["outcome"] != "unknown" and "target_commit" not in evidence)):
        raise ValueError("run, attempt, mode or target changed")
    return row


# Only emit fixed categories, never paths, status strings from reports, or raw Git diagnostics.
REASONS = {
    "incomplete or damaged report; no automatic outcome": "no_eligible_report",
    "git unavailable or worktree missing": "git_or_worktree_unavailable",
    "runtime branch deleted; no reliable commit association": "deleted_branch",
    "no attempt file changes to attribute": "no_delta",
    "branch no longer descends from pre-run HEAD": "branch_rewritten",
    "host commit does not match the complete set of attempt paths": "commit_files_differ",
    "attempt paths not all present in target diff": "target_files_differ",
    "ambiguous association or subsequent commits; rework cannot be inferred": "ambiguous_commits",
    "candidate commit only on feature branch; no attempt files in target diff": "branch_only",
    "single host commit is target ancestor and attempt files occur in base..target diff": "merged",
}


@dataclass(frozen=True)
class Change:
    cwd: str
    start: datetime
    finish: Optional[datetime]
    kind: str
    problem: str
    head: str
    branch: str
    before: str
    after: str
    files: frozenset
    fingerprint: str


def change(data, status, row):
    # Keep only metadata needed for adjacency. No report bodies or raw responses.
    start = timestamp(data["started_at"])
    try:
        finish = timestamp(data["finished_at"])
    except (KeyError, AttributeError, ValueError):
        finish = None
    before, after = status.get("git_before") or {}, status.get("git_after") or {}
    head, branch = before.get("head"), before.get("branch")
    pre, post = before.get("files_sha256"), after.get("files_sha256")
    files = status.get("changed_files")
    kind = row["execution_status"]
    if kind not in ("timeout", "cancelled"):
        kind = "report"
    problem = ""
    if (status.get("run_id") != row["run_id"] or status.get("attempt_id") != row["attempt_id"]
            or not isinstance(head, str) or not re.fullmatch(r"[0-9a-f]{40}(?:[0-9a-f]{24})?", head)
            or not isinstance(branch, str) or not branch.strip()):
        problem = "unstable_identity"
    elif kind == "report" and status.get("status") == "hook_blocked" and row["report_evidence"] == "unregistered":
        problem = "hook_blocked"
    elif head != after.get("head") or branch != after.get("branch"):
        problem = "unstable_identity"
    elif kind != "report" and (data.get("status") != "error" or status.get("status") != kind
                               or status.get("complete") is not False or status.get("summary_published")
                               or row["report_evidence"] != "unregistered"):
        problem = "invalid_status"
    elif kind == "report" and (row["report_evidence"] not in ("intact", "retained_copy")
                               or status.get("complete") is not True or data.get("status") != "complete"):
        problem = "unverified_report"
    elif not finish or finish < start:
        problem = "ambiguous_time"
    elif not all(isinstance(h, str) and re.fullmatch("[0-9a-f]{64}", h) for h in (pre, post)):
        problem = "missing_snapshot"
    elif (not isinstance(files, list) or not files or files != row["changed_files"] or pre == post
          or any(not isinstance(p, str) or not p.strip() or Path(p).is_absolute()
                 or ".." in Path(p).parts or str(Path(p)) != p or p == "." for p in files)
          or len(set(files)) != len(files)):
        problem = "invalid_delta"
    report_hash = next((r.get("report_sha256") for r in data["reports"] if r["attempt_id"] == row["attempt_id"]), None)
    identity = [row["run_id"], row["attempt_id"], kind, status["cwd"], data["started_at"], data.get("finished_at"),
                head, branch, pre, post, report_hash, sorted(files) if not problem else None]
    digest = sha256(json.dumps(identity, separators=(",", ":")).encode()).hexdigest()
    return Change(status["cwd"], start, finish, kind, problem, head, branch, pre, post,
                  frozenset(files) if not problem else frozenset(), digest)


def target_paths(repository, tip, item):
    # A path may have changed for an unrelated reason. Never infer a decision here.
    try:
        local_git(repository, "merge-base", "--is-ancestor", item.head, tip)
        paths = local_git(repository, "diff", "--no-ext-diff", "--no-textconv", "--no-renames",
                          "--name-only", "-z", item.head, tip, "--")
        matched = item.files.intersection(paths.decode().split("\0"))
    except (subprocess.CalledProcessError, UnicodeDecodeError):
        return "unverified_base"
    return "all" if matched == item.files else "some" if matched else "none"


def compare_adjacent(events, item, previous, counts, overlap, pairs):
    # Never skip a blocked / partial attempt to make a pair look continuous.
    others = [p for p in events if p is not item and p.cwd == item.cwd]
    candidates = [p for p in others if (p.start < item.start) == previous]
    if item.problem:
        counts[item.problem] += 1
        return
    if any(p.start <= item.finish and (not p.finish or p.finish < p.start or p.finish >= item.start)
           for p in others):
        counts["ambiguous_time"] += 1
        return
    if not candidates:
        counts["none_in_window"] += 1
        return
    neighbor = (max if previous else min)(candidates, key=lambda p: p.start)
    if not neighbor.finish or any(p is not neighbor and p.start <= neighbor.finish
                                  and (not p.finish or p.finish >= neighbor.start) for p in others):
        counts["ambiguous_time"] += 1
    elif neighbor.problem:
        counts[neighbor.problem] += 1
    elif (neighbor.head, neighbor.branch) != (item.head, item.branch):
        counts["different_base"] += 1
    else:
        a, b = (neighbor, item) if previous else (item, neighbor)
        relation = "same_snapshot" if a.after == b.before else "different_snapshot"
        counts[f"{neighbor.kind}_{relation}"] += 1
        if a.files & b.files:
            overlap["previous" if previous else "following"] += 1
        pairs.add(a.fingerprint + b.fingerprint)


def chains(events, repository, tip):
    previous, following, targets, overlap = Counter(), Counter(), Counter(), Counter()
    pairs, timeouts = set(), set()
    for item in events:
        if item.kind == "timeout":
            if not item.problem:
                timeouts.add(item.fingerprint)
                targets[target_paths(repository, tip, item)] += 1
            compare_adjacent(events, item, True, previous, overlap, pairs)
            compare_adjacent(events, item, False, following, overlap, pairs)
    return {"previous": previous, "following": following, "target_paths": targets, "overlapping_paths": overlap,
            "timeout_sha256": sha256("".join(sorted(timeouts)).encode()).hexdigest() if timeouts else None,
            "evidence_sha256": sha256("".join(sorted(pairs)).encode()).hexdigest() if pairs else None}


def summarize(binary, state, repository, ref, since, until, roots, timeout_chains=False):
    if since >= until or not roots or any(not r.is_absolute() or ".." in r.parts for r in roots):
        raise ValueError("invalid time range or worktree roots")
    tip = branch_tip(repository, ref)
    counts = {key: Counter() for key in ("report_evidence", "assessment", "git_outcome",
                                         "legacy_outcome", "reasons")}
    invalid = runs = total = 0
    events = []
    for directory in (state / "runs").iterdir():
        if not directory.is_dir():
            continue
        try:
            selected = attempts(directory, since, until, roots)
        except (OSError, ValueError, KeyError, TypeError, AttributeError):
            invalid += 1
            continue
        runs += bool(selected)
        for run, attempt, data, status in selected:
            row = inspect(binary, state, run, attempt, ref, tip)
            if timeout_chains:
                events.append(change(data, status, row))
            total += 1
            counts["report_evidence"][row["report_evidence"]] += 1
            counts["assessment"][row["assessment"]] += 1
            counts["git_outcome"][row["outcome"]] += 1
            counts["reasons"][REASONS.get(row["evidence"].get("reason"), "other")] += 1
            if row["legacy_outcome"] in ("merged", "merged-after-rework", "discarded"):
                counts["legacy_outcome"][row["legacy_outcome"]] += 1
    if timeout_chains:
        counts["timeout_chains"] = chains(events, repository, tip)
    if branch_tip(repository, ref) != tip:
        raise ValueError("target changed during scan")
    return {"since": since.isoformat(), "until": until.isoformat(), "target_commit": tip,
            "unscoped_invalid_runs": invalid, "selected_runs": runs, "attempts": total, **counts}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path, help="trusted multi-ai binary or runner")
    parser.add_argument("--state-dir", required=True, type=Path)
    parser.add_argument("--repository", required=True, type=Path, help="local repository pinning the target")
    parser.add_argument("--worktree-root", required=True, action="append", type=Path,
                        help="absolute recorded working directory or parent, repeatable, may no longer exist")
    parser.add_argument("--into", required=True, help="full local branch ref")
    parser.add_argument("--since", required=True, type=timestamp, help="inclusive, with UTC offset")
    parser.add_argument("--until", required=True, type=timestamp, help="exclusive, with UTC offset")
    parser.add_argument("--timeout-chains", action="store_true",
                        help="compare adjacent snapshots and target paths without inferring adoption")
    args = parser.parse_args()
    try:
        summary = summarize(args.binary.resolve(strict=True), args.state_dir.resolve(strict=True),
                            args.repository, args.into, args.since, args.until, args.worktree_root, args.timeout_chains)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError):
        parser.exit(1, "Cannot verify scope, local branch or native reconciliation. No summary emitted.\n")
    print(json.dumps(summary, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
