use multi_ai::{
    config::{Config, Route},
    review::{classify, pick_seats, quota_penalty, quota_schedulable},
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_multi-ai")
}
fn make_route(id: &str, pool: &str, rank: u32, script: &Path, extract: &str) -> Value {
    json!({"id":id,"legacy_id":id,"pool":pool,"family":"test","label":id,"agentic":true,"cost":"sub","rank":rank,"argv":["/bin/sh",script,"{prompt}","{outfile}"],"extract":extract,"default_timeout":5})
}
struct Fixture {
    temp: TempDir,
    config: PathBuf,
    state: PathBuf,
    cwd: PathBuf,
}
impl Fixture {
    fn new(routes: Value) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config");
        let state = temp.path().join("state");
        let cwd = temp.path().join("cwd");
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(&cwd).unwrap();
        fs::write(
            config.join("routes.json"),
            serde_json::to_vec(&routes).unwrap(),
        )
        .unwrap();
        Self {
            temp,
            config,
            state,
            cwd,
        }
    }
    fn command(&self) -> Command {
        let mut c = Command::new(binary());
        c.env_clear()
            .current_dir(&self.cwd)
            .env("HOME", self.temp.path())
            .env("MULTI_AI_CONFIG_DIR", &self.config)
            .env("MULTI_AI_STATE_DIR", &self.state)
            .env("PATH", "/usr/bin:/bin");
        c
    }
    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
}
fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, body).unwrap();
    p
}
fn ok(o: &Output) {
    assert!(
        o.status.success(),
        "status={} stderr={}",
        o.status,
        String::from_utf8_lossy(&o.stderr)
    );
}
fn failure(o: &Output) {
    assert!(
        !o.status.success(),
        "unexpected success: {}",
        String::from_utf8_lossy(&o.stdout)
    );
}
fn value(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn classification_keeps_context_and_echo_out_of_cooldown() {
    assert_eq!(
        classify("maximum context length exceeded 429", 1, false, ""),
        "error"
    );
    assert_eq!(
        classify(
            "request input 402 and 429\nunsupported model",
            1,
            false,
            "request input 402 and 429"
        ),
        "error"
    );
    assert_eq!(
        classify("Error [truncated]: exhausted output budget", 1, false, ""),
        "truncated"
    );
    assert_eq!(
        classify(
            "Error [cancelled]: Request cancelled by SIGTERM",
            1,
            false,
            ""
        ),
        "cancelled"
    );
    assert_eq!(classify("Please log in; 401", 1, false, ""), "auth");
    assert_eq!(classify("quota exhausted", 1, false, ""), "quota");
    assert_eq!(classify("connection reset", 1, false, ""), "transport");
    assert_eq!(
        classify(
            r#"[claude-code:unrecognized_model] {"model":"deepseek-v4-pro"}"#,
            1,
            false,
            ""
        ),
        "model"
    );
    assert_eq!(
        classify("The model `kimi-x` does not exist", 1, false, ""),
        "model"
    );
    assert_eq!(classify("file does not exist", 1, false, ""), "error");
    assert_eq!(classify("429", 0, false, ""), "ok");
    assert_eq!(classify("401", 1, true, ""), "timeout");
}
#[test]
fn quota_requires_two_fresh_windows_and_thresholds() {
    let live = |a: f64, b: f64| json!({"source":"live","stale":false,"windows":[{"name":"5h","remaining":a},{"name":"周","remaining":b}]});
    assert!(quota_schedulable(&live(0.8, 0.9)));
    assert!(!quota_schedulable(
        &json!({"source":"record","stale":false,"windows":[{"name":"周","remaining":0.99}]})
    ));
    assert!(!quota_schedulable(
        &json!({"source":"record","stale":true,"windows":[{"name":"5h","remaining":0.9},{"name":"周","remaining":0.9}]})
    ));
    assert_eq!(
        quota_penalty("low", &json!({"low":live(0.3,0.8),"high":live(0.8,0.9)})),
        1
    );
    assert_eq!(
        quota_penalty("low", &json!({"low":live(0.4,0.8),"high":live(0.8,0.9)})),
        0
    );
    assert_eq!(
        quota_penalty("low", &json!({"low":live(0.3,0.8),"high":live(0.7,0.9)})),
        0
    );
}
#[test]
fn selection_obeys_rank_pool_exclusion_and_only_order() {
    let temp = tempfile::tempdir().unwrap();
    let path = script(temp.path(), "ok.sh", "printf ok\n");
    let mut config = Config::load().unwrap();
    let mut explicit = make_route("explicit", "selection-test-d", 1, &path, "stdout");
    explicit["explicit_only"] = json!(true);
    config.routes = serde_json::from_value(json!([
        explicit,
        make_route("third", "selection-test-c", 30, &path, "stdout"),
        make_route("first", "selection-test-a", 10, &path, "stdout"),
        make_route("same-wallet", "selection-test-a", 12, &path, "stdout"),
        make_route("second", "selection-test-b", 20, &path, "stdout")
    ]))
    .unwrap();
    let ids = |r: Vec<Route>| r.into_iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(
        ids(pick_seats(
            &config,
            4,
            &[],
            &[],
            false,
            false,
            &json!({}),
            false
        )),
        ["first", "second", "third"]
    );
    assert_eq!(
        ids(pick_seats(
            &config,
            4,
            &[],
            &["same-wallet".into()],
            false,
            false,
            &json!({}),
            false
        )),
        ["second", "third"]
    );
    assert_eq!(
        ids(pick_seats(
            &config,
            4,
            &["third".into(), "same-wallet".into(), "first".into()],
            &[],
            false,
            false,
            &json!({}),
            false
        )),
        ["third", "same-wallet"]
    );
    assert_eq!(
        ids(pick_seats(
            &config,
            1,
            &["explicit".into()],
            &[],
            false,
            false,
            &json!({}),
            false
        )),
        ["explicit"]
    );
}

#[test]
fn antigravity_routes_select_explicit_models_and_record_usage() {
    const MODEL: &str = "gemini-4-hydrogen-high";
    const ROUTE: &str = "agy-gemini-4-hydrogen-high-cli";
    let built_in: Value = serde_json::from_str(include_str!("../config/routes.json")).unwrap();
    let routes: Vec<_> = built_in
        .as_array()
        .unwrap()
        .iter()
        .filter(|route| route["argv"][0] == "agy")
        .collect();
    assert_eq!(routes.len(), 20);
    let f = Fixture::new(json!(routes));
    let agy = script(
        f.temp.path(),
        "agy",
        r#"#!/bin/sh
if [ "$1" = models ]; then
    printf '%s\t%s\n' gemini-4-hydrogen-high 'Gemini Hydrogen High'
    exit 0
fi
if [ "$1" = -p ] && [ "$2" = /usage ]; then
    printf '%s\n' '{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.83}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-5h","window":"5h","remaining_fraction":0.52}]}]}}}'
    exit 0
fi
while [ "$#" -gt 1 ]; do
    case "$1" in
        --model) model=$2; shift ;;
        --output-format) format=$2; shift ;;
    esac
    shift
done
[ "$format" = json ] || exit 2
case "$model" in
    gemini-4-hydrogen-high)
        printf '%s\n' '{"status":"SUCCESS","response":"OK","usage":{"input_tokens":17,"output_tokens":3,"thinking_tokens":2,"cache_read_tokens":4,"total_tokens":20,"unknown":"ignore"}}' ;;
    *)
        printf '%s\n' '{"status":"ERROR","response":"partial","error":{"message":"model not found"}}' ;;
