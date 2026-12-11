use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
fn batch_command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_multi-ai"));
    command
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("MULTI_AI_CONFIG_DIR", root.join("config"))
        .env("MULTI_AI_STATE_DIR", root.join("state"))
        .current_dir(root)
        .args([
            "batch",
            "--jobs",
            "jobs.json",
            "--outdir",
            "out",
            "--source-id",
            "fixture",
        ]);
    command
}
fn run(root: &Path, extra: &[&str]) -> Output {
    batch_command(root).args(extra).output().unwrap()
}
#[test]
fn twenty_jobs_pool_limit_failure_isolation_and_resume() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    fs::create_dir(root.join("config")).unwrap();
    let script = root.join("fake.sh");
    fs::write(
        &script,
        r#"cd "$2"
while ! mkdir lock 2>/dev/null; do sleep 0.01; done
n=$(cat active 2>/dev/null || echo 0); n=$((n+1)); echo "$n" > active
m=$(cat peak 2>/dev/null || echo 0); if [ "$n" -gt "$m" ]; then echo "$n" > peak; fi
echo "$1" >> calls
rmdir lock
sleep 0.05
while ! mkdir lock 2>/dev/null; do sleep 0.01; done
n=$(cat active); echo "$((n-1))" > active
rmdir lock
if [ "$1" = job-7 ] && [ ! -f failed ]; then touch failed; echo 'fixture failure' >&2; exit 1; fi
printf 'answer %s' "$1"
"#,
    )
    .unwrap();
    fs::write(root.join("config/routes.json"),serde_json::to_vec(&json!([{"id":"fake","legacy_id":"fake","pool":"test","family":"test","label":"fake","agentic":true,"cost":"sub","rank":1,"argv":["/bin/sh",script,"{prompt}",root],"extract":"stdout","default_timeout":10}])).unwrap()).unwrap();
    let jobs = (0..20)
        .map(|n| {
            fs::write(root.join(format!("p{n}")), format!("job-{n}")).unwrap();
            json!({"id":format!("j{n}"),"prompt_file":format!("p{n}"),"cwd":".","route":"fake"})
        })
        .collect::<Vec<_>>();
    fs::write(
        root.join("jobs.json"),
        serde_json::to_vec(&json!({"jobs":jobs,"pool_limits":{"test":2}})).unwrap(),
    )
    .unwrap();
    let first = run(root, &[]);
    assert!(
        !first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(
        first["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["status"] == "ok")
            .count(),
        19
    );
    assert_eq!(fs::read_to_string(root.join("peak")).unwrap().trim(), "2");
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        20
    );
    let second = run(root, &["--resume"]);
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        21
    );
    let second: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(
        second["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["cached"] == true)
            .count(),
        19
    );
}

