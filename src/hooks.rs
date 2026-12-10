use crate::{args::Args, config::Config};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::signal::unix::{Signal, SignalKind, signal};

#[derive(Deserialize)]
struct Hooks {
    #[serde(default)]
    pre_delegate_implement: Vec<Hook>,
}
#[derive(Deserialize)]
struct Hook {
    cmd: Vec<String>,
    #[serde(default)]
    required: bool,
}

fn timeout(args: &Args, flag: &str, default: u64) -> Result<Duration> {
    let duration = Duration::from_secs(args.number(flag, default)?);
    if duration.is_zero() || Instant::now().checked_add(duration).is_none() {
        bail!("--{flag} must be a supported positive number of seconds");
    }
    Ok(duration)
}

pub(crate) fn hook_timeout(args: &Args) -> Result<Duration> {
    timeout(args, "hook-timeout", 60)
}

pub(crate) async fn pre_delegate_implement(
    cwd: &Path,
    config: &Config,
    args: &Args,
    budget: Duration,
    signals: &mut HostSignals,
) -> Result<Option<Value>> {
    let path = cwd.join(".multi-ai/hooks.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("read pre-hook config {}", path.display()));
        }
    };
    let hooks: Hooks = serde_json::from_slice(&bytes)
        .with_context(|| format!("invalid pre-hook config {}", path.display()))?;
    if hooks.pre_delegate_implement.is_empty() {
        return Ok(None);
    }
    if !args.has("trust-hooks") {
        return Ok(Some(json!({"status":"hook_blocked","error":format!(
            "workspace hooks configured at {}; pass --trust-hooks to authorize this worktree’s code", path.display()
        )})));
    }
    let budget = budget.min(hook_timeout(args)?);
    let started = Instant::now();
    let mut outcomes = Vec::new();
    for (index, hook) in hooks.pre_delegate_implement.into_iter().enumerate() {
        let remaining = budget.saturating_sub(started.elapsed());
        let outcome = if signals.pending().await {
            cancelled()
        } else {
            match hook.cmd.split_first() {
                Some((program, arguments)) if !remaining.is_zero() => {
                    let mut command = tokio::process::Command::new(program);
                    command.args(arguments).env(
                        "MULTI_AI_ALLOW_DIRTY",
                        if args.has("allow-dirty") { "1" } else { "0" },
                    );
                    run_host(command, cwd, config, remaining, signals).await?
                }
                Some(_) => json!({"status":"timeout","exit_code":null}),
                None => json!({"status":"launch_error","error":"empty hook cmd","exit_code":null}),
            }
        };
        for key in ["stdout_tail", "stderr_tail"] {
            if let Some(tail) = outcome[key].as_str().filter(|tail| !tail.is_empty()) {
                eprint!("{tail}");
            }
        }
        let status = outcome["status"].as_str().unwrap_or("error").to_owned();
        let detail = format!(
            "pre_delegate_implement hook #{} {status}{}{}",
            index + 1,
            outcome["exit_code"]
                .as_i64()
                .map_or_else(String::new, |code| format!(" (exit {code})")),
            outcome["error"]
                .as_str()
                .map_or_else(String::new, |error| format!(": {error}")),
        );
        outcomes.push(json!({"index":index+1,"required":hook.required,"result":outcome}));
        if status == "cancelled" || (status != "passed" && hook.required) || status == "timeout" {
            let status = match status.as_str() {
                "cancelled" => "cancelled",
                "timeout" => "hook_timeout",
                _ => "hook_failed",
            };
            return Ok(Some(
                json!({"status":status,"error":format!("{detail}; dispatch refused"),"results":outcomes}),
            ));
        }
        if status != "passed" {
            eprintln!("multi-ai: warning: optional {detail}");
        }
    }
    if signals.pending().await {
        return Ok(Some(
            json!({"status":"cancelled","error":"pre_delegate_implement cancelled; dispatch refused","results":outcomes}),
        ));
    }
    Ok(Some(json!({"status":"ok","results":outcomes})))
}