esac
"#,
    );
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |args: &[&str]| {
        f.command()
            .env("PATH", f.temp.path())
            .args(args)
            .output()
            .unwrap()
    };
    let list = run(&["routes", "--task-type", "review", "--json"]);
    ok(&list);
    let list: Value = serde_json::from_slice(&list.stdout).unwrap();
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|route| route["id"] == ROUTE)
        .unwrap();
    assert_eq!(row["model"], MODEL);
    assert_eq!(
        row["guidance"]["task_types"],
        json!(["investigate", "review", "walkthrough", "implement"])
    );
    assert_eq!(row["explicit_only"], true);
    assert!(
        !list
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["model"] == "gemini-4-hydrogen-low")
    );

    let listed = run(&["doctor", "--models", "--only", ROUTE, "--json"]);
    ok(&listed);
    let listed: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(listed["agyCli"]["checked"], true);
    assert_eq!(listed["agyCli"]["missing"], json!([]));
    let retired = run(&[
        "doctor",
        "--models",
        "--only",
        "agy-gemini-4-neon-high-cli",
        "--json",
    ]);
    failure(&retired);
    let retired: Value = serde_json::from_slice(&retired.stdout).unwrap();
    assert_eq!(retired["agyCli"]["missing"], json!(["gemini-4-neon-high"]));

    let quota = run(&["usage", "--json"]);
    ok(&quota);
    let quota: Value = serde_json::from_slice(&quota.stdout).unwrap();
    let windows = |pool: &str| {
        &quota["pools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["pool"] == pool)
            .unwrap()["quota"]["windows"]
    };
    assert_eq!(windows("google")[0]["remaining"], 0.83);
    assert_eq!(windows("google-partner")[0]["remaining"], 0.52);

    let output = run(&["run", ROUTE, "--json", "Say OK"]);
    ok(&output);
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["output"], "OK");
    assert_eq!(
        result["response"]["usage"],
        json!({
            "input_tokens": 17, "output_tokens": 3, "thinking_tokens": 2,
            "cache_read_tokens": 4, "total_tokens": 20
        })
    );
    let output = run(&["run", "agy-cli", "Say OK"]);
    failure(&output);
    assert!(String::from_utf8_lossy(&output.stderr).contains("model not found"));
    assert!(output.stdout.is_empty());
}
#[test]
fn repeated_input_contents_are_passed_not_just_paths() {
    let temp = tempfile::tempdir().unwrap();
    let path = script(temp.path(), "echo.sh", "printf '%s' \"$1\"\n");
    let f = Fixture::new(json!([make_route(
        "echo-cli",
        "echo-test",
        1,
        &path,
        "stdout"
    )]));
    let one = f.cwd.join("one.md");
    let two = f.cwd.join("two.md");
    fs::write(&one, "evidence-one").unwrap();
    fs::write(&two, "evidence-two").unwrap();
    let out = f.run(&[
        "run",
        "echo-cli",
        "task",
        "--input",
        one.to_str().unwrap(),
        "--input",
        two.to_str().unwrap(),
    ]);
    ok(&out);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("evidence-one") && text.contains("evidence-two") && text.contains("task")
    );
}
#[test]
fn jsonl_last_message_with_tool_calls_is_not_a_final_answer() {
    let temp = tempfile::tempdir().unwrap();
    let path = script(
        temp.path(),
        "tool.sh",
        r#"printf '%s\n' '{"role":"assistant","content":"not final"}' '{"role":"assistant","content":"tool phase","tool_calls":[{"name":"read"}]}'
"#,
    );
    let f = Fixture::new(json!([make_route(
        "json-cli",
        "json-test",
        1,
        &path,
        "jsonl-assistant"
    )]));
    let out = f.run(&["run", "json-cli", "task"]);
    failure(&out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("empty"));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("not final"));
}
#[test]
fn file_extractor_keeps_stdout_noise_out_of_report() {
    let temp = tempfile::tempdir().unwrap();
    let path = script(
        temp.path(),
        "file.sh",
        "printf noise\nprintf final > \"$2\"\n",
    );
    let f = Fixture::new(json!([make_route(
        "file-cli",
        "file-test",
        1,
        &path,
        "last-message-file"
    )]));
    let out = f.run(&["run", "file-cli", "task"]);
    ok(&out);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "final");
}
#[test]
fn exact_resume_is_zero_calls_but_changed_prompt_executes() {
    let temp = tempfile::tempdir().unwrap();
    let count = temp.path().join("count");
    let path = script(
        temp.path(),
        "count.sh",
        &format!("echo call >> '{}'\nprintf complete\n", count.display()),
    );
    let f = Fixture::new(json!([make_route(
        "cache-cli",
        "cache-test",
        1,
        &path,
        "stdout"
    )]));
    let out = f.cwd.join("answer.md");
    let base = [
        "run",
        "cache-cli",
        "task",
        "--out",
        out.to_str().unwrap(),
        "--cwd",
        f.cwd.to_str().unwrap(),
        "--source-id",
        "immutable-source",
    ];
    ok(&f.run(&base));
    let mut resume = base.to_vec();
    resume.push("--resume");
    let cached = f.run(&resume);
    ok(&cached);
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 1);
    assert_eq!(
        value(&PathBuf::from(format!("{}.status.json", out.display())))["cached"],
        true
    );
    resume[2] = "changed task";
    ok(&f.run(&resume));
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 2);
    assert_eq!(fs::read_to_string(out).unwrap(), "complete");
    assert!(f.state.join("history").read_dir().unwrap().count() >= 1);
}
#[test]
fn timeout_kills_subprocess_group_including_grandchildren() {
    let temp = tempfile::tempdir().unwrap();
    let orphan = temp.path().join("orphan");
    let pidfile = temp.path().join("descendant-pid");
    let path = script(
        temp.path(),
        "tree.sh",
        &format!(
            "(sleep 20; echo escaped > '{}') &\necho $! > '{}'\nwait\n",
            orphan.display(),
            pidfile.display()
        ),
    );
    let f = Fixture::new(json!([make_route(
        "tree-cli",
        "tree-test",
        1,
        &path,
        "stdout"
    )]));
    let report = f.cwd.join("timeout.md");
    let out = f.run(&[
        "run",
        "tree-cli",
        "task",
        "--timeout",
        "5",
        "--out",
        report.to_str().unwrap(),
    ]);
    failure(&out);
    let status = value(&PathBuf::from(format!("{}.status.json", report.display())));
    assert_eq!(status["status"], "timeout");
    assert!(
        status["response"]["seconds"].as_f64().unwrap() < 5.5,
        "request exceeded its own budget"
    );
    let pid: i32 = fs::read_to_string(pidfile).unwrap().trim().parse().unwrap();
    let start = Instant::now();
    while unsafe { libc::kill(pid, 0) } == 0 && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_ne!(
        unsafe { libc::kill(pid, 0) },
        0,
        "grandchild survived timeout"
    );
    assert!(
        !orphan.exists(),
        "grandchild escaped process group cancellation"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("timeout"));
}
#[test]
fn dispatch_immediately_starts_backup_while_other_initial_seat_waits() {
    let temp = tempfile::tempdir().unwrap();
    let fast = script(
        temp.path(),
        "quota.sh",
        "echo '429 quota exhausted' >&2\nexit 1\n",
    );
    let slow_started = temp.path().join("slow-started");
    let slow_finished = temp.path().join("slow-finished");
    let slow = script(
        temp.path(),
        "slow.sh",
        &format!(
            "echo started > '{}'\nsleep 2\necho done > '{}'\nprintf slow-complete\n",
            slow_started.display(),
            slow_finished.display()
        ),
    );
    let marker = temp.path().join("backup-started");
    let backup = script(
        temp.path(),
        "backup.sh",
        &format!(
            "echo started > '{}'\nprintf backup-complete\n",
            marker.display()
        ),
    );
    let f = Fixture::new(json!([
        make_route("fast-fail", "fast-wallet", 1, &fast, "stdout"),
        make_route("slow-cli", "slow-wallet", 2, &slow, "stdout"),
        make_route("backup-cli", "backup-wallet", 3, &backup, "stdout")
    ]));
    let outdir = f.cwd.join("reports");
    let mut c = f.command();
    c.args([
        "review",
        "task",
        "--seats",
        "2",
        "--no-quota",
        "--outdir",
        outdir.to_str().unwrap(),
    ]);
    let mut child = c.spawn().unwrap();
    let start = Instant::now();
    while !marker.exists() && start.elapsed() < Duration::from_secs(8) {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if !marker.exists() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("backup did not start");
    }
    assert!(
        !slow_finished.exists(),
        "backup waited for unrelated slow initial seat"
    );
    assert!(child.wait().unwrap().success());
    let status = value(&outdir.join("dispatch.json"));
    assert_eq!(status["completedSeats"], 2);
    assert_eq!(status["status"], "complete");
    assert!(outdir.join("slow-cli.md").exists() && outdir.join("backup-cli.md").exists());
    assert_eq!(
        value(&f.state.join("review/state.json"))["pools"]["fast-wallet"]["kind"],
        "quota"
    );
}
#[test]
fn insufficient_successful_seats_is_nonzero_and_old_report_survives() {
    let temp = tempfile::tempdir().unwrap();
    let path = script(temp.path(), "error.sh", "echo unsupported >&2\nexit 1\n");
    let f = Fixture::new(json!([make_route(
        "error-cli",
        "error-wallet",
        1,
        &path,
        "stdout"
    )]));
    let outdir = f.cwd.join("reports");
    fs::create_dir_all(&outdir).unwrap();
    fs::write(outdir.join("error-cli.md"), "previous complete report").unwrap();
    let out = f.run(&[
        "review",
        "task",
        "--seats",
        "2",
        "--no-quota",
        "--outdir",
        outdir.to_str().unwrap(),
    ]);
    failure(&out);
    assert_eq!(value(&outdir.join("dispatch.json"))["status"], "incomplete");
    assert_eq!(
        fs::read_to_string(outdir.join("error-cli.md")).unwrap(),
        "previous complete report"
    );
}
#[test]
fn verify_attaches_findings_and_evidence_and_excludes_same_wallet() {
    let temp = tempfile::tempdir().unwrap();
    let path = script(temp.path(), "echo.sh", "printf '%s' \"$1\"\n");
    let f = Fixture::new(json!([
        make_route("author-cli", "same-wallet", 1, &path, "stdout"),
        make_route("verify-cli", "same-wallet", 2, &path, "stdout")
    ]));
    let findings = f.cwd.join("findings.md");
    fs::write(&findings, "finding-x").unwrap();
    let out = f.run(&[
        "verify",
        "--findings",
        findings.to_str().unwrap(),
        "--by",
        "verify-cli",
        "--exclude",
        "author-cli",
    ]);
    failure(&out);
    let out = f.run(&[
        "verify",
        "--findings",
        findings.to_str().unwrap(),
        "--by",
        "verify-cli",
    ]);
    ok(&out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("finding-x"));
    assert!(String::from_utf8_lossy(&out.stderr).contains("未声明出具方"));
}

#[test]
fn cancellation_stops_dispatch_without_launching_backup() {
    let temp = tempfile::tempdir().unwrap();
    let started = temp.path().join("started");
    let orphan = temp.path().join("orphan");
    let backup_started = temp.path().join("backup");
    let slow = script(
        temp.path(),
        "slow.sh",
        &format!(
            "echo ready > '{}'\n(sleep 2; echo escaped > '{}') &\nwait\n",
            started.display(),
            orphan.display()
        ),
    );
    let backup = script(
        temp.path(),
        "backup.sh",
        &format!(
            "echo launched > '{}'\nprintf backup\n",
            backup_started.display()
        ),
    );
    let f = Fixture::new(json!([
        make_route("slow-cli", "cancel-wallet", 1, &slow, "stdout"),
        make_route("backup-cli", "backup-wallet", 2, &backup, "stdout")
    ]));
    let outdir = f.cwd.join("reports");
    let mut command = f.command();
    command
        .args([
            "review",
            "task",
            "--seats",
            "1",
            "--no-quota",
            "--outdir",
            outdir.to_str().unwrap(),
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    let start = Instant::now();
    while !started.exists() && start.elapsed() < Duration::from_secs(8) {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if !started.exists() {
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!(
            "CLI failed to start: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let output = child.wait_with_output().unwrap();
    failure(&output);
    assert_eq!(value(&outdir.join("dispatch.json"))["status"], "cancelled");
    assert!(!backup_started.exists());
    std::thread::sleep(Duration::from_millis(2200));
    assert!(!orphan.exists());
}

#[test]
fn parallel_pool_failures_preserve_both_cooldowns() {
    let temp = tempfile::tempdir().unwrap();
    let fail = script(
        temp.path(),
        "fail.sh",
        "echo '429 quota exhausted' >&2\nexit 1\n",
    );
    let f = Fixture::new(json!([
        make_route("first-cli", "first-wallet", 1, &fail, "stdout"),
        make_route("second-cli", "second-wallet", 2, &fail, "stdout")
    ]));
    let out = f.run(&["review", "task", "--seats", "2", "--no-quota"]);
    failure(&out);
    let state = value(&f.state.join("review/state.json"));
    assert_eq!(state["pools"]["first-wallet"]["kind"], "quota");
    assert_eq!(state["pools"]["second-wallet"]["kind"], "quota");
}

#[test]
fn damaged_cache_is_never_reused() {
    let temp = tempfile::tempdir().unwrap();
    let count = temp.path().join("count");
    let path = script(
        temp.path(),
        "count.sh",
        &format!("echo call >> '{}'\nprintf complete\n", count.display()),
    );
    let f = Fixture::new(json!([make_route(
        "cache-cli",
        "cache-test",
        1,
        &path,
        "stdout"
    )]));
    let out = f.cwd.join("answer.md");
    let base = [
        "run",
        "cache-cli",
        "task",
        "--out",
        out.to_str().unwrap(),
        "--source-id",
        "immutable-source",
    ];
    ok(&f.run(&base));
    let cache = PathBuf::from(format!("{}.cache.json", out.display()));
    let mut row = value(&cache);
    row["content"] = json!("tampered");
    fs::write(&cache, serde_json::to_vec(&row).unwrap()).unwrap();
    let mut resume = base.to_vec();
    resume.push("--resume");
    ok(&f.run(&resume));
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 2);
}

#[test]
fn public_cli_failure_never_prints_configured_key() {
    let temp = tempfile::tempdir().unwrap();
    let path = script(
        temp.path(),
        "secret.sh",
        "printf '%s' \"$DEEPSEEK_API_KEY\" >&2\nexit 1\n",
    );
    let f = Fixture::new(json!([make_route(
        "secret-cli",
        "secret-test",
        1,
        &path,
        "stdout"
    )]));
    let key = "private-secret-value-for-test";
    let out = f
        .command()
        .env("DEEPSEEK_API_KEY", key)
        .args(["run", "secret-cli", "task"])
        .output()
        .unwrap();
    failure(&out);
    assert!(!String::from_utf8_lossy(&out.stdout).contains(key));
    assert!(!String::from_utf8_lossy(&out.stderr).contains(key));
    assert!(String::from_utf8_lossy(&out.stderr).contains("[REDACTED]"));
}

#[test]
fn changing_wrapper_implementation_invalidates_same_source_cache() {
    let temp = tempfile::tempdir().unwrap();
    let count = temp.path().join("count");
    let path = script(
        temp.path(),
        "implementation.sh",
        &format!("echo call >> '{}'\nprintf version-one\n", count.display()),
    );
    let f = Fixture::new(json!([make_route(
        "cache-cli",
        "implementation-test",
        1,
        &path,
        "stdout"
    )]));
    let output = f.cwd.join("answer.md");
    let base = [
        "run",
        "cache-cli",
        "task",
        "--out",
        output.to_str().unwrap(),
        "--source-id",
        "immutable-source",
    ];
    ok(&f.run(&base));
    let mut resume = base.to_vec();
    resume.push("--resume");
    ok(&f.run(&resume));
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 1);
    fs::write(
        &path,
        format!("echo call >> '{}'\nprintf version-two\n", count.display()),
    )
    .unwrap();
    ok(&f.run(&resume));
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 2);
    assert_eq!(fs::read_to_string(&output).unwrap(), "version-two");
}

#[test]
fn changed_default_model_config_invalidates_cache_without_recording_secrets() {
    let temp = tempfile::tempdir().unwrap();
    let count = temp.path().join("count");
    let path = script(
        temp.path(),
        "model.sh",
        &format!("echo call >> '{}'\nprintf complete\n", count.display()),
    );
    let mut configured = make_route("codex-fixture", "model-config-test", 1, &path, "stdout");
    configured["legacy_id"] = json!("codex");
    let f = Fixture::new(json!([configured]));
    let directory = f.temp.path().join(".codex");
    fs::create_dir_all(&directory).unwrap();
    let model = directory.join("config.toml");
    let secret = "virtual-config-secret-for-test";
    fs::write(
        &model,
        format!("model = \"first-model\"\napi_key = \"{secret}\"\n"),
    )
    .unwrap();
    let output = f.cwd.join("answer.md");
    let base = [
        "run",
        "codex-fixture",
        "task",
        "--out",
        output.to_str().unwrap(),
        "--source-id",
        "immutable-source",
    ];
    ok(&f.run(&base));
    let mut resume = base.to_vec();
    resume.push("--resume");
    ok(&f.run(&resume));
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 1);
    fs::write(
        &model,
        format!("model = \"second-model\"\napi_key = \"{secret}\"\n"),
    )
    .unwrap();
    ok(&f.run(&resume));
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 2);
    let cache = PathBuf::from(format!("{}.cache.json", output.display()));
    assert!(!fs::read_to_string(cache).unwrap().contains(secret));
}

