//! Reviewer independence by model family. A judge rates its own family's output as
//! "satisfied" far more often than an outside judge, so review/verify can exclude the
//! implementer's family: explicitly (`--exclude-family`), from a recorded run
//! (`--author-run`), or by default from the ledger's implement records for the `--cwd`
//! worktree (`--allow-same-family` opts out of that default only).
use crate::{
    args::Args,
    config::{Config, Route},
    runtime,
};
use anyhow::{Result, bail};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Excluded families and the human-readable reasons, printed before any model call.
#[derive(Debug, Default, Clone)]
pub struct FamilyExclusion {
    pub families: BTreeSet<String>,
    pub reasons: Vec<String>,
    pub ledger_author_exclusion: &'static str,
}

impl FamilyExclusion {
    pub fn contains(&self, family: &str) -> bool {
        self.families.contains(family)
    }
    pub fn list(&self) -> Vec<String> {
        self.families.iter().cloned().collect()
    }
}

fn route_family(routes: &[Route], id: &str) -> Option<String> {
    routes
        .iter()
        .find(|r| r.id == id)
        .or_else(|| routes.iter().find(|r| r.legacy_id == id))
        .map(|r| r.family.clone())
        .filter(|f| !f.is_empty() && f != "unknown")
}

fn collect_families(value: &Value, routes: &[Route], out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(family) = map.get("family").and_then(Value::as_str)
                && !family.is_empty()
                && family != "unknown"
            {
                out.insert(family.to_owned());
            } else if let Some(route) = map
                .get("route")
                .or_else(|| map.get("target"))
                .and_then(Value::as_str)
                && let Some(family) = route_family(routes, route)
            {
                out.insert(family);
            }
            for (key, item) in map {
                // Earlier attempts and fallbacks are part of who wrote the output.
                if matches!(key.as_str(), "result" | "current_status" | "results")
                    || item.is_array()
                {
                    collect_families(item, routes, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_families(item, routes, out);
            }
        }
        _ => {}
    }
}

/// Families that produced a recorded run: its manifest reports, status and attempt metadata.
pub fn run_families(state: &Path, run_id: &str, routes: &[Route]) -> Result<BTreeSet<String>> {
    if !runtime::safe_id(run_id) {
        bail!("--author-run 不是合法的运行编号：{run_id}");
    }
    let runs = state.join("runs");
    let exact = runs.join(run_id);
    let dir = if exact.join("manifest.json").is_file() {
        exact
    } else {
        let matches: Vec<PathBuf> = fs::read_dir(&runs)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(run_id))
            .map(|e| e.path())
            .filter(|p| p.join("manifest.json").is_file())
            .collect();
        match matches.as_slice() {
            [one] => one.clone(),
            [] => bail!("--author-run {run_id}：在 {} 找不到该运行", runs.display()),
            _ => bail!(
                "--author-run {run_id} 匹配到 {} 个运行，请给完整编号",
                matches.len()
            ),
        }
    };
    // Only this run: its manifest (reports, status, fallbacks) and attempt metadata.
    let manifest: Value = serde_json::from_slice(&fs::read(dir.join("manifest.json"))?)?;
    if manifest["run_id"]
        .as_str()
        .is_none_or(|id| Some(id) != dir.file_name().and_then(|name| name.to_str()))
    {
        bail!("--author-run {run_id} 与运行清单身份不符");
    }
    let mut families = BTreeSet::new();
    collect_families(&manifest, routes, &mut families);
    if let Some(progress) = manifest["outputs"]["progress"].as_str() {
        let progress = dir.join(progress);
        for child in fs::read_dir(&progress).into_iter().flatten().flatten() {
            if let Ok(bytes) = fs::read(child.path().join("metadata.json"))
                && let Ok(metadata) = serde_json::from_slice::<Value>(&bytes)
            {
                collect_families(&metadata, routes, &mut families);
            }
        }
    }
    if families.is_empty() {
        bail!(
            "--author-run {run_id}：运行记录里没有可识别的通路或家族，无法确定实施方；改用 --exclude-family"
        );
    }
    Ok(families)
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command.current_dir(dir).args(args);
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let out = command.output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Current branch name; detached HEAD or a non-Git directory gives None.
fn branch_of(dir: &Path) -> Option<String> {
    git(dir, &["symbolic-ref", "-q", "--short", "HEAD"])
}

