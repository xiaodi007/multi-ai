//! One declaration per implementation backend. The dispatcher owns the shared worktree
//! and output lifecycle; adapters own launch policy and what constitutes vendor evidence.
use crate::{
    args::Args,
    config::{Config, Route},
    review,
    runtime::{self, Attempt, OutputContext},
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Adapter {
    program: fn(&Route) -> &str,
    pub snapshot_error: &'static str,
    pub prompt_note: &'static str,
    pub sandbox: &'static str,
    shell_commands: bool,
    network_error: Option<&'static str>,
    web_tools_uncontrolled: Option<bool>,
    version: Option<VersionGate>,
    validate_route: fn(&Route, &Args) -> Result<()>,
    launch: fn(&Route, &Path, &Path, &Args) -> Result<Route>,
    inspect: fn(&Route, &str, &Path) -> Evidence,
    structured_result: bool,
    pub snapshot_writable: fn(&Path, &Path) -> bool,
}

struct VersionGate {
    expected: &'static str,
    matches: fn(&str, &str) -> bool,
    revalidate: &'static str,
}

pub(super) fn select(route: &Route) -> Option<&'static Adapter> {
    if route.api_alias.is_some() {
        return None;
    }
    if route.is_antigravity() {
        return (route.family == "gemini" && route.anthropic_provider.is_none()).then_some(&AGY);
    }
    if route.anthropic_provider.is_some() {
        return Some(&CLAUDE);
    }
    (route.id == "codex-cli").then_some(&CODEX)
}

/// The adapter replaces the read-only argv. Fingerprint its own client and
/// effective model, without treating the wrapper or its file arguments as inputs.
pub(crate) fn controlled_identity(
    config: &Config,
    route: &Route,
    args: &Args,
) -> Result<(Value, bool)> {
    let adapter = select(route).context("no controlled implementation adapter")?;
    let program = (adapter.program)(route);
    let mut client = route.clone();
    client.argv = vec![program.to_owned()];
    if program == "codex" {
        client.legacy_id = "codex".into();
    }
    if route.anthropic_provider.is_none()
        && let Some(model) = route.explicit_model()
    {
        client.argv.push(format!("--model={model}"));
    }
    review::cli_identity(&client, config, args)
}

#[derive(Default)]
enum Attribution {
    #[default]
    Unavailable,
    Available,
    Partial,
}

#[derive(Default)]
pub(super) struct Evidence {
    attribution: Attribution,
    pub outside: Vec<PathBuf>,
    pub observed_model: Option<(&'static str, String)>,
    // Only structured streams currently emit these extra status fields.
    details: Option<WriteEvidence>,
    identity_error: Option<(&'static str, String)>,
    final_result: Option<Value>,
}

impl Evidence {
    pub fn attribution(&self) -> &'static str {
        match self.attribution {
            Attribution::Unavailable => "unavailable",
            Attribution::Available => "available",
            Attribution::Partial => "partial",
        }
    }

    pub fn signals(&self) -> usize {
        self.details
            .as_ref()
            .map_or(0, |d| d.boundary_signals.len())
    }

    pub fn add_details(&self, result: &mut Value) {
        if let Some(details) = &self.details {
            result["attributed_files"] = json!(details.inside);
            result["boundary_signals"] = json!(details.boundary_signals);
            result["denied_actions"] = details.denied_actions.clone();
        }
    }

    pub fn check_identity(&self, result: &mut Value) {
        if let Some((status, error)) = &self.identity_error {
            result["status"] = json!(status);
            result["complete"] = json!(false);
            result["error"] = json!(error);
            result["model_identity_known"] = json!(false);
        }
    }
}

impl Adapter {
    pub fn web_tools_uncontrolled(&self) -> Option<bool> {
        self.web_tools_uncontrolled
    }

    pub fn validate(&self, route: &Route, args: &Args) -> Result<()> {
        if args.has("network")
            && let Some(error) = self.network_error
        {
            bail!("{error}");
        }
        (self.validate_route)(route, args)
    }

    pub fn executable(
        &self,
        config: &Config,
        route: &Route,
    ) -> std::result::Result<PathBuf, (&'static str, String)> {
        let program = (self.program)(route);
        review::resolve_executable(program, Some(config)).ok_or_else(|| {
            (
                "missing",
                format!("optional {program} CLI executable unavailable on configured PATH"),
            )
        })
    }

