//! Only isolated state and a local printf fixture. No provider configuration is read.
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BODY: &str = "private fixture body";

fn cli(root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_multi-ai"));
    cmd.args(args)
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("AI_LEDGER_FILE", "off")
        .env("MULTI_AI_CONFIG_DIR", root.join("config"))
        .env("MULTI_AI_STATE_DIR", root.join("state"));
    cmd
}
fn value(out: Output) -> Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn audit(root: &Path) -> Value {
    let result = value(
        cli(
            root,
            &["feedback", "audit", "--state-dir", "state", "--json"],
        )
        .output()
        .unwrap(),
    );
    assert!(!result.to_string().contains(BODY));
    result
}

fn call(root: &Path, policy: Option<&str>, resume: bool) -> PathBuf {
    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(root.join("config/routes.json"),json!([{"id":"fixture","legacy_id":"fixture","pool":"offline","family":"test","label":"fixture","agentic":true,"cost":"sub","rank":1,"argv":["/usr/bin/printf",format!("src/a.rs:4 真问题 {BODY}")],"extract":"stdout","default_timeout":10}]).to_string()).unwrap();
    fs::write(
        root.join("canaries.json"),
        r#"[{"match":"src/a.rs:4","expect":"真问题"}]"#,
    )
    .unwrap();
    let mut run = cli(
        root,
        &[
            "run",
            "fixture",
            "--json",
            "--out",
            "one.md",
            "--task-type",
            "review",
            "--source-id",
            "v1",
            "--canary-file",
            "canaries.json",
            "review this",
        ],
    );
    if let Some(policy) = policy {
        run.env("MULTI_AI_FEEDBACK_RETENTION", policy);
    }
    if resume {
        run.arg("--resume");
    }
    let result = value(run.output().unwrap());
    assert_eq!(result["cached"] == true, resume);
    let run = result["run_id"].as_str().unwrap();
    let attempt = result["attempt_id"].as_str().unwrap();
    value(
        cli(
            root,
            &[
                "feedback",
                "--run",
                run,
                "--report",
                attempt,
                "--accepted",
                "2",
                "--false-positive",
                "1",
                "--evidence",
                "fixture",
            ],
        )
        .output()
        .unwrap(),
    );
    root.join("state/runs").join(run)
}
fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn write(path: &Path, v: &Value) {
    fs::write(path, serde_json::to_vec(v).unwrap()).unwrap()
}

