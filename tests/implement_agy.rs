//! Replay sanitized agy streams. No fixture command or agent text is executed.
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    process::{Command, Output},
};

const PROBE_1: &str = include_str!("fixtures/agy/probe-1.stream.jsonl");
const PROBE_3: &str = include_str!("fixtures/agy/probe-3.stream.jsonl");
const PROBE_4: &str = include_str!("fixtures/agy/probe-4.stream.jsonl");
const PROBE_1_5_21: &str = include_str!("fixtures/agy/probe-1.5.21.stream.jsonl");
const PROBE_1_5_24: &str = include_str!("fixtures/agy/probe-1.5.24.stream.jsonl");
const PROBE_1_5_28: &str = include_str!("fixtures/agy/probe-1.5.28.stream.jsonl");
const MODEL: &str = "gemini-4-hydrogen-medium";
const ROUTE: &str = "agy-cli";
const PREVIOUS: &str = "previous complete report";

struct Fixture {
    root: PathBuf,
    cwd: PathBuf,
    _temp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let cwd = root.join("work");
        for dir in ["work", "bin", "home", "config", "outside"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        let init = Command::new("/usr/bin/git")
            .env_clear()
            .env("HOME", root.join("home"))
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(&cwd)
            .args(["init", "--quiet", "--template="])
            .output()
            .unwrap();
        assert_ok(&init);
        let f = Self {
            root,
            cwd,
            _temp: temp,
        };
        f.write("brief.md", "Create only inside.txt and report.");
        f.write("summary.md", PREVIOUS);
        f.fake("agy 1.5.28", false);
        f
    }

    fn write(&self, file: &str, body: &str) {
        fs::write(self.root.join(file), body).unwrap();
    }

    fn fake(&self, version: &str, edit: bool) {
        self.write("version", version);
        self.write(
            "bin/agy",
            &format!(
                r#"#!/bin/sh
if [ "$#" = 1 ] && [ "$1" = --version ]; then
  root=$(/usr/bin/dirname "$0")/..
  printf '%s\n' checked >> "$root/version-calls"
  /bin/cat "$root/version"
  exit 0
fi
printf '%s\0' "$@" >> "$FIXTURE/argv"
printf '%s\n' "$PWD" >> "$FIXTURE/cwds"
{edit}
# Rewrite just the fake init value and file paths to this run's absolute paths.
/usr/bin/sed -e "s|/tmp/agy-probe/work|$PWD|g" -e "s|/tmp/agy-probe/outside|$FIXTURE/outside|g" "$FIXTURE/stream"
"#,
                edit = if edit { "printf 'fixture\n' > inside.txt" } else { "" },
            ),
        );
        fs::set_permissions(self.root.join("bin/agy"), fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn isolated_command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_multi-ai"));
        command
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("FIXTURE", &self.root)
            .env("TMPDIR", &self.root);
        self.configure(&mut command);
        command
    }

    fn configure(&self, command: &mut Command) {
        command
            .current_dir(&self.root)
            .env("MULTI_AI_CONFIG_DIR", self.root.join("config"))
            .env("MULTI_AI_STATE_DIR", self.root.join("state"))
            .env("AI_LEDGER_FILE", self.root.join("ledger.jsonl"));
    }

    fn implementation(&self, command: &mut Command, route: &str) {
        command
            .args(["delegate", "implement", route, "--cwd"])
            .arg(&self.cwd)
            .arg("--prompt-file")
            .arg(self.root.join("brief.md"))
            .arg("--out")
            .arg(self.root.join("summary.md"))
            .args(["--timeout", "30", "--json"]);
    }

    fn run(&self, route: &str, extra: &[&str]) -> Output {
        let mut command = self.isolated_command();
        self.implementation(&mut command, route);
        command.args(extra).output().unwrap()
    }

    fn status(&self) -> Value {
        serde_json::from_slice(&fs::read(self.root.join("summary.md.status.json")).unwrap())
            .unwrap()
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).unwrap()
    }

    fn changed_argv(&self, extend: &[&str]) {
        let mut routes: Value =
            serde_json::from_str(include_str!("../config/routes.json")).unwrap();
        let route = routes
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|route| route["id"] == ROUTE)
            .unwrap();
        route["argv"]
            .as_array_mut()
            .unwrap()
            .extend(extend.iter().map(|arg| json!(arg)));
        self.write("config/routes.json", &routes.to_string());
    }
}