/// The worktree a path belongs to: Git top level when available, else the path itself.
pub fn worktree_of(dir: &Path) -> PathBuf {
    let canonical = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    git(&canonical, &["rev-parse", "--show-toplevel"])
        .and_then(|p| fs::canonicalize(&p).ok())
        .unwrap_or(canonical)
}

/// Families of `delegate implement ROUTE` starts recorded in the ledger for this worktree.
/// When both the record and the worktree name a branch, they must match: a worktree path
/// reused for later work on another branch does not inherit an old implementer.
pub fn ledger_implement_families(
    ledger: &Path,
    worktree: &Path,
    routes: &[Route],
) -> BTreeSet<String> {
    scan_ledger(ledger, worktree, routes).0
}

fn scan_ledger(
    ledger: &Path,
    worktree: &Path,
    routes: &[Route],
) -> (BTreeSet<String>, &'static str) {
    let bytes = match fs::read(ledger) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("⚠ 无法读取实施账本，无法确认评审独立性：{error}");
            return (BTreeSet::new(), "unreadable");
        }
    };
    let branch = branch_of(worktree);
    let mut trees = HashMap::<String, PathBuf>::new();
    let mut families = BTreeSet::new();
    let mut status = "checked";
    for line in bytes
        .split(|&b| b == b'\n')
        .filter(|line| !line.trim_ascii().is_empty())
    {
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            // Keep excluding the authors we can identify on the other lines.
            status = "unreadable";
            continue;
        };
        if !event["event"].is_string() {
            status = "unreadable";
            continue;
        }
        // A custom task label does not change who ran delegate implement.
        if event["event"] != "start" {
            continue;
        }
        let mut words = event["what"].as_str().unwrap_or("").split_whitespace();
        if words.next() != Some("delegate") || words.next() != Some("implement") {
            continue;
        }
        let (Some(route), Some(cwd)) = (words.next(), event["cwd"].as_str()) else {
            status = "unreadable";
            continue;
        };
        let tree = trees
            .entry(cwd.to_owned())
            .or_insert_with(|| worktree_of(Path::new(cwd)));
        if tree != worktree {
            continue;
        }
        let recorded = event["branch"]
            .as_str()
            .filter(|b| !b.is_empty() && *b != "HEAD");
        if let (Some(recorded), Some(current)) = (recorded, branch.as_deref())
            && recorded != current
        {
            continue;
        }
        if let Some(family) = route_family(routes, route) {
            families.insert(family);
        } else if status == "checked" {
            status = "unknown_author";
        }
    }
    if status != "checked" {
        eprintln!("⚠ 实施账本存在无法核对的记录，无法确认评审独立性（{status}）");
    }
    (families, status)
}