fn cancelled() -> Value {
    json!({"status":"cancelled","exit_code":null})
}

pub(crate) struct HostSignals {
    interrupt: Signal,
    terminate: Signal,
}

impl HostSignals {
    pub(crate) fn subscribe() -> Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    pub(crate) async fn recv(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }

    pub(crate) async fn pending(&mut self) -> bool {
        tokio::select! {
            biased;
            _ = self.recv() => true,
            _ = std::future::ready(()) => false,
        }
    }
}

pub(crate) struct Verification {
    argv: Vec<String>,
    timeout: Duration,
}

impl Verification {
    pub(crate) fn from_args(args: &Args) -> Result<Option<Self>> {
        let Some(raw) = args.get("verify-cmd") else {
            if args.has("verify-timeout") {
                bail!("--verify-timeout requires --verify-cmd");
            }
            return Ok(None);
        };
        if !args.has("trust-hooks") {
            bail!("--verify-cmd runs worktree code on the host and requires --trust-hooks");
        }
        let argv: Vec<String> =
            serde_json::from_str(raw).context("--verify-cmd requires a JSON argv array")?;
        if argv.first().is_none_or(|program| program.trim().is_empty())
            || argv.iter().any(|arg| arg.contains('\0'))
        {
            bail!("invalid --verify-cmd argv");
        }
        Ok(Some(Self {
            argv,
            timeout: timeout(args, "verify-timeout", 120)?,
        }))
    }

    pub(crate) async fn run(
        &self,
        cwd: &Path,
        config: &Config,
        signals: &mut HostSignals,
    ) -> Result<Value> {
        let mut command = tokio::process::Command::new(&self.argv[0]);
        command.args(&self.argv[1..]);
        run_host(command, cwd, config, self.timeout, signals).await
    }
}

async fn run_host(
    mut command: tokio::process::Command,
    cwd: &Path,
    config: &Config,
    timeout: Duration,
    signals: &mut HostSignals,
) -> Result<Value> {
    let started = Instant::now();
    if signals.pending().await {
        return Ok(cancelled());
    }
    let mut child = match command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0)
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return Ok(json!({"status":"launch_error","exit_code":null,"error":error.to_string()}));
        }
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let stdout_pipe = child.stdout.take().context("host command stdout missing")?;
    let stderr_pipe = child.stderr.take().context("host command stderr missing")?;
    let outcome = tokio::select! {
        biased;
        _ = signals.recv() => Ok(("cancelled", None)),
        result = tokio::time::timeout(timeout, async {
            // Keep the leader unreaped while descendants still hold the pipes.
            tokio::try_join!(read_tail(stdout_pipe, &mut stdout), read_tail(stderr_pipe, &mut stderr))?;
            child.wait().await
        }) => match result {
            Ok(result) => result.map(|exit| (if exit.success() { "passed" } else { "failed" }, exit.code())),
            Err(_) => Ok(("timeout", None)),
        },
    };
    if let Some(pid) = child.id() {
        // Only signal a group whose leader has not been reaped by this process.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
        let _ = child.wait().await;
    }
    let (status, exit_code) = outcome?;
    Ok(
        json!({"status":status,"exit_code":exit_code,"elapsed_ms":started.elapsed().as_millis(),
        "stdout_tail":crate::review::redact_verification_tail(config, &stdout),
        "stderr_tail":crate::review::redact_verification_tail(config, &stderr)}),
    )
}

async fn read_tail(
    mut input: impl tokio::io::AsyncRead + Unpin,
    tail: &mut Vec<u8>,
) -> std::io::Result<()> {
    use tokio::io::AsyncReadExt;
    const LIMIT: usize = 16 * 1024;
    let mut buffer = [0; 4096];
    loop {
        let count = input.read(&mut buffer).await?;
        if count == 0 {
            return Ok(());
        }
        let excess = (tail.len() + count).saturating_sub(LIMIT);
        tail.drain(..excess);
        tail.extend_from_slice(&buffer[..count]);
    }
}