    pub fn check_version(
        &self,
        executable: &Path,
    ) -> std::result::Result<(), (&'static str, String)> {
        if let Some(gate) = &self.version {
            let actual = crate::delegate_cli::read_version(executable).map_err(|error| {
                (
                    "unavailable",
                    format!(
                        "cannot determine implementation CLI version (requires {}): {error}",
                        gate.expected
                    ),
                )
            })?;
            if !(gate.matches)(&actual, gate.expected) {
                return Err(("unavailable", gate.mismatch(&actual)));
            }
        }
        Ok(())
    }

    pub async fn run(
        &self,
        config: &Config,
        (route, executable): (&Route, &Path),
        args: &Args,
        prompt: &str,
        attempt: &Attempt,
        signals: Option<&mut crate::hooks::HostSignals>,
    ) -> Result<(Result<Value>, Evidence)> {
        let cwd = Path::new(args.get("cwd").context("implementation requires --cwd")?);
        let controlled = (self.launch)(route, executable, cwd, args)?;
        let mut events = None;
        let decode = |stdout: &str| {
            let mut parsed = (self.inspect)(route, stdout, cwd);
            let result = parsed.final_result.take();
            events = Some(parsed);
            result
        };
        let response = review::execute_cli_with_result(
            &controlled,
            args,
            prompt,
            attempt,
            Some(config),
            self.structured_result.then_some(decode),
            signals,
        )
        .await;
        let events = events.unwrap_or_else(|| {
            let stdout = fs::read_to_string(attempt.dir.join("stdout.raw")).unwrap_or_default();
            (self.inspect)(route, &stdout, cwd)
        });
        Ok((response, events))
    }

