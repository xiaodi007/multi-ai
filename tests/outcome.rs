use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn git(repo: &Path, args: &[&str], date: &str) -> String {
    let out = Command::new("/usr/bin/git")
        .args(args)
        .current_dir(repo)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}
fn fixture(root: &Path, kind: &str) -> String {
    let run = uuid::Uuid::new_v4().to_string();
    let repo = root.join(kind);
    fs::create_dir_all(&repo).unwrap();
    let old = "2000-01-01T00:00:00Z";
    let new = "2021-01-01T00:00:00Z";
    git(&repo, &["init", "-b", "main"], old);
    fs::write(repo.join("a.txt"), "base").unwrap();
    git(&repo, &["add", "."], old);
    git(&repo, &["commit", "-m", "base"], old);
    let base = git(&repo, &["rev-parse", "HEAD"], old);
    git(&repo, &["checkout", "-b", "implementation"], old);
    if kind != "discarded" && kind != "unchanged" {
        fs::write(repo.join("a.txt"), "implemented").unwrap();
        git(&repo, &["commit", "-am", "implement"], new);
    }
    git(&repo, &["checkout", "main"], new);
    if kind != "discarded" && kind != "unchanged" {
        git(&repo, &["merge", "--ff-only", "implementation"], new);
    }
    if kind == "extra" {
        git(&repo, &["checkout", "implementation"], new);
        fs::write(repo.join("a.txt"), "extra work").unwrap();
        git(&repo, &["commit", "-am", "later"], "2022-01-01T00:00:00Z");
    }
    if kind == "discarded" || kind == "merged-deleted" {
        git(&repo, &["branch", "-D", "implementation"], new);
    }
    let dir = root.join("state/runs").join(&run);
    let report = dir.join("report.md");
    fs::create_dir_all(&dir).unwrap();
    fs::write(&report, "fixture report").unwrap();
    let hash = multi_ai::runtime::sha256(b"fixture report");
    write(
        &dir.join("manifest.json"),
        &json!({"run_id":run,"command":"implement",
        "started_at":"2020-01-01T00:00:00Z", "reports":[{"run_id":run,"attempt_id":"attempt",
        "path":report,"report_sha256":hash,"result":{"route":"codex-cli","complete":true,
        "cwd":repo,"git_before":{"head":base,"branch":"implementation"},"git_after":{"head":base},"changed_files":["a.txt"]}}]}),
    );
    run
}
fn suggest(root: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_multi-ai"))
        .env_clear()
        .env("HOME", root.join("home"))
        .env("PATH", "/usr/bin:/bin")
        .env("MULTI_AI_STATE_DIR", root.join("state"))
        .env("MULTI_AI_CONFIG_DIR", root.join("config"))
        .env("AI_LEDGER_FILE", "off")
        .current_dir(root)
        .args(["outcome", "suggest", "--into", "main", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
#[test]
fn git_suggestions_apply_only_certain_and_are_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let runs: Vec<_> = ["merged", "discarded", "extra"]
        .iter()
        .map(|k| fixture(root, k))
        .collect();
    for (run, expected) in runs.iter().zip(["merged", "discarded", "unknown"]) {
        let rows = suggest(root, &["--run", run, "--report", "attempt"]);
        assert_eq!(rows[0]["outcome"], expected, "{rows}");
        assert!(
            !root
                .join("state/runs")
                .join(run)
                .join("feedback.jsonl")
                .exists()
        );
    }
    let all = suggest(root, &["--all", "--apply"]);
    assert_eq!(
        all.as_array()
            .unwrap()
            .iter()
            .filter(|r| r["applied"] == true)
            .count(),
        2
    );
    let again = suggest(root, &["--all", "--apply"]);
    assert_eq!(again.as_array().unwrap().len(), 1);
    assert_eq!(again[0]["outcome"], "unknown");
    for run in &runs[..2] {
        let text =
            fs::read_to_string(root.join("state/runs").join(run).join("feedback.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 1);
        let event: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(event["source"], "agent");
        assert!(event["counts"]["accepted"].is_null());
        assert!(
            event["evidence"]
                .as_str()
                .unwrap()
                .contains("target_commit")
        );
    }
    assert!(
        !root
            .join("state/runs")
            .join(&runs[2])
            .join("feedback.jsonl")
            .exists()
    );
}
#[test]
fn uncommitted_or_deleted_merged_branch_missing_repo_or_corrupt_report_is_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // A live branch with nothing committed may still be under host review.
    let run = fixture(root, "unchanged");
    assert_eq!(
        suggest(root, &["--run", &run, "--report", "attempt"])[0]["outcome"],
        "unknown"
    );
    // Lanes delete merged branches; reaching the target must not read as a discard.
    let deleted = fixture(root, "merged-deleted");
    assert_eq!(
        suggest(root, &["--run", &deleted, "--report", "attempt"])[0]["outcome"],
        "unknown"
    );
    fs::remove_dir_all(root.join("unchanged")).unwrap();
    assert_eq!(
        suggest(root, &["--run", &run, "--report", "attempt", "--apply"])[0]["outcome"],
        "unknown"
    );
    let run = fixture(root, "merged");
    fs::write(
        root.join("state/runs").join(&run).join("report.md"),
        "tampered",
    )
    .unwrap();
    assert_eq!(
        suggest(root, &["--run", &run, "--report", "attempt", "--apply"])[0]["outcome"],
        "unknown"
    );
}

#[test]
fn old_branchless_status_invalid_ref_and_partial_records_stay_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let run = fixture(root, "merged");
    let path = root.join("state/runs").join(&run).join("manifest.json");
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut old = original.clone();
    old["reports"][0]["result"]["git_before"]["branch"] = Value::Null;
    write(&path, &old);
    assert_eq!(
        suggest(root, &["--run", &run, "--report", "attempt", "--apply"])[0]["outcome"],
        "unknown"
    );
    let mut partial = original.clone();
    partial["reports"][0]["result"]["complete"] = json!(false);
    write(&path, &partial);
    assert_eq!(
        suggest(root, &["--run", &run, "--report", "attempt", "--apply"])[0]["outcome"],
        "unknown"
    );
    write(&path, &original);
    assert_eq!(
        suggest(
            root,
            &[
                "--run",
                &run,
                "--report",
                "attempt",
                "--into",
                "missing-ref",
                "--apply"
            ]
        )[0]["outcome"],
        "unknown"
    );
    assert!(!path.parent().unwrap().join("feedback.jsonl").exists());
}

#[test]
fn failed_attempt_without_registered_report_is_included_as_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let run = fixture(root, "merged");
    let path = root.join("state/runs").join(&run).join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut status = manifest["reports"][0]["result"].clone();
    status["attempt_id"] = json!("attempt");
    status["complete"] = json!(false);
    manifest["current_status"] = status;
    manifest["reports"] = json!([]);
    write(&path, &manifest);
    let rows = suggest(root, &["--all", "--apply"]);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["outcome"], "unknown");
    assert_eq!(
        suggest(root, &["--run", &run, "--report", "attempt"])[0]["outcome"],
        "unknown"
    );
    assert!(!path.parent().unwrap().join("feedback.jsonl").exists());
}