/// Build the exclusion for review/verify from flags, an author run and the ledger default.
pub fn resolve(config: &Config, args: &Args) -> Result<FamilyExclusion> {
    let mut result = FamilyExclusion::default();
    let known: BTreeSet<&str> = config.routes.iter().map(|r| r.family.as_str()).collect();
    for family in args.all("exclude-family") {
        for family in family.split(',').map(str::trim).filter(|f| !f.is_empty()) {
            if !known.contains(family) {
                eprintln!("⚠ --exclude-family {family}：没有已配置通路属于该家族");
            }
            result.families.insert(family.to_owned());
        }
    }
    if !result.families.is_empty() {
        result
            .reasons
            .push(format!("--exclude-family {}", result.list().join(",")));
    }
    if let Some(run) = args.get("author-run") {
        let families = run_families(&runtime::state_dir(), run, &config.routes)?;
        result.reasons.push(format!(
            "--author-run {run} 的实施方家族 {}",
            families.iter().cloned().collect::<Vec<_>>().join(",")
        ));
        result.families.extend(families);
    }
    result.ledger_author_exclusion = match (args.get("cwd"), crate::ledger::ledger_file()) {
        (None, _) => "skipped_no_cwd",
        (_, None) => "skipped_ledger_disabled",
        (Some(cwd), Some(ledger)) => {
            let worktree = worktree_of(Path::new(cwd));
            let (families, status) = scan_ledger(&ledger, &worktree, &config.routes);
            if !families.is_empty() {
                let names = families.iter().cloned().collect::<Vec<_>>().join(",");
                if args.has("allow-same-family") {
                    eprintln!(
                        "⚠ 账本显示 {} 由 {names} 家族实施；--allow-same-family 已放开同家族评审",
                        worktree.display()
                    );
                } else {
                    result.reasons.push(format!(
                        "账本显示 {} 由 {names} 家族实施（--allow-same-family 可放开）",
                        worktree.display()
                    ));
                    result.families.extend(families);
                }
            }
            if args.has("allow-same-family") {
                "skipped_allow_same_family"
            } else {
                status
            }
        }
    };
    if !result.families.is_empty() {
        eprintln!(
            "排除模型家族 {}：{}",
            result.list().join(","),
            result.reasons.join("；")
        );
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn routes() -> Vec<Route> {
        serde_json::from_value(json!([
            {"id":"impl-cli","legacy_id":"impl","pool":"p1","family":"openai","label":"x","agentic":true,"cost":"sub","rank":1,"argv":["/bin/true"],"extract":"stdout","default_timeout":5},
            {"id":"other-cli","legacy_id":"other","pool":"p2","family":"kimi","label":"x","agentic":true,"cost":"sub","rank":2,"argv":["/bin/true"],"extract":"stdout","default_timeout":5}
        ]))
        .unwrap()
    }

    #[test]
    fn ledger_default_matches_worktree_and_implement_only() {
        let temp = tempfile::tempdir().unwrap();
        let tree = temp.path().join("tree");
        let other = temp.path().join("other");
        fs::create_dir_all(tree.join("sub")).unwrap();
        fs::create_dir_all(&other).unwrap();
        let ledger = temp.path().join("events.jsonl");
        let lines = [
            json!({"event":"start","what":"delegate implement impl-cli","task_type":"implement","cwd":tree}),
            json!({"event":"start","what":"review","task_type":"review","cwd":tree}),
            json!({"event":"start","what":"delegate implement other-cli","task_type":"implement","cwd":other}),
        ];
        fs::write(
            &ledger,
            lines
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let routes = routes();
        let families = ledger_implement_families(&ledger, &worktree_of(&tree), &routes);
        assert_eq!(families.into_iter().collect::<Vec<_>>(), ["openai"]);
        assert!(
            ledger_implement_families(&ledger, &worktree_of(&tree.join("nope")), &routes)
                .is_empty()
        );
    }

    #[test]
    fn ledger_default_ignores_other_branches_of_a_reused_worktree() {
        let temp = tempfile::tempdir().unwrap();
        let tree = temp.path().join("repo");
        fs::create_dir_all(&tree).unwrap();
        let ok = Command::new("git")
            .current_dir(&tree)
            .args(["init", "-q", "-b", "feature"])
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return; // without git the branch filter cannot apply either
        }
        let ledger = temp.path().join("events.jsonl");
        let lines = [
            json!({"event":"start","what":"delegate implement impl-cli","task_type":"implement","cwd":tree,"branch":"main"}),
            json!({"event":"start","what":"delegate implement other-cli","task_type":"implement","cwd":tree,"branch":"feature"}),
        ];
        fs::write(
            &ledger,
            lines
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let families = ledger_implement_families(&ledger, &worktree_of(&tree), &routes());
        assert_eq!(families.into_iter().collect::<Vec<_>>(), ["kimi"]);
    }

    #[test]
    fn author_run_reads_status_and_falls_back_to_route() {
        let temp = tempfile::tempdir().unwrap();
        let run = temp.path().join("runs/abc-123");
        fs::create_dir_all(&run).unwrap();
        fs::write(
            run.join("manifest.json"),
            json!({"run_id":"abc-123","command":"implement","reports":[],"current_status":{"route":"impl-cli","status":"ok"},"outputs":{}}).to_string(),
        )
        .unwrap();
        let routes = routes();
        let families = run_families(temp.path(), "abc", &routes).unwrap();
        assert_eq!(families.into_iter().collect::<Vec<_>>(), ["openai"]);
        assert!(run_families(temp.path(), "zzz", &routes).is_err());
        assert!(run_families(temp.path(), "../x", &routes).is_err());
    }
}
