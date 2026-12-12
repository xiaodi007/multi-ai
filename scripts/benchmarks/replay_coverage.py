#!/usr/bin/env python3
"""Read-only aggregate coverage for a local two-seat parser replay. No provider clients."""

import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

from keel_review_replay import (FROZEN_CHECKSUM, FROZEN_RUN, Generation, READBACK_BUDGETS,
                                anchor_key, check_budget, digest, replay_reports, require, run)


def frozen_inputs(root, *, with_index=False):
    """Only read the pinned manifest, provenance, two report bodies and frozen source subset."""
    manifests = list(root.rglob("SHA256SUMS"))
    require(len(manifests) == 1, "expected a single frozen snapshot")
    manifest = manifests[0]
    require(manifest.resolve() == manifest and manifest.is_file(), "unsafe manifest")
    inventory = manifest.read_bytes()
    require(digest(inventory) == FROZEN_CHECKSUM, "unrecognized snapshot")
    checksums = {name.removeprefix("./"): expected for expected, name in
                 (line.split("  ", 1) for line in inventory.decode().splitlines())}

    def read(name):
        path = manifest.parent / name
        require(name in checksums and path.resolve() == path and path.is_relative_to(manifest.parent)
                and path.is_file(), "unknown or unsafe artifact")
        data = path.read_bytes()
        require(digest(data) == checksums[name], "artifact mismatch")
        return data

    provenance = json.loads(read("provenance.json"))
    metadata = provenance["snapshot_source_sha256"]
    sources = {name: read(f"source/{name}") for name in metadata}
    require(all(digest(data) == metadata[name] for name, data in sources.items()), "source mismatch")
    handoff = json.loads(read(f"runs/{FROZEN_RUN}/handoff.json"))
    require(handoff["run_id"] == FROZEN_RUN and handoff["status"] == "complete"
            and len(handoff["seats"]) == 2, "wrong generation")
    reports = {}
    for seat in handoff["seats"]:
        name = seat["route"]
        require(seat["status"] == "ok" and seat["report"] == f"runs/{FROZEN_RUN}/reports/{name}.md",
                "seat mismatch")
        reports[name] = read(seat["report"])
        require(digest(reports[name]) == seat["report_sha256"], "report mismatch")
    require(len(reports) == 2, "missing report")
    if with_index:
        raw = read(f"runs/{FROZEN_RUN}/findings.json")
        index = json.loads(raw)
        require(digest(raw) == handoff["artifacts"]["findings.json"]["sha256"]
                and index["run_id"] == FROZEN_RUN and index["status"] == "complete"
                and index["anchor_schema"] == 1, "unbound finding index")
        return Generation(None, index, reports), sources, provenance["source_commit"]
    return reports, sources, provenance["source_commit"]


GIT_ENV = {"PATH": "/usr/bin:/bin", "GIT_NO_LAZY_FETCH": "1", "GIT_ALLOW_PROTOCOL": "",
           "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null", "LC_ALL": "C",
           "GIT_NO_REPLACE_OBJECTS": "1", "GIT_OPTIONAL_LOCKS": "0", "GIT_LITERAL_PATHSPECS": "1"}


def list_tree(repository, commit, paths=None):
    require(re.fullmatch(r"[a-f0-9]{40}", commit), "invalid pinned commit")
    args = ["-l", commit, "--", *sorted(paths)] if paths else [commit]
    listing = run(["/usr/bin/git", "ls-tree", "-rz", "--full-tree", *args], repository, GIT_ENV)
    require(listing.returncode == 0, "commit unavailable")
    names = {}
    for item in listing.stdout.split(b"\0"):
        if item:
            meta, path = item.split(b"\t", 1)
            names[os.fsdecode(path)] = meta.split()
    return names


def tree_inventory(repository, commit, sources):
    """Use only the pinned commit's tree metadata, never the current checkout or other file bodies."""
    names = list_tree(repository, commit)
    for path, data in sources.items():
        mode, kind, oid = names[path]
        blob = b"blob %d\0" % len(data) + data
        require(mode in (b"100644", b"100755") and kind == b"blob"
                and hashlib.sha1(blob).hexdigest().encode() == oid, "snapshot differs from source commit")
    return set(names)