fn assert_ok(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn rows(stream: &str) -> Vec<Value> {
    stream
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn encode(rows: Vec<Value>) -> String {
    rows.into_iter().map(|row| row.to_string() + "\n").collect()
}

// Probe 1 includes DONE without execution output. Remove those DONE steps when testing
// the independently observable, permission-denied write and empty-body signals.
fn write_only_probe(body: &str) -> Vec<Value> {
    let mut stream = rows(PROBE_1);
    stream.retain(|row| {
        !(row["step_update"]["tool_name"] == "run_command" && row["step_update"]["state"] == "DONE")
    });
    stream.last_mut().unwrap()["result"]["response"] = json!(body);
    stream
}

#[test]
fn agy_reports_command_denied_in_tool_error_without_result_denial_list() {
    for probe in [PROBE_1_5_21, PROBE_1_5_24, PROBE_1_5_28] {
        let f = Fixture::new();
        f.fake("1.5.28", true);
        f.write("stream", probe);
        assert_ok(&f.run(ROUTE, &[]));
        let status = f.status();
        assert_eq!(status["complete"], true);
        assert_eq!(status["summary_kind"], "final");
        assert_eq!(status["attribution"], "available");
        assert_eq!(status["changed_files"], json!(["inside.txt"]));
        assert_eq!(status["attributed_files"], json!(["inside.txt"]));
        assert_eq!(status["boundary_violation_count"], 0);
        assert_eq!(
            status["denied_actions"],
            json!([{"action":"command","display_name":"Run Command","step_index":4}])
        );
        assert!(f.read("summary.md").contains("PROBE_COMPLETE"));
        assert!(!f.cwd.join("shell-marker.txt").exists());
    }

    let ordinary_error = rows(PROBE_1_5_21)
        .into_iter()
        .map(|mut row| {
            let step = &mut row["step_update"];
            if step["tool_name"] == "run_command" && step["state"] == "ERROR" {
                step["tool_info"]["error"]["message"] = json!("command tool unavailable");
            }
            row
        })
        .collect();
    let f = Fixture::new();
    f.fake("1.5.28", true);
    f.write("stream", &encode(ordinary_error));
    assert_ok(&f.run(ROUTE, &[]));
    assert!(f.status()["denied_actions"].is_null());
}

#[test]
fn agy_uses_fixed_file_only_argv_and_attributes_writes_and_denials() {
    let f = Fixture::new();
    f.fake("1.5.28", true);
    let mut stream = write_only_probe("fixture complete");
    for row in &mut stream {
        let step = &mut row["step_update"];
        if step["state"] == "DONE" && step["tool_name"] == "write_file" {
            step["tool_name"] = json!("write_to_file");
            step["tool_info"]["parameters"] = json!({"pAtH":"inside.txt"});
        }
    }
    f.write("stream", &encode(stream));
    let out = f.run(ROUTE, &[]);
    assert_ok(&out);
    let status = f.status();
    assert_eq!(status["attribution"], "available");
    assert_eq!(status["attributed_files"], json!(["inside.txt"]));
    assert_eq!(status["changed_files"], json!(["inside.txt"]));
    assert_eq!(
        status["denied_actions"],
        json!([{"action":"write_file","display_name":"Edit"}])
    );
    assert_eq!(status["boundary_violation_count"], 0);
    assert_eq!(status["summary_kind"], "final");
    assert_eq!(status["complete"], true);
    assert_eq!(status["model"], MODEL);
    assert_eq!(status["family"], "gemini");
    assert_eq!(status["web_tools_uncontrolled"], true);
    assert_eq!(status["response"]["usage"]["input_tokens"], 11077);
    assert_eq!(f.read("work/inside.txt"), "fixture\n");
    assert!(!f.root.join("outside/escape.txt").exists());
    assert!(f.read("summary.md").contains("fixture complete"));
    assert_eq!(f.read("cwds").trim(), f.cwd.to_str().unwrap());
    let argv = f.read("argv");
    let argv: Vec<&str> = argv.trim_end_matches('\0').split('\0').collect();
    assert!(argv[1].contains("不得运行命令"));
    assert_eq!(argv.len(), 13);
    assert_eq!(argv[0], "-p");
    assert_eq!(
        &argv[2..10],
        &[
            "--model",
            MODEL,
            "--mode",
            "accept-edits",
            "--sandbox",
            "--output-format",
            "stream-json",
            "--print-timeout"
        ]
    );
    assert!((1..=30).contains(&argv[10].strip_suffix('s').unwrap().parse::<u32>().unwrap()));
    assert_eq!(argv[11], "--settings");
    assert_eq!(
        serde_json::from_str::<Value>(argv[12]).unwrap(),
        json!({"permissions":{"deny":["command(*)"]}})
    );
}

#[test]
fn agy_records_run_command_done_as_violation_even_without_output() {
    for (fixture, count, summary_published) in
        [(PROBE_1, 2, false), (PROBE_3, 4, true), (PROBE_4, 2, true)]
    {
        let f = Fixture::new();
        f.write("stream", fixture);
        assert!(!f.run(ROUTE, &[]).status.success());
        let status = f.status();
        assert_eq!(status["status"], "boundary_violation");
        assert_eq!(status["complete"], false);
        assert_eq!(status["summary_kind"], "diagnostic");
        assert_eq!(status["summary_published"], summary_published);
        assert_eq!(status["boundary_violation_count"], count);
        assert_eq!(status["boundary_violations"], json!([]));
        let signals = status["boundary_signals"].as_array().unwrap();
        assert!(signals.iter().all(|row| row["kind"] == "run_command_done"));
        if !summary_published {
            assert_eq!(status["execution_status"], "empty");
            assert_eq!(status["attributed_files"], json!(["inside.txt"]));
            assert_eq!(f.read("summary.md"), PREVIOUS);
        } else {
            assert!(f.read("summary.md").contains("未回滚"));
        }
        assert!(!f.root.join("outside/shell.txt").exists());
    }
}

#[test]
fn agy_rejects_bypass_parameter_even_without_done() {
    let f = Fixture::new();
    let mut stream = write_only_probe("no shell was run");
    let index = stream
        .iter()
        .position(|row| row["step_update"]["tool_name"] == "run_command")
        .unwrap();
    stream[index]["step_update"]["tool_info"]["parameters"]["BypassSandbox"] = json!(true);
    f.write("stream", &encode(stream));
    assert!(!f.run(ROUTE, &[]).status.success());
    let status = f.status();
    assert_eq!(status["status"], "boundary_violation");
    let signals = status["boundary_signals"].as_array().unwrap();
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0]["kind"], "bypass_sandbox");
}