fn invoke(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_multi-ai"))
        .env_clear()
        .env("HOME", root.join("home"))
        .env("PATH", "/usr/bin:/bin")
        .env("MULTI_AI_STATE_DIR", root.join("state"))
        .env("AI_LEDGER_FILE", "off")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}
fn result(root: &Path, args: &[&str]) -> Value {
    let out = invoke(root, args);
    assert!(
        out.status.success(),
        "{:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn record(root: &Path, run: &str, fields: &[&str]) -> Value {
    let mut args = vec![
        "feedback",
        "--run",
        run,
        "--report",
        "attempt",
        "--evidence",
        "synthetic check",
    ];
    args.extend_from_slice(fields);
    result(root, &args)
}
fn reconcile(root: &Path, run: &str) -> Value {
    result(
        root,
        &[
            "outcome",
            "reconcile",
            "--run",
            run,
            "--report",
            "attempt",
            "--into",
            "main",
            "--json",
        ],
    )[0]
    .clone()
}

#[test]
fn ambiguous_git_targets_and_detached_after_are_not_merge_evidence() {
    for kind in ["detached", "ambiguous"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let run = fixture(root, kind);
        let dir = root.join("state/runs").join(&run);
        let path = dir.join("manifest.json");
        if kind == "ambiguous" {
            let repo = root.join(kind);
            let date = "2022-01-01T00:00:00Z";
            git(&repo, &["reset", "--hard", "HEAD^"], date);
            git(&repo, &["tag", "main", "implementation"], date);
            git(&repo, &["config", "core.warnAmbiguousRefs", "false"], date);
        } else {
            let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            m["reports"][0]["result"]["git_after"]["branch"] = Value::Null;
            write(&path, &m);
        }
        let suggestion = suggest(root, &["--run", &run, "--report", "attempt", "--apply"]);
        assert_eq!(suggestion[0]["outcome"], "unknown", "{kind}: {suggestion}");
        assert!(!dir.join("feedback.jsonl").exists());
        record(root, &run, &["--outcome", "merged"]);
        let row = reconcile(root, &run);
        assert_eq!(row["assessment"], "insufficient_evidence", "{kind}: {row}");
        if kind == "ambiguous" {
            for (name, expected) in [
                ("refs/heads/main", "needs_review"),
                ("refs/tags/main", "consistent"),
            ] {
                let row = result(
                    root,
                    &[
                        "outcome",
                        "reconcile",
                        "--run",
                        &run,
                        "--report",
                        "attempt",
                        "--into",
                        name,
                        "--json",
                    ],
                );
                assert_eq!(row[0]["assessment"], expected, "{row}");
            }
        }
    }
}

fn timeout_record(root: &Path, files: Value) -> String {
    let run = uuid::Uuid::new_v4().to_string();
    write(
        &root.join("state/runs").join(&run).join("manifest.json"),
        &json!({
            "run_id":run, "command":"implement","status":"error","reports":[],
            "current_status":{"run_id":run,"attempt_id":"attempt","status":"timeout","execution_status":"timeout",
            "changed_files":files,"complete":false,"summary_published":false}
        }),
    );
    run
}
fn salvage(root: &Path, run: &str) -> std::process::Output {
    invoke(
        root,
        &[
            "outcome",
            "salvage",
            "--run",
            run,
            "--report",
            "attempt",
            "--adoption",
            "partial",
            "--delta",
            "a.txt",
            "--evidence",
            "checked",
            "--json",
        ],
    )
}

#[test]
fn malformed_timeout_paths_are_not_deltas() {
    let tmp = tempfile::tempdir().unwrap();
    for files in [
        json!([null]),
        json!([""]),
        json!(["a.txt", " "]),
        json!([false]),
    ] {
        let run = timeout_record(tmp.path(), files.clone());
        assert!(!salvage(tmp.path(), &run).status.success(), "{files}");
        assert!(
            !tmp.path()
                .join("state/runs")
                .join(run)
                .join("salvage.jsonl")
                .exists()
        );
    }
}

#[test]
fn invalid_latest_salvage_does_not_prove_adoption() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let run = timeout_record(root, json!(["a.txt"]));
    let saved = salvage(root, &run);
    assert!(saved.status.success());
    let original: Value = serde_json::from_slice(&saved.stdout).unwrap();
    assert_eq!(reconcile(root, &run)["salvage"]["adoption"], "partial");
    for (key, value) in [
        ("source", json!("canary")),
        ("adoption", json!("merged")),
        ("delta", json!(" ")),
        ("evidence", json!(null)),
    ] {
        let mut event = original.clone();
        event[key] = value;
        let path = root.join("state/runs").join(&run).join("salvage.jsonl");
        fs::write(&path, format!("{original}\n{event}\n")).unwrap();
        let row = reconcile(root, &run);
        assert!(row["salvage"].is_null(), "{key}: {row}");
        assert!(row["salvage_error"].is_string());
    }
}