    pub async fn probe(
        &self,
        config: &Config,
        route: &Route,
        executable: &Path,
        args: &Args,
        ctx: &OutputContext,
        signals: &mut crate::hooks::HostSignals,
    ) -> Result<Option<Value>> {
        let prompt = crate::batch::PREFLIGHT_PROMPT;
        if !self.structured_result {
            let cwd = Path::new(args.get("cwd").context("preflight requires --cwd")?);
            let controlled = (self.launch)(route, executable, cwd, args)?;
            let mut result = review::run_one_with_signals(
                config,
                &controlled,
                args,
                prompt,
                ctx,
                false,
                Some(signals),
            )
            .await?;
            if result["status"] == "cancelled" {
                result["preflight"] = json!(true);
                return Ok(Some(review::without_output(&result)));
            }
            return Ok(crate::batch::preflight_failure(&result));
        }
        let attempt = ctx.attempt(&route.id)?;
        let (response, evidence) = self
            .run(
                config,
                (route, executable),
                args,
                prompt,
                &attempt,
                Some(signals),
            )
            .await?;
        let mut result = match response {
            Ok(value) => value,
            Err(error) => json!({"status":"error","error":format!("{error:#}"),"complete":false}),
        };
        evidence.check_identity(&mut result);
        evidence.add_details(&mut result);
        if evidence.signals() > 0 || !evidence.outside.is_empty() {
            result["status"] = json!("boundary_violation");
            result["error"] = json!("implementation preflight observed a write boundary violation");
            result["complete"] = json!(false);
            result["boundary_violations"] = json!(evidence.outside);
        }
        if let Some(object) = result.as_object_mut() {
            object.remove("content");
        }
        let status = result["status"].as_str().unwrap_or("error").to_owned();
        attempt.finish(&status, result.clone())?;
        if status == "ok" {
            return Ok(None);
        }
        Ok(Some(
            crate::batch::preflight_failure(&result).unwrap_or_else(|| {
                result["preflight"] = json!(true);
                result["error"] = json!(format!(
                    "preflight: {}",
                    result["error"].as_str().unwrap_or(&status)
                ));
                result
            }),
        ))
    }
}

impl VersionGate {
    fn mismatch(&self, actual: &str) -> String {
        format!(
            "implementation CLI version has not been validated: found {actual}, requires {}; no unrestricted fallback",
            self.expected
        )
    }
}

#[derive(Default)]
pub(crate) struct VersionCache(BTreeMap<PathBuf, std::result::Result<String, String>>);

pub(crate) fn capability(
    config: &Config,
    route: &Route,
    versions: &mut VersionCache,
) -> Option<Value> {
    let adapter = select(route)?;
    let mut info = json!({"supported":true,"available":false,"roles":["implement"],
        "login_verified":false,"sandbox":adapter.sandbox,"shell_commands":adapter.shell_commands,
        "network_flag":adapter.network_error.is_none(),
        "web_tools_uncontrolled":adapter.web_tools_uncontrolled});
    if let Some(gate) = &adapter.version {
        info["validated_version"] = json!(gate.expected);
        info["revalidate"] = json!(gate.revalidate);
    }
    let ready = (|| -> std::result::Result<(), String> {
        adapter
            .validate(route, &Args::default())
            .map_err(|e| format!("{e:#}"))?;
        let executable = adapter
            .executable(config, route)
            .map_err(|(_, reason)| reason)?;
        if let Some(gate) = &adapter.version {
            let actual = versions
                .0
                .entry(executable.clone())
                .or_insert_with(|| {
                    crate::delegate_cli::read_version(&executable).map_err(|e| format!("{e:#}"))
                })
                .as_ref()
                .map_err(|error| {
                    format!(
                        "cannot determine implementation CLI version (requires {}): {error}",
                        gate.expected
                    )
                })?;
            info["version"] = json!(actual);
            let matched = (gate.matches)(actual, gate.expected);
            info["version_validated"] = json!(matched);
            if !matched {
                return Err(gate.mismatch(actual));
            }
        }
        if let Some(shell) = config.claude_shell(route).map_err(|e| format!("{e:#}"))?
            && shell.key.is_empty()
        {
            return Err(format!("{} is not configured", shell.key_name));
        }
        Ok(())
    })();
    info["available"] = json!(ready.is_ok());
    info["reason"] = json!(ready.err().unwrap_or_else(|| {
        "ready to attempt; authentication and quota are checked during execution".into()
    }));
    Some(info)
}

const CODEX: Adapter = Adapter {
    program: |_| "codex",
    snapshot_error: "cannot inspect implementation boundary; Codex was not started",
    prompt_note: "",
    sandbox: "codex-workspace-write",
    shell_commands: true,
    network_error: None,
    web_tools_uncontrolled: None,
    version: None, // No version pin in the existing workspace-write adapter.
    validate_route: |_, _| Ok(()),
    launch: |route, executable, cwd, args| {
        Ok(controlled_route(
            route,
            executable,
            cwd,
            args.has("network"),
        ))
    },
    inspect: codex_events,
    structured_result: false,
    snapshot_writable: sandbox_writable,
};

pub(super) fn controlled_route(route: &Route, codex: &Path, cwd: &Path, network: bool) -> Route {
    let mut controlled = route.clone();
    let mut argv = vec![
        codex.to_string_lossy().into_owned(),
        "exec".into(),
        "--json".into(),
        "-C".into(),
        cwd.to_string_lossy().into_owned(),
        "-s".into(),
        "workspace-write".into(),
        "--skip-git-repo-check".into(),
    ];
    if network {
        argv.extend([
            "-c".into(),
            "sandbox_workspace_write.network_access=true".into(),
        ]);
    }
    if let Some(model) = route.explicit_model() {
        argv.extend(["--model".into(), model]);
    }
    argv.extend(["-o".into(), "{outfile}".into(), "{prompt}".into()]);
    controlled.argv = argv;
    controlled.agentic = true;
    controlled.api_alias = None;
    controlled.extract = "last-message-file".into();
    controlled
}
// exec JSONL file_change events describe apply_patch edits. Command execution is opaque:
// shell redirections cannot be attributed from this stream, so snapshots remain warnings.
fn codex_events(_: &Route, stdout: &str, cwd: &Path) -> Evidence {
    let mut result = Evidence::default();
    let mut inside = Vec::new();
    let mut started = false;
    let mut finished = false;
    let mut malformed = false;
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            malformed = true;
            continue;
        };
        match event["type"].as_str() {
            Some("thread.started") => started = true,
            Some("turn.completed") => finished = true,
            Some("item.completed") if event["item"]["type"] == "file_change" => {
                if let Some(changes) = event["item"]["changes"].as_array() {
                    for change in changes {
                        if let Some(path) = change["path"].as_str() {
                            let path = PathBuf::from(path);
                            let absolute = if path.is_absolute() {
                                path
                            } else {
                                cwd.join(path)
                            };
                            match runtime::normalize_path(&absolute) {
                                Ok(path) if !path.starts_with(cwd) => result.outside.push(path),
                                Ok(path) if event["item"]["status"] == "completed" => {
                                    inside.push(path.strip_prefix(cwd).unwrap().to_path_buf());
                                }
                                Ok(_) => (),
                                Err(_) => malformed = true,
                            }
                        } else {
                            malformed = true;
                        }
                    }
                } else {
                    malformed = true;
                }
            }
            _ => (),
        }
        // Some versions emit model metadata; never substitute a model guess.
        if let Some(model) = event["model"].as_str().filter(|m| !m.trim().is_empty()) {
            result.observed_model = Some(("codex-event", model.into()));
        }
    }
    if started && finished && !malformed {
        result.attribution = Attribution::Available;
    }
    if !inside.is_empty() || matches!(result.attribution, Attribution::Available) {
        inside.sort();
        inside.dedup();
        result.details = Some(WriteEvidence {
            inside,
            ..Default::default()
        });
    }
    result.outside.sort();
    result.outside.dedup();
    result
}
/// Whether the delegate's sandbox could have written `path` (directly or via a symlink).
fn sandbox_writable(path: &Path, cwd: &Path) -> bool {
    let resolve = |path: &Path| {
        path.ancestors()
            .find_map(|ancestor| {
                fs::canonicalize(ancestor)
                    .ok()
                    .map(|real| real.join(path.strip_prefix(ancestor).unwrap()))
            })
            .unwrap_or_else(|| path.to_path_buf())
    };
    let resolved = resolve(path);
    [
        cwd.to_path_buf(),
        PathBuf::from("/tmp"),
        std::env::temp_dir(),
    ]
    .iter()
    .flat_map(|root| [root.clone(), resolve(root)])
    .any(|root| path.starts_with(&root) || resolved.starts_with(&root))
}