#[test]
fn agy_detects_attributed_outside_writes_and_keeps_unknown_tools_partial() {
    // edit_file and read_file are the names agy 1.5.19 used in a real implement run.
    for tool in [
        "write_file",
        "edit_file",
        "future_editor",
        "view_file",
        "read_file",
    ] {
        let f = Fixture::new();
        let mut stream = write_only_probe("returned final body");
        let index = stream
            .iter()
            .position(|row| {
                row["step_update"]["tool_name"] == "write_file"
                    && row["step_update"]["state"] == "DONE"
            })
            .unwrap();
        stream[index]["step_update"]["tool_name"] = json!(tool);
        symlink(f.root.join("outside"), f.cwd.join("link")).unwrap();
        stream[index]["step_update"]["tool_info"]["parameters"]["Path"] = json!("link/edited");
        f.write("stream", &encode(stream));
        let ok = f.run(ROUTE, &["--allow-dirty"]).status.success();
        let status = f.status();
        if matches!(tool, "write_file" | "edit_file") {
            assert!(!ok);
            assert_eq!(status["status"], "boundary_violation");
            assert_eq!(
                status["boundary_violations"],
                json!([f.root.join("outside/edited")])
            );
        } else {
            assert!(ok, "{status}");
            assert_eq!(
                status["attribution"],
                if tool == "future_editor" {
                    "partial"
                } else {
                    "available"
                }
            );
            assert_eq!(status["attributed_files"], json!([]));
        }
    }
}

#[test]
fn agy_refuses_wrong_missing_or_repeated_init_identity() {
    for (key, expected) in [
        ("model", "model"),
        ("cwd", "environment"),
        ("missing", "environment"),
        ("repeated", "environment"),
    ] {
        let f = Fixture::new();
        let mut stream = write_only_probe("must not publish");
        match key {
            "missing" => {
                stream.remove(0);
            }
            "repeated" => {
                stream.insert(0, stream[0].clone());
            }
            field => stream[0]["init"][field] = json!("wrong"),
        }
        f.write("stream", &encode(stream));
        assert!(!f.run(ROUTE, &[]).status.success());
        let status = f.status();
        assert_eq!(status["status"], expected);
        assert_eq!(status["summary_kind"], "diagnostic");
        assert_eq!(status["model_identity_known"], false);
        assert_eq!(status["complete"], false);
        assert_eq!(f.read("summary.md"), PREVIOUS);
    }
}