#[test]
fn preview_is_read_only_and_deduplicates_corrections_cache_and_canaries() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let dir = call(root, None, false);
    let cache = call(root, None, true);
    let cached = read(&cache.join("manifest.json"));
    let run = cached["run_id"].as_str().unwrap();
    let attempt = cached["reports"][0]["attempt_id"].as_str().unwrap();
    let mut correction = cli(
        root,
        &[
            "feedback",
            "--run",
            run,
            "--report",
            attempt,
            "--accepted",
            "5",
            "--evidence",
            "correction",
        ],
    );
    value(correction.output().unwrap());
    let intact = audit(root);
    assert_eq!(intact["reasons"]["intact"], json!({"events":5,"reports":2}));
    assert_eq!(intact["current"]["accepted"], 5);
    assert_eq!(intact["current"]["false_positive"], 1);
    fs::remove_dir_all(root.join("one.md.progress")).unwrap();
    let before = fs::read(dir.join("manifest.json")).unwrap();
    let events = fs::read(cache.join("feedback.jsonl")).unwrap();
    let result = audit(root);
    assert_eq!(result, audit(root));
    assert_eq!(result["events"], 5);
    assert_eq!(result["reports"], 2);
    assert_eq!(
        result["reasons"]["missing_exact_copy"],
        json!({"events":5,"reports":2})
    );
    assert_eq!(result["current"]["invalid_feedback"], 5);
    assert_eq!(result["preview"]["invalid_feedback"], 0);
    assert_eq!(result["delta"]["invalid_feedback"], -5);
    assert_eq!(result["preview"]["sample_count"], 1);
    assert_eq!(result["preview"]["canary_samples"], 1);
    assert_eq!(result["preview"]["verified_samples"], 1);
    assert_eq!(result["preview"]["accepted"], 5);
    assert_eq!(result["preview"]["false_positive"], 1);
    assert_eq!(result["preview"]["host_cost_samples"], 0);
    assert_eq!(
        value(cli(root, &["scorecard", "--json"]).output().unwrap())["invalid_feedback"],
        5
    );
    assert!(!correction.output().unwrap().status.success());
    assert!(
        !correction
            .arg("--state-dir")
            .arg("other")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(before, fs::read(dir.join("manifest.json")).unwrap());
    assert_eq!(events, fs::read(cache.join("feedback.jsonl")).unwrap());
    assert!(!root.join("one.md.progress").exists());
    // An alias must not turn a deleted original into a scoreable report.
    fs::write(dir.join("evidence.deleted"), "").unwrap();
    assert_eq!(audit(root)["preview"]["verified_samples"], 0);
    fs::remove_file(dir.join("evidence.deleted")).unwrap();
    let mut damaged = read(&dir.join("manifest.json"));
    damaged["reports"][0]["report_sha256"] = json!("0".repeat(64));
    write(&dir.join("manifest.json"), &damaged);
    assert_eq!(audit(root)["preview"]["verified_samples"], 0);
}
#[test]
fn missing_is_the_only_path_condition_that_may_use_the_manifest() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let dir = call(root, None, false);
    let path = dir.join("manifest.json");
    let initial = read(&path);
    let original = PathBuf::from(initial["reports"][0]["path"].as_str().unwrap());
    let check = |reason: &str| {
        let result = audit(root);
        assert_eq!(
            result["reasons"][reason],
            json!({"events":2,"reports":1}),
            "{result}"
        );
        assert_eq!(result["preview"]["invalid_feedback"], 2);
    };
    fs::write(&original, "truncated").unwrap();
    check("changed");
    fs::set_permissions(&original, fs::Permissions::from_mode(0o000)).unwrap();
    check("unreadable");
    fs::remove_file(&original).unwrap();
    symlink(root.join("absent"), &original).unwrap();
    check("unreadable");
    fs::remove_file(&original).unwrap();
    let parent = original.parent().unwrap();
    fs::remove_dir_all(parent).unwrap();
    symlink(root.join("absent"), parent).unwrap();
    check("unreadable");
    fs::remove_file(parent).unwrap();
    for (key, val, reason) in [
        ("attempt_id", json!("different"), "identity_mismatch"),
        ("run_id", json!("different"), "identity_mismatch"),
        ("complete", json!(false), "incomplete"),
        ("status", json!("timeout"), "incomplete"),
        ("partial", json!(true), "incomplete"),
        ("cancelled", json!(true), "incomplete"),
        (
            "response",
            json!({"complete":true,"exitCode":1}),
            "incomplete",
        ),
        ("output", json!("wrong"), "missing_unverified"),
    ] {
        let mut modified = initial.clone();
        modified["reports"][0]["result"][key] = val;
        write(&path, &modified);
        check(reason);
    }
    let mut diagnostic = initial.clone();
    let result = &mut diagnostic["reports"][0]["result"];
    result["status"] = json!("boundary_violation");
    result["complete"] = json!(false);
    result["execution_status"] = json!("ok");
    result["summary_published"] = json!(true);
    result["response"] = json!({"complete":true,"exitCode":0});
    write(&path, &diagnostic);
    assert_eq!(audit(root)["reasons"]["missing_exact_copy"]["events"], 2);
    diagnostic["reports"][0]["result"]["summary_published"] = json!(false);
    write(&path, &diagnostic);
    check("incomplete");
    let mut wrong = initial.clone();
    wrong["reports"][0]["path"] = json!(root.join("missing"));
    write(&path, &wrong);
    check("identity_mismatch");
    write(&path, &initial);
    fs::write(dir.join("evidence.deleted"), "").unwrap();
    check("deleted");
}
#[test]
fn retention_is_opt_in_and_an_explicit_tombstone_wins() {
    for policy in ["retain", "statistics"] {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let dir = call(root, Some(policy), false);
        let manifest = read(&dir.join("manifest.json"));
        assert_eq!(manifest["feedback_retention"], policy);
        assert!(manifest["reports"][0]["evidence_content"].is_null());
        fs::remove_dir_all(root.join("one.md.progress")).unwrap();
        let result = audit(root);
        if policy == "retain" {
            assert_eq!(result["current"]["verified_samples"], 1);
            assert_eq!(result["current"]["invalid_feedback"], 0);
            assert_eq!(result["delta"]["verified_samples"], 0);
        } else {
            assert!(!manifest.to_string().contains(BODY));
            assert_eq!(result["reasons"]["statistics_only"]["events"], 2);
            assert_eq!(result["preview"]["verified_samples"], 0);
        }
        fs::write(dir.join("evidence.deleted"), "").unwrap();
        let result = audit(root);
        assert_eq!(result["reasons"]["deleted"]["events"], 2);
        assert_eq!(result["current"]["verified_samples"], 0);
        assert_eq!(result["preview"]["verified_samples"], 0);
    }
}