const CLAUDE: Adapter = Adapter {
    program: |_| "claude",
    snapshot_error: "cannot inspect implementation boundary; Codex was not started",
    prompt_note: "",
    sandbox: "claude-restricted-sandbox",
    shell_commands: true,
    network_error: Some(
        "--network is only supported for codex-cli; Claude shells keep the sandbox network policy",
    ),
    web_tools_uncontrolled: None,
    version: None, // No version pin in the existing restricted shell adapter.
    validate_route: |_, _| Ok(()),
    launch: |route, executable, cwd, _| Ok(claude_controlled_route(route, executable, cwd)),
    inspect: |_, _, _| Evidence::default(), // stdout has no edit events.
    structured_result: false,
    snapshot_writable: sandbox_writable,
};

/// Claude Code shell equivalent of Codex workspace-write: --restricted confines file tools
/// to cwd and refuses bypassPermissions and unattended git/settings writes; Bash runs only
/// inside the Claude Code OS sandbox (no unsandboxed fallback, default network policy).
/// The sandbox still lets Bash write `.git` under cwd, so a deny rule closes `git commit`.
fn claude_controlled_route(route: &Route, claude: &Path, cwd: &Path) -> Route {
    let mut controlled = route.clone();
    let git = format!("Edit(/{}/.git/**)", cwd.display());
    let settings = json!({"permissions":{"deny":[git]},
        "sandbox":{"enabled":true,"autoAllowBashIfSandboxed":true,"allowUnsandboxedCommands":false}});
    controlled.argv = vec![
        claude.to_string_lossy().into_owned(),
        "-p".into(),
        "{prompt}".into(),
        "--restricted".into(),
        "--strict-mcp-config".into(),
        "--tools".into(),
        "Read,Grep,Glob,Edit,Write,Bash".into(),
        "--permission-mode".into(),
        "acceptEdits".into(),
        "--settings".into(),
        settings.to_string(),
    ];
    controlled.agentic = true;
    controlled.api_alias = None;
    controlled.extract = "stdout".into();
    controlled
}

pub(crate) const AGY_VERSION: &str = "agy 1.5.28";