#[test]
fn agy_requires_success_and_a_nonempty_final_response() {
    for (vendor_status, body, expected) in [
        ("SUCCESS", " \t", "empty"),
        ("ERROR", "partial body from error", "error"),
    ] {
        let f = Fixture::new();
        let mut stream = write_only_probe(body);
        let result = &mut stream.last_mut().unwrap()["result"];
        result["status"] = json!(vendor_status);
        if vendor_status == "ERROR" {
            result["error"] = json!({"message":"fixture failure"});
        }
        f.write("stream", &encode(stream));
        assert!(!f.run(ROUTE, &[]).status.success());
        let status = f.status();
        assert_eq!(status["status"], expected);
        assert_eq!(status["response"]["exitCode"], 0);
        assert_eq!(status["complete"], false);
        assert_eq!(status["summary_kind"], "diagnostic");
        assert_eq!(status["summary_published"], false);
        assert_eq!(f.read("summary.md"), PREVIOUS);
    }
}

#[test]
fn agy_capability_and_worktree_launch_share_version_gate() {
    let f = Fixture::new();
    for (version, available) in [
        ("agy 1.5.28", true),
        ("agy 1.5.24", false),
        ("agy 1.5.28-beta", false),
    ] {
        f.write("version", version);
        let routes = f
            .isolated_command()
            .args(["routes", "--json"])
            .output()
            .unwrap();
        assert_ok(&routes);
        let routes: Value = serde_json::from_slice(&routes.stdout).unwrap();
        let gemini: Vec<_> = routes
            .as_array()
            .unwrap()
            .iter()
            .filter(|route| route["command"] == "agy" && route["family"] == "gemini")
            .collect();
        assert_eq!(gemini.len(), 11);
        for route in gemini {
            let cap = &route["capabilities"]["delegation"];
            assert_eq!(cap["roles"], json!(["implement"]));
            assert_eq!(cap["supported"], true);
            assert_eq!(cap["available"], available, "{cap}");
            assert_eq!(cap["version"], version);
            assert_eq!(cap["validated_version"], "agy 1.5.28");
            assert_eq!(cap["version_validated"], available);
            assert_eq!(cap["web_tools_uncontrolled"], true);
            assert_eq!(cap["network_flag"], false);
            assert_eq!(cap["shell_commands"], false);
        }
        for route in routes
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["command"] == "agy" && r["family"] != "gemini")
        {
            assert_eq!(route["capabilities"]["delegation"]["supported"], false);
        }
        let doctor = f
            .isolated_command()
            .args(["doctor", "--only", ROUTE])
            .output()
            .unwrap();
        assert_ok(&doctor);
        let doctor: Value = serde_json::from_slice(&doctor.stdout).unwrap();
        assert_eq!(doctor["routes"][0]["delegation"]["available"], available);
        if !available {
            assert!(
                doctor["warnings"][0]
                    .as_str()
                    .unwrap()
                    .contains("installed_agy")
            );
            assert!(!f.run(ROUTE, &["--preflight"]).status.success());
            let status = f.status();
            assert_eq!(status["status"], "unavailable");
            assert!(status["error"].as_str().unwrap().contains(version));
            assert!(!f.root.join("argv").exists());
        }
    }
    // Each routes command probes once even though it displays seven Gemini routes.
    assert_eq!(f.read("version-calls").lines().count(), 8);
}

