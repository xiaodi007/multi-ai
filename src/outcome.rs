//! Conservative git suggestions, never an inference of merged-after-rework.
use crate::{args::Args, runtime};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

pub(crate) fn has_outcome(dir: &Path, attempt: &Value, hash: &Value) -> Result<bool> {
    let text = match fs::read_to_string(dir.join("feedback.jsonl")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    for line in text.lines().filter(|s| !s.trim().is_empty()) {
        // Damaged feedback must not silently turn an existing outcome into a new one.
        let row: Value = serde_json::from_str(line)?;
        if row["attempt_id"] == *attempt
            && row["report_sha256"] == *hash
            && row["implementation"]["outcome"].is_string()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("/usr/bin/git")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.warnAmbiguousRefs=true",
        ])
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .output()
        .context("git unavailable or worktree missing")?;
    // rev-parse can exit 0 and select a tag over the same-named branch.
    // Reject warnings without depending on Git's diagnostic language.
    if !out.status.success() || (args.first() == Some(&"rev-parse") && !out.stderr.is_empty()) {
        bail!(
            "git inspection failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8(out.stdout)?
        .trim_end_matches('\n')
        .to_owned())
}
fn names(text: &str) -> Vec<String> {
    text.split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn infer(
    manifest: &Value,
    row: &Value,
    into: &str,
    evidence: &mut Value,
    reconcile: bool,
) -> Result<&'static str> {
    // Use the immutable per-report status in the manifest, not the reusable output
    // .status.json, which may already belong to a later invocation.
    let status = &row["result"];
    let cwd = Path::new(status["cwd"].as_str().context("missing worktree")?);
    let target = git(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{into}^{{commit}}"),
        ],
    )?;
    evidence["target_commit"] = json!(target);
    let before = status["git_before"]["head"]
        .as_str()
        .context("missing pre-run HEAD")?;
    let branch = status["git_before"]["branch"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing runtime branch (old or detached record)")?;
    let files = status["changed_files"]
        .as_array()
        .context("missing changed files")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .context("invalid changed file")
        })
        .collect::<Result<Vec<_>>>()?;
    if files.is_empty() {
        bail!("no attempt file changes to attribute");
    }
    if status["git_after"]["head"] != status["git_before"]["head"]
        || status["git_after"]
            .get("branch")
            .is_some_and(|b| b != branch)
    {
        bail!("HEAD or branch changed during implementation; attribution ambiguous");
    }
    let base = git(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{before}^{{commit}}"),
        ],
    )?;
    let changed = names(&git(
        cwd,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-only",
            "--no-renames",
            "-z",
            &base,
            &target,
            "--",
        ],
    )?);
    let matched: Vec<_> = files
        .iter()
        .filter(|p| changed.contains(p))
        .cloned()
        .collect();
    *evidence = json!({"inference":"git", "ref":into,"target_commit":target,"before_commit":base,
        "cwd":cwd,"branch":branch,"attempt_files":files,"matched_files":matched, "run_started_at":manifest["started_at"]});
    // Enumerating refs distinguishes a missing branch from an inspection failure.
    let full_branch = format!("refs/heads/{branch}");
    let refs = git(
        cwd,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads/",
        ],
    )?;
    let tip = refs
        .lines()
        .filter_map(|l| l.split_once(' '))
        .find(|(r, _)| *r == full_branch)
        .map(|(_, h)| h);
    // Lanes delete merged branches and reuse the worktree, so a missing branch is only
    // a discard when none of the attempt paths reached the target either.
    let Some(tip) = tip else {
        if reconcile {
            evidence["reason"] = json!("runtime branch deleted; no reliable commit association");
            return Ok("unknown");
        }
        if matched.is_empty() {
            evidence["reason"] =
                json!("runtime branch no longer exists and no attempt paths in base..target diff");
            return Ok("discarded");
        }
        evidence["reason"] = json!("runtime branch deleted but attempt paths reached target");
        return Ok("unknown");
    };
    evidence["branch_commit"] = json!(tip);
    let ancestor = git(cwd, &["merge-base", &base, tip])?;
    if ancestor != base {
        bail!("branch no longer descends from pre-run HEAD");
    }
    let commits = git(
        cwd,
        &["log", "--format=%H %ct", &format!("{base}..{tip}"), "--"],
    )?;
    let commits: Vec<_> = commits.lines().collect();
    evidence["branch_commits"] = json!(commits);
    let started = chrono::DateTime::parse_from_rfc3339(
        manifest["started_at"]
            .as_str()
            .context("missing run time")?,
    )?
    .timestamp();
    let mut late = Vec::new();
    for line in &commits {
        let (hash, time) = line.split_once(' ').context("invalid commit record")?;
        // Include the run's second to avoid claiming no later commit at second precision.
        if time.parse::<i64>()? >= started {
            late.push(hash);
        }
    }
    evidence["post_run_commits"] = json!(late);
    // A single host commit containing only attempt paths is the narrow association
    // we can use. Multiple commits or unrelated files may include rework: unknown.
    if commits.len() == 1 && late.len() == 1 && (reconcile || !matched.is_empty()) {
        let commit_files = names(&git(
            cwd,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--name-only",
                "--no-renames",
                "-z",
                &base,
                tip,
                "--",
            ],
        )?);
        evidence["commit_files"] = json!(commit_files);
        let merged_base = git(cwd, &["merge-base", tip, &target])?;
        if reconcile {
            // A different commit touching the same files may be a squash or a rewrite.
            // Only flag a branch-only candidate with no matching paths on the target.
            if commit_files.len() != files.len() || !files.iter().all(|p| commit_files.contains(p))
            {
                bail!("host commit does not match the complete set of attempt paths");
            }
            if merged_base != tip && matched.is_empty() && merged_base == base {
                evidence["branch_only"] = json!(true);
                evidence["reason"] = json!(
                    "candidate commit only on feature branch; no attempt files in target diff"
                );
                return Ok("unknown");
            }
            if matched.len() != files.len() {
                bail!("attempt paths not all present in target diff");
            }
        }
        if merged_base == tip
            && !matched.is_empty()
            && !commit_files.is_empty()
            && commit_files.iter().all(|p| files.contains(p))
        {
            evidence["reason"] = json!(
                "single host commit is target ancestor and attempt files occur in base..target diff"
            );
            return Ok("merged");
        }
    }
    // A live branch with nothing committed yet may still be under host review: never discard it.
    evidence["reason"] =
        json!("ambiguous association or subsequent commits; rework cannot be inferred");
    Ok("unknown")
}