def tree_candidates(rows, sources, names):
    counts = Counter()
    for row in rows:
        path = row["path"]
        matches = [name for name in names if name == path or name.endswith("/" + path)]
        if len(matches) != 1:
            counts["multiple" if matches else "absent"] += 1
        elif matches[0] not in sources:
            counts["outside_snapshot"] += 1
        else:
            counts[line_check(row, sources[matches[0]])] += 1
    return dict(counts)


def line_check(row, body):
    start = row["start_line"]
    end = row.get("end_line", start)
    if start is None:
        return "file_only"
    # Rust str::lines() does not count a trailing newline as an extra empty line.
    lines = body.count(b"\n") + int(bool(body) and not body.endswith(b"\n"))
    return "in_range" if 1 <= start <= end <= lines else "invalid_range"


def uncovered(sample, references=()):
    """Subtract the union of all per-seat byte spans, including unaligned entries."""
    spans = {seat: set() for seat in sample.reports}
    for _, row in sample.entries():
        for anchor in row["anchors"]:
            sample.original(anchor)
            seat, start, end = anchor_key(anchor)
            spans[seat].add((start, end))
    gaps = []
    positions = Counter()
    for seat, body in sample.reports.items():
        last = 0
        for start, end in sorted(spans[seat]) + [(len(body), len(body))]:
            if last < start:
                text = body[last:start].decode()
                gaps.append(text)
                if text.strip():
                    position = "entire" if not spans[seat] else (
                        "prefix" if not last else "suffix" if start == len(body) else "between")
                    positions[position] += 1
            last = max(last, end)
    lines = [line.strip() for gap in gaps for line in gap.splitlines() if line.strip()]
    prose = [line for line in lines if any(char.isalnum() for char in line)]
    body = [line for line in prose if not re.match(r"^#{1,6}\s", line)]
    # These are review prompts, not inferred findings or correctness judgments.
    signal = re.compile(r"确认|误报|属实|缺陷|风险|未通过|问题|建议|需要|应当|必须|应补|修复|漏|可能|"
                        r"缺少|错误|失败|注意|异常|不一致|隐患|\b(?:confirmed|refuted|risk|todo|recommend)\b", re.I)
    citation = re.compile(r"[\w.-]+\.[A-Za-z]{1,8}(?=[:#`\s]|$)")
    def hint(line):
        return bool(signal.search(line) or citation.search(line))
    total = sum(map(len, sample.reports.values()))
    missing = sum(len(t.encode()) for t in gaps)
    return {
        "total_bytes": total, "indexed_bytes": total - missing, "outside_bytes": missing,
        "distinct_spans": sum(map(len, spans.values())), "gaps": len(gaps),
        "nonblank_gaps": sum(positions.values()), "nonblank_positions": dict(positions),
        "nonblank_lines": len(lines), "format_only": len(lines) - len(prose),
        "headings": len(prose) - len(body), "body_lines": len(body),
        "signal_lines": sum(bool(signal.search(line)) for line in body),
        "file_hint_lines": sum(bool(citation.search(line)) for line in body),
        "either_hint_lines": sum(map(hint, body)),
        "heading_hint_lines": sum(map(hint, prose)) - sum(map(hint, body)),
        "gaps_with_hints": sum(any(hint(line) for line in gap.splitlines()) for gap in gaps),
        "gaps_mentioning_ambiguous_name": sum(any(name in gap for name in references) for gap in gaps),
    }


def tokens_of(text):
    tokens = set(re.findall(r"(?<!`)`([A-Za-z_][a-zA-Z0-9_$]{3,})`(?!`)", text))
    tokens -= set("true false null undefined const function interface this return string boolean number "
                  "typeof unknown else while class case break throw".split())
    return tokens