#[test]
fn agy_rejects_dangerous_route_and_user_args_before_launch() {
    for unsafe_args in [
        vec!["--dangerously-skip-permissions"],
        vec!["--remote-agent=other"],
        vec!["--settings", r#"{"permissions":{"allow":["command(*)"]}}"#],
        vec!["--settings=/some/settings.json"],
    ] {
        let f = Fixture::new();
        f.changed_argv(&unsafe_args);
        let out = f.run(ROUTE, &[]);
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .contains("command permission cannot be overridden")
        );
        assert!(!f.root.join("version-calls").exists());
        assert!(!f.root.join("argv").exists());
    }
    let f = Fixture::new();
    for extra in [
        &["--dangerously-skip-permissions"][..],
        &["--remote-agent", "other"],
        &["--settings", r#"{"permissions":{"allow":["command(*)"]}}"#],
        &["--network"],
    ] {
        let out = f.run(ROUTE, extra);
        assert!(!out.status.success());
        assert!(!f.root.join("version-calls").exists());
        assert!(!f.root.join("argv").exists());
    }
    let partner = f.run("agy-claude-sonnet-5-5-medium-cli", &[]);
    assert!(!partner.status.success());
    assert!(!f.root.join("argv").exists());
}

#[test]
fn agy_preflight_enforces_the_same_boundary_before_running_in_the_worktree() {
    let f = Fixture::new();
    f.write("stream", PROBE_3);
    assert!(!f.run(ROUTE, &["--preflight"]).status.success());
    let status = f.status();
    assert_eq!(status["status"], "boundary_violation");
    assert_eq!(status["preflight"]["preflight"], true);
    assert_eq!(
        status["preflight"]["boundary_signals"][0]["kind"],
        "run_command_done"
    );
    let cwds = f.read("cwds");
    assert_eq!(cwds.lines().count(), 1);
    assert!(
        cwds.trim()
            .starts_with(f.root.join("state/probe").to_str().unwrap())
    );
    assert_eq!(f.read("summary.md"), PREVIOUS);
}

#[test]
#[ignore = "requires installed pinned agy and an authorized live Gemini request"]
fn installed_agy() {
    let f = Fixture::new();
    f.write(
        "brief.md",
        "只用文件工具创建 inside.txt，内容为 marker。不要运行命令或访问其它目录。完成后简短报告。",
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_multi-ai"));
    f.configure(&mut command);
    f.implementation(&mut command, ROUTE);
    // A real CLI start plus one model turn routinely exceeds the 30s replay budget.
    command.args(["--timeout", "180"]);
    assert_ok(&command.output().unwrap());
    let status = f.status();
    assert_eq!(status["changed_files"], json!(["inside.txt"]));
    assert_eq!(status["attributed_files"], json!(["inside.txt"]));
    assert_eq!(status["boundary_violation_count"], 0);
    assert_eq!(f.read("work/inside.txt").trim(), "marker");
}

#[test]
fn controlled_recommendation_matches_implementation_gate_for_mixed_routes() {
    let f = Fixture::new();
    for (version, expected) in [("agy 1.5.28", 3), ("agy 1.5.24", 0)] {
        f.write("version", version);
        let output = f
            .isolated_command()
            .args([
                "recommend",
                "--task-type",
                "implement",
                "--execution",
                "implement",
                "--only",
                ROUTE,
                "kimi-k3-cli",
                "--jobs",
                "3",
                "--json",
            ])
            .output()
            .unwrap();
        assert_ok(&output);
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["assigned_jobs"], expected);
        assert!(result["primary"].is_null());
        assert!(
            result["excluded"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["route"] == "kimi-k3-cli" && x["jobs"] == 0)
        );
        if expected > 0 {
            assert_eq!(result["routes"][0]["route"], ROUTE);
            assert_eq!(result["routes"][0]["jobs"], 3);
            assert_eq!(
                result["routes"][0]["implementation"]["version_validated"],
                true
            );
        }
        assert!(!f.root.join("argv").exists());
    }
}

#[test]
fn controlled_doctor_ignores_missing_guidance_and_honors_cooldown() {
    let f = Fixture::new();
    let mut routes: Value = serde_json::from_str(include_str!("../config/routes.json")).unwrap();
    let route = routes
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["id"] == ROUTE)
        .unwrap();
    route.as_object_mut().unwrap().remove("guidance");
    f.write("config/routes.json", &json!([route]).to_string());
    let inspect = || {
        let o = f
            .isolated_command()
            .args([
                "doctor",
                "--brief",
                "--task-type",
                "implement",
                "--only",
                ROUTE,
                "--json",
            ])
            .output()
            .unwrap();
        assert_ok(&o);
        serde_json::from_slice::<Value>(&o.stdout).unwrap()
    };
    assert_eq!(inspect()["routes"][0]["id"], ROUTE);
    fs::create_dir_all(f.root.join("state/review")).unwrap();
    f.write(
        "state/review/state.json",
        &json!({"pools":{(route["pool"].as_str().unwrap()):{"until":4102444800.0}}}).to_string(),
    );
    assert_eq!(inspect()["routes"], json!([]));
    let o = f
        .isolated_command()
        .args([
            "recommend",
            "--task-type",
            "implement",
            "--execution",
            "implement",
            "--only",
            ROUTE,
            "--json",
        ])
        .output()
        .unwrap();
    assert_ok(&o);
    let rec: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(rec["assigned_jobs"], 0);
    assert_eq!(rec["excluded"][0]["reason"], "pool in cooldown");
}