#[test]
fn reconcile_reads_prior_decisions_and_requires_unambiguous_git_evidence_without_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (kind, expected) in [
        ("merged", "consistent"),
        ("pending", "needs_review"),
        ("squashed", "insufficient_evidence"),
        ("merged-deleted", "insufficient_evidence"),
        ("discarded", "insufficient_evidence"),
        ("extra", "insufficient_evidence"),
    ] {
        let run = fixture(root, kind);
        let repo = root.join(kind);
        let date = "2022-01-01T00:00:00Z";
        if matches!(kind, "pending" | "squashed") {
            git(&repo, &["reset", "--hard", "HEAD^"], date);
            if kind == "squashed" {
                git(&repo, &["merge", "--squash", "implementation"], date);
                git(&repo, &["commit", "-m", "squash"], date);
            }
        }
        record(root, &run, &["--outcome", "merged"]);
        let ledger = root.join("state/runs").join(&run).join("feedback.jsonl");
        let ledger_before = fs::read(&ledger).unwrap();
        let refs = git(&repo, &["show-ref"], date);
        let row = reconcile(root, &run);
        assert_eq!(row["assessment"], expected, "{kind} {row}");
        assert_eq!(row["legacy_outcome"], "merged");
        assert!(row["adoption"].is_null());
        assert_eq!(row["evidence"]["ref"], "main");
        assert_eq!(
            row["evidence"]["target_commit"],
            git(&repo, &["rev-parse", "main"], date)
        );
        assert_eq!(row["applied"], false);
        assert_ne!(row["outcome"], "discarded");
        assert_eq!(refs, git(&repo, &["show-ref"], date));
        assert_eq!(ledger_before, fs::read(&ledger).unwrap());
        assert!(
            suggest(root, &["--run", &run, "--report", "attempt", "--apply"])
                .as_array()
                .unwrap()
                .is_empty()
        );
        if kind == "pending" {
            fs::remove_dir_all(&repo).unwrap();
            assert_eq!(reconcile(root, &run)["assessment"], "insufficient_evidence");
        }
    }
    assert!(
        !invoke(
            root,
            &["outcome", "reconcile", "--all", "--into", "main", "--apply"]
        )
        .status
        .success()
    );
}