#[test]
fn explicit_k3_identity_can_resume_without_default_model_config() {
    let temp = tempfile::tempdir().unwrap();
    let count = temp.path().join("count");
    let path = script(
        temp.path(),
        "k3.sh",
        &format!("echo call >> '{}'\nprintf complete\n", count.display()),
    );
    let mut configured = make_route("k3-fixture", "k3-cache-test", 1, &path, "stdout");
    configured["legacy_id"] = json!("kimi-k3");
    configured["argv"]
        .as_array_mut()
        .unwrap()
        .extend([json!("-m"), json!("kimi-code/k3")]);
    let f = Fixture::new(json!([configured]));
    let output = f.cwd.join("answer.md");
    let base = [
        "run",
        "k3-fixture",
        "task",
        "--out",
        output.to_str().unwrap(),
        "--source-id",
        "immutable-source",
    ];
    ok(&f.run(&base));
    let mut resume = base.to_vec();
    resume.push("--resume");
    ok(&f.run(&resume));
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 1);
}

#[test]
fn unknown_vendor_default_does_not_reuse_old_report() {
    let temp = tempfile::tempdir().unwrap();
    let count = temp.path().join("count");
    let path = script(
        temp.path(),
        "unknown.sh",
        &format!("echo call >> '{}'\nprintf complete\n", count.display()),
    );
    let mut configured = make_route("codex-fixture", "unknown-cache-test", 1, &path, "stdout");
    configured["legacy_id"] = json!("codex");
    let f = Fixture::new(json!([configured]));
    let output = f.cwd.join("answer.md");
    let base = [
        "run",
        "codex-fixture",
        "task",
        "--out",
        output.to_str().unwrap(),
        "--source-id",
        "immutable-source",
    ];
    ok(&f.run(&base));
    let mut resume = base.to_vec();
    resume.push("--resume");
    let out = f.run(&resume);
    ok(&out);
    assert_eq!(fs::read_to_string(&count).unwrap().lines().count(), 2);
    assert!(String::from_utf8_lossy(&out.stderr).contains("不能可靠确定"));
    assert!(!PathBuf::from(format!("{}.cache.json", output.display())).exists());
}

fn all_files(dir: &Path, files: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                all_files(&path, files);
            } else {
                files.push(path);
            }
        }
    }
}

#[test]
fn known_key_split_across_chunks_is_masked_in_raw_and_partial_artifacts() {
    let temp = tempfile::tempdir().unwrap();
    let ready = temp.path().join("ready");
    let path = script(
        temp.path(),
        "split.sh",
        &format!(
            r#"printf '{{"role":"assistant","content":"%s"}}\n' "$DEEPSEEK_API_KEY"
printf '{{"role":"assistant","content":"split-pri'
printf 'split-pri' >&2
echo ready > '{}'
sleep 0.4
printf 'vate-key-for-test-429"}}\n'
printf 'vate-key-for-test-429' >&2
"#,
            ready.display()
        ),
    );
    let f = Fixture::new(json!([make_route(
        "json-cli",
        "raw-redaction-test",
        1,
        &path,
        "jsonl-assistant"
    )]));
    let output = f.cwd.join("answer.md");
    let key = "split-private-key-for-test-429";
    let mut command = f.command();
    command
        .env("DEEPSEEK_API_KEY", key)
        .args([
            "run",
            "json-cli",
            "task",
            "--out",
            output.to_str().unwrap(),
            "--json",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().unwrap();
    let start = Instant::now();
    while !ready.exists() && start.elapsed() < Duration::from_secs(8) {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(ready.exists());
    let progress = PathBuf::from(format!("{}.progress", output.display()));
    let mut files = vec![];
    all_files(&progress, &mut files);
    for file in files {
        let bytes = fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(key),
            "key present in live artifact {}",
            file.display()
        );
    }
    let out = child.wait_with_output().unwrap();
    ok(&out);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(result["output"].as_str().unwrap().contains("[REDACTED]"));
    assert!(result["run_id"].is_string() && result["attempt_id"].is_string());
    let mut files = vec![];
    all_files(&progress, &mut files);
    let mut checked_partial = false;
    for file in files {
        let bytes = fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(key),
            "key present in final artifact {}",
            file.display()
        );
        if file.file_name().is_some_and(|n| n == "answer.partial.txt") {
            checked_partial = true;
            assert!(String::from_utf8_lossy(&bytes).contains("[REDACTED]"));
        }
    }
    assert!(checked_partial);
}

#[test]
fn last_message_staging_file_is_masked_after_body_extraction() {
    let temp = tempfile::tempdir().unwrap();
    let path = script(
        temp.path(),
        "file-key.sh",
        "printf '%s' \"$DEEPSEEK_API_KEY\" > \"$2\"\n",
    );
    let f = Fixture::new(json!([make_route(
        "file-cli",
        "file-redaction-test",
        1,
        &path,
        "last-message-file"
    )]));
    let output = f.cwd.join("answer.md");
    let key = "virtual-staged-key-for-test";
    let out = f
        .command()
        .env("DEEPSEEK_API_KEY", key)
        .args(["run", "file-cli", "task", "--out", output.to_str().unwrap()])
        .output()
        .unwrap();
    ok(&out);
    let mut files = vec![];
    all_files(
        &PathBuf::from(format!("{}.progress", output.display())),
        &mut files,
    );
    assert!(
        files
            .iter()
            .any(|p| p.file_name().is_some_and(|n| n == "last-message.txt"))
    );
    for file in files {
        assert!(
            !String::from_utf8_lossy(&fs::read(&file).unwrap()).contains(key),
            "key in {}",
            file.display()
        );
    }
    assert_eq!(fs::read_to_string(output).unwrap(), "[REDACTED]");
}

#[test]
fn kimi_fixed_tail_reports_matching_quota_line_in_status() {
    let tail = include_str!("fixtures/kimi-5h-stderr.txt");
    assert_eq!(
        classify(
            " M request-429-1302.rs\n?? quota exhausted.txt\nunsupported model",
            1,
            false,
            ""
        ),
        "error"
    );
    let reason = "APIStatusError: 403 You've reached your 5-hour usage limit";
    assert_eq!(classify(tail, 1, false, ""), "quota");
    assert_eq!(
        multi_ai::review::failure_reason(tail, "", "quota", ""),
        reason
    );
    assert_eq!(
        classify("429 code 1302 too many requests", 1, false, ""),
        "rate_limit"
    );
    assert_eq!(
        classify(
            r#"{"code":"insufficient_quota","message":"You exceeded your current quota"}"#,
            1,
            false,
            ""
        ),
        "quota"
    );
    assert_eq!(
        classify(
            "Error [quota] is quoted task text\nunsupported model",
            1,
            false,
            "Error [quota] is quoted task text"
        ),
        "error"
    );
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("stderr");
    fs::write(&fixture, tail).unwrap();
    let path = script(
        temp.path(),
        "quota.sh",
        &format!("cat '{}' >&2\nexit 1\n", fixture.display()),
    );
    let f = Fixture::new(json!([make_route(
        "kimi-fixture",
        "fixture-pool",
        1,
        &path,
        "stdout"
    )]));
    let out = f.cwd.join("report.md");
    failure(&f.run(&[
        "run",
        "kimi-fixture",
        "task",
        "--out",
        out.to_str().unwrap(),
    ]));
    let status = value(&PathBuf::from(format!("{}.status.json", out.display())));
    assert_eq!(status["status"], "quota");
    assert_eq!(status["error"], reason);
    assert!(!out.exists());
}

#[test]
fn auth_tokens_require_boundaries() {
    for text in ["x401y", "1403", "unforbidden", "authentication_notes"] {
        assert_eq!(classify(text, 1, false, ""), "error", "{text}");
    }
    for text in ["HTTP 401", "403 Forbidden", "authentication failed"] {
        assert_eq!(classify(text, 1, false, ""), "auth", "{text}");
    }
}

#[test]
fn capacity_diagnostics_have_distinct_status() {
    for text in [
        "at capacity",
        "overloaded",
        "server is busy",
        "HTTP 503",
        "try a different model",
        "temporarily unavailable",
    ] {
        assert_eq!(classify(text, 1, false, ""), "capacity", "{text}");
    }
}

#[test]
fn vendor_diagnostics_exclude_tools_and_assistant_text() {
    for (id, stdout, expected) in [
        (
            "other",
            "{\"type\":\"unknown\",\"message\":{\"role\":\"tool\",\"content\":\"401 Unauthorized\"},\"error\":{\"message\":\"ordinary failure\"}}",
            "error",
        ),
        (
            "other",
            "{\"type\":\"vendor.failure\",\"message\":\"401 Unauthorized\"}",
            "auth",
        ),
        (
            "codex-cli",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"command_execution\",\"aggregated_output\":\"<tool_result>\"}}\n{\"type\":\"error\",\"message\":\"401 Unauthorized\"}",
            "auth",
        ),
        (
            "codex-cli",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"401 Unauthorized\"}}\n{\"type\":\"turn.failed\",\"error\":{\"message\":\"ordinary failure\"}}",
            "error",
        ),
        (
            "grok-cli",
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"tool_result\",\"content\":\"401 Unauthorized\"}]}}\n{\"type\":\"result\",\"is_error\":true,\"errors\":[\"overloaded\"]}",
            "capacity",
        ),
        (
            "kimi-k3-cli",
            "{\"role\":\"tool\",\"content\":\"401 Unauthorized\"}\n{\"type\":\"error\",\"error\":{\"message\":\"ordinary failure\"}}",
            "error",
        ),
        (
            "other",
            "<tool_result>\n{\"type\":\"error\",\"message\":\"401 Unauthorized\"}\n</tool_result>\nordinary failure",
            "error",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let p = script(
            temp.path(),
            "fake.sh",
            &format!("cat <<'FIXTURE'\n{stdout}\nFIXTURE\nexit 1\n"),
        );
        let f = Fixture::new(json!([make_route(id, "pool", 1, &p, "stdout")]));
        failure(&f.run(&[
            "run",
            id,
            "task",
            "--out",
            "answer.md",
            "--rate-limit-retries",
            "0",
        ]));
        let result = value(&f.cwd.join("answer.md.status.json"));
        assert_eq!(result["status"], expected, "{id}");
        assert!(
            expected == "auth" || !result["error"].as_str().unwrap().contains("401"),
            "{id}: {result}"
        );
    }
}

fn shell_route(script: &Path, record: &Path) -> Value {
    let mut route = make_route("shell-cli", "deepseek-api", 1, script, "stdout");
    route["argv"] = json!(["/bin/sh", script, record]);
    route["anthropic_provider"] = json!("deepseek");
    route
}

#[test]
fn claude_shell_route_gets_only_its_provider_endpoint_and_key() {
    let temp = tempfile::tempdir().unwrap();
    let record = temp.path().join("env.txt");
    let p = script(temp.path(), "claude.sh", "env > \"$1\"\necho done\n");
    let f = Fixture::new(json!([shell_route(&p, &record)]));
    let key = "deepseek-key-for-shell-test";
    ok(&f
        .command()
        .env("DEEPSEEK_API_KEY", key)
        .env("ZHIPU_API_KEY", "other-provider-key")
        .env("ANTHROPIC_API_KEY", "host-anthropic-key")
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_ENTRYPOINT", "host")
        .args(["run", "shell-cli", "task", "--out", "answer.md"])
        .output()
        .unwrap());
    let env = fs::read_to_string(&record).unwrap();
    for line in [
        "ANTHROPIC_BASE_URL=https://api.deepseek.com/anthropic",
        &format!("ANTHROPIC_AUTH_TOKEN={key}"),
        "ANTHROPIC_MODEL=deepseek-v4-pro",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL=deepseek-flash",
        "CLAUDE_CODE_SUBAGENT_MODEL=deepseek-v4-pro",
    ] {
        assert!(env.lines().any(|l| l == line), "missing {line}");
    }
    for name in [
        "DEEPSEEK_API_KEY=",
        "ZHIPU_API_KEY=",
        "ANTHROPIC_API_KEY=",
        "CLAUDECODE=",
        "CLAUDE_CODE_ENTRYPOINT=",
    ] {
        assert!(!env.lines().any(|l| l.starts_with(name)), "leaked {name}");
    }
    let dir = env
        .lines()
        .find_map(|l| l.strip_prefix("CLAUDE_CONFIG_DIR="))
        .unwrap();
    assert!(Path::new(dir).starts_with(&f.state), "{dir}");
    assert!(
        !Path::new(dir).exists(),
        "private Claude config must be removed: {dir}"
    );
    let routes: Value = serde_json::from_slice(&f.run(&["routes", "--json"]).stdout).unwrap();
    assert_eq!(routes[0]["model"], "deepseek-v4-pro");
    assert_eq!(routes[0]["model_source"], "provider:deepseek");
}

#[test]
fn claude_shell_route_without_key_never_launches() {
    let temp = tempfile::tempdir().unwrap();
    let record = temp.path().join("env.txt");
    let p = script(temp.path(), "claude.sh", "env > \"$1\"\n");
    let f = Fixture::new(json!([shell_route(&p, &record)]));
    failure(&f.run(&["run", "shell-cli", "task", "--out", "answer.md"]));
    assert!(!record.exists());
    let result = value(&f.cwd.join("answer.md.status.json"));
    assert_eq!(result["status"], "missing");
    assert!(
        result["error"]
            .as_str()
            .unwrap()
            .contains("DEEPSEEK_API_KEY")
    );
}

#[test]
fn arrears_cool_down_until_reset_and_status_says_recharge() {
    let temp = tempfile::tempdir().unwrap();
    let p = script(
        temp.path(),
        "arrears.sh",
        "echo 'HTTP 429: Your account org-x is suspended due to insufficient balance, please recharge your account' >&2\nexit 1\n",
    );
    let f = Fixture::new(json!([make_route("owed", "owed-pool", 1, &p, "stdout")]));
    failure(&f.run(&["run", "owed", "task", "--out", "answer.md"]));
    assert_eq!(
        value(&f.cwd.join("answer.md.status.json"))["status"],
        "quota"
    );
    let state = value(&f.state.join("review/state.json"));
    let pool = &state["pools"]["owed-pool"];
    assert_eq!(pool["billing"], true);
    let days = (pool["until"].as_f64().unwrap() - pool_now()) / 86400.0;
    assert!(days > 6.0, "{pool}");
    let status = String::from_utf8_lossy(&f.run(&["status"]).stdout).into_owned();
    assert!(
        status.contains("欠费停用") && status.contains("multi-ai reset owed-pool"),
        "{status}"
    );
    ok(&f.run(&["reset", "owed-pool"]));
    let status = String::from_utf8_lossy(&f.run(&["status"]).stdout).into_owned();
    assert!(status.contains("owed-pool 未冷却"), "{status}");
}

#[test]
fn ordinary_quota_keeps_short_cooldown() {
    let temp = tempfile::tempdir().unwrap();
    let p = script(
        temp.path(),
        "quota.sh",
        "echo 'quota exceeded' >&2\nexit 1\n",
    );
    let f = Fixture::new(json!([make_route("q", "q-pool", 1, &p, "stdout")]));
    failure(&f.run(&["run", "q", "task", "--out", "answer.md"]));
    let pool = &value(&f.state.join("review/state.json"))["pools"]["q-pool"];
    assert_eq!(pool["billing"], false);
    assert!(
        pool["until"].as_f64().unwrap() - pool_now() < 2.0 * 3600.0,
        "{pool}"
    );
}

fn pool_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

#[test]
fn review_only_needs_explicit_permission_for_an_unlisted_backup() {
    let temp = tempfile::tempdir().unwrap();
    let bad = script(temp.path(), "bad", "echo quota exhausted >&2; exit 1");
    let backup = script(
        temp.path(),
        "good",
        "echo invoked > backup; printf 'fictional answer'",
    );
    let f = Fixture::new(json!([
        make_route("bad", "bad-pool", 1, &bad, "stdout"),
        make_route("good", "good-pool", 2, &backup, "stdout")
    ]));
    let args = [
        "review",
        "fictional",
        "--only",
        "bad",
        "--no-quota",
        "--outdir",
        "out",
    ];
    failure(&f.run(&args));
    assert!(!f.cwd.join("backup").exists());
    ok(&f.run(&["reset", "bad-pool"]));
    let mut permitted = args.to_vec();
    permitted.extend(["--fallback", "good"]);
    ok(&f.run(&permitted));
    assert!(f.cwd.join("backup").is_file());
}

#[test]
fn review_handoff_preserves_generations_and_compares_actual_sent_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let response = script(
        temp.path(),
        "fake",
        r#"case "$1" in
  *partial-failure*) printf 'fixture failed' >&2; exit 1 ;;
  *changed-case*) printf 'changed while the reviewer ran' > src/other.rs
    cat <<'REPORT'
## CONFIRMED src/a.rs:2 paraphrased defect

## CONFIRMED src/new.rs:9 new finding

## 补充讨论

| CONFIRMED 需要补充测试证据 |
| CONFIRMED 需要检查边界条件 |
| CONFIRMED 需要评估合入影响 |

## CONFIRMED 全局契约缺少回退策略
REPORT
    ;;
  *) printf '## CONFIRMED src/a.rs:2 repeated finding\n\n## CONFIRMED src/old.rs:4 baseline finding\n' ;;