fn read_manifest(dir: &Path) -> Result<Value> {
    let path = dir.join("manifest.json");
    if !fs::symlink_metadata(dir)?.is_dir() || !fs::symlink_metadata(&path)?.is_file() {
        bail!("expected a regular run directory and manifest");
    }
    let manifest: Value = serde_json::from_slice(&fs::read(path)?)?;
    if dir.file_name().and_then(|s| s.to_str()) != manifest["run_id"].as_str() {
        bail!("manifest run identity mismatch: {}", dir.display());
    }
    Ok(manifest)
}

// No complete report exists. A host can bind a recovery decision to the actual
// terminal status, never to a previous report at the same output path.
fn timeout_delta(manifest: &Value, id: &Value) -> Result<String> {
    let current = &manifest["current_status"];
    if manifest["command"] != "implement"
        || manifest["status"] != "error"
        || current["run_id"] != manifest["run_id"]
        || current["attempt_id"] != *id
        || current["execution_status"] != "timeout"
        || current["status"] != "timeout"
        || current["complete"] != false
        || current["summary_published"] == true
        || current["changed_files"].as_array().is_none_or(|files| {
            files.is_empty()
                || files
                    .iter()
                    .any(|path| path.as_str().is_none_or(|s| s.trim().is_empty()))
        })
        || manifest["reports"]
            .as_array()
            .is_none_or(|rows| rows.iter().any(|r| r["attempt_id"] == *id))
    {
        bail!("salvage requires a timed-out implementation with a recorded delta and no report");
    }
    Ok(runtime::sha256(&serde_json::to_vec(current)?))
}