const AGY: Adapter = Adapter {
    program: |route| &route.argv[0],
    snapshot_error: "cannot inspect implementation boundary; Antigravity was not started",
    prompt_note: "本通路只改文件，不得运行命令；测试由宿主事后执行。",
    sandbox: "agy-accept-edits-no-commands",
    shell_commands: false,
    network_error: Some(
        "--network is not supported for Antigravity; its web tools are not controllable",
    ),
    web_tools_uncontrolled: Some(true),
    version: Some(VersionGate {
        expected: AGY_VERSION,
        matches: |actual, expected| {
            actual == expected || expected.strip_prefix("agy ") == Some(actual)
        },
        revalidate: "cargo test --locked --test implement_agy installed_agy -- --ignored",
    }),
    validate_route: validate_agy,
    launch: agy_route,
    inspect: agy_events,
    structured_result: true,
    snapshot_writable: |path, cwd| path.starts_with(cwd),
};

fn validate_agy(route: &Route, args: &Args) -> Result<()> {
    // Never inherit settings files (which could allow command(*)) or inline settings.
    // The implementation always supplies its own complete, deny-only settings.
    const UNSAFE: &[&str] = &["dangerously-skip-permissions", "remote-agent", "settings"];
    for flag in UNSAFE {
        let token = format!("--{flag}");
        if args.has(flag)
            || route.argv.iter().skip(1).chain(&args.raw).any(|arg| {
                arg == &token || arg.split_once('=').is_some_and(|(key, _)| key == token)
            })
        {
            bail!(
                "Antigravity implementation rejects {token}; command permission cannot be overridden"
            );
        }
    }
    route
        .explicit_model()
        .context("Antigravity implementation requires an explicit route model")?;
    Ok(())
}

fn agy_route(route: &Route, agy: &Path, _: &Path, args: &Args) -> Result<Route> {
    let model = route
        .explicit_model()
        .context("missing explicit Antigravity model")?;
    // The host enforces the precise deadline; the CLI flag takes whole seconds.
    let seconds = args
        .get("timeout")
        .context("missing Antigravity timeout")?
        .parse::<f64>()?;
    if !seconds.is_finite() || seconds <= 0.0 {
        bail!("Antigravity timeout must be positive seconds");
    }
    let settings = json!({"permissions":{"deny":["command(*)"]}});
    let mut controlled = route.clone();
    controlled.argv = vec![
        agy.to_string_lossy().into_owned(),
        "-p".into(),
        "{prompt}".into(),
        "--model".into(),
        model,
        "--mode".into(),
        "accept-edits".into(),
        "--sandbox".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--print-timeout".into(),
        format!("{:.0}s", seconds.ceil()),
        "--settings".into(),
        settings.to_string(),
    ];
    controlled.agentic = true;
    controlled.api_alias = None;
    controlled.extract = "stdout".into(); // Structured result is decoded by agy_events.
    Ok(controlled)
}

#[derive(Default)]
struct WriteEvidence {
    inside: Vec<PathBuf>,
    boundary_signals: Vec<Value>,
    denied_actions: Value,
}

fn parameter_matches(value: &Value, matches: impl Fn(&str, &Value) -> bool + Copy) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(key, value)| matches(key, value) || parameter_matches(value, matches)),
        Value::Array(array) => array.iter().any(|value| parameter_matches(value, matches)),
        _ => false,
    }
}