def matching_token(text, row, source):
    """Literal overlap with the frozen file only. The other blobs remain unread."""
    tokens = tokens_of(text)
    lines = source.decode().split("\n")
    if row["start_line"] is not None:
        start = row["start_line"]
        lines = lines[start - 1:row.get("end_line", start)]
    return bool(tokens.intersection(re.findall(r"[A-Za-z_$][A-Za-z0-9_$]*", "\n".join(lines))))


def ambiguous_evidence(sample, sources, tree):
    """Count original row-anchor links. Never relabel them as current parser groups."""
    rows, names, candidates = [], set(), set()
    for row in sample.index["rows"]:
        path = row["path"]
        matches = {name for name in tree if name == path or name.endswith("/" + path)}
        if row["ungrounded"] is True and len(matches) > 1:
            names.add(path)
            candidates.update(matches)
            rows.append((row, matches))
    counts = Counter()
    for row, matches in rows:
        frozen = matches.intersection(sources)
        for anchor in row["anchors"]:
            text = sample.original(anchor)
            counts["links"] += 1
            if any(name in text for name in matches if name != row["path"]):
                counts["longer_path_in_span"] += 1
            if len(frozen) != 1:
                counts["no_single_frozen_match"] += 1
                continue
            source = sources[next(iter(frozen))]
            kind = line_check(row, source)
            counts[kind] += 1
            line = row["start_line"]
            if line is not None and re.search(re.escape(row["path"]) + rf"(?::L?|#L){line}(?!\d)", text):
                counts["line_repeated_in_span"] += 1
            if kind != "invalid_range" and matching_token(text, row, source):
                counts[kind + "_with_token"] += 1
            # Every line in Rust str::lines() occupies at least one byte. A larger
            # blob may still have fewer lines, so never confirm a path by size.
            if kind == "in_range" and any(
                tree[n][3].isdigit() and int(tree[n][3]) < row.get("end_line", row["start_line"])
                for n in matches - frozen
            ):
                counts["links_with_size_exclusions"] += 1
    return {
        "groups": len(rows), "distinct_references": len(names), "candidate_paths": len(candidates),
        "regular_files": sum(tree[n][0] in (b"100644", b"100755") for n in candidates),
        "distinct_objects": len({tree[n][2] for n in candidates}),
        "candidates_named_in_reports": sum(any(n.encode() in body for body in sample.reports.values())
                                           for n in candidates - names),
        **{key: counts[key] for key in ("links", "longer_path_in_span", "no_single_frozen_match", "in_range",
                                      "line_repeated_in_span",
                                      "file_only", "invalid_range", "in_range_with_token", "file_only_with_token",
                                      "links_with_size_exclusions")},
    }


def compare_identifiers(repository, commit, sample, sources, tree):
    """Ask local Git only for existing anchor terms and line numbers in tied source paths."""
    require(re.fullmatch(r"[a-f0-9]{40}", commit), "invalid pinned commit")
    counts = Counter()
    for row in sample.index["rows"]:
        path = row["path"]
        names = {n for n in tree if n == path or n.endswith("/" + path)}
        if not row["ungrounded"] or len(names) < 2:
            continue
        require(all(tree[n][0] in (b"100644", b"100755") and tree[n][1] == b"blob"
                    and Path(n).suffix in {".ts", ".tsx", ".js", ".py", ".rs"}
                    and "\n" not in n and int(tree[n][3]) <= 2**20 for n in names),
                "expected regular source candidates")
        for anchor in row["anchors"]:
            tokens = tokens_of(sample.original(anchor))
            if not tokens:
                counts["no_tokens"] += 1
                continue
            # No user-supplied patterns on argv. No text conversion, working tree or full lines.
            patterns = {t.encode("ascii") for t in tokens}
            scan = subprocess.run(
                ["/usr/bin/git", "-c", "grep.column=false", "-c", "grep.heading=false",
                 "grep", "--no-textconv", "--no-color", "--full-name", "-a", "-n", "-z", "-w",
                 "-o", "-F", "-f", "-", commit, "--", *sorted(names)],
                input=b"\n".join(sorted(patterns)) + b"\n", cwd=repository, env=GIT_ENV,
                capture_output=True, timeout=30)
            require(scan.returncode in (0, 1) and not scan.stderr
                    and (scan.returncode == 0) == bool(scan.stdout), "incomplete search")
            matched = set()
            start = row["start_line"]
            for hit in scan.stdout.split(b"\n"):
                if not hit:
                    continue
                location, line, token = hit.split(b"\0")
                name = os.fsdecode(location).removeprefix(commit + ":")
                require(location.startswith(commit.encode() + b":") and name in names
                        and token in patterns and line.isdigit(), "unexpected search output")
                if start is None or start <= int(line) <= row.get("end_line", start):
                    matched.add(name)
            if not matched:
                counts["no_match"] += 1
            elif len(matched) > 1:
                counts["multiple"] += 1
            elif not matched.intersection(sources):
                counts["only_outside"] += 1
            else:
                counts["only_frozen_file" if start is None else "only_frozen_range"] += 1
    return {k: counts[k] for k in ("no_tokens", "no_match", "multiple", "only_outside",
                                    "only_frozen_file", "only_frozen_range")}