esac"#,
    );
    let f = Fixture::new(json!([make_route(
        "fixture", "wallet", 1, &response, "stdout"
    )]));
    let git = Command::new("/usr/bin/git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(["init", "--quiet", "--template="])
        .current_dir(&f.cwd)
        .output()
        .unwrap();
    ok(&git);
    fs::create_dir(f.cwd.join("src")).unwrap();
    fs::write(f.cwd.join("src/a.rs"), "context\nshared line\n").unwrap();
    for (file, contents) in [
        ("z.rules", "final static rule"),
        ("a.rules", "first static rule"),
    ] {
        fs::write(f.cwd.join(file), contents).unwrap();
    }
    let options = [
        "--only",
        "fixture",
        "--no-quota",
        "--cwd",
        ".",
        "--outdir",
        "out",
        "--format",
        "brief",
        "--background",
        "z.rules",
        "--background",
        "a.rules",
    ];
    let run = |task: &str, extra: &[&str]| {
        f.command()
            .args(["review", task])
            .args(options)
            .args(extra)
            .output()
            .unwrap()
    };
    let one = run("baseline-case", &[]);
    ok(&one);
    assert!(one.stdout.len() <= 4096);
    let first_brief: Value = serde_json::from_slice(&one.stdout).unwrap();
    assert_eq!(first_brief["read_full_recommended"], false);
    assert_eq!(first_brief["read_full_reasons"], json!([]));
    let base = value(&f.cwd.join("out/handoff.json"));
    let base_file = f.cwd.join("out").join(base["findings"].as_str().unwrap());
    let base_findings = value(&base_file);
    let base_raw = fs::read(&base_file).unwrap();
    let previous_report = f
        .cwd
        .join("out")
        .join(base["seats"][0]["report"].as_str().unwrap());
    let previous_raw = fs::read(&previous_report).unwrap();
    let run_id = base["run_id"].as_str().unwrap();
    assert_eq!(base["evidence"]["workspace_matched_at_handoff"], true);
    assert!(base_findings["rows"][0]["source_span_sha256"].is_string());
    let prior = base_findings["rows"][0]["finding_id"].as_str().unwrap();

    let two = run(
        "changed-case",
        &["--since-run", run_id, "--prior-fp", prior],
    );
    ok(&two);
    let next_brief: Value = serde_json::from_slice(&two.stdout).unwrap();
    assert_eq!(next_brief["omitted_findings"], 0);
    assert_eq!(next_brief["unaligned_count"], 4);
    assert_eq!(next_brief["omitted_unaligned"], 1);
    assert_eq!(next_brief["read_full_recommended"], true);
    assert_eq!(next_brief["delta_unreported_count"], 1);
    assert_eq!(
        next_brief["read_full_reasons"],
        json!([
            "unaligned_findings",
            "uncovered_prose",
            "baseline_delta_attention"
        ])
    );
    assert_eq!(
        next_brief["top_unaligned"][0]["summary"],
        "## CONFIRMED 全局契约缺少回退策略"
    );
    let current = value(&f.cwd.join("out/handoff.json"));
    assert_eq!(
        next_brief["workspace_protections"]["source_grounding"],
        "skipped_workspace_unstable"
    );
    assert_eq!(
        current["workspace_protections"],
        next_brief["workspace_protections"]
    );
    let findings = value(
        &f.cwd
            .join("out")
            .join(current["findings"].as_str().unwrap()),
    );
    assert_ne!(
        base["evidence"]["prompt_sha256"],
        current["evidence"]["prompt_sha256"]
    );
    assert_eq!(current["evidence"]["workspace_matched_at_handoff"], false);
    assert_eq!(findings["delta"]["workspace_match_changed"], true);
    assert_eq!(findings["rows"][0]["match_strength"], "exact_location");
    assert_eq!(findings["rows"][0]["matched_baseline_id"], prior);
    assert_eq!(
        findings["rows"][0]["delta_status"],
        "同位置有基线发现，待核对"
    );
    assert_eq!(
        findings["delta"]["unreported"][0]["status"],
        "本轮未重报（需区分已修与漏报）"
    );
    assert_eq!(fs::read(&base_file).unwrap(), base_raw);
    assert_eq!(fs::read(&previous_report).unwrap(), previous_raw);
    let plain = run("changed-case", &[]);
    ok(&plain);
    assert_eq!(
        value(&f.cwd.join("out/handoff.json"))["evidence"]["prompt_sha256"],
        current["evidence"]["prompt_sha256"]
    );
    let last_complete = fs::read(f.cwd.join("out/handoff.json")).unwrap();
    let failed = run("partial-failure", &[]);
    failure(&failed);
    assert_eq!(
        serde_json::from_slice::<Value>(&failed.stdout).unwrap()["status"],
        "failed"
    );
    assert_eq!(
        fs::read(f.cwd.join("out/handoff.json")).unwrap(),
        last_complete
    );

    let evidence = f
        .cwd
        .join("out")
        .join(current["feedback_reports"].as_str().unwrap());
    fs::write(f.cwd.join("filled.tsv"), "id\taccepted\tfalse_positive\tuncertain\tevidence\tscreen_min\nfixture\t1\t0\t0\tfictional evidence\t\n").unwrap();
    ok(&f.run(&[
        "feedback",
        "--batch",
        evidence.to_str().unwrap(),
        "--from",
        "filled.tsv",
    ]));
}

#[test]
fn review_brief_surfaces_an_unreported_baseline_without_other_omissions() {
    let temp = tempfile::tempdir().unwrap();
    let response = script(
        temp.path(),
        "fake",
        r#"case "$1" in
  *first-pass*) printf '## CONFIRMED src/guard.rs:6 recurring issue\n\n## CONFIRMED src/baseline.rs:10 missing check\n' ;;
  *) printf '## CONFIRMED src/guard.rs:6 recurring issue\n' ;;
esac"#,
    );
    let f = Fixture::new(json!([make_route(
        "fixture", "wallet", 1, &response, "stdout"
    )]));
    let options = [
        "--only",
        "fixture",
        "--no-quota",
        "--outdir",
        "out",
        "--format",
        "brief",
    ];
    let first = f
        .command()
        .args(["review", "first-pass"])
        .args(options)
        .output()
        .unwrap();
    ok(&first);
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["read_full_recommended"], false);
    let run = first["run_id"].as_str().unwrap();
    let second = f
        .command()
        .args(["review", "second-pass", "--since-run", run])
        .args(options)
        .output()
        .unwrap();
    ok(&second);
    let second: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(second["omitted_findings"], 0);
    assert_eq!(second["unaligned_count"], 0);
    assert_eq!(second["delta_unreported_count"], 1);
    assert_eq!(second["delta_ambiguous_count"], 0);
    assert_eq!(second["read_full_recommended"], true);
    assert_eq!(
        second["read_full_reasons"],
        json!(["baseline_delta_attention"])
    );
}