fn salvage(args: &Args, dir: &Path) -> Result<i32> {
    let source = runtime::feedback_source(args)?;
    let adoption = args
        .get("adoption")
        .filter(|v| matches!(*v, "adopted" | "partial"))
        .context("requires --adoption adopted|partial")?;
    let delta = args
        .get("delta")
        .filter(|s| !s.trim().is_empty())
        .context("describe the adopted changes with --delta")?;
    let evidence = args
        .get("evidence")
        .filter(|s| !s.trim().is_empty())
        .context("record host tests with --evidence")?;
    let path = dir.join("salvage.jsonl");
    let _lock = runtime::OutputLock::acquire(&[(path.clone(), true)])?;
    let manifest = read_manifest(dir)?;
    let id = json!(args.get("report"));
    let hash = timeout_delta(&manifest, &id)?;
    let event = json!({
        "event_id": uuid::Uuid::new_v4().to_string(), "created_at": chrono::Utc::now().to_rfc3339(),
        "run_id": manifest["run_id"], "attempt_id": id, "status_sha256":hash,
        "source":source, "adoption":adoption, "delta":delta, "evidence":evidence
    });
    runtime::append_feedback_locked(&path, &event)?;
    runtime::stdout_line(format_args!("{}", serde_json::to_string_pretty(&event)?))?;
    Ok(0)
}

fn latest_salvage(dir: &Path, manifest: &Value, id: &Value) -> Result<Value> {
    let Ok(hash) = timeout_delta(manifest, id) else {
        return Ok(Value::Null);
    };
    let path = dir.join("salvage.jsonl");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
        Ok(m) if m.is_file() && m.len() <= 32 * 1024 * 1024 => (),
        _ => bail!("invalid salvage ledger"),
    }
    for line in fs::read_to_string(path)?.lines().rev() {
        let event: Value = serde_json::from_str(line)?;
        if event["run_id"] == manifest["run_id"]
            && event["attempt_id"] == *id
            && event["status_sha256"] == hash
        {
            if !matches!(event["source"].as_str(), Some("agent" | "human"))
                || !matches!(event["adoption"].as_str(), Some("adopted" | "partial"))
                || ["delta", "evidence"]
                    .iter()
                    .any(|k| event[*k].as_str().is_none_or(|s| s.trim().is_empty()))
            {
                bail!("invalid salvage decision");
            }
            return Ok(
                json!({"adoption":event["adoption"],"source":event["source"],"event_id":event["event_id"],"status_sha256":hash}),
            );
        }
    }
    Ok(Value::Null)
}