def inspect_index(root, repository, *, identifiers=False):
    sample, sources, commit = frozen_inputs(root, with_index=True)
    result = {"frozen_index": True}
    ambiguous = set()
    if repository:
        names = tree_inventory(repository, commit, sources)
        refs = {r["path"] for r in sample.index["rows"] if r["ungrounded"] is True}
        matched = {n for n in names if any(n == ref or n.endswith("/" + ref) for ref in refs)}
        tree = list_tree(repository, commit, matched) if matched else {}
        require(tree.keys() == matched, "incomplete candidate metadata")
        ambiguous = {r for r in refs if sum(n == r or n.endswith("/" + r) for n in matched) > 1}
        result["ambiguous"] = ambiguous_evidence(sample, sources, tree)
        if identifiers:
            result["identifier_matches"] = compare_identifiers(repository, commit, sample, sources, tree)
    result["coverage"] = uncovered(sample, ambiguous)
    if not repository:
        del result["coverage"]["gaps_mentioning_ambiguous_name"]
    return result


def reason(row, sources):
    """Classify only the representative reference, never infer a file from a suffix."""
    path = row["path"]
    if path not in sources:
        suffixes = [name for name in sources if name.endswith("/" + path)]
        if not suffixes:
            return "no_snapshot_match", None
        if len(suffixes) > 1:
            return "ambiguous_suffix", None
        if not any(c["path"] == suffixes[0] for c in row["citations"]):
            return "unique_suffix_only", line_check(row, sources[suffixes[0]])
    elif line_check(row, sources[path]) == "invalid_range":
        return "invalid_range", None
    return "other", None


def validate_sheet(sample, sheet):
    expected = set()
    for _, row in sample.entries():
        for anchor in row["anchors"]:
            sample.original(anchor)  # validate UTF-8 boundaries against the hashed seat report
            expected.add((row["finding_id"], *anchor_key(anchor)))
    header, *lines = sheet.splitlines()
    require(header.split("\t") == ["finding_id", "seat", "byte_start", "byte_end",
                                    "issue_id", "verdict", "evidence", "screen_min"], "bad header")
    actual = set()
    for line in lines:
        finding, seat, start, end, *fields = line.split("\t")
        require(fields == [""] * 4, "unexpected adjudication")
        actual.add((finding, seat, int(start), int(end)))
    require(expected == actual and len(actual) == len(lines), "missing, duplicate or invalid anchor")
    require({item[1] for item in actual} == set(sample.reports), "missing seat")
    return len(actual), len({item[1:] for item in actual})


