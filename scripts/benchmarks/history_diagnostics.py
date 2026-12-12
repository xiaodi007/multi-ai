#!/usr/bin/env python3
"""Count structural gaps in a trusted, idle multi-ai store. No IDs or paths in output."""

import argparse
from collections import Counter
import json
import os
from pathlib import Path
import stat
import subprocess
import sys


LIMIT = 32 * 1024 * 1024
ABSENT = "absent"


def kind(path):
    try:
        mode = path.lstat().st_mode
    except FileNotFoundError:
        return ABSENT
    except OSError:
        return "unreadable"
    if stat.S_ISDIR(mode):
        return "directory"
    if stat.S_ISREG(mode):
        return "file"
    return "other"


def read_metadata(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
        info = os.fstat(f.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size > LIMIT:
            raise ValueError
        data = f.read(LIMIT + 1)
        if len(data) > LIMIT:
            raise ValueError
        return data.decode("utf-8")


def status_ids(value):
    """Only count explicit attempt identifiers in envelopes read by src/stats.rs."""
    if isinstance(value, dict):
        for key in ("attempt_id", "attemptId"):
            if isinstance(value.get(key), str) and value[key]:
                yield value[key]
                break
        yield from status_ids(value.get("result"))
        for key in ("results", "route_attempts", "attempts"):
            if isinstance(value.get(key), list):
                for child in value[key]:
                    yield from status_ids(child)


def progress_gap(path):
    state = kind(path)
    if state != ABSENT:
        return None if state == "directory" else "not_directory_or_unreadable"
    if kind(path.parent.parent) == ABSENT:
        return "grandparent_absent"
    if kind(path.parent) == ABSENT:
        return "parent_absent"
    return "run_directory_absent"


def feedback_gaps(run, progress, manifest, rows, counters):
    ledger = run / "feedback.jsonl"
    if kind(ledger) != "file":
        return
    counts = Counter()
    try:
        lines = read_metadata(ledger).splitlines()
    except (OSError, ValueError):
        return  # The native audit counts unreadable ledgers.
    for line in lines:
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if not isinstance(event, dict) or event.get("run_id") != run.name:
            continue
        key = event.get("attempt_id")
        if (isinstance(key, str) and key in rows
                and event.get("report_sha256") == rows[key].get("report_sha256")):
            counts[key] += 1

    for key, n in counts.items():
        attempt = progress / key
        if kind(progress) == ABSENT:
            reason = "progress_absent"
        elif kind(attempt) == ABSENT:
            reason = "attempt_absent"
        elif kind(attempt) != "directory" or kind(attempt / "report.md") != ABSENT:
            continue
        elif kind(attempt / "metadata.json") == ABSENT:
            reason = "metadata_also_absent"
        else:
            reason = "report_absent"
        counters["missing_original_events"][reason] += n
        counters["missing_original_reports"][reason] += 1
        # Only the presence of a candidate field. The native audit handles hashes and policy.
        row = rows[key]
        result = row.get("result") or {}
        bodies = [result.get("output"), result.get("content"), row.get("evidence_content")]
        if not any(isinstance(body, str) and body.strip() for body in bodies):
            command = manifest.get("command")
            group = command if command in ("implement", "delegate") else "other"
            counters["no_body_field_events"][group] += n
            counters["no_body_field_reports"][group] += 1


def inspect(state):
    runs = state / "runs"
    if kind(runs) != "directory":
        raise ValueError
    counters = {k: Counter() for k in (
        "progress_gaps", "manifest_coverage_in_gaps", "missing_metadata",
        "missing_original_events", "missing_original_reports",
        "no_body_field_events", "no_body_field_reports",
    )}
    valid = invalid = affected = 0
    for run in runs.iterdir():
        if kind(run) != "directory":
            continue
        try:
            manifest = json.loads(read_metadata(run / "manifest.json"))
            if not isinstance(manifest, dict):
                raise ValueError
        except (OSError, ValueError):
            invalid += 1
            continue
        valid += 1
        raw = (manifest.get("outputs") or {}).get("progress")
        progress = run / raw if isinstance(raw, str) else None
        reports = manifest.get("reports") or []
        rows = {r["attempt_id"]: r for r in reports}
        if len(rows) != len(reports) or (progress is None and rows):
            raise ValueError
        ids = set(status_ids(manifest.get("current_status")))
        if progress is None:
            gap = "not_recorded"
        else:
            # Restrict the additional inspection to the Rust engine's own managed layout.
            if (manifest.get("run_id") != run.name or progress.name != "run-" + run.name
                    or ".." in progress.parts or progress.resolve() != progress):
                raise ValueError
            for key, row in rows.items():
                if (not key or key in (".", "..") or "/" in key
                        or row.get("path") != str(progress / key / "report.md")):
                    raise ValueError
            gap = progress_gap(progress)
            feedback_gaps(run, progress, manifest, rows, counters)
        if gap:
            counters["progress_gaps"][gap] += 1
            coverage = "registered_reports" if rows else "status_ids_only" if ids else "neither"
            counters["manifest_coverage_in_gaps"][coverage] += 1
            continue
        missing = False
        for child in progress.iterdir():
            if kind(child) == "directory" and kind(child / "metadata.json") == ABSENT:
                missing = True
                relation = "status_only" if child.name in ids else "unmatched"
                if child.name in rows:
                    relation = "registered_report"
                counters["missing_metadata"][relation] += 1
        affected += missing
    return dict(counters, readable_manifests=valid, invalid_manifests=invalid,
                runs_missing_metadata=affected)


def native(binary, state, *args):
    result = subprocess.run(
        [binary, *args, "--state-dir", state, "--json"], cwd="/",
        env={"PATH": "/usr/bin:/bin", "HOME": "/nonexistent", "AI_LEDGER_FILE": "off"},
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        check=True, timeout=120,
    )
    return json.loads(result.stdout)


def diagnose(binary, state):
    result = inspect(state)
    stats = native(binary, state, "stats")
    audit = native(binary, state, "feedback", "audit")
    gaps = sum(result["progress_gaps"].values())
    known = result["invalid_manifests"] + sum(result["missing_metadata"].values())
    if (stats["runs"] != result["readable_manifests"]
            or stats["invalid_records"] != audit["invalid_records"]
            or stats["missing_progress_runs"] != gaps or audit["missing_progress_runs"] != gaps
            or known > stats["invalid_records"]):
        raise ValueError
    result["other_invalid_records"] = stats["invalid_records"] - known
    result["stats"] = {k: int(stats[k]) for k in ("runs", "attempts", "invalid_records", "missing_progress_runs")}
    for k in ("calls", "successful", "cached", "skipped", "in_progress"):
        result["stats"][k] = sum(int(r[k]) for r in stats["routes"])
    result["stats"]["failures"] = sum(int(n) for r in stats["routes"] for n in r["failures"].values())
    result["audit"] = {k: int(audit[k]) for k in ("events", "reports", "unreadable_ledgers")}
    for k in ("intact", "retained_copy", "missing_exact_copy", "missing_unverified",
              "statistics_only", "incomplete", "deleted", "identity_mismatch",
              "changed", "unreadable", "invalid_event"):
        reason = audit["reasons"].get(k, {})
        if not reason:
            continue
        result["audit"][k] = {field: int(reason.get(field, 0)) for field in ("events", "reports")}
    for k in ("current", "preview"):
        result["audit"][k] = {field: int(audit[k][field]) for field in
                              ("invalid_feedback", "verified_samples", "outcome_samples")}
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--state-dir", type=Path, required=True)
    args = parser.parse_args()
    try:
        result = diagnose(args.binary.absolute(), args.state_dir.resolve(strict=True))
    except (OSError, ValueError, RuntimeError, KeyError, TypeError, AttributeError, subprocess.SubprocessError):
        sys.exit("Diagnostics stopped. Check the binary, state layout, permissions and concurrent writes.")
    print(json.dumps(result, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
