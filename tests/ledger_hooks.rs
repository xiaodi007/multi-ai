//! All commands are offline failures/help; hooks are local shell fixtures only.
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

fn fixture() -> TempDir {
    tempfile::tempdir().unwrap()
}
fn command(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_multi-ai"));
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.join("home"))
        .env("MULTI_AI_CONFIG_DIR", root.join("config"))
        .env("MULTI_AI_STATE_DIR", root.join("state"))
        .env("AI_LEDGER_FILE", root.join("events.jsonl"))
        .current_dir(root);
    cmd
}
fn events(root: &Path) -> Vec<Value> {
    fs::read_to_string(root.join("events.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn pair(root: &Path, output: &Output) -> Vec<Value> {
    let entries = events(root);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["event"], "start");
    assert_eq!(entries[1]["event"], "finish");
    assert_eq!(entries[0]["id"], entries[1]["id"]);
    assert_eq!(entries[1]["exit"], output.status.code().unwrap());
    for event in &entries {
        assert_eq!(event["v"], 1);
        chrono::DateTime::parse_from_rfc3339(event["at"].as_str().unwrap()).unwrap();
        assert!(event["head"].is_string());
        assert!(event["out"].is_string());
    }
    entries
}

#[test]
fn schema_inference_and_explicit_task_type() {
    for (args, inferred) in [
        (vec!["delegate", "implement"], json!("implement")),
        (vec!["delegate", "extract"], Value::Null),
        (vec!["batch"], Value::Null),
        (vec!["review"], json!("review")),
        (vec!["dispatch", "--kind", "verify"], json!("verify")),
        (vec!["review", "--kind", "explore"], json!("explore")),
        (vec!["run"], Value::Null),
        (vec!["verify"], json!("verify")),
    ] {
        for explicit in [false, true] {
            let temp = fixture();
            let mut cmd = command(temp.path());
            cmd.args(&args).args(["--out=report.md"]);
            if explicit {
                cmd.args(["--task-type", "custom"]);
            }
            let output = cmd.output().unwrap();
            let entries = pair(temp.path(), &output);
            let start = &entries[0];
            assert_eq!(
                start["task_type"],
                if explicit {
                    json!("custom")
                } else {
                    inferred.clone()
                }
            );
            assert_eq!(start["actor"], "multi-ai");
            assert!(start["what"].as_str().unwrap().starts_with(args[0]));
            assert_eq!(
                Path::new(start["cwd"].as_str().unwrap())
                    .canonicalize()
                    .unwrap(),
                temp.path().canonicalize().unwrap()
            );
            assert!(start["pid"].as_u64().unwrap() > 0);
            assert!(start["host"].is_string());
            assert!(start["branch"].is_string());
            assert!(start.get("card").is_none());
            assert_eq!(entries[1]["out"], "report.md");
        }
    }
}

#[test]
fn card_precedence_and_valid_options() {
    for explicit in [false, true] {
        let temp = fixture();
        let mut cmd = command(temp.path());
        cmd.args(["verify", "--findings", "missing.md", "--task-type", "audit"])
            .env("AI_LEDGER_CARD", "env-card");
        if explicit {
            cmd.arg("--card=cli-card");
        }
        let output = cmd.output().unwrap();
        let entries = pair(temp.path(), &output);
        assert_eq!(
            entries[0]["card"],
            if explicit { "cli-card" } else { "env-card" }
        );
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Unknown argument"));
    }
}

#[test]
fn disabled_default_and_write_failures_preserve_exit() {
    for value in ["", "off"] {
        let temp = fixture();
        let output = command(temp.path())
            .env("AI_LEDGER_FILE", value)
            .args(["run", "--help"])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(!temp.path().join("events.jsonl").exists());
        assert!(!temp.path().join("home/.local").exists());
    }
    let temp = fixture();
    let output = command(temp.path())
        .env_remove("AI_LEDGER_FILE")
        .args(["run", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        temp.path()
            .join("home/.local/state/ai-ledger/events.jsonl")
            .exists()
    );
    for args in [vec!["run", "--help"], vec!["run"]] {
        let baseline = command(temp.path())
            .env("AI_LEDGER_FILE", "off")
            .args(&args)
            .output()
            .unwrap();
        let output = command(temp.path())
            .env("AI_LEDGER_FILE", temp.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), baseline.status.code());
        assert!(String::from_utf8_lossy(&output.stderr).contains("ledger append failed"));
    }
}

#[test]
fn metadata_cwd_outdir_escaping_and_parse_error() {
    let temp = fixture();
    let cwd = temp.path().join("target-dir");
    fs::create_dir(&cwd).unwrap();
    let output = command(temp.path())
        .args([
            "batch",
            "--cwd",
            cwd.to_str().unwrap(),
            "--outdir",
            "quoted\"\npath",
            "--card",
            "卡\n片",
            "--timeout",
        ])
        .output()
        .unwrap();
    let entries = pair(temp.path(), &output);
    assert_eq!(entries[0]["cwd"], cwd.to_str().unwrap());
    assert_eq!(entries[0]["out"], "quoted\"\npath");
    assert_eq!(entries[0]["card"], "卡\n片");
    assert_eq!(entries[1]["exit"], 2);
}

#[test]
fn concurrent_appends_are_complete_lines() {
    let temp = fixture();
    let children: Vec<_> = (0..24)
        .map(|_| {
            command(temp.path())
                .args(["run", "--help"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    let entries = events(temp.path());
    assert_eq!(entries.len(), 48);
    let ids: std::collections::HashSet<_> =
        entries.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 24);
    for id in ids {
        let matched: Vec<_> = entries.iter().filter(|e| e["id"] == id).collect();
        assert_eq!(matched.len(), 2);
        assert_eq!(matched[0]["event"], "start");
        assert_eq!(matched[1]["event"], "finish");
    }
}

fn implementation_fixture() -> TempDir {
    use std::os::unix::fs::PermissionsExt;
    let temp = fixture();
    let root = temp.path();
    let tree = root.join("tree");
    fs::create_dir(&tree).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("/usr/bin/git")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(&tree)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "--quiet", "--template="]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "fixture",
    ]);
    fs::create_dir_all(tree.join(".git/info")).unwrap();
    fs::write(tree.join(".git/info/exclude"), ".multi-ai/\nmarker\n").unwrap();
    fs::write(root.join("brief.md"), "Test fixture").unwrap();
    let cli = root.join("codex");
    fs::write(
        &cli,
        r#"#!/bin/sh
while [ "$#" -gt 0 ]; do
    if [ "$1" = -o ]; then shift; printf 'fictional implementation complete' > "$1"; fi
    shift
done
"#,
    )
    .unwrap();
    fs::set_permissions(cli, fs::Permissions::from_mode(0o755)).unwrap();
    temp
}
fn hook_config(root: &Path, value: Value) {
    fs::create_dir_all(root.join("tree/.multi-ai")).unwrap();
    fs::write(root.join("tree/.multi-ai/hooks.json"), value.to_string()).unwrap();
}
fn implementation_command(root: &Path) -> Command {
    let mut command = command(root);
    command.args([
        "delegate",
        "implement",
        "codex-cli",
        "--cwd",
        "tree",
        "--prompt-file",
        "brief.md",
        "--out",
        "summary.md",
        "--path-prepend",
        root.to_str().unwrap(),
    ]);
    command
}
fn implement(root: &Path, extra: &[&str]) -> Output {
    implementation_command(root).args(extra).output().unwrap()
}
#[test]
fn absent_hooks_skip_and_required_failure_refuses_dispatch() {
    let temp = implementation_fixture();
    let root = temp.path();
    let baseline = implement(root, &[]);
    assert!(
        baseline.status.success(),
        "{}",
        String::from_utf8_lossy(&baseline.stderr)
    );
    hook_config(
        root,
        json!({"pre_delegate_implement":[{"cmd":["/bin/sh", "-c", "echo checked > marker; exit 7"],"required":true}]}),
    );
    let denied = implement(root, &[]);
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("--trust-hooks"));
    assert!(!root.join("tree/marker").exists());
    fs::write(root.join("tree/dirty"), "").unwrap();
    let dirty = implement(root, &["--trust-hooks"]);
    assert!(!dirty.status.success());
    assert!(!root.join("tree/marker").exists());
    fs::remove_file(root.join("tree/dirty")).unwrap();
    fs::remove_file(root.join("events.jsonl")).unwrap();
    let output = implement(root, &["--trust-hooks"]);
    assert!(!output.status.success());
    assert!(root.join("tree/marker").exists());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("dispatch refused") && stderr.contains('7'));
    pair(root, &output);
}
#[test]
fn optional_failures_warn_and_successful_hooks_continue_in_order() {
    let temp = implementation_fixture();
    let root = temp.path();
    hook_config(
        root,
        json!({"pre_delegate_implement":[
        {"cmd":["/bin/sh", "-c", "echo hook-banner; echo first > marker; exit 9"],"required":false},
        {"cmd":["/bin/sh", "-c", "echo second >> marker"],"required":true}]}),
    );
    let output = implement(root, &["--trust-hooks"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("warning: optional"));
    assert!(stderr.contains("hook-banner"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("hook-banner"));
    assert_eq!(
        fs::read_to_string(root.join("tree/marker")).unwrap(),
        "first\nsecond\n"
    );
    pair(root, &output);
}
#[test]
fn malformed_hooks_fail_closed_and_other_commands_ignore_hooks() {
    let temp = implementation_fixture();
    let root = temp.path();
    hook_config(
        root,
        json!({"pre_delegate_implement":[{"cmd":[],"required":true}]}),
    );
    assert!(
        String::from_utf8_lossy(&implement(root, &["--trust-hooks"]).stderr)
            .contains("empty hook cmd")
    );
    fs::write(root.join("tree/.multi-ai/hooks.json"), "broken json").unwrap();
    assert!(
        String::from_utf8_lossy(&implement(root, &["--trust-hooks"]).stderr)
            .contains("invalid pre-hook config")
    );
    assert!(
        command(root)
            .args(["run", "--help"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn reordered_options_infer_implement_and_short_output_alias_is_recorded() {
    let temp = fixture();
    let output = command(temp.path())
        .args([
            "delegate",
            "--card",
            "C1",
            "implement",
            "invalid-route",
            "-o",
            "summary.md",
        ])
        .output()
        .unwrap();
    let entries = pair(temp.path(), &output);
    assert_eq!(entries[0]["task_type"], "implement");
    assert_eq!(entries[0]["out"], "summary.md");
    assert_eq!(entries[0]["card"], "C1");
    assert!(!String::from_utf8_lossy(&output.stderr).contains("Unknown argument"));
}

#[test]
fn cwd_git_identity_matches_the_selected_repository() {
    let temp = fixture();
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = command(temp.path())
        .args(["run", "--cwd", repo.to_str().unwrap()])
        .output()
        .unwrap();
    let entries = pair(temp.path(), &output);
    for (field, args) in [
        ("head", vec!["rev-parse", "HEAD"]),
        ("branch", vec!["rev-parse", "--abbrev-ref", "HEAD"]),
    ] {
        let expected = Command::new("/usr/bin/git")
            .env_clear()
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(expected.status.success());
        assert_eq!(
            entries[0][field],
            String::from_utf8(expected.stdout).unwrap().trim()
        );
    }
}
#[test]
fn hooks_see_allow_dirty_switch() {
    let temp = implementation_fixture();
    let root = temp.path();
    hook_config(
        root,
        json!({"pre_delegate_implement":[{"cmd":["/bin/sh", "-c", "echo $MULTI_AI_ALLOW_DIRTY >> marker"],"required":true}]}),
    );
    assert!(implement(root, &["--trust-hooks"]).status.success());
    assert!(
        implement(root, &["--trust-hooks", "--allow-dirty"])
            .status
            .success()
    );
    assert_eq!(
        fs::read_to_string(root.join("tree/marker")).unwrap(),
        "0\n1\n"
    );
}

#[test]
fn opted_in_verification_failure_keeps_previous_summary() {
    let temp = implementation_fixture();
    let root = temp.path();
    assert!(implement(root, &[]).status.success());
    let previous = fs::read(root.join("summary.md")).unwrap();
    let cmd = r#"["/bin/sh","-c","echo fictional failure >&2; exit 7"]"#;
    let denied = implement(root, &["--verify-cmd", cmd]);
    assert!(!denied.status.success());
    let output = implement(root, &["--trust-hooks", "--verify-cmd", cmd]);
    assert!(!output.status.success());
    let status: Value =
        serde_json::from_slice(&fs::read(root.join("summary.md.status.json")).unwrap()).unwrap();
    assert_eq!(status["status"], "verification_failed");
    assert_eq!(status["verification"]["exit_code"], 7);
    assert_eq!(status["verification"]["stderr_tail"], "fictional failure\n");
    assert_eq!(fs::read(root.join("summary.md")).unwrap(), previous);
}

fn host() -> String {
    String::from_utf8(Command::new("hostname").output().unwrap().stdout)
        .unwrap()
        .trim()
        .to_owned()
}
fn alive(pid: &str) -> bool {
    Command::new("/bin/ps")
        .args(["-p", pid, "-o", "pid="])
        .output()
        .unwrap()
        .stdout
        .iter()
        .any(u8::is_ascii_digit)
}
fn wait_for(mut done: impl FnMut() -> bool) {
    for _ in 0..100 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("condition not reached");
}

#[test]
fn stop_ends_only_the_named_run_and_its_vendor_group() {
    let temp = fixture();
    let root = temp.path();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(root.join("slow.sh"), "echo $$ > child.pid\nsleep 30\n").unwrap();
    fs::write(
        root.join("config/routes.json"),
        serde_json::to_vec(&json!([{"id":"slow","legacy_id":"slow","pool":"p","family":"test","label":"slow","agentic":true,"cost":"sub","rank":1,"argv":["/bin/sh",root.join("slow.sh"),"{prompt}"],"extract":"stdout","default_timeout":60}])).unwrap(),
    )
    .unwrap();
    let mut run = command(root)
        .args(["run", "slow", "task", "--out", "answer.md"])
        .spawn()
        .unwrap();
    wait_for(|| root.join("child.pid").exists() && root.join("events.jsonl").exists());
    let child = fs::read_to_string(root.join("child.pid"))
        .unwrap()
        .trim()
        .to_owned();
    let id = events(root)[0]["id"].as_str().unwrap().to_owned();
    let list = command(root).args(["stop", "--list"]).output().unwrap();
    let listed = String::from_utf8_lossy(&list.stdout);
    assert!(
        listed.contains(&id) && listed.contains("running"),
        "{listed}"
    );
    let stop = command(root).args(["stop", &id[..15]]).output().unwrap();
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert!(!run.wait().unwrap().success());
    wait_for(|| !alive(&child));
    assert_eq!(events(root).last().unwrap()["event"], "finish");
    let again = command(root).args(["stop", &id]).output().unwrap();
    assert!(!again.status.success());
}

#[test]
fn stop_never_signals_a_reused_pid() {
    let temp = fixture();
    let root = temp.path();
    let mut stranger = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let pid = stranger.id();
    fs::write(
        root.join("events.jsonl"),
        format!(
            "{}\n",
            json!({"v":1,"event":"start","actor":"multi-ai","id":"20990101T000000-1-x","pid":pid,"host":host(),"what":"run slow","at":"2099-01-01T00:00:00Z"})
        ),
    )
    .unwrap();
    let stop = command(root).args(["stop", "20990101"]).output().unwrap();
    assert!(!stop.status.success());
    assert!(String::from_utf8_lossy(&stop.stderr).contains("进程已不在"));
    assert!(
        stranger.try_wait().unwrap().is_none(),
        "unrelated process was signalled"
    );
    stranger.kill().unwrap();
    let _ = stranger.wait();
}

#[test]
fn hook_timeout_cleans_up_descendants_and_releases_worktree() {
    let temp = implementation_fixture();
    let root = temp.path();
    hook_config(
        root,
        json!({"pre_delegate_implement":[
            {"cmd":["/bin/sh","-c","sleep 60 & echo $! > marker"],"required":true}
        ]}),
    );
    let started = std::time::Instant::now();
    let result = implement(root, &["--trust-hooks", "--hook-timeout", "1"]);
    assert!(!result.status.success());
    assert!(started.elapsed() < std::time::Duration::from_secs(15));
    let status: Value =
        serde_json::from_slice(&fs::read(root.join("summary.md.status.json")).unwrap()).unwrap();
    assert_eq!(status["status"], "hook_timeout");
    assert_eq!(status["model_calls"], 0);
    let pid = fs::read_to_string(root.join("tree/marker")).unwrap();
    wait_for(|| {
        let output = Command::new("/bin/ps")
            .args(["-p", pid.trim(), "-o", "state="])
            .output()
            .unwrap();
        !output.status.success()
            || String::from_utf8_lossy(&output.stdout)
                .trim()
                .starts_with('Z')
    });
    fs::remove_file(root.join("tree/.multi-ai/hooks.json")).unwrap();
    let next = implement(root, &[]);
    assert!(
        next.status.success(),
        "{}",
        String::from_utf8_lossy(&next.stderr)
    );
}

#[test]
fn successful_verifier_that_changes_the_worktree_preserves_diagnostics_and_accounting() {
    let temp = implementation_fixture();
    let root = temp.path();
    hook_config(
        root,
        json!({"pre_delegate_implement":[
            {"cmd":["/bin/sh","-c","printf hook > touched-by-hook"],"required":false}
        ]}),
    );
    let hook = implement(root, &["--trust-hooks", "--allow-dirty"]);
    assert!(!hook.status.success());
    let path = root.join("summary.md.status.json");
    let status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(status["status"], "hook_worktree_changed");
    assert_eq!(status["hook_changed_files"], json!(["touched-by-hook"]));
    assert_eq!(status["model_calls"], 0);
    fs::remove_file(root.join("tree/touched-by-hook")).unwrap();
    fs::remove_file(root.join("tree/.multi-ai/hooks.json")).unwrap();
    let result = implement(
        root,
        &[
            "--trust-hooks",
            "--verify-cmd",
            r#"["/bin/sh","-c","echo built; echo output >&2; printf fixture > created-by-verifier"]"#,
        ],
    );
    assert!(!result.status.success());
    let status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(status["status"], "verification_failed");
    assert_eq!(status["verification"]["status"], "worktree_changed");
    assert_eq!(
        status["verification"]["changed_files"],
        json!(["created-by-verifier"])
    );
    assert_eq!(status["verification"]["stdout_tail"], "built\n");
    assert_eq!(status["verification"]["stderr_tail"], "output\n");
    let score = command(root)
        .args(["scorecard", "--task-type", "implement", "--json"])
        .output()
        .unwrap();
    let score: Value = serde_json::from_slice(&score.stdout).unwrap();
    assert_eq!(score["cells"][0]["sample_count"], 1);
    assert_eq!(score["cells"][0]["verification_failure_count"], 1);
    assert_eq!(score["cells"][0]["failure_rate"], 0.0);
}

#[test]
fn cancelled_hook_sequence_does_not_start_the_next_hook() {
    let temp = implementation_fixture();
    let root = temp.path();
    hook_config(
        root,
        json!({"pre_delegate_implement":[
            {"cmd":["/bin/sh","-c","touch marker; kill -TERM \"$PPID\""],"required":false},
            {"cmd":["/bin/sh","-c","touch second-hook-ran"],"required":true}
        ]}),
    );
    let output = implement(root, &["--trust-hooks"]);
    assert!(!output.status.success());
    assert!(root.join("tree/marker").exists());
    assert!(!root.join("tree/second-hook-ran").exists());
    let state: Value =
        serde_json::from_slice(&fs::read(root.join("summary.md.status.json")).unwrap()).unwrap();
    assert_eq!(state["status"], "cancelled");
    assert_eq!(state["model_calls"], 0);
}

#[test]
fn cancelled_local_verification_is_excluded_from_scorecard_failures() {
    use std::process::Stdio;
    let temp = implementation_fixture();
    let root = temp.path();
    let child = implementation_command(root)
        .args([
            "--trust-hooks",
            "--verify-cmd",
            r#"["/bin/sh","-c","touch marker; sleep 30"]"#,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(|| root.join("tree/marker").exists());
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    let state: Value =
        serde_json::from_slice(&fs::read(root.join("summary.md.status.json")).unwrap()).unwrap();
    assert_eq!(state["status"], "cancelled");
    assert_eq!(state["verification"]["status"], "cancelled");
    let score = command(root)
        .args(["scorecard", "--task-type", "implement", "--json"])
        .output()
        .unwrap();
    let score: Value = serde_json::from_slice(&score.stdout).unwrap();
    assert_eq!(score["cells"][0]["sample_count"], 1);
    assert_eq!(score["cells"][0]["verification_failure_count"], 0);
    assert_eq!(score["cells"][0]["failure_rate"], 0.0);
}

#[test]
fn cancelled_implementation_preflight_never_starts_vendor_implementation() {
    use std::process::Stdio;
    let temp = implementation_fixture();
    let root = temp.path();
    let vendor = root.join("codex");
    fs::write(
        &vendor,
        r#"#!/bin/sh
case "$*" in
  *"只回复两个字：正常"*) touch "$FIXTURE_ROOT/probe-started"; sleep 30 ;;
  *) touch "$FIXTURE_ROOT/implementation-started" ;;
esac
"#,
    )
    .unwrap();
    let child = implementation_command(root)
        .env("FIXTURE_ROOT", root)
        .arg("--preflight")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for(|| root.join("probe-started").exists());
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(!root.join("implementation-started").exists());
    assert!(
        fs::read_dir(root.join("state/probe"))
            .unwrap()
            .next()
            .is_none()
    );
    let status: Value =
        serde_json::from_slice(&fs::read(root.join("summary.md.status.json")).unwrap()).unwrap();
    assert_eq!(status["status"], "cancelled");
    assert_eq!(status["preflight"]["status"], "cancelled");
    assert_eq!(status["model_calls"], 0);
    let artifacts = std::path::Path::new(status["preflight"]["artifacts"].as_str().unwrap());
    let metadata: Value =
        serde_json::from_slice(&fs::read(artifacts.join("metadata.json")).unwrap()).unwrap();
    assert_eq!(metadata["status"], "cancelled");
}