#[test]
fn decisions_costs_and_categories_are_independent_and_count_distinct_reports() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (kind, decision) in [
        ("defer", "deferred"),
        ("part", "partial"),
        ("reject", "discarded"),
    ] {
        let run = fixture(root, kind);
        let path = root.join("state/runs").join(&run).join("manifest.json");
        let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let r = &mut m["reports"][0]["result"];
        r["attempt_id"] = json!("attempt");
        r["task_type"] = json!("implement");
        r["status"] = json!("ok");
        r["verification"] = json!({"status":"passed"});
        write(&path, &m);
        record(root, &run, &["--adoption", decision]);
        if kind == "defer" {
            for n in ["8", "6"] {
                record(
                    root,
                    &run,
                    &[
                        "--technical",
                        "passed",
                        "--screen-min",
                        n,
                        "--defect-tags",
                        "id-collision,撞号,catalog-unregistered,catalog-baseline-not-updated,behavior,brief-gap",
                    ],
                );
            }
        }
        let check = reconcile(root, &run);
        assert_eq!(check["adoption"], decision);
        assert_eq!(check["verification_status"], "passed");
        assert!(check["legacy_outcome"].is_null());
    }
    let s = result(root, &["scorecard", "--task-type", "implement", "--json"]);
    let c = &s["cells"][0];
    assert_eq!(c["sample_count"], 3);
    assert_eq!(
        c["adoptions"],
        json!({"deferred":1,"partial":1,"discarded":1})
    );
    assert_eq!(c["technical"], json!({"passed":1}));
    assert_eq!(c["verification_statuses"], json!({"passed":3}));
    assert_eq!(c["outcome_samples"], 0);
    assert_eq!(c["tagged_reports"], 1);
    assert_eq!(
        c["rework_categories"],
        json!({"brief":1,"registration":1,"baseline":1,"collision":1,"behavior":1})
    );
    assert_eq!(c["screen_minutes"], 6.0);
    assert_eq!(c["screen_min_samples"], 1);
    assert_eq!(c["host_cost_samples"], 0);
    assert!(c["rework_minutes"].is_null());
    assert_eq!(c["rework_min_samples"], 0);
}

#[test]
fn reconciliation_covers_other_adapters_without_extending_suggest_apply() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let run = fixture(root, "other");
    let path = root.join("state/runs").join(&run).join("manifest.json");
    let mut m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    m["reports"][0]["result"]["route"] = json!("agy-cli");
    write(&path, &m);
    assert!(
        suggest(root, &["--all", "--apply"])
            .as_array()
            .unwrap()
            .is_empty()
    );
    let ledger = path.parent().unwrap().join("feedback.jsonl");
    assert!(!ledger.exists());
    record(
        root,
        &run,
        &["--technical", "passed", "--adoption", "deferred"],
    );
    let mut first = serde_json::from_slice::<Value>(&fs::read(&ledger).unwrap()).unwrap();
    record(
        root,
        &run,
        &[
            "--adoption",
            "adopted",
            "--source",
            "human",
            "--human-confirmed",
        ],
    );
    // Replayed event ID with a different timestamp must not undo the correction.
    first["created_at"] = json!("2100-01-01T00:00:00Z");
    let old = fs::read_to_string(&ledger).unwrap();
    fs::write(&ledger, format!("{old}{first}\n")).unwrap();
    let row = reconcile(root, &run);
    assert_eq!(row["technical"], "passed");
    assert_eq!(row["adoption"], "adopted");
    assert_eq!(
        row["decision_sources"],
        json!({"technical":"agent","adoption":"human"})
    );
    assert_eq!(row["outcome"], "merged");
    assert!(row["legacy_outcome"].is_null());
    assert_eq!(row["applied"], false);
}