#[test]
fn review_brief_prefers_original_finding_order_and_keeps_legacy_default() {
    let temp = tempfile::tempdir().unwrap();
    let response = script(
        temp.path(),
        "fake",
        r#"cat <<'REPORT'
试验示例 src/a.rs:1 没有问题。

### 1. [P0 · 确认缺陷] 第一个问题

1. 首处证据 src/z.rs:10。
2. 别处证据 src/b.rs:20，旧报告曾判误报。

### 2. [P1 · 确认缺陷] 第二个问题

证据 src/y.rs:4。
REPORT"#,
    );
    let f = Fixture::new(json!([make_route(
        "fixture", "wallet", 1, &response, "stdout"
    )]));
    let options = ["review", "fixture", "--only", "fixture", "--no-quota"];
    let mut legacy = options.to_vec();
    legacy.extend(["--outdir", "legacy"]);
    ok(&f.run(&legacy));
    assert!(f.cwd.join("legacy/fixture.md").is_file());
    assert!(!f.cwd.join("legacy/handoff.json").exists());

    let mut brief = options.to_vec();
    brief.extend(["--outdir", "brief", "--format", "brief"]);
    let output = f.run(&brief);
    ok(&output);
    let brief: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(brief["top_findings"][0]["location"], "src/z.rs:10");
    assert_eq!(brief["top_findings"][0]["extra_locations_count"], 1);
    assert_eq!(brief["top_findings"][1]["location"], "src/y.rs:4");
    assert_eq!(brief["top_findings"].as_array().unwrap().len(), 3);
    assert_eq!(brief["omitted_findings"], 0);
    let handoff = Path::new(brief["handoff"].as_str().unwrap());
    let index = value(&handoff.parent().unwrap().join("findings.json"));
    assert_eq!(index["rows"].as_array().unwrap().len(), 4);
    assert!(
        index["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["location"] == "src/b.rs:20")
    );
}

#[test]
fn review_handoff_indexes_original_ranges_and_rejects_ambiguous_legacy_ids() {
    let temp = tempfile::tempdir().unwrap();
    let response = script(temp.path(), "fake", "printf x >> calls\ncat report.md");
    let f = Fixture::new(json!([make_route(
        "fixture", "wallet", 1, &response, "stdout"
    )]));
    let first = "### [P1] 同一个通用标题\r\n\r\n事务恢复🧪证据 src/logic.rs:7。";
    let second = "### [P1] 同一个通用标题\r\n\r\n列表过滤证据 src/logic.rs:7。";
    let unaligned = "### [P0] 架构阻断\r\n\r\n这里没有源码定位。";
    let raw = format!("未经索引的全局约束。\r\n\r\n{first}\r\n\r\n{second}\r\n\r\n{unaligned}");
    fs::write(f.cwd.join("report.md"), &raw).unwrap();
    let run = |extra: &[&str]| {
        f.command()
            .args([
                "review",
                "case",
                "--only",
                "fixture",
                "--no-quota",
                "--outdir",
                "out",
                "--format",
                "brief",
            ])
            .args(extra)
            .output()
            .unwrap()
    };
    let output = run(&[]);
    ok(&output);
    let brief: Value = serde_json::from_slice(&output.stdout).unwrap();
    let manifest_path = Path::new(brief["handoff"].as_str().unwrap());
    let generation = manifest_path.parent().unwrap();
    let index_path = generation.join("findings.json");
    let mut index = value(&index_path);
    let body = fs::read_to_string(generation.join("reports/fixture.md")).unwrap();
    assert_eq!(body, raw);
    let entries = [&index["rows"][0], &index["rows"][1], &index["unaligned"][0]];
    let mut ids = std::collections::BTreeSet::new();
    for (entry, expected) in entries.into_iter().zip([first, second, unaligned]) {
        assert!(ids.insert(entry["finding_id"].as_str().unwrap()));
        let anchor = &entry["anchors"][0];
        let start = anchor["byte_start"].as_u64().unwrap() as usize;
        let end = anchor["byte_end"].as_u64().unwrap() as usize;
        assert_eq!(anchor["seat"], "fixture");
        assert_eq!(body.get(start..end), Some(expected));
    }
    assert_eq!(
        brief["top_unaligned"][0]["finding_id"],
        index["unaligned"][0]["finding_id"]
    );
    assert_eq!(
        brief["read_full_reasons"],
        json!(["unaligned_findings", "uncovered_prose"])
    );

    // Model an old generation with IDs that cannot uniquely address an index row.
    index.as_object_mut().unwrap().remove("anchor_schema");
    for row in index["rows"].as_array_mut().unwrap() {
        row["finding_id"] = json!("duplicate");
        row.as_object_mut().unwrap().remove("anchors");
    }
    let bytes = serde_json::to_vec(&index).unwrap();
    fs::write(&index_path, &bytes).unwrap();
    let mut manifest = value(manifest_path);
    manifest["artifacts"]["findings.json"]["sha256"] = json!(multi_ai::runtime::sha256(&bytes));
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let run_id = brief["run_id"].as_str().unwrap();
    let rejected = run(&["--since-run", run_id, "--prior-fp", "duplicate"]);
    failure(&rejected);
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("ambiguous in the baseline"));
    assert_eq!(fs::read_to_string(f.cwd.join("calls")).unwrap(), "x");
    ok(&run(&["--since-run", run_id]));
}

#[test]
fn handoff_show_reads_partial_generation_and_checks_hashes_within_budget() {
    let temp = tempfile::tempdir().unwrap();
    let first = script(temp.path(), "first", "cat first.md");
    let second = script(temp.path(), "second", "cat second.md");
    let broken = script(temp.path(), "broken", "printf 'fixture failed' >&2; exit 1");
    let f = Fixture::new(json!([
        make_route("first", "one", 1, &first, "stdout"),
        make_route("second", "two", 2, &second, "stdout"),
        make_route("broken", "three", 3, &broken, "stdout"),
    ]));
    let detail = "事务🧪 \"引号\" \\ 证据\u{1}\r\n".repeat(350);
    fs::write(f.cwd.join("first.md"), format!(
        "## CONFIRMED src/logic.rs:7\r\n\r\n{detail}\r\n## CONFIRMED 架构风险\r\n\r\n没有源码行号。"
    )).unwrap();
    fs::write(
        f.cwd.join("second.md"),
        "## REFUTED src/logic.rs:7\n\n第二席的原文。",
    )
    .unwrap();
    let review = f.run(&[
        "review",
        "case",
        "--only",
        "first",
        "second",
        "broken",
        "--no-quota",
        "--outdir",
        "out",
        "--format",
        "brief",
    ]);
    failure(&review);
    let brief: Value = serde_json::from_slice(&review.stdout).unwrap();
    let manifest_path = Path::new(brief["handoff"].as_str().unwrap());
    let generation = manifest_path.parent().unwrap();
    let finding = brief["top_findings"][0]["finding_id"].as_str().unwrap();
    let unaligned = brief["top_unaligned"][0]["finding_id"].as_str().unwrap();
    fs::write(
        f.config.join("routes.json"),
        "this route configuration is invalid",
    )
    .unwrap();
    let show = |id: &str, budget: &str| {
        f.run(&[
            "handoff",
            "show",
            manifest_path.to_str().unwrap(),
            "--finding",
            id,
            "--max-bytes",
            budget,
            "--json",
        ])
    };
    let output = show(finding, "1536");
    ok(&output);
    assert!(output.stdout.len() <= 1536);
    let shown: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(shown["generation_status"], "partial");
    assert_eq!(shown["complete_seats"], 2);
    assert_eq!(shown["target_seats"], 3);
    let excerpts = shown["excerpts"].as_array().unwrap();
    assert_eq!(excerpts.len(), 2);
    assert_eq!(excerpts[0]["seat"], "first");
    assert_eq!(excerpts[0]["truncated"], true);
    assert!(excerpts[0]["excerpt"].as_str().unwrap().contains("事务🧪"));
    assert_eq!(
        excerpts[1]["excerpt"],
        "## REFUTED src/logic.rs:7\n\n第二席的原文。"
    );
    assert_eq!(excerpts[1]["truncated"], false);
    let compact = show(finding, "512");
    ok(&compact);
    assert!(compact.stdout.len() <= 512);
    assert_eq!(
        serde_json::from_slice::<Value>(&compact.stdout).unwrap()["truncated"],
        true
    );
    let unlocated = show(unaligned, "1536");
    ok(&unlocated);
    let unlocated: Value = serde_json::from_slice(&unlocated.stdout).unwrap();
    assert_eq!(unlocated["entry_type"], "unaligned");
    assert_eq!(
        unlocated["excerpts"][0]["excerpt"],
        "## CONFIRMED 架构风险\r\n\r\n没有源码行号。"
    );

    let error_code = |output: &Output| {
        failure(output);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["error"]["code"].clone()
    };
    assert_eq!(error_code(&show("missing", "1536")), "FINDING_NOT_FOUND");
    assert_eq!(
        error_code(&f.run(&["handoff", "show", "out/handoff.json", "--finding", finding])),
        "INVALID_GENERATION"
    );
    let index_path = generation.join("findings.json");
    let mut index = fs::OpenOptions::new()
        .append(true)
        .open(&index_path)
        .unwrap();
    std::io::Write::write_all(&mut index, b"\n").unwrap();
    assert_eq!(error_code(&show(finding, "1536")), "ARTIFACT_HASH_MISMATCH");
    let mut bytes = fs::read(&index_path).unwrap();
    bytes.pop();
    fs::write(index_path, bytes).unwrap();
    fs::write(generation.join("reports/first.md"), "modified report").unwrap();
    assert_eq!(error_code(&show(finding, "1536")), "REPORT_HASH_MISMATCH");
}

#[test]
fn handoff_show_keeps_fenced_reproduction_and_trailing_evidence_together() {
    let temp = tempfile::tempdir().unwrap();
    let response = script(temp.path(), "fake", "cat report.md");
    let f = Fixture::new(json!([make_route(
        "fixture", "wallet", 1, &response, "stdout"
    )]));
    let cases = [
        (
            "src/log.rs:10",
            "检查日志 src/log.rs:10。\r\n```text\r\nCONFIRMED\r\n```",
            Value::Null,
        ),
        (
            "src/cli.rs:578",
            "### [P1] 执行顺序\r\n\r\n复现脚本：\r\n````sh\r\n# 模拟并发修改🧪\r\n```\r\n| ignored separator\r\n\r\nREFUTED\r\n./run.sh\r\n````\r\n\r\n问题位于 src/cli.rs:578，需在取锁后执行。",
            json!(true),
        ),
        (
            "src/verify.rs:30",
            "### [P1] 验证状态\r\n\r\n下例包含标题符号。\r\n~~~sh\r\n## 模拟输出\r\nsrc/verify.rs:30\r\nCONFIRMED\r\n| 记录 |\r\n~~~~\r\n\r\n判定：REFUTED",
            json!(false),
        ),
        (
            "src/actual.rs",
            "### [P1] 原文中的文件引用\r\n\r\n````text\r\n`src/sample.rs`\r\n```\r\n````\r\n\r\n证据见 `src/actual.rs`。",
            json!(true),
        ),
        (
            "src/cli.rs:900",
            "### [P1] 残缺围栏 src/cli.rs:900\r\n~~~sh\r\nsome output",
            json!(true),
        ),
        (
            "src/config.rs:70",
            "### [P1] 残缺围栏后的独立发现 src/config.rs:70",
            json!(true),
        ),
    ];
    let report = cases
        .each_ref()
        .map(|(_, excerpt, _)| *excerpt)
        .join("\r\n\r\n");
    fs::write(f.cwd.join("report.md"), report).unwrap();
    let review = f.run(&[
        "review",
        "case",
        "--only",
        "fixture",
        "--no-quota",
        "--outdir",
        "out",
        "--format",
        "brief",
    ]);
    ok(&review);
    let brief: Value = serde_json::from_slice(&review.stdout).unwrap();
    let manifest = brief["handoff"].as_str().unwrap();
    let index = value(&Path::new(manifest).with_file_name("findings.json"));
    let rows = index["rows"].as_array().unwrap();
    assert_eq!(rows.len(), cases.len());
    assert_eq!(index["unaligned"], json!([]));
    for (location, expected, verdict) in cases {
        let title = expected.lines().next().unwrap();
        let row = rows.iter().find(|row| row["summary"] == title).unwrap();
        assert_eq!(row["location"], location, "{title}");
        assert_eq!(row["verdicts"]["fixture"], verdict, "{title}");
        let out = f.run(&[
            "handoff",
            "show",
            manifest,
            "--finding",
            row["finding_id"].as_str().unwrap(),
        ]);
        ok(&out);
        let shown: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(shown["excerpts"][0]["excerpt"], expected);
        assert_eq!(shown["truncated"], false);
    }
}