fn reconcile_row(
    run: &crate::stats::RunRecords,
    ledger: &crate::evidence::Ledger,
    row: &Value,
    result: &mut Value,
) {
    let status = &row["result"];
    result["execution_status"] = status["execution_status"].clone();
    result["verification_status"] = status["verification"]["status"].clone();
    result["changed_files"] = status["changed_files"].clone();
    result["attributed_files"] = status["attributed_files"].clone();
    result["attribution"] = status["attribution"].clone();
    match latest_salvage(&run.directory, &run.manifest, &row["attempt_id"]) {
        Ok(salvage) => result["salvage"] = salvage,
        Err(_) => result["salvage_error"] = json!("could not verify salvage ledger"),
    }
    let mut decisions = json!({});
    let mut sources = json!({});
    let mut seen = std::collections::HashSet::new();
    for (reason, event) in &ledger.events {
        if reason.usable()
            && event["event_id"].as_str().is_none_or(|id| seen.insert(id))
            && event["attempt_id"] == row["attempt_id"]
            && matches!(event["source"].as_str(), Some("agent" | "human"))
        {
            for field in ["outcome", "technical", "adoption"] {
                if event["implementation"][field].is_string() {
                    decisions[field] = event["implementation"][field].clone();
                    sources[field] = event["source"].clone();
                }
            }
        }
    }
    result["legacy_outcome"] = decisions["outcome"].clone();
    result["decision_sources"] = sources;
    result["technical"] = decisions["technical"].clone();
    result["adoption"] = decisions["adoption"].clone();
    let recorded_merge = matches!(
        decisions["outcome"].as_str(),
        Some("merged" | "merged-after-rework")
    );
    result["assessment"] = json!(if result["outcome"] == "merged"
        && (decisions["outcome"] == "discarded"
            || matches!(
                decisions["adoption"].as_str(),
                Some("deferred" | "discarded")
            ))
        || recorded_merge && result["evidence"]["branch_only"] == true
    {
        "needs_review"
    } else if recorded_merge && result["outcome"] == "merged" {
        "consistent"
    } else {
        "insufficient_evidence"
    });
}