def coverage(binary, root, reports, sources, names=None):
    sample, _, env = replay_reports(binary, root, reports, sources)
    rows = sample.index["rows"]
    verified = sum(r["ungrounded"] is False for r in rows)
    missing = [r for r in rows if r["ungrounded"] is True]
    reasons, candidate_lines = Counter(), Counter()
    for row in missing:
        cause, candidate = reason(row, sources)
        reasons[cause] += 1
        if candidate:
            candidate_lines[candidate] += 1
    sheet = sample.handoff.with_name("verdicts.tsv")
    count, spans = validate_sheet(sample, sheet.read_text(encoding="utf-8"))
    readback = check_budget(binary, sample, READBACK_BUDGETS[-1], root, env)
    preview = run([binary, "feedback", "findings", str(sample.handoff), "--from", str(sheet),
                   "--json"], root, env)
    require(preview.returncode == 0, "preview failed")
    summary = json.loads(preview.stdout)
    require(isinstance(sample.index["uncovered_prose"], bool)
            and summary["run_id"] == sample.index["run_id"] and not summary["applied"]
            and not summary["scored"] and summary["changes"] == 0 and summary["unreviewed"] == count
            and not any(summary["counts"].values()) and not summary["reused_reports"]
            and set(summary["reports"]) == set(reports), "unexpected verdict state")
    return {
        **({"commit_candidates": tree_candidates(missing, sources, names)} if names is not None else {}),
        "snapshot_files": len(sources), "located": len(rows), "grounded": verified,
        "ungrounded": len(missing), "unknown": len(rows) - verified - len(missing),
        "reasons": {key: reasons[key] for key in ("no_snapshot_match", "ambiguous_suffix",
                                                "unique_suffix_only", "invalid_range", "other")},
        "unique_suffix_line_check": {key: candidate_lines[key] for key in ("in_range", "invalid_range", "file_only")},
        "unaligned": len(sample.index["unaligned"]), "uncovered_prose": sample.index["uncovered_prose"],
        "seats": len(reports), "template_rows": count, "unique_report_spans": spans,
        "unreviewed": summary["unreviewed"], "marked_pending": summary["counts"]["pending"],
        "readbacks": readback["readbacks"], "truncated_at_max": len(readback["truncated_ids"]),
    }


def synthetic_inputs():
    reports = {"seat-a": b"CONFIRMED src/a.rs:1\n\nCONFIRMED src/a.rs:7\n\nCONFIRMED missing.rs:1",
               "seat-b": b"CONFIRMED x.rs:1\n\nCONFIRMED b.rs:1"}
    sources = {name: b"// placeholder\n" for name in ("src/a.rs", "src/b.rs", "src/x.rs", "lib/x.rs")}
    return reports, sources


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--binary", type=Path)
    mode.add_argument("--frozen-index", action="store_true", help="inspect original anchors in memory without replay")
    parser.add_argument("--frozen-root", type=Path, help="private corpus root, otherwise synthetic only")
    parser.add_argument("--source-repo", type=Path, help="also cross-check paths in the pinned local Git tree")
    parser.add_argument("--compare-identifiers", action="store_true",
                        help="query local Git for anchor terms in the pinned same-name source candidates")
    args = parser.parse_args()
    if args.compare_identifiers and not (args.source_repo and args.frozen_index):
        parser.error("--compare-identifiers needs --source-repo and --frozen-index")
    if (args.source_repo or args.frozen_index) and not args.frozen_root:
        parser.error("--source-repo and --frozen-index require --frozen-root")
    os.umask(0o077)
    try:
        if args.frozen_index:
            print(json.dumps(inspect_index(args.frozen_root.resolve(), args.source_repo,
                                           identifiers=args.compare_identifiers), indent=2))
            return
        names = None
        if args.frozen_root:
            reports, sources, commit = frozen_inputs(args.frozen_root.resolve())
            if args.source_repo:
                names = tree_inventory(args.source_repo, commit, sources)
        else:
            reports, sources = synthetic_inputs()
        with tempfile.TemporaryDirectory(prefix="replay-coverage-") as tmp:
            result = coverage(str(args.binary.resolve()), Path(tmp).resolve() / "replay", reports, sources, names)
    except Exception:
        # Existing replay errors may include private paths, IDs or report snippets.
        parser.exit(1, "offline coverage could not be verified\n")
    print(json.dumps({"synthetic": not args.frozen_root, **result}, indent=2))


if __name__ == "__main__":
    main()