#[test]
fn shrinking_a_handoff_warns_about_top_level_reports_and_keeps_same_generation_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let response = script(temp.path(), "fake", "printf '## CONFIRMED src/a.rs:10\n'");
    let f = Fixture::new(json!([
        make_route("first", "one", 1, &response, "stdout"),
        make_route("second", "two", 2, &response, "stdout")
    ]));
    let review = |routes: &[&str]| {
        f.command()
            .args([
                "review",
                "case",
                "--no-quota",
                "--outdir",
                "out",
                "--format",
                "brief",
                "--only",
            ])
            .args(routes)
            .output()
            .unwrap()
    };
    let first = review(&["first", "second"]);
    ok(&first);
    let root = f.cwd.join("out");
    let old_projection = fs::read(root.join("second.md")).unwrap();
    fs::write(root.join("notes.md"), "user notes").unwrap();
    let second = review(&["first"]);
    ok(&second);
    assert!(String::from_utf8_lossy(&second.stderr).contains("本轮分代的 reports/"));
    assert_eq!(
        value(&root.join("dispatch.json"))["compatibility_projection_has_extra_markdown"],
        true
    );
    let brief: Value = serde_json::from_slice(&second.stdout).unwrap();
    let reports = Path::new(brief["handoff"].as_str().unwrap()).with_file_name("reports");
    assert!(reports.join("first.md").is_file());
    assert!(!reports.join("second.md").exists());
    assert_eq!(fs::read(root.join("second.md")).unwrap(), old_projection);
    assert_eq!(
        fs::read_to_string(root.join("notes.md")).unwrap(),
        "user notes"
    );
}

#[test]
fn handoff_show_rejects_legacy_ambiguity_bad_ranges_and_symlinked_runs() {
    let temp = tempfile::tempdir().unwrap();
    let response = script(temp.path(), "fake", "printf x >> calls\ncat report.md");
    let f = Fixture::new(json!([make_route(
        "fixture", "wallet", 1, &response, "stdout"
    )]));
    fs::create_dir(f.cwd.join("out")).unwrap();
    std::os::unix::fs::symlink(f.cwd.join("out"), f.cwd.join("alias")).unwrap();
    let body = "## CONFIRMED src/logic.rs:7\r\n\r\n这是一条发现。";
    fs::write(f.cwd.join("report.md"), body).unwrap();
    let output = f.run(&[
        "review",
        "case",
        "--only",
        "fixture",
        "--no-quota",
        "--outdir",
        "alias",
        "--format",
        "brief",
    ]);
    ok(&output);
    let brief: Value = serde_json::from_slice(&output.stdout).unwrap();
    let manifest_path = Path::new(brief["handoff"].as_str().unwrap());
    let generation = manifest_path.parent().unwrap();
    let index_path = generation.join("findings.json");
    let mut manifest = value(manifest_path);
    let original = value(&index_path);
    let finding = original["rows"][0]["finding_id"].as_str().unwrap();
    let through_alias = f
        .cwd
        .join("alias/runs")
        .join(brief["run_id"].as_str().unwrap())
        .join("handoff.json");
    ok(&f.run(&[
        "handoff",
        "show",
        through_alias.to_str().unwrap(),
        "--finding",
        finding,
    ]));
    for extra in [["--finding", "duplicate"], ["--unknown-option", "value"]] {
        let out = f
            .command()
            .args([
                "handoff",
                "show",
                manifest_path.to_str().unwrap(),
                "--finding",
                finding,
            ])
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
    let no_baseline = f.run(&["review", "case", "--outdir", "out", "--prior-fp", finding]);
    assert_eq!(no_baseline.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&no_baseline.stderr).contains("--prior-fp requires --since-run")
    );
    let show_error = || {
        let output = f.run(&[
            "handoff",
            "show",
            manifest_path.to_str().unwrap(),
            "--finding",
            finding,
        ]);
        failure(&output);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["error"]["code"].clone()
    };
    let mut write_index = |index: &Value| {
        let bytes = serde_json::to_vec(index).unwrap();
        fs::write(&index_path, &bytes).unwrap();
        manifest["artifacts"]["findings.json"]["sha256"] = json!(multi_ai::runtime::sha256(&bytes));
        fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    };
    let mut index = original.clone();
    index.as_object_mut().unwrap().remove("anchor_schema");
    index["rows"][0].as_object_mut().unwrap().remove("anchors");
    write_index(&index);
    assert_eq!(show_error(), "ANCHORS_UNAVAILABLE");
    let dupe = index["rows"][0].clone();
    index["rows"].as_array_mut().unwrap().push(dupe);
    write_index(&index);
    assert_eq!(show_error(), "AMBIGUOUS_FINDING_ID");

    let mut index = original.clone();
    index["rows"][0]["anchors"][0]["byte_start"] = json!(body.find('这').unwrap() + 1);
    write_index(&index);
    assert_eq!(show_error(), "INVALID_ANCHOR_SPAN");

    let runs = generation.parent().unwrap();
    let moved = f.cwd.join("moved-runs");
    fs::rename(runs, &moved).unwrap();
    std::os::unix::fs::symlink(moved, runs).unwrap();
    assert_eq!(show_error(), "INVALID_GENERATION");
    let baseline = f.run(&[
        "review",
        "case",
        "--only",
        "fixture",
        "--no-quota",
        "--outdir",
        "out",
        "--since-run",
        brief["run_id"].as_str().unwrap(),
    ]);
    failure(&baseline);
    assert_eq!(fs::read_to_string(f.cwd.join("calls")).unwrap(), "x");
}

#[test]
fn empty_review_publishes_status_with_and_without_a_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let script = script(
        temp.path(),
        "fake",
        "touch unexpectedly-called; printf 'fixture'",
    );
    let f = Fixture::new(json!([make_route(
        "fixture", "wallet", 1, &script, "stdout"
    )]));
    for outdir in ["brief", "legacy"] {
        let mut args = vec![
            "review",
            "fixture task",
            "--no-quota",
            "--only",
            "fixture",
            "--exclude-family",
            "test",
            "--outdir",
            outdir,
        ];
        if outdir == "brief" {
            args.extend([
                "--format",
                "brief",
                "--progress-dir",
                "separate-empty-progress",
            ]);
        }
        let result = f.run(&args);
        failure(&result);
        let dir = f.cwd.join(outdir);
        let status = value(&dir.join("dispatch.json"));
        assert_eq!(status["status"], "incomplete");
        assert_eq!(status["completedSeats"], 0);
        if outdir == "brief" {
            let brief: Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(brief["status"], "failed");
            assert_eq!(brief["dispatch_status"], "incomplete");
            assert_eq!(brief["read_full_recommended"], true);
            assert_eq!(brief["read_full_reasons"], json!(["incomplete_seats"]));
            assert_eq!(brief["reports"], Value::Null);
            let handoff = Path::new(brief["handoff"].as_str().unwrap());
            assert!(handoff.parent().unwrap().join("findings.json").is_file());
            assert_eq!(value(handoff)["run_id"], status["run_id"]);
        }
    }
    assert!(!f.cwd.join("unexpectedly-called").exists());

    failure(&f.run(&[
        "review",
        "fixture task",
        "--no-quota",
        "--outdir",
        "unused",
        "--prior-fp",
        "fake-id",
        "--format",
        "brief",
    ]));
    assert!(!f.cwd.join("unexpectedly-called").exists());
}

#[test]
fn background_aliases_are_deduplicated_and_doctor_brief_is_offline() {
    let temp = tempfile::tempdir().unwrap();
    let spy = script(
        temp.path(),
        "fake",
        r#"printf '%s' "$1" > observed; printf 'fixture answer'"#,
    );
    let f = Fixture::new(json!([make_route("fixture", "wallet", 1, &spy, "stdout")]));
    fs::write(f.cwd.join("base.md"), "Static instruction exactly once").unwrap();
    fs::write(f.cwd.join("delta.md"), "Latest diff placeholder").unwrap();
    let doctor = f.run(&["doctor", "--brief", "--only", "fixture"]);
    ok(&doctor);
    let brief: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(brief["offline"], true);
    assert_eq!(brief["routes"][0]["id"], "fixture");
    assert!(!f.cwd.join("observed").exists());
    let invocation = f.run(&[
        "run",
        "fixture",
        "Final task placeholder",
        "--background",
        "./base.md",
        "--background",
        "base.md",
        "--input",
        "delta.md",
    ]);
    ok(&invocation);
    let prompt = fs::read_to_string(f.cwd.join("observed")).unwrap();
    assert_eq!(prompt.matches("Static instruction exactly once").count(), 1);
    assert!(prompt.find("Static instruction").unwrap() < prompt.find("Latest diff").unwrap());
    assert!(prompt.find("Latest diff").unwrap() < prompt.find("Final task").unwrap());
}

#[test]
fn doctor_reports_route_configuration_source_and_drift() {
    let f = Fixture::new(json!([]));
    let path = f.config.join("routes.json");
    fs::remove_file(&path).unwrap();
    let full = |extra: &[&str]| {
        let mut args = vec!["doctor", "--json"];
        args.extend_from_slice(extra);
        let output = f.run(&args);
        ok(&output);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["config_audit"].clone()
    };
    assert_eq!(
        full(&[]),
        json!({"routes_source":"builtin","shadowed_builtin_ids":[],"non_builtin_ids":[],"modified_builtin_ids":[]})
    );

    fs::write(&path, include_str!("fixtures/routes-e5356c7.json")).unwrap();
    let routes_before = f.run(&["routes", "--json"]);
    ok(&routes_before);
    let audit = full(&["--only", "agy-cli"]);
    assert_eq!(audit["routes_source"], "user_file");
    assert_eq!(
        audit["shadowed_builtin_ids"],
        json!([
            "agy-claude-opus-5-5-high-cli",
            "agy-claude-opus-5-5-low-cli",
            "agy-claude-opus-5-5-medium-cli",
            "agy-claude-sonnet-5-5-high-cli",
            "agy-claude-sonnet-5-5-low-cli",
            "agy-claude-sonnet-5-5-medium-cli",
            "agy-gemini-4-carbon-high-cli",
            "agy-gemini-4-carbon-low-cli",
            "agy-gemini-4-carbon-medium-cli",
            "agy-gemini-4-neon-high-cli",
            "agy-gemini-4-neon-low-cli",
            "agy-gemini-4-neon-medium-cli",
            "agy-gemini-4-neon-xhigh-cli",
            "agy-gemini-pro-orchestrator-argon-cli",
            "agy-gemini-pro-orchestrator-cli",
            "agy-gemini-pro-orchestrator-neon-cli"
        ])
    );
    assert_eq!(
        audit["non_builtin_ids"],
        json!([
            "agy-claude-opus-4-6-thinking-cli",
            "agy-claude-sonnet-4-6-cli",
            "agy-gemini-3.8-flash-high-cli",
            "agy-gemini-3.8-flash-low-cli",
            "agy-gemini-3.8-flash-medium-cli",
            "agy-gpt-oss-120b-medium-cli"
        ])
    );
    assert_eq!(audit["modified_builtin_ids"], json!([]));
    let brief = f.run(&["doctor", "--brief", "--json", "--only", "agy-cli"]);
    ok(&brief);
    let brief: Value = serde_json::from_slice(&brief.stdout).unwrap();
    let brief = &brief["config_audit"];
    assert_eq!(
        brief,
        &json!({"routes_source":"user_file","shadowed":16,"non_builtin":6,"modified":0})
    );
    assert!(serde_json::to_vec(brief).unwrap().len() <= 100);
    let plain = f.run(&["doctor", "--only", "agy-cli"]);
    ok(&plain);
    assert!(String::from_utf8_lossy(&plain.stderr).contains("agy-gemini-4-neon-high-cli"));
    let routes_after = f.run(&["routes", "--json"]);
    ok(&routes_after);
    assert_eq!(routes_before.stdout, routes_after.stdout);
    assert_eq!(
        serde_json::from_slice::<Vec<Value>>(&routes_after.stdout)
            .unwrap()
            .len(),
        21
    );

    let mut current: Vec<Value> =
        serde_json::from_str(include_str!("../config/routes.json")).unwrap();
    let route = current.iter_mut().find(|r| r["id"] == "agy-cli").unwrap();
    route["default_timeout"] = json!(route["default_timeout"].as_u64().unwrap() + 1);
    fs::write(&path, serde_json::to_vec(&current).unwrap()).unwrap();
    assert_eq!(
        full(&[]),
        json!({"routes_source":"user_file","shadowed_builtin_ids":[],"non_builtin_ids":[],"modified_builtin_ids":["agy-cli"]})
    );
}