pub fn command(args: &Args) -> Result<i32> {
    for flag in ["apply", "all"] {
        if args.values.contains_key(flag) {
            bail!("--{flag} is a flag and does not accept a value");
        }
    }
    let reconcile = args.positional == ["reconcile"];
    let recovery = args.positional == ["salvage"];
    if args.positional != ["suggest"] && !reconcile && !recovery {
        bail!("use outcome suggest, reconcile or salvage");
    }
    if (reconcile || recovery) && args.has("apply") {
        bail!("--apply is only supported by outcome suggest");
    }
    if recovery && (args.has("all") || args.has("into")) {
        bail!("salvage requires a single --run and --report, without --into");
    }
    if !recovery
        && ["adoption", "delta", "evidence", "source", "human-confirmed"]
            .iter()
            .any(|key| args.has(key))
    {
        bail!("recovery options require outcome salvage");
    }
    if args.has("all") && (args.has("run") || args.has("report")) {
        bail!("--all conflicts with --run/--report");
    }
    let runs = runtime::state_dir().join("runs");
    let dirs = if args.has("all") {
        match fs::read_dir(&runs) {
            Ok(entries) => entries.map(|e| Ok(e?.path())).collect::<Result<Vec<_>>>()?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        }
    } else {
        let run = args.get("run").context("requires --run")?;
        uuid::Uuid::parse_str(run).context("invalid run ID")?;
        let report = args.get("report").context("requires --report")?;
        if !runtime::safe_id(report) {
            bail!("invalid report ID");
        }
        if recovery {
            return salvage(args, &runs.join(run));
        }
        vec![runs.join(run)]
    };
    let into = args
        .get("into")
        .filter(|s| !s.is_empty())
        .context("requires --into REF")?;
    let mut suggestions = Vec::new();
    for dir in dirs {
        let manifest = match read_manifest(&dir) {
            Ok(m) => m,
            Err(e) if args.has("all") => {
                suggestions.push(
                    json!({"outcome":"unknown","assessment":"insufficient_evidence","manifest":dir,"evidence":{"reason":e.to_string()}}),
                );
                continue;
            }
            Err(e) => return Err(e),
        };
        if manifest["command"] != "implement" {
            continue;
        }
        let run = crate::stats::RunRecords {
            directory: dir,
            manifest,
            attempts: Vec::new(),
        };
        let ledger = reconcile.then(|| crate::evidence::Ledger::load(std::slice::from_ref(&run)));
        let manifest = &run.manifest;
        let mut reports = manifest["reports"]
            .as_array()
            .context("missing reports")?
            .clone();
        let current = &manifest["current_status"];
        if (reconcile || current["route"] == "codex-cli")
            && current["attempt_id"].is_string()
            && !reports
                .iter()
                .any(|r| r["attempt_id"] == current["attempt_id"])
        {
            // Failed/partial attempts may have a status but no registered report.
            // Include them in the scan, but never fabricate a feedback binding.
            reports.push(json!({"attempt_id":current["attempt_id"], "result":current}));
        }
        if let Some(id) = args.get("report")
            && !reports.iter().any(|row| row["attempt_id"] == id)
        {
            bail!("report not found in run");
        }
        for row in &reports {
            if (!reconcile && row["result"]["route"] != "codex-cli")
                || args.get("report").is_some_and(|id| row["attempt_id"] != id)
            {
                continue;
            }
            let mut suggestion = json!({"run_id":manifest["run_id"],"attempt_id":row["attempt_id"],"outcome":"unknown","applied":false,"evidence":{}});
            if !reconcile && has_outcome(&run.directory, &row["attempt_id"], &row["report_sha256"])?
            {
                continue;
            }
            let integrity = crate::evidence::inspect(&run.directory, manifest, row);
            let mut evidence = json!({"inference":"git", "ref":into});
            let outcome = if !integrity.usable()
                || row["result"]["complete"] != true
                || manifest["status"] == "running"
            {
                evidence["reason"] = json!("incomplete or damaged report; no automatic outcome");
                "unknown"
            } else {
                match infer(manifest, row, into, &mut evidence, reconcile) {
                    Ok(outcome) => outcome,
                    Err(e) => {
                        evidence["reason"] = json!(e.to_string());
                        "unknown"
                    }
                }
            };
            suggestion["outcome"] = json!(outcome);
            suggestion["evidence"] = evidence;
            if let Some(ledger) = &ledger {
                suggestion["report_evidence"] = if row["report_sha256"].is_null() {
                    json!("unregistered")
                } else {
                    json!(integrity)
                };
                reconcile_row(&run, ledger, row, &mut suggestion);
            }
            if args.has("apply") && outcome != "unknown" {
                let mut feedback = Args::default();
                feedback.set(
                    "run",
                    manifest["run_id"].as_str().context("missing run ID")?,
                );
                feedback.set(
                    "report",
                    row["attempt_id"].as_str().context("missing attempt ID")?,
                );
                feedback.set("source", "agent");
                feedback.set("outcome", outcome);
                feedback.set(
                    "evidence",
                    format!("git inference: {}", suggestion["evidence"]),
                );
                suggestion["applied"] = json!(runtime::apply_outcome(&feedback)?);
            }
            suggestions.push(suggestion);
        }
    }
    if args.has("json") {
        println!("{}", serde_json::to_string_pretty(&suggestions)?);
    } else if reconcile {
        println!(
            "RUN\tATTEMPT\tEXECUTION\tVERIFY\tTECHNICAL\tADOPTION\tSALVAGE\tLEGACY\tGIT\tASSESSMENT\tEVIDENCE"
        );
        for row in suggestions {
            for key in [
                "run_id",
                "attempt_id",
                "execution_status",
                "verification_status",
                "technical",
                "adoption",
                "salvage",
                "legacy_outcome",
                "outcome",
                "assessment",
            ] {
                print!(
                    "{}\t",
                    row[key]
                        .as_str()
                        .or_else(|| row[key]["adoption"].as_str())
                        .unwrap_or("-")
                );
            }
            println!("{}", row["evidence"]);
        }
    } else {
        println!("RUN\tATTEMPT\tOUTCOME\tAPPLIED\tEVIDENCE");
        for row in suggestions {
            println!(
                "{}\t{}\t{}\t{}\t{}",
                row["run_id"].as_str().unwrap_or("?"),
                row["attempt_id"].as_str().unwrap_or("?"),
                row["outcome"].as_str().unwrap_or("unknown"),
                row["applied"],
                row["evidence"]
            );
        }
    }
    Ok(0)
}