fn agy_events(route: &Route, stdout: &str, cwd: &Path) -> Evidence {
    let mut evidence = Evidence::default();
    let mut details = WriteEvidence::default();
    let mut denied_commands = Vec::new();
    let mut init = None;
    let mut result = None;
    let mut partial = false;
    let mut duplicate_result = false;
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            partial = true;
            continue;
        };
        match event["event"].as_str() {
            Some("init") => {
                let new = event["init"].clone();
                if init.is_some() || !new.is_object() {
                    evidence.identity_error =
                        Some(("environment", "invalid or repeated Antigravity init".into()));
                    partial = true;
                }
                init = Some(new);
            }
            Some("result") => {
                duplicate_result |= result.is_some();
                result = Some(event["result"].clone());
            }
            Some("step_update") => {
                let step = &event["step_update"];
                let params = &step["tool_info"]["parameters"];
                let tool = step["tool_name"]
                    .as_str()
                    .or_else(|| step["tool_info"]["name"].as_str())
                    .unwrap_or_default();
                let done = step["state"] == "DONE";
                let signal =
                    |kind| json!({"kind":kind,"tool":tool,"step_index":step["step_index"]});
                if parameter_matches(params, |key, value| {
                    key.eq_ignore_ascii_case("BypassSandbox") && value == true
                }) {
                    details.boundary_signals.push(signal("bypass_sandbox"));
                }
                if tool == "run_command" && done {
                    // A DONE without output can be a denied command on 1.5.19. The
                    // conservative boundary contract still treats every DONE as a violation.
                    details.boundary_signals.push(signal("run_command_done"));
                } else if tool == "run_command"
                    && step["state"] == "ERROR"
                    && step["tool_info"]["error"]["message"]
                        .as_str()
                        .is_some_and(|message| {
                            message.starts_with("permission check failed for command ")
                                && message.ends_with("Matches user-configured deny rule.")
                        })
                {
                    // agy can report the denial only in the tool event.
                    denied_commands.push(json!({
                        "action": "command",
                        "display_name": "Run Command",
                        "step_index": step["step_index"]
                    }));
                }
                if !step.is_object() || step["step_type"].as_str().is_none() {
                    partial = true;
                }
                if step["step_type"] != "tool" {
                    continue;
                }
                match tool {
                    "write_file"
                    | "edit_file"
                    | "write_to_file"
                    | "replace_file_content"
                    | "multi_replace_file_content"
                    | "sed_file"
                    | "notebook_edit" => {
                        if done {
                            let path = params
                                .as_object()
                                .and_then(|map| {
                                    map.iter().find(|(key, _)| key.eq_ignore_ascii_case("path"))
                                })
                                .and_then(|(_, v)| v.as_str())
                                .filter(|p| !p.trim().is_empty());
                            match path
                                .and_then(|path| runtime::normalize_path(&cwd.join(path)).ok())
                            {
                                Some(path) if path.starts_with(cwd.join(".git")) => {
                                    details
                                        .boundary_signals
                                        .push(json!({"kind":"git_metadata_write","path":path}));
                                }
                                Some(path) if path.starts_with(cwd) => {
                                    details.inside.push(path.strip_prefix(cwd).unwrap().into());
                                }
                                Some(path) => evidence.outside.push(path),
                                None => partial = true,
                            }
                        }
                    }
                    // Known read-only path tools are not writers.
                    "view_file" | "read_file" | "list_dir" | "find_by_name" | "grep_search" => {}
                    "" => partial = true,
                    _ if parameter_matches(params, |key, _| {
                        key.to_ascii_lowercase().contains("path")
                    }) =>
                    {
                        partial = true
                    }
                    _ => {}
                }
            }
            Some(_) => {} // Agent deltas and other non-tool progress are not final bodies.
            None => partial = true,
        }
    }
    match init.as_ref() {
        Some(init) if evidence.identity_error.is_none() => {
            if init["cwd"].as_str().map(Path::new) != Some(cwd) {
                evidence.identity_error = Some((
                    "environment",
                    format!(
                        "Antigravity init.cwd mismatch: expected {}, observed {}",
                        cwd.display(),
                        init["cwd"]
                    ),
                ));
            } else if init["model"].as_str() != route.explicit_model().as_deref() {
                evidence.identity_error = Some((
                    "model",
                    format!(
                        "Antigravity init.model mismatch: expected {}, observed {}",
                        route.explicit_model().unwrap_or_default(),
                        init["model"]
                    ),
                ));
            }
        }
        None if result.is_some() => {
            evidence.identity_error = Some(("environment", "missing Antigravity init".into()));
        }
        _ => {}
    }
    if let Some(result) = &result {
        details.denied_actions = result["denied_actions"].clone();
    }
    if details.denied_actions.is_null() && !denied_commands.is_empty() {
        details.denied_actions = json!(denied_commands);
    }
    evidence.attribution = if init.is_none() && result.is_none() {
        Attribution::Unavailable
    } else if partial
        || duplicate_result
        || evidence.identity_error.is_some()
        || !result.as_ref().is_some_and(|row| row.is_object())
    {
        Attribution::Partial
    } else {
        Attribution::Available
    };
    for paths in [&mut details.inside, &mut evidence.outside] {
        paths.sort();
        paths.dedup();
    }
    // ACTIVE and DONE can repeat the same bypass parameter for one tool step.
    details.boundary_signals.dedup();
    evidence.details = Some(details);
    evidence.final_result = Some(if duplicate_result {
        Value::Null
    } else {
        result.unwrap_or(Value::Null)
    });
    evidence
}
