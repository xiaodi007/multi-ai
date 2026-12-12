//! Report-level evidence for scoring, feedback and Git suggestions.
//! A missing path is distinct from a changed or unreadable original.
use crate::{runtime, stats};
use anyhow::{Result, bail};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const LIMIT: u64 = 32 * 1024 * 1024;

pub(crate) fn retention() -> Result<String> {
    match std::env::var("MULTI_AI_FEEDBACK_RETENTION") {
        Err(std::env::VarError::NotPresent) => Ok("original".into()),
        Ok(mode) if matches!(mode.as_str(), "original" | "retain" | "statistics") => Ok(mode),
        _ => bail!("MULTI_AI_FEEDBACK_RETENTION must be original, retain or statistics"),
    }
}

/// Strip the result body and nested status copies only from the private manifest.
/// Published reports, diagnostic artifacts and legacy status files keep their contract.
pub(crate) fn strip_content(value: &mut Value) {
    match value {
        Value::Array(rows) => rows.iter_mut().for_each(strip_content),
        Value::Object(fields) => {
            for key in [
                "output",
                "content",
                "reasoning",
                "structured",
                "handoff",
                "canary_results",
                "decoy_results",
            ] {
                fields.remove(key);
            }
            fields.values_mut().for_each(strip_content);
        }
        _ => {}
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Evidence {
    Intact,
    RetainedCopy,
    MissingExactCopy,
    MissingUnverified,
    Changed,
    Unreadable,
    IdentityMismatch,
    Incomplete,
    Deleted,
    StatisticsOnly,
    InvalidEvent,
}

impl Evidence {
    pub(crate) fn usable(self) -> bool {
        matches!(self, Self::Intact | Self::RetainedCopy)
    }
}

pub(crate) fn complete(result: &Value) -> bool {
    if [result, &result["response"]].iter().any(|v| {
        v["partial"] == true
            || v["cancelled"] == true
            || (!v["exitCode"].is_null() && v["exitCode"] != 0)
    }) {
        return false;
    }
    if result["status"] == "boundary_violation" {
        return result["summary_published"] == true && stats::execution_success(result);
    }
    (result["complete"] == true
        || (result.get("complete").is_none() && result["status"] == "complete"))
        && (result["status"].is_null()
            || matches!(result["status"].as_str(), Some("ok" | "complete")))
        && (result["execution_status"].is_null() || result["execution_status"] == "ok")
        && (result["error"].is_null() || result["error"] == false || result["error"] == "")
        && result["summary_published"] != false
        && result["response"]["complete"] != false
}

fn original(path: &Path, hash: &str) -> Evidence {
    use Evidence::*;
    // A dangling link higher in the path would otherwise look like ENOENT.
    for ancestor in path.ancestors().skip(1) {
        if cfg!(target_os = "macos")
            && (ancestor == Path::new("/var") || ancestor == Path::new("/tmp"))
        {
            // System aliases used by older callers. New output paths are canonicalized.
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return Unreadable,
        }
    }
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.len() <= LIMIT => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return MissingUnverified,
        _ => return Unreadable,
    }
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    else {
        return Unreadable;
    };
    let mut bytes = Vec::new();
    if !file.metadata().is_ok_and(|m| m.is_file())
        || file.take(LIMIT + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > LIMIT
    {
        return Unreadable;
    }
    if !bytes.is_empty() && runtime::sha256(&bytes) == hash {
        Intact
    } else {
        Changed
    }
}

pub(crate) fn inspect(dir: &Path, manifest: &Value, row: &Value) -> Evidence {
    use Evidence::*;
    let (Some(run), Some(attempt), Some(hash), Some(path)) = (
        manifest["run_id"].as_str(),
        row["attempt_id"].as_str(),
        row["report_sha256"].as_str(),
        row["path"].as_str(),
    ) else {
        return IdentityMismatch;
    };
    let path = Path::new(path);
    let result = &row["result"];
    let consistent = |key: &str, id: &str| result.get(key).is_none_or(|v| v == id);
    if !runtime::safe_id(run)
        || !runtime::safe_id(attempt)
        || hash.len() != 64
        || !hash.bytes().all(|c| c.is_ascii_hexdigit())
        || dir.file_name().and_then(|v| v.to_str()) != Some(run)
        || row.get("run_id").is_some_and(|v| v != run)
        || !consistent("run_id", run)
        || !consistent("attempt_id", attempt)
        || !consistent("runId", run)
        || !consistent("attemptId", attempt)
        || !consistent("report_sha256", hash)
        || !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        || manifest["reports"]
            .as_array()
            .is_none_or(|rows| rows.iter().filter(|r| r["attempt_id"] == attempt).count() != 1)
        || manifest["outputs"]["progress"]
            .as_str()
            .is_some_and(|p| Path::new(p).join(attempt).join("report.md") != path)
    {
        return IdentityMismatch;
    }
    match fs::symlink_metadata(dir.join("evidence.deleted")) {
        Ok(_) => return Deleted,
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Unreadable,
    }
    if !complete(result) {
        return Incomplete;
    }
    let status = original(path, hash);
    if status != MissingUnverified {
        return status;
    }
    let retain = match manifest.get("feedback_retention") {
        None => false,
        Some(v) if v == "original" => false,
        Some(v) if v == "retain" => true,
        _ => return StatisticsOnly,
    };
    // Original-only legacy formats remain scoreable at their registered path.
    // Recovery requires a full run/attempt binding and an explicit complete artifact.
    if row["run_id"] != run
        || path.file_name().and_then(|s| s.to_str()) != Some("report.md")
        || path
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            != Some(attempt)
        || path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            != Some(format!("run-{run}").as_str())
    {
        return IdentityMismatch;
    }
    if result["complete"] != true && result["status"] != "boundary_violation" {
        return Incomplete;
    }
    let matches = |s: &str| {
        !s.trim().is_empty() && s.len() as u64 <= LIMIT && runtime::sha256(s.as_bytes()) == hash
    };
    if [&result["output"], &result["content"]]
        .iter()
        .any(|v| v.as_str().is_some_and(matches))
        || retain && row["evidence_content"].as_str().is_some_and(matches)
    {
        if retain {
            RetainedCopy
        } else {
            MissingExactCopy
        }
    } else {
        MissingUnverified
    }
}

#[derive(Default)]
pub(crate) struct Ledger {
    pub(crate) events: Vec<(Evidence, Value)>,
    unreadable_ledgers: u64,
}

impl Ledger {
    pub(crate) fn load(runs: &[stats::RunRecords]) -> Self {
        let mut ledger = Self::default();
        let mut ordered = Vec::new();
        for run in runs {
            let path = run.directory.join("feedback.jsonl");
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Ok(m) if m.is_file() && m.len() <= LIMIT => {}
                _ => {
                    ledger.unreadable_ledgers += 1;
                    continue;
                }
            }
            let Ok(text) = fs::read_to_string(&path) else {
                ledger.unreadable_ledgers += 1;
                continue;
            };
            for (index, line) in text.lines().enumerate() {
                let event = serde_json::from_str::<Value>(line).unwrap_or(Value::Null);
                let status =
                    if !matches!(event["source"].as_str(), Some("agent" | "human" | "canary")) {
                        Evidence::InvalidEvent
                    } else if let Some(report) =
                        run.manifest["reports"].as_array().and_then(|rows| {
                            rows.iter().find(|r| r["attempt_id"] == event["attempt_id"])
                        })
                        && event["run_id"] == run.manifest["run_id"]
                        && event["report_sha256"] == report["report_sha256"]
                    {
                        inspect(&run.directory, &run.manifest, report)
                    } else {
                        Evidence::IdentityMismatch
                    };
                ordered.push((
                    event["created_at"].as_str().unwrap_or("").to_owned(),
                    &run.directory,
                    index,
                    status,
                    event,
                ));
            }
        }
        ordered.sort_by(|a, b| (&a.0, a.1, a.2).cmp(&(&b.0, b.1, b.2)));
        ledger.events = ordered
            .into_iter()
            .map(|(_, _, _, reason, event)| (reason, event))
            .collect();
        ledger
    }

    pub(crate) fn invalid_files(&self) -> u64 {
        self.unreadable_ledgers
    }

    pub(crate) fn summary(&self) -> Value {
        let mut reasons = BTreeMap::<Evidence, (usize, HashSet<(&str, &str)>)>::new();
        let mut reports = HashSet::new();
        for (reason, event) in &self.events {
            let (count, ids) = reasons.entry(*reason).or_default();
            *count += 1;
            if let (Some(run), Some(attempt)) =
                (event["run_id"].as_str(), event["attempt_id"].as_str())
            {
                reports.insert((run, attempt));
                ids.insert((run, attempt));
            }
        }
        let reasons = reasons
            .into_iter()
            .map(|(k, (events, ids))| (k, json!({"events":events,"reports":ids.len()})))
            .collect::<BTreeMap<_, _>>();
        json!({"schema_version":1,"events":self.events.len(),"reports":reports.len(),"reasons":reasons,"unreadable_ledgers":self.unreadable_ledgers})
    }
}