#[test]
fn quota_switches_pool_and_queued_jobs_skip_exhausted_pool() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    fs::create_dir(root.join("config")).unwrap();
    fs::write(root.join("quota.sh"), "echo call >> quota-calls\necho \"403 You've reached your 5-hour usage limit\" >&2\nexit 1\n").unwrap();
    fs::write(
        root.join("ok.sh"),
        "echo call >> backup-calls\nprintf 'complete %s' \"$1\"\n",
    )
    .unwrap();
    let route = |id: &str, pool: &str, script: &str| json!({"id":id,"legacy_id":id,"pool":pool,"family":"test","label":id,"agentic":true,"cost":"sub","rank":1,"argv":["/bin/sh",root.join(script),"{prompt}"],"extract":"stdout","default_timeout":10});
    fs::write(
        root.join("config/routes.json"),
        serde_json::to_vec(&json!([
            route("quota", "window", "quota.sh"),
            route("backup", "other", "ok.sh")
        ]))
        .unwrap(),
    )
    .unwrap();
    fs::write(root.join("p"), "fixture").unwrap();
    fs::write(root.join("jobs.json"),serde_json::to_vec(&json!({"jobs":(0..4).map(|n|json!({"id":format!("j{n}"),"prompt_file":"p","cwd":".","route":"quota","fallback":["backup"]})).collect::<Vec<_>>(),"pool_limits":{"window":1,"other":2}})).unwrap()).unwrap();
    let first = run(root, &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let summary = String::from_utf8_lossy(&first.stderr);
    assert!(
        summary
            .lines()
            .any(|l| l.contains("回落：quota:quota(") && l.ends_with("→ backup")),
        "{summary}"
    );
    assert_eq!(
        fs::read_to_string(root.join("quota-calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(
        fs::read_to_string(root.join("backup-calls"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    let second = run(root, &["--resume"]);
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        fs::read_to_string(root.join("backup-calls"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    let v: Value = serde_json::from_slice(&second.stdout).unwrap();
    assert!(
        v["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["cached"] == true)
    );
}

#[test]
fn rate_limit_retries_without_pool_cooldown_and_remains_resumable() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    fs::create_dir(root.join("config")).unwrap();
    fs::write(
        root.join("rate.sh"),
        r#"n=$(cat calls 2>/dev/null || echo 0); n=$((n+1)); echo "$n" > calls
if [ "$n" -le 2 ]; then echo '429 code 1302 too many requests' >&2; exit 1; fi
printf complete
"#,
    )
    .unwrap();
    fs::write(root.join("config/routes.json"),serde_json::to_vec(&json!([{"id":"rate","legacy_id":"rate","pool":"zhipu","family":"test","label":"rate","agentic":true,"cost":"sub","rank":1,"argv":["/bin/sh",root.join("rate.sh")],"extract":"stdout","default_timeout":10}])).unwrap()).unwrap();
    fs::write(root.join("p"), "fixture").unwrap();
    fs::write(
        root.join("jobs.json"),
        serde_json::to_vec(
            &json!({"jobs":[{"id":"j","prompt_file":"p","cwd":".","route":"rate"}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let output = run(
        root,
        &["--rate-limit-retries", "2", "--retry-delay-ms", "10"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_to_string(root.join("calls")).unwrap().trim(), "3");
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        result["results"][0]["route_attempts"][0]["attempts"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let output = run(
        root,
        &[
            "--resume",
            "--rate-limit-retries",
            "2",
            "--retry-delay-ms",
            "10",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read_to_string(root.join("calls")).unwrap().trim(), "3");
    assert!(!root.join("state/review/state.json").exists());
}

#[test]
fn http_quota_and_rate_limit_are_distinct() {
    use multi_ai::api::http_error_code;
    assert_eq!(
        http_error_code(403, "You've reached your 5-hour usage limit"),
        "quota"
    );
    assert_eq!(http_error_code(429, "insufficient balance"), "quota");
    assert_eq!(
        http_error_code(429, r#"{"error":{"code":"1302"}}"#),
        "rate_limit"
    );
    assert_eq!(http_error_code(403, "forbidden"), "auth");
}

#[test]
fn preflight_skips_a_route_whose_model_is_rejected_before_any_job_runs() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    fs::create_dir(root.join("config")).unwrap();
    fs::write(
        root.join("dead.sh"),
        format!("echo call >> '{}/dead-calls'\necho '[claude-code:unrecognized_model] {{\"model\":\"gone\"}}' >&2\nexit 1\n", root.display()),
    )
    .unwrap();
    fs::write(
        root.join("ok.sh"),
        format!(
            "echo call >> '{}/ok-calls'\nprintf 'complete %s' \"$1\"\n",
            root.display()
        ),
    )
    .unwrap();
    let route = |id: &str, script: &str, rank: u32| json!({"id":id,"legacy_id":id,"pool":id,"family":"test","label":id,"agentic":true,"cost":"sub","rank":rank,"argv":["/bin/sh",root.join(script),"{prompt}"],"extract":"stdout","default_timeout":10});
    fs::write(
        root.join("config/routes.json"),
        serde_json::to_vec(&json!([
            route("dead", "dead.sh", 1),
            route("ok", "ok.sh", 2)
        ]))
        .unwrap(),
    )
    .unwrap();
    let jobs = (0..3)
        .map(|n| {
            fs::write(root.join(format!("p{n}")), format!("job-{n}")).unwrap();
            json!({"id":format!("j{n}"),"prompt_file":format!("p{n}"),"cwd":".","route":"dead","fallback":["ok"]})
        })
        .collect::<Vec<_>>();
    fs::write(
        root.join("jobs.json"),
        serde_json::to_vec(&json!({"jobs":jobs})).unwrap(),
    )
    .unwrap();
    let out = run(root, &["--preflight"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let calls = |name: &str| {
        fs::read_to_string(root.join(name))
            .unwrap_or_default()
            .lines()
            .count()
    };
    // One preflight call per route; jobs never invoke the dead route.
    assert_eq!(calls("dead-calls"), 1);
    assert_eq!(calls("ok-calls"), 4);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    for row in report["results"].as_array().unwrap() {
        assert_eq!(row["status"], "ok", "{row}");
        assert_eq!(row["route"], "ok", "{row}");
        assert_eq!(row["route_attempts"][0]["status"], "model", "{row}");
        assert_eq!(row["route_attempts"][0]["preflight"], true, "{row}");
    }
    assert!(String::from_utf8_lossy(&out.stderr).contains("preflight: skip dead"));
    // Without a fallback, a job on a dead route reports the preflight failure, not a call.
    let jobs = json!({"jobs":[{"id":"solo","prompt_file":"p0","cwd":".","route":"dead"}]});
    fs::write(root.join("jobs.json"), serde_json::to_vec(&jobs).unwrap()).unwrap();
    fs::remove_dir_all(root.join("out")).unwrap();
    let out = run(root, &["--preflight"]);
    assert!(!out.status.success());
    assert_eq!(calls("dead-calls"), 2);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["results"][0]["status"], "model");
    assert_eq!(report["results"][0]["model_calls"], 0);
}

#[test]
fn batch_writes_a_verdict_template_and_blank_rows_are_skipped_on_import() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    fs::create_dir(root.join("config")).unwrap();
    fs::write(root.join("ok.sh"), "printf 'finding for %s' \"$1\"\n").unwrap();
    fs::write(
        root.join("config/routes.json"),
        serde_json::to_vec(&json!([{"id":"ok","legacy_id":"ok","pool":"ok","family":"test","label":"ok","agentic":true,"cost":"sub","rank":1,"argv":["/bin/sh",root.join("ok.sh"),"{prompt}"],"extract":"stdout","default_timeout":10}])).unwrap(),
    )
    .unwrap();
    let jobs = (0..3)
        .map(|n| {
            fs::write(root.join(format!("p{n}")), format!("job-{n}")).unwrap();
            json!({"id":format!("j{n}"),"prompt_file":format!("p{n}"),"cwd":".","route":"ok","task_type":"review"})
        })
        .collect::<Vec<_>>();
    fs::write(
        root.join("jobs.json"),
        serde_json::to_vec(&json!({"jobs":jobs})).unwrap(),
    )
    .unwrap();
    let out = run(root, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("verdicts.template.tsv"));
    let template = fs::read_to_string(root.join("out/verdicts.template.tsv")).unwrap();
    let lines: Vec<_> = template.lines().collect();
    assert_eq!(
        lines[0],
        "id\taccepted\tfalse_positive\tuncertain\tevidence\tscreen_min"
    );
    assert_eq!(lines[1..], ["j0\t\t\t\t\t", "j1\t\t\t\t\t", "j2\t\t\t\t\t"]);
    // The host fills only what was reviewed; untouched rows are not an error.
    let filled = template.replacen("j1\t\t\t\t\t", "j1\t2\t1\t\thost checked\t3", 1);
    fs::write(root.join("verdicts.tsv"), filled).unwrap();
    let feedback = Command::new(env!("CARGO_BIN_EXE_multi-ai"))
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("MULTI_AI_CONFIG_DIR", root.join("config"))
        .env("MULTI_AI_STATE_DIR", root.join("state"))
        .current_dir(root)
        .args(["feedback", "--batch", "out", "--from", "verdicts.tsv"])
        .output()
        .unwrap();
    assert!(
        feedback.status.success(),
        "{}",
        String::from_utf8_lossy(&feedback.stderr)
    );
    let written: Value = serde_json::from_slice(&feedback.stdout).unwrap();
    assert_eq!(written["written"], 1);
    assert_eq!(written["events"][0]["batch_id"], "j1");
}

fn preflight_fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("config")).unwrap();
    fs::write(root.join("prompt"), "fictional task").unwrap();
    let script = root.join("fake.sh");
    fs::write(
        &script,
        format!(
            "echo called >> '{}'; printf 'fixture report'",
            root.join("calls").display()
        ),
    )
    .unwrap();
    fs::write(
        root.join("config/routes.json"),
        json!([{
            "id":"fixture","legacy_id":"fixture","pool":"fixture","family":"fixture",
            "label":"fixture","agentic":true,"cost":"sub","rank":1,
            "argv":["/bin/sh",script],"extract":"stdout","default_timeout":10
        }])
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("jobs.json"),
        json!({"jobs":[{
            "id":"a","prompt_file":"prompt","cwd":".","route":"fixture"
        }]})
        .to_string(),
    )
    .unwrap();
    temp
}

fn preflight_calls(root: &Path, name: &str) -> Vec<String> {
    fs::read_to_string(root.join(name))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn transient_preflight_capacity_allows_all_jobs_without_cooling_the_pool() {
    let temp = preflight_fixture();
    let root = temp.path();
    fs::write(
        root.join("fake.sh"),
        format!(
            "if [ ! -f '{calls}' ]; then\n  echo probe >> '{calls}'\n  echo 'server is busy' >&2\n  exit 1\nfi\necho job >> '{calls}'\nprintf 'fixture report'\n",
            calls = root.join("calls").display()
        ),
    )
    .unwrap();
    let jobs = (0..4)
        .map(|n| json!({"id":format!("j{n}"),"prompt_file":"prompt","cwd":".","route":"fixture"}))
        .collect::<Vec<_>>();
    fs::write(root.join("jobs.json"), json!({"jobs":jobs}).to_string()).unwrap();

    let out = run(root, &["--preflight"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(stdout["results"].as_array().unwrap().len(), 4);
    for job in stdout["results"].as_array().unwrap() {
        assert_eq!(job["status"], "ok", "{job}");
        assert_ne!(job["model_calls"].as_u64(), Some(0), "{job}");
        // A successful CLI invocation does not report its internal model-call count.
        assert_eq!(job["attempts"][0]["response"]["exitCode"], 0, "{job}");
        assert_eq!(job["route_attempts"].as_array().unwrap().len(), 1);
    }
    assert!(stdout.get("preflight_warnings").is_none());
    let status: Value =
        serde_json::from_slice(&fs::read(root.join("out/dispatch.json")).unwrap()).unwrap();
    assert_eq!(
        status["preflight_warnings"],
        json!([{"route":"fixture","pool":"fixture","status":"capacity"}])
    );
    assert_eq!(
        preflight_calls(root, "calls"),
        ["probe", "job", "job", "job", "job"]
    );
    assert!(!root.join("state/review/state.json").exists());
}

#[test]
fn persistent_preflight_capacity_retries_in_the_job_then_uses_same_pool_fallback() {
    let temp = preflight_fixture();
    let root = temp.path();
    let calls = root.join("calls");
    fs::write(
        root.join("fake.sh"),
        format!(
            "echo primary >> '{}'; echo 'server is busy' >&2; exit 1\n",
            calls.display()
        ),
    )
    .unwrap();
    let backup = root.join("backup.sh");
    fs::write(
        &backup,
        format!(
            "echo backup >> '{}'; printf 'fallback report'\n",
            calls.display()
        ),
    )
    .unwrap();
    let config = root.join("config/routes.json");
    let mut routes: Vec<Value> = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    let mut fallback = routes[0].clone();
    fallback["id"] = json!("backup");
    fallback["legacy_id"] = json!("backup");
    fallback["argv"] = json!(["/bin/sh", backup]);
    routes.push(fallback);
    fs::write(config, serde_json::to_vec(&routes).unwrap()).unwrap();
    fs::write(
        root.join("jobs.json"),
        json!({"jobs":[{"id":"a","prompt_file":"prompt","cwd":".","route":"fixture","fallback":["backup"]}]}).to_string(),
    )
    .unwrap();

    let out = run(
        root,
        &[
            "--preflight",
            "--rate-limit-retries",
            "1",
            "--retry-delay-ms",
            "1",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout: Value = serde_json::from_slice(&out.stdout).unwrap();
    let job = &stdout["results"][0];
    assert_eq!(job["status"], "ok", "{job}");
    assert_eq!(job["route"], "backup", "{job}");
    assert_eq!(job["route_attempts"][0]["status"], "capacity", "{job}");
    assert!(job["route_attempts"][0].get("preflight").is_none(), "{job}");
    assert_eq!(job["route_attempts"][1]["route"], "backup", "{job}");
    let calls = preflight_calls(root, "calls");
    assert_eq!(calls.len(), 5, "{calls:?}");
    assert!(calls[..2].iter().any(|call| call == "primary"), "{calls:?}");
    assert!(calls[..2].iter().any(|call| call == "backup"), "{calls:?}");
    assert_eq!(calls[2..], ["primary", "primary", "backup"]);
    assert!(!root.join("state/review/state.json").exists());
}

#[test]
fn preflight_still_skips_other_existing_fatal_statuses() {
    for (status, command) in [
        ("auth", "echo '401 Unauthorized' >&2; exit 1"),
        ("quota", "echo '429 quota exhausted' >&2; exit 1"),
        ("model", "echo 'model_not_found' >&2; exit 1"),
        ("empty", "exit 0"),
        ("error", "echo 'fixture failure' >&2; exit 1"),
    ] {
        let temp = preflight_fixture();
        let root = temp.path();
        fs::write(
            root.join("fake.sh"),
            format!(
                "echo probe >> '{}'; {command}\n",
                root.join("calls").display()
            ),
        )
        .unwrap();
        let out = run(root, &["--preflight"]);
        assert!(!out.status.success(), "{status}");
        let stdout: Value = serde_json::from_slice(&out.stdout).unwrap();
        let job = &stdout["results"][0];
        assert_eq!(job["status"], status, "{job}");
        assert_eq!(job["preflight"], true, "{job}");
        assert_eq!(job["model_calls"], 0, "{job}");
        assert_eq!(preflight_calls(root, "calls"), ["probe"]);
        let dispatch: Value =
            serde_json::from_slice(&fs::read(root.join("out/dispatch.json")).unwrap()).unwrap();
        assert!(dispatch.get("preflight_warnings").is_none(), "{dispatch}");
    }
}

#[test]
fn preflight_skips_all_cached_jobs() {
    let temp = preflight_fixture();
    let root = temp.path();
    let first = run(root, &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let restored = run(root, &["--resume", "--preflight"]);
    assert!(
        restored.status.success(),
        "{}",
        String::from_utf8_lossy(&restored.stderr)
    );
    let status: Value = serde_json::from_slice(&restored.stdout).unwrap();
    assert_eq!(status["results"][0]["cached"], true);
    assert_eq!(fs::read_to_string(root.join("calls")).unwrap(), "called\n");
}

#[test]
fn preflight_never_precedes_invalid_job_output_validation() {
    let temp = preflight_fixture();
    let root = temp.path();
    fs::create_dir(root.join("out")).unwrap();
    std::os::unix::fs::symlink(root.join("prompt"), root.join("out/a.md")).unwrap();
    let unsafe_path = run(root, &["--preflight"]);
    assert!(!unsafe_path.status.success());
    assert!(String::from_utf8_lossy(&unsafe_path.stderr).contains("managed job output"));
    assert!(!root.join("calls").exists());
}

#[test]
fn corrupt_resume_still_runs_the_probe_and_stable_background_is_sent_once() {
    let temp = preflight_fixture();
    let root = temp.path();
    fs::write(root.join("background.md"), "Static text sent once").unwrap();
    fs::write(
        root.join("jobs.json"),
        json!({"jobs":[{
            "id":"a","prompt_file":"prompt","cwd":".","route":"fixture",
            "background":["background.md","./background.md"]
        }]})
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("fake.sh"),
        format!(
            "printf '%s\\n' \"$1\" >> '{}'; printf 'fixture report'",
            root.join("observed").display()
        ),
    )
    .unwrap();
    let config_path = root.join("config/routes.json");
    let mut routes: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    routes[0]["argv"]
        .as_array_mut()
        .unwrap()
        .push(json!("{prompt}"));
    fs::write(config_path, routes.to_string()).unwrap();
    let first = run(root, &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let observed = fs::read_to_string(root.join("observed")).unwrap();
    assert_eq!(observed.matches("Static text sent once").count(), 1);
    assert!(observed.find("Static text").unwrap() < observed.find("fictional task").unwrap());

    fs::write(root.join("out/a.md.cache.json"), "{broken").unwrap();
    fs::remove_file(root.join("observed")).unwrap();
    let next = run(root, &["--resume", "--preflight"]);
    assert!(
        next.status.success(),
        "{}",
        String::from_utf8_lossy(&next.stderr)
    );
    let observed = fs::read_to_string(root.join("observed")).unwrap();
    assert_eq!(observed.matches("只回复两个字：正常").count(), 1);
    assert_eq!(observed.matches("fictional task").count(), 1);
}

#[test]
fn cancelling_preflight_never_starts_waiting_jobs() {
    use std::{
        process::Stdio,
        time::{Duration, Instant},
    };
    let temp = preflight_fixture();
    let root = temp.path();
    let config_path = root.join("config/routes.json");
    let mut routes: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    routes[0]["argv"]
        .as_array_mut()
        .unwrap()
        .push(json!("{prompt}"));
    fs::write(config_path, routes.to_string()).unwrap();
    fs::write(root.join("fake.sh"),format!(
        "if [ \"$1\" = '只回复两个字：正常' ]; then touch '{}'; sleep 30; else touch '{}'; fi; printf 'fixture report'",
        root.join("probe-started").display(),root.join("job-started").display()
    )).unwrap();
    let mut child = batch_command(root)
        .arg("--preflight")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while !root.join("probe-started").exists() {
        assert!(child.try_wait().unwrap().is_none());
        assert!(started.elapsed() < Duration::from_secs(15));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    let status: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(status["status"], "cancelled");
    assert_eq!(status["results"][0]["status"], "cancelled");
    assert!(!root.join("job-started").exists());
    assert_eq!(fs::read_dir(root.join("state/probe")).unwrap().count(), 0);
}