#[test]
fn review_handoff_reports_which_workspace_protections_ran() {
    let temp = tempfile::tempdir().unwrap();
    let response = script(
        temp.path(),
        "fake",
        "printf '### [P1] fixture\\n\\nEvidence src/actual.rs:1\\n'",
    );
    let mut author = make_route("author-cli", "author-pool", 1, &response, "stdout");
    author["family"] = json!("author");
    let f = Fixture::new(json!([
        author,
        make_route("other-cli", "other-pool", 2, &response, "stdout")
    ]));
    let review = |outdir: &str, extra: &[&str], ledger: &Path| {
        let out = f
            .command()
            .env("AI_LEDGER_FILE", ledger)
            .args([
                "review",
                "fixture",
                "--only",
                "author-cli",
                "--only",
                "other-cli",
                "--seats",
                "1",
                "--no-quota",
                "--outdir",
                outdir,
                "--format",
                "brief",
            ])
            .args(extra)
            .output()
            .unwrap();
        ok(&out);
        assert!(out.stdout.len() <= 4096);
        let brief: Value = serde_json::from_slice(&out.stdout).unwrap();
        let manifest = Path::new(brief["handoff"].as_str().unwrap());
        let manifest = value(&f.cwd.join(manifest));
        assert_eq!(
            brief["workspace_protections"],
            manifest["workspace_protections"]
        );
        manifest
    };
    let ledger = f.temp.path().join("ledger.jsonl");
    let external = review(
        "external",
        &["--cwd", ".", "--source-id", "snapshot"],
        &ledger,
    );
    assert_eq!(
        external["workspace_protections"]["source_grounding"],
        "skipped_no_git_identity"
    );

    let git = Command::new("/usr/bin/git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(["init", "--quiet", "--template=", "-b", "fixture"])
        .current_dir(&f.cwd)
        .output()
        .unwrap();
    ok(&git);
    fs::create_dir(f.cwd.join("src")).unwrap();
    fs::write(f.cwd.join("src/actual.rs"), "fn fixture() {}\n").unwrap();
    fs::write(
        &ledger,
        format!(
            "{}\n",
            json!({"event":"start","what":"delegate implement author-cli","task_type":"implement","cwd":f.cwd,"branch":"fixture"})
        ),
    )
    .unwrap();

    let implicit = review("implicit", &[], &ledger);
    assert_eq!(implicit["seats"][0]["route"], "author-cli");
    assert_eq!(
        implicit["workspace_protections"],
        json!({"source_grounding":"skipped_no_cwd","ledger_author_exclusion":"skipped_no_cwd"})
    );
    let explicit = review("explicit", &["--cwd", "."], &ledger);
    assert_eq!(explicit["seats"][0]["route"], "other-cli");
    assert_eq!(
        explicit["workspace_protections"],
        json!({"source_grounding":"checked","ledger_author_exclusion":"checked"})
    );
    let disabled = review(
        "disabled",
        &["--cwd", ".", "--exclude-family", "author"],
        Path::new("off"),
    );
    assert_eq!(disabled["seats"][0]["route"], "other-cli");
    assert_eq!(
        disabled["workspace_protections"]["ledger_author_exclusion"],
        "skipped_ledger_disabled"
    );
}

#[test]
fn partial_generation_can_import_feedback_from_its_completed_seat() {
    let temp = tempfile::tempdir().unwrap();
    let good = script(
        temp.path(),
        "good",
        "printf '## CONFIRMED src/a.rs:5 genuine fixture'",
    );
    let bad = script(temp.path(), "bad", "echo 'fixture rejected' >&2; exit 1");
    let f = Fixture::new(json!([
        make_route("good", "pool-a", 1, &good, "stdout"),
        make_route("bad", "pool-b", 2, &bad, "stdout")
    ]));
    let result = f.run(&[
        "review",
        "fixture prompt",
        "--no-quota",
        "--only",
        "good",
        "bad",
        "--outdir",
        "out",
        "--format",
        "brief",
    ]);
    failure(&result);
    let brief: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(brief["status"], "partial");
    assert_eq!(brief["failed_seats"][0]["route"], "bad");
    assert!(!f.cwd.join("out/handoff.json").exists());
    let envelope = value(Path::new(brief["handoff"].as_str().unwrap()));
    let reports = f
        .cwd
        .join("out")
        .join(envelope["feedback_reports"].as_str().unwrap());
    fs::write(
        f.cwd.join("filled.tsv"),
        "id\taccepted\tfalse_positive\tuncertain\tevidence\ngood\t1\t0\t0\tChecked fixture\n",
    )
    .unwrap();
    ok(&f.run(&[
        "feedback",
        "--batch",
        reports.to_str().unwrap(),
        "--from",
        "filled.tsv",
    ]));
}

#[test]
fn failed_compatibility_projection_does_not_unpublish_the_generation() {
    let temp = tempfile::tempdir().unwrap();
    let fake = script(
        temp.path(),
        "fixture",
        "mkdir out/fixture.md; printf '## CONFIRMED src/a.rs:3 Output projection fixture'",
    );
    let f = Fixture::new(json!([make_route("fixture", "pool", 1, &fake, "stdout")]));
    let result = f.run(&[
        "review",
        "task",
        "--no-quota",
        "--only",
        "fixture",
        "--outdir",
        "out",
        "--progress-dir",
        "separate-success-progress",
        "--format",
        "brief",
    ]);
    ok(&result);
    let brief: Value = serde_json::from_slice(&result.stdout).unwrap();
    let pointer = value(&f.cwd.join("out/handoff.json"));
    let status = value(&f.cwd.join("out/dispatch.json"));
    assert_eq!(brief["status"], "complete");
    assert_eq!(pointer["run_id"], brief["run_id"]);
    assert!(f.cwd.join("separate-success-progress").is_dir());
    assert_eq!(
        status["compatibility_projection_errors"][0]["route"],
        "fixture"
    );
    assert!(
        f.cwd
            .join("out")
            .join(pointer["seats"][0]["report"].as_str().unwrap())
            .is_file()
    );
}

#[test]
fn review_records_task_card_and_hidden_checks_per_seat_even_on_resume() {
    let temp = tempfile::tempdir().unwrap();
    let fake = script(
        temp.path(),
        "agent",
        r#"
case "$*" in *private-answer*|*card-17*|*known.json*) exit 19;; esac
printf 'CONFIRMED src/item.rs:8\n'
"#,
    );
    let f = Fixture::new(json!([
        make_route("seat-a", "a", 1, &fake, "stdout"),
        make_route("seat-b", "b", 2, &fake, "stdout")
    ]));
    let checks = script(
        f.temp.path(),
        "known.json",
        r#"[{"match":"src/item.rs:8","expect":"真问题"},{"match":"regex:unseen","expect":"private-answer"}]"#,
    );
    let ledger = f.temp.path().join("ledger");
    let mut args = vec![
        "review",
        "fixture",
        "--only",
        "seat-a",
        "seat-b",
        "--no-quota",
        "--source-id",
        "snapshot",
        "--card",
        "card-17",
        "--outdir",
        "out",
        "--format",
        "brief",
        "--canary-file",
        checks.to_str().unwrap(),
    ];
    for cached in [false, true] {
        let out = f
            .command()
            .env("AI_LEDGER_FILE", &ledger)
            .args(&args)
            .output()
            .unwrap();
        ok(&out);
        let brief: Value = serde_json::from_slice(&out.stdout).unwrap();
        let file = Path::new(brief["handoff"].as_str().unwrap());
        let h = value(file);
        let run = f.state.join("runs").join(h["run_id"].as_str().unwrap());
        let m = value(&run.join("manifest.json"));
        for obj in [&m, &h, &value(&file.with_file_name("dispatch.json"))] {
            assert_eq!(obj["task_type"], "review");
            assert_eq!(obj["card"], "card-17");
        }
        assert_eq!(h["author_run"], Value::Null);
        assert_eq!(h["seats"].as_array().unwrap().len(), 2);
        for seat in h["seats"].as_array().unwrap() {
            assert_eq!(seat["task_type"], "review");
            assert_eq!(seat["cached"], cached);
            assert_eq!(seat["canary_hits"], 1);
            assert_eq!(seat["canary_total"], 2);
        }
        assert_eq!(
            fs::read_to_string(run.join("feedback.jsonl"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        assert_eq!(
            fs::read_to_string(file.with_file_name("feedback.tsv"))
                .unwrap()
                .lines()
                .count(),
            3
        );
        args.push("--resume");
    }
    let start: Value =
        serde_json::from_str(fs::read_to_string(ledger).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(start["task_type"], "review");
    assert_eq!(start["card"], "card-17");
    let score: Value = serde_json::from_slice(&f.run(&["scorecard", "--json"]).stdout).unwrap();
    assert_eq!(score["cells"].as_array().unwrap().len(), 2);
    for row in score["cells"].as_array().unwrap() {
        assert_eq!(row["sample_count"], 1);
        assert_eq!(row["task_type"], "review");
        assert_eq!(row["canary_samples"], 1);
    }
}

#[test]
fn review_records_excludes_author_on_replacement_and_skips_failed_checks() {
    let temp = tempfile::tempdir().unwrap();
    let good = script(temp.path(), "good", "echo 'CONFIRMED src/a.rs:3'");
    let fail = script(temp.path(), "bad", "echo 'quota exhausted' >&2; exit 1");
    let mut author = make_route("author", "p0", 1, &good, "stdout");
    author["family"] = json!("writer");
    let f = Fixture::new(json!([
        author,
        make_route("fail", "p1", 2, &fail, "stdout"),
        make_route("good", "p2", 3, &good, "stdout")
    ]));
    let dir = f.state.join("runs/writer-run");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("manifest.json"), json!({"run_id":"writer-run","command":"implement","reports":[],"current_status":{"family":"writer"}}).to_string()).unwrap();
    let private = script(
        f.temp.path(),
        "known",
        r#"[{"match":"src/a.rs:3","expect":"真问题"}]"#,
    );
    let out = f.run(&[
        "dispatch",
        "review changes",
        "--only",
        "author",
        "fail",
        "--fallback",
        "author",
        "--fallback",
        "good",
        "--seats",
        "1",
        "--cwd",
        ".",
        "--no-quota",
        "--author-run",
        "writer-run",
        "--kind",
        "verify",
        "--outdir",
        "out",
        "--format",
        "brief",
        "--canary-file",
        private.to_str().unwrap(),
    ]);
    ok(&out);
    let h = value(&f.cwd.join("out/handoff.json"));
    assert_eq!(h["task_type"], "verify");
    assert_eq!(h["author_run"], "writer-run");
    assert_eq!(h["excluded_families"], json!(["writer"]));
    let seats = h["seats"].as_array().unwrap();
    assert_eq!(seats.len(), 2);
    assert_eq!(seats[0]["route"], "fail");
    assert!(seats[0]["canary_total"].is_null());
    assert_eq!(seats[1]["route"], "good");
    assert_eq!(seats[1]["canary_hits"], 1);
    let events = f
        .state
        .join("runs")
        .join(h["run_id"].as_str().unwrap())
        .join("feedback.jsonl");
    assert_eq!(fs::read_to_string(events).unwrap().lines().count(), 1);
}

#[test]
fn review_records_partial_has_no_recall_for_failure_and_rejects_attached_answers() {
    let temp = tempfile::tempdir().unwrap();
    let good = script(temp.path(), "review", "echo 'CONFIRMED src/a.rs:3'");
    let bad = script(temp.path(), "bad", "exit 1");
    let f = Fixture::new(json!([
        make_route("good", "a", 1, &good, "stdout"),
        make_route("bad", "b", 2, &bad, "stdout")
    ]));
    let private = script(
        f.temp.path(),
        "answers",
        r#"[{"match":"src/a.rs:3","expect":"真问题"}]"#,
    );
    let mut args = vec![
        "review",
        "task",
        "--task-type",
        "walkthrough",
        "--no-quota",
        "--outdir",
        "reviews",
        "--format",
        "brief",
        "--canary-file",
        private.to_str().unwrap(),
    ];
    let out = f.run(&args);
    failure(&out);
    let brief: Value = serde_json::from_slice(&out.stdout).unwrap();
    let h = value(Path::new(brief["handoff"].as_str().unwrap()));
    assert_eq!(h["task_type"], "walkthrough");
    assert_eq!(h["status"], "partial");
    assert_eq!(
        h["seats"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["canary_total"] == 1)
            .count(),
        1
    );
    let redirected = f
        .command()
        .args([
            "review",
            "--no-quota",
            "--only",
            "good",
            "--outdir",
            "redirected",
            "--canary-file",
            private.to_str().unwrap(),
        ])
        .stdin(fs::File::open(&private).unwrap())
        .output()
        .unwrap();
    failure(&redirected);
    assert!(String::from_utf8_lossy(&redirected.stderr).contains("must be separate"));
    assert!(!f.cwd.join("redirected/good.md").exists());
    fs::hard_link(private.as_path(), f.cwd.join("leak")).unwrap();
    args.extend(["--input", "leak"]);
    let out = f.run(&args);
    failure(&out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("must be separate"));
}

fn verdict_sheet(f: &Fixture, extra: &[&str]) -> (String, String) {
    let out = f
        .command()
        .args([
            "review",
            "case",
            "--no-quota",
            "--outdir",
            "out",
            "--source-id",
            "snapshot",
            "--format",
            "brief",
        ])
        .args(extra)
        .output()
        .unwrap();
    let brief: Value = serde_json::from_slice(&out.stdout).unwrap();
    let handoff = brief["handoff"].as_str().unwrap();
    let template = fs::read_to_string(Path::new(handoff).with_file_name("verdicts.tsv")).unwrap();
    (handoff.into(), template)
}
fn fill_verdicts(sheet: &str, fields: impl Fn(usize, &str) -> String) -> String {
    let mut lines = sheet.lines();
    let mut tsv = lines.next().unwrap().to_owned() + "\n";
    for (idx, line) in lines.enumerate() {
        tsv.push_str(&line.split('\t').take(4).collect::<Vec<_>>().join("\t"));
        tsv.push('\t');
        tsv.push_str(&fields(idx, line));
        tsv.push('\n');
    }
    tsv
}
fn verdicts(f: &Fixture, h: &str, args: &[&str]) -> Output {
    f.command()
        .args(["feedback", "findings", h, "--json"])
        .args(args)
        .output()
        .unwrap()
}
fn summary(out: Output) -> Value {
    ok(&out);
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn finding_verdicts_nine_claims_and_append_only_corrections() {
    let tmp = tempfile::tempdir().unwrap();
    let agent = script(tmp.path(), "agent", "cat input.md");
    let f = Fixture::new(json!([make_route("one", "p", 1, &agent, "stdout")]));
    let report = (1..=9)
        .map(|i| format!("### [P1] Claim {i}\n\nsrc/file{i}.rs:5\n\n"))
        .collect::<String>();
    fs::write(f.cwd.join("input.md"), &report).unwrap();
    let (h, sheet) = verdict_sheet(&f, &[]);
    assert_eq!(sheet.lines().count(), 10);
    for row in sheet.lines().skip(1) {
        let parts = row.split('\t').collect::<Vec<_>>();
        let item = summary(f.run(&["handoff", "show", &h, "--finding", parts[0]]));
        let text = &report[parts[2].parse::<usize>().unwrap()..parts[3].parse::<usize>().unwrap()];
        assert_eq!(item["excerpts"][0]["excerpt"], text);
    }
    let filled = fill_verdicts(&sheet, |i, _| {
        format!(
            "issue{i}\t{}\ttest {i}\t{}",
            match i {
                0 => "defect",
                1 => "docs",
                2 => "false_positive",
                _ => "design",
            },
            if i == 0 { "2.5" } else { "" }
        )
    });
    let file = f.cwd.join("filled.tsv");
    fs::write(&file, &filled).unwrap();
    let run = value(Path::new(&h))["run_id"].as_str().unwrap().to_owned();
    let dir = f.state.join("runs").join(&run);
    let log = dir.join("finding-verdicts.jsonl");
    let preview = summary(verdicts(&f, &h, &["--from", "filled.tsv"]));
    assert!(!log.exists());
    assert_eq!(preview["counts"]["defect"], 1);
    assert_eq!(preview["counts"]["docs"], 1);
    assert_eq!(preview["counts"]["false_positive"], 1);
    assert_eq!(preview["counts"]["design"], 6);
    assert_eq!(preview["reports"]["one"]["screen_samples"], 1);
    assert_eq!(preview["reports"]["one"]["screen_min"], 2.5);
    let apply = ["--from", "filled.tsv", "--apply"];
    failure(&verdicts(
        &f,
        &h,
        &["--from", "filled.tsv", "--apply", "--source", "human"],
    ));
    failure(&verdicts(
        &f,
        &h,
        &["--from", "filled.tsv", "--apply", "--source", "canary"],
    ));
    assert!(!log.exists());
    assert_eq!(summary(verdicts(&f, &h, &apply))["changes"], 9);
    let saved = fs::read(&log).unwrap();
    assert_eq!(summary(verdicts(&f, &h, &apply))["changes"], 0);
    assert_eq!(fs::read(&log).unwrap(), saved);
    assert!(!dir.join("feedback.jsonl").exists());
    // A legacy report-level correction remains authoritative for scoring.
    let generation = Path::new(&h).parent().unwrap();
    let reports = generation.join("reports");
    fs::write(
        f.cwd.join("legacy.tsv"),
        "id\taccepted\tfalse_positive\tuncertain\tevidence\none\t2\t1\t\told feedback\n",
    )
    .unwrap();
    ok(&f.run(&[
        "feedback",
        "--batch",
        reports.to_str().unwrap(),
        "--from",
        "legacy.tsv",
    ]));
    let score = || summary(f.run(&["scorecard", "--json"]))["cells"][0].clone();
    let before = score();
    assert_eq!(before["accepted"], 2);
    assert_eq!(before["verified_samples"], 1);
    for invalid in [
        filled.replace("2.5", "NaN"),
        filled.replace("defect", "test").replace("design", "bad"),
        filled.replacen(&run, "old", 1),
        format!("{filled}{}\n", filled.lines().nth(1).unwrap()),
    ] {
        fs::write(&file, invalid).unwrap();
        failure(&verdicts(&f, &h, &apply));
        assert_eq!(fs::read(&log).unwrap(), saved);
    }
    fs::write(&file, filled.replace("false_positive", "pending")).unwrap();
    // The history must still fit the reader after a correction. A damaged
    // final delimiter must never join two JSON objects on the same line.
    let mut full = saved[..saved.len() - 1].to_vec();
    full.resize(32 * 1024 * 1024 - 1, b' ');
    full.push(b'\n');
    for invalid in [&full[..], &saved[..saved.len() - 1]] {
        fs::write(&log, invalid).unwrap();
        failure(&verdicts(&f, &h, &["--from", "filled.tsv"]));
        failure(&verdicts(&f, &h, &apply));
        assert!(fs::read(&log).unwrap() == invalid);
    }
    fs::write(&log, &saved).unwrap();
    let changed = summary(verdicts(&f, &h, &apply));
    assert_eq!(changed["changes"], 1);
    assert_eq!(changed["counts"]["pending"], 1);
    assert_eq!(changed["counts"]["false_positive"], 0);
    assert!(fs::read(&log).unwrap().starts_with(&saved));
    assert_eq!(score(), before);
    let reviewed = summary(verdicts(
        &f,
        &h,
        &[
            "--from",
            "filled.tsv",
            "--apply",
            "--source",
            "human",
            "--human-confirmed",
        ],
    ));
    assert_eq!(reviewed["issues"]["issue0"][0]["source"], "human");
    assert_eq!(score(), before);
    let (other, _) = verdict_sheet(&f, &[]);
    failure(&verdicts(&f, &other, &apply));
    fs::write(
        Path::new(&h).with_file_name("reports").join("one.md"),
        "tampered",
    )
    .unwrap();
    failure(&verdicts(&f, &h, &apply));
    failure(&verdicts(&f, &h, &[]));
}

#[test]
fn finding_verdicts_deduplicate_issue_and_keep_each_seat_and_cache_separate() {
    let tmp = tempfile::tempdir().unwrap();
    let one = script(tmp.path(), "one", "echo 'CONFIRMED src/a.rs:1'");
    let two = script(
        tmp.path(),
        "two",
        "printf 'CONFIRMED src/a.rs:1\\n\\nCONFIRMED src/b.rs:7\\n'",
    );
    let f = Fixture::new(json!([
        make_route("first", "p1", 1, &one, "stdout"),
        make_route("second", "p2", 2, &two, "stdout")
    ]));
    let (h, sheet) = verdict_sheet(&f, &[]);
    assert_eq!(sheet.lines().count(), 4);
    let tsv = fill_verdicts(&sheet, |_, line| {
        let fields: Vec<_> = line.split('\t').collect();
        let body = fs::read_to_string(
            Path::new(&h)
                .with_file_name("reports")
                .join(format!("{}.md", fields[1])),
        )
        .unwrap();
        let claim = &body[fields[2].parse::<usize>().unwrap()..fields[3].parse::<usize>().unwrap()];
        if claim.contains("b.rs") {
            "extra\ttest\tfailing case\t".into()
        } else {
            "shared\tdefect\treproducer\t".into()
        }
    });
    fs::write(f.cwd.join("filled.tsv"), tsv).unwrap();
    let v = summary(verdicts(&f, &h, &["--from", "filled.tsv", "--apply"]));
    assert_eq!(v["counts"]["defect"], 1);
    assert_eq!(v["issues"]["shared"].as_array().unwrap().len(), 2);
    assert_eq!(v["reports"]["first"]["counts"]["defect"], 1);
    assert_eq!(v["reports"]["second"]["counts"]["defect"], 1);
    assert_eq!(v["reports"]["second"]["unique_useful"], json!(["extra"]));
    assert!(v["reports"]["second"]["screen_min"].is_null());
    let (cached, tpl) = verdict_sheet(&f, &["--resume"]);
    assert_eq!(tpl.lines().count(), 1);
    let reuse = summary(verdicts(&f, &cached, &[]));
    assert_eq!(reuse["reused_reports"].as_array().unwrap().len(), 2);
    assert_eq!(reuse["counts"]["defect"], 0);
    let (partial, tpl) = verdict_sheet(&f, &["--seats", "3"]);
    assert_eq!(value(Path::new(&partial))["status"], "partial");
    fs::write(
        f.cwd.join("partial.tsv"),
        fill_verdicts(&tpl, |i, _| format!("i{i}\tpending\tneeds reproduction\t")),
    )
    .unwrap();
    assert_eq!(
        summary(verdicts(
            &f,
            &partial,
            &["--from", "partial.tsv", "--apply"]
        ))["changes"],
        3
    );
}

#[test]
fn hidden_answers_cannot_be_managed_outputs_even_when_attached_as_a_copy() {
    let temp = tempfile::tempdir().unwrap();
    let sentinel = temp.path().join("called");
    let fake = script(
        temp.path(),
        "fake",
        &format!("touch '{}'; echo accepted", sentinel.display()),
    );
    let f = Fixture::new(json!([make_route("good", "a", 1, &fake, "stdout")]));
    let answers = r#"[{"match":"src/a.rs:3","expect":"private-answer"}]"#;
    fs::create_dir(f.cwd.join("out")).unwrap();
    fs::write(f.cwd.join("copy.json"), answers).unwrap();
    for path in [
        "out/dispatch.json",
        "out/handoff.json",
        "out/good.md",
        "result.md",
        "result.md.status.json",
        "result.md.partial",
        "result.md.cache.json",
    ] {
        fs::write(f.cwd.join(path), answers).unwrap();
        let mut cmd = f.command();
        if path.starts_with("out/") {
            cmd.args([
                "review",
                "case",
                "--only",
                "good",
                "--outdir",
                "out",
                "--no-quota",
            ]);
        } else {
            cmd.args(["run", "good", "case", "--out", "result.md"]);
        }
        if path.ends_with("dispatch.json") {
            cmd.args(["--input", "copy.json"]);
        }
        let out = cmd.args(["--canary-file", path]).output().unwrap();
        failure(&out);
        assert_eq!(
            fs::read_to_string(f.cwd.join(path)).unwrap(),
            answers,
            "{path}"
        );
        assert!(!sentinel.exists(), "{path}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("--canary-file"),
            "{path}"
        );
    }
    fs::write(f.cwd.join("known.json"), answers).unwrap();
    fs::hard_link(f.cwd.join("known.json"), f.cwd.join("alias.status.json")).unwrap();
    let out = f.run(&[
        "run",
        "good",
        "case",
        "--out",
        "alias",
        "--canary-file",
        "known.json",
    ]);
    failure(&out);
    assert!(!sentinel.exists());
    assert_eq!(
        fs::read_to_string(f.cwd.join("alias.status.json")).unwrap(),
        answers
    );
}
