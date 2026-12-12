use crate::{
    args::Args,
    cli::UsageError,
    consensus, packet,
    runtime::{self, OutputContext},
};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::LazyLock,
};
use uuid::Uuid;

pub(crate) struct Handoff {
    baseline: Option<Value>,
    prior_fp: BTreeSet<String>,
    cwd: Option<PathBuf>,
    workspace: Option<Value>,
}

fn check_kind(path: &Path, directory: bool) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            } =>
        {
            Ok(())
        }
        Ok(_) => bail!("invalid managed review path: {}", path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}

impl Handoff {
    pub(crate) fn enabled(args: &Args) -> Result<bool> {
        let brief = match args.get("format") {
            None | Some("legacy") => false,
            Some("brief") => true,
            Some(_) => bail!("review --format must be legacy or brief"),
        };
        let enabled = brief || args.has("with-consensus") || args.has("since-run");
        if args.has("prior-fp") && !args.has("since-run") {
            return Err(UsageError("--prior-fp requires --since-run RUN_ID".into()).into());
        }
        if enabled && (!args.has("outdir") || args.has("dry-run")) {
            bail!("review handoff requires --outdir and cannot be used with --dry-run");
        }
        Ok(enabled)
    }

    pub(crate) fn validate_directory(root: &Path) -> Result<()> {
        check_kind(&root.join("runs"), true)?;
        check_kind(&root.join("handoff.json"), false)
    }

    pub(crate) fn prepare(ctx: &OutputContext, args: &Args) -> Result<Self> {
        let root = ctx
            .outdir
            .as_deref()
            .context("review handoff requires --outdir")?;
        Self::validate_directory(root)?;
        let runs = root.join("runs");
        fs::create_dir_all(&runs)
            .with_context(|| format!("create review generations at {}", runs.display()))?;
        let baseline = args
            .get("since-run")
            .map(|id| {
                let id = Uuid::parse_str(id)
                    .context("--since-run requires a full run UUID")?
                    .to_string();
                let generation = format!("runs/{id}");
                let bytes = packet::read_beneath(
                    root,
                    &format!("{generation}/findings.json"),
                    16 * 1024 * 1024,
                )
                .context("read baseline findings in this review outdir")?;
                let manifest: Value = serde_json::from_slice(&packet::read_beneath(
                    root,
                    &format!("{generation}/handoff.json"),
                    16 * 1024 * 1024,
                )?)?;
                if manifest["run_id"] != id
                    || manifest["artifacts"]["findings.json"]["sha256"] != runtime::sha256(&bytes)
                {
                    bail!("baseline findings hash mismatch");
                }
                let value: Value = serde_json::from_slice(&bytes)?;
                if value["schema_version"] != 1
                    || value["run_id"] != id
                    || value["status"] != "complete"
                {
                    bail!("--since-run requires a complete version 1 review generation");
                }
                Ok::<_, anyhow::Error>(value)
            })
            .transpose()?;
        let prior_fp: BTreeSet<_> = args.all("prior-fp").into_iter().collect();
        if let Some(baseline) = &baseline {
            let rows = baseline["rows"]
                .as_array()
                .context("baseline has no findings array")?;
            for id in &prior_fp {
                let mut matches = rows.iter().filter(|row| row["finding_id"] == id.as_str());
                if matches.next().is_none() {
                    bail!("--prior-fp {id} does not identify a located baseline finding");
                }
                if matches.next().is_some() {
                    bail!("--prior-fp {id} is ambiguous in the baseline generation");
                }
            }
        }
        let cwd = args.get("cwd").map(fs::canonicalize).transpose()?;
        let workspace = cwd.as_ref().and_then(|cwd| {
            runtime::workspace_identity(cwd, args.get("source-id"), &ctx.excludes)
                .ok()
                .flatten()
        });
        Ok(Self {
            baseline,
            prior_fp,
            cwd,
            workspace,
        })
    }

    pub(crate) fn validate_reports(
        ctx: &OutputContext,
        routes: impl Iterator<Item = impl AsRef<str>>,
    ) -> Result<()> {
        let root = ctx
            .outdir
            .as_deref()
            .context("review handoff requires --outdir")?;
        for name in routes {
            check_kind(&root.join(format!("{}.md", name.as_ref())), false)?;
            check_kind(
                &root.join(".cache").join(format!("{}.json", name.as_ref())),
                false,
            )?;
        }
        Ok(())
    }

    pub(crate) fn stage(
        self,
        ctx: &OutputContext,
        args: &Args,
        status: &Value,
        results: &[Value],
        evidence_sha256: String,
        dissent_sha256: String,
    ) -> Result<Value> {
        let root = ctx
            .outdir
            .as_ref()
            .context("review handoff requires --outdir")?;
        Self::validate_directory(root)?;
        let run = &ctx.run_id;
        let relative = PathBuf::from("runs").join(run);
        let generation = root.join(&relative);
        let complete = status["status"] == "complete";
        let reports: Vec<_> = results.iter().filter(|row| row["status"] == "ok").collect();
        let outcome = if complete {
            "complete"
        } else if reports.is_empty() {
            "failed"
        } else {
            "partial"
        };
        let mut seats = Vec::new();
        let mut bodies = Vec::new();
        let mut artifacts = Vec::new();
        let mut feedback =
            String::from("id\taccepted\tfalse_positive\tuncertain\tevidence\tscreen_min\n");
        for row in results {
            let mut seat = json!({
                "route": row["route"], "status": row["status"], "attempt_id": row["attempt_id"],
                "cached": row["cached"] == true, "role": row["role"],
                "family":row["family"],"task_type":ctx.task_type,
                "canary_hits":row["canary_hits"],"canary_total":row["canary_total"],
                "evidence_sha256": if row["role"] == "dissent" { &dissent_sha256 } else { &evidence_sha256 },
            });
            if row["status"] == "ok" {
                let provider = row["provider"]
                    .as_str()
                    .context("report provider missing")?;
                let body = row["output"].as_str().context("review report missing")?;
                let file = format!("reports/{provider}.md");
                seat["report"] = json!(relative.join(&file));
                seat["report_sha256"] = json!(runtime::sha256(body.as_bytes()));
                feedback.push_str(&format!("{provider}\t\t\t\t\t\n"));
                bodies.push((provider.to_owned(), body.to_owned()));
                artifacts.push((file, body.to_owned()));
                artifacts.push((format!("reports/{provider}.md.status.json"), serde_json::to_string_pretty(
                    &json!({"run_id":run,"attempt_id":row["attempt_id"],"status":"ok","complete":true,
                        "task_type":ctx.task_type,"card":status["card"],"report_sha256":seat["report_sha256"]})
                )?));
            }
            seats.push(seat);
        }
        let mut files = Vec::new();
        let matching_workspace = self.cwd.as_ref().filter(|cwd| {
            self.workspace.as_ref().is_some_and(|before| {
                before["files_sha256"].is_string()
                    && runtime::workspace_identity_with_files(
                        cwd,
                        args.get("source-id"),
                        &ctx.excludes,
                        &mut files,
                    )
                    .ok()
                    .flatten()
                    .as_ref()
                        == Some(before)
            })
        });
        let source_grounding = if matching_workspace.is_some() {
            "checked"
        } else if self.cwd.is_none() {
            "skipped_no_cwd"
        } else if self
            .workspace
            .as_ref()
            .is_some_and(|before| before["files_sha256"].is_string())
        {
            "skipped_workspace_unstable"
        } else {
            "skipped_no_git_identity"
        };
        // Provider order makes source-order ties independent of completion timing.
        bodies.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        let snapshot = matching_workspace.map(|_| files.as_slice());
        let (mut aligned, sources) =
            consensus::align_with_workspace(&bodies, args, true, snapshot)?;
        let rows = aligned["rows"].as_array_mut().context("findings missing")?;
        annotate_rows(rows, matching_workspace.map(PathBuf::as_path), snapshot);
        for (index, row) in rows.iter_mut().enumerate() {
            row["finding_id"] = json!(format!("{run}:{}", index + 1));
        }
        let located_count = rows.len();
        let reported_routes: BTreeSet<_> = reports
            .iter()
            .filter_map(|row| row["route"].as_str())
            .collect();
        let mut delta = Value::Null;
        if let Some(baseline) = &self.baseline {
            delta = compare_findings(rows, baseline, &self.prior_fp, complete);
            delta["baseline_reported_routes"] = baseline["reported_routes"].clone();
            delta["reported_routes_changed"] = baseline["reported_routes"]
                .as_array()
                .map(|previous| {
                    previous
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<BTreeSet<_>>()
                        != reported_routes
                })
                .into();
            delta["workspace_match_changed"] = baseline["evidence"]["workspace_matched_at_handoff"]
                .as_bool()
                .map(|verified| verified != matching_workspace.is_some())
                .into();
        }
        let unaligned = aligned["unaligned"]
            .as_array_mut()
            .context("unaligned findings missing")?;
        for (index, row) in unaligned.iter_mut().enumerate() {
            row["finding_id"] = json!(format!("{run}:{}", located_count + index + 1));
        }
        let evidence = json!({
            "prompt_sha256": evidence_sha256, "dissent_prompt_sha256": dissent_sha256,
            "workspace": self.workspace, "workspace_matched_at_handoff": matching_workspace.is_some(),
        });
        let findings = json!({
            "schema_version": 1, "anchor_schema": 1, "run_id": run, "status": outcome,
            "evidence": evidence, "reported_routes":reported_routes,
            "rows": aligned["rows"], "unaligned": aligned["unaligned"],
            "delta": delta, "uncovered_prose": aligned["uncovered_prose"],
        });
        let (top, omitted) = brief_findings(findings["rows"].as_array().unwrap(), &sources);
        let unaligned = findings["unaligned"].as_array().unwrap();
        let mut unaligned_preview: Vec<_> = unaligned.iter().collect();
        unaligned_preview.sort_by_key(|row| {
            !row["summary"]
                .as_str()
                .and_then(|summary| summary.strip_prefix('#'))
                .is_some_and(|heading| heading.trim_start_matches('#').starts_with(' '))
        });
        let mut envelope = json!({
            "schema_version": 1, "run_id": run, "status": outcome, "dispatch_status": status["status"],
            "task_type":ctx.task_type,"card":status["card"],"author_run":status["author_run"],
            "excluded_families":status["excluded_families"],
            "target_seats": status["targetSeats"], "complete_seats": reports.len(),
            "generation": relative, "findings": relative.join("findings.json"),
            "disagreements": relative.join("disagreements.md"),
            "verdicts":relative.join("verdicts.tsv"),
            "feedback": relative.join("feedback.tsv"), "feedback_reports": relative.join("reports"),
            "evidence": evidence, "seats": seats,
            "workspace_protections":{
                "source_grounding":source_grounding,
                "ledger_author_exclusion":status["ledger_author_exclusion"],
            },
            "top_findings": top,
            "omitted_findings": omitted,
            "unaligned_count": unaligned.len(),
            "uncovered_prose": findings["uncovered_prose"],
            "top_unaligned": unaligned_preview.iter().take(3).collect::<Vec<_>>(),
        });
        if let Some(delta) = findings["delta"].as_object() {
            envelope["delta_unreported_count"] =
                json!(delta["unreported"].as_array().map_or(0, Vec::len));
            envelope["delta_ambiguous_count"] =
                json!(delta["ambiguous"].as_array().map_or(0, Vec::len));
        }
        artifacts.push((
            "dispatch.json".into(),
            serde_json::to_string_pretty(status)?,
        ));
        artifacts.push((
            "findings.json".into(),
            serde_json::to_string_pretty(&findings)?,
        ));
        artifacts.push(("disagreements.md".into(), consensus::markdown(&aligned)));
        artifacts.push(("feedback.tsv".into(), feedback));
        artifacts.push((
            "verdicts.tsv".into(),
            crate::verdicts::template(&envelope, &findings)?,
        ));
        let staged = root.join("runs").join(format!(".handoff-{run}"));
        fs::DirBuilder::new().mode(0o700).create(&staged)?;
        let write_result = (|| -> Result<()> {
            let files: Vec<_> = artifacts
                .iter()
                .map(|(name, body)| (name.as_str(), body.as_str()))
                .collect();
            envelope["artifacts"] = runtime::write_generation(&staged, &files, |_| Ok(()))?;
            runtime::atomic_json(&staged.join("handoff.json"), &envelope)?;
            fs::rename(&staged, &generation)?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_dir_all(&staged);
        }
        write_result?;
        Ok(envelope)
    }
}

fn brief_findings(rows: &[Value], sources: &[consensus::RowSource]) -> (Vec<Value>, usize) {
    let mut order: Vec<_> = rows.iter().zip(sources).collect();
    order.sort_by_key(|(row, source)| {
        let agreement = match row["kind"].as_str() {
            Some("结论相反") => 0,
            Some("全部提到") => 1,
            Some("多家提到") => 2,
            _ => 3,
        };
        (
            row["ungrounded"] == true,
            agreement,
            !source.titled,
            source.first_seen,
            source.first_citation,
        )
    });
    // Group the preview only. The full index retains each aligned location.
    let mut owners = BTreeMap::<usize, usize>::new();
    let mut groups: Vec<(&Value, Vec<Value>)> = Vec::new();
    for (row, source) in order {
        let mut scopes = source.scopes.iter();
        let owner = scopes.next().and_then(|scope| owners.get(scope));
        // A shared reference is insufficient when another seat contributes a new
        // scope, and every conflicting location needs its own verification.
        if let Some(owner) = owner
            && row["kind"] != "结论相反"
            && scopes.all(|scope| owners.get(scope) == Some(owner))
        {
            groups[*owner].1.push(json!({
                "finding_id": row["finding_id"], "location": row["location"],
                "end_line": row["end_line"],
            }));
        } else {
            let index = groups.len();
            for scope in &source.scopes {
                owners.entry(*scope).or_insert(index);
            }
            groups.push((row, Vec::new()));
        }
    }
    let omitted = groups.len().saturating_sub(8);
    let top = groups
        .into_iter()
        .take(8)
        .map(|(row, extra)| {
            let mut row = row.clone();
            row["extra_locations_count"] = json!(extra.len());
            if !extra.is_empty() {
                row["extra_locations"] = json!(extra);
            }
            row
        })
        .collect();
    (top, omitted)
}

pub(crate) fn print_brief(root: &Path, envelope: &Value) -> Result<()> {
    let location = root.join(
        envelope["generation"]
            .as_str()
            .context("missing generation")?,
    );
    let brief = compact_brief(&location, envelope)?;
    runtime::stdout_line(format_args!("{brief}"))
}

fn compact_brief(location: &Path, envelope: &Value) -> Result<String> {
    let clip = |value: &Value, limit: usize| -> Option<String> {
        Some(value.as_str()?.chars().take(limit).collect())
    };
    let mut findings: Vec<_> = envelope["top_findings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| {
            json!({
                "finding_id":row["finding_id"],"kind":clip(&row["kind"], 16),
                "location":clip(&row["location"], 160), "summary":clip(&row["summary"], 240),
                "ungrounded":row["ungrounded"],"delta_status":clip(&row["delta_status"], 24),
                "extra_locations_count":row["extra_locations_count"],
            })
        })
        .collect();
    let mut omitted = envelope["omitted_findings"].as_u64().unwrap_or_default();
    let unaligned_count = envelope["unaligned_count"].as_u64().unwrap_or_default();
    let uncovered_prose = envelope["uncovered_prose"] == true;
    let mut unaligned: Vec<_> = envelope["top_unaligned"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| json!({"finding_id":row["finding_id"],"seat":clip(&row["seat"], 64),"summary":clip(&row["summary"], 120)}))
        .collect();
    let mut failures: Vec<_> = envelope["seats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|seat| seat["status"] != "ok")
        .map(|seat| json!({"route":seat["route"],"status":seat["status"]}))
        .collect();
    let mut omitted_failures = 0usize;
    let complete_seats = envelope["complete_seats"].as_u64().unwrap_or_default();
    let target_seats = envelope["target_seats"].as_u64().unwrap_or_default();
    let no_located_findings = complete_seats > 0 && findings.is_empty() && omitted == 0;
    let has_failed_seats = !failures.is_empty();
    let delta_unreported = envelope["delta_unreported_count"].as_u64();
    let delta_ambiguous = envelope["delta_ambiguous_count"].as_u64();
    let baseline_needs_attention =
        delta_unreported.unwrap_or_default() > 0 || delta_ambiguous.unwrap_or_default() > 0;
    let mut brief = json!({
        "schema_version": 1, "run_id": envelope["run_id"], "status": envelope["status"],
        "dispatch_status":envelope["dispatch_status"],
        "complete_seats": envelope["complete_seats"], "target_seats": envelope["target_seats"],
        "handoff": location.join("handoff.json"),
        "feedback": "feedback.tsv", "disagreements": "disagreements.md",
        "findings": "findings.json", "reports": (complete_seats > 0).then_some("reports"),
        "unaligned_count": unaligned_count,
    });
    if let Some(protections) = envelope.get("workspace_protections") {
        brief["workspace_protections"] = protections.clone();
    }
    if delta_unreported.is_some() || delta_ambiguous.is_some() {
        brief["delta_unreported_count"] = json!(delta_unreported.unwrap_or_default());
        brief["delta_ambiguous_count"] = json!(delta_ambiguous.unwrap_or_default());
    }
    loop {
        let reasons: Vec<_> = [
            (omitted > 0, "omitted_findings"),
            (unaligned_count > 0, "unaligned_findings"),
            (uncovered_prose, "uncovered_prose"),
            (complete_seats < target_seats, "incomplete_seats"),
            (has_failed_seats, "failed_seats"),
            (no_located_findings, "no_located_findings"),
            (baseline_needs_attention, "baseline_delta_attention"),
        ]
        .into_iter()
        .filter_map(|(applies, reason)| applies.then_some(reason))
        .collect();
        brief["top_findings"] = json!(findings);
        brief["omitted_findings"] = json!(omitted);
        brief["top_unaligned"] = json!(unaligned);
        brief["omitted_unaligned"] = json!(unaligned_count.saturating_sub(unaligned.len() as u64));
        brief["read_full_recommended"] = json!(!reasons.is_empty());
        brief["read_full_reasons"] = json!(reasons);
        brief["failed_seats"] = json!(failures);
        brief["omitted_failed_seats"] = json!(omitted_failures);
        let text = serde_json::to_string(&brief)?;
        if text.len() < 4096 {
            return Ok(text);
        }
        if unaligned.pop().is_some() {
            continue;
        }
        if failures.len() <= 4 && findings.pop().is_some() {
            omitted += 1;
        } else if failures.pop().is_some() {
            omitted_failures += 1;
        } else {
            bail!("handoff path too long for brief output");
        }
    }
}

enum Source {
    Text(String),
    Missing,
    Unavailable,
}
impl Source {
    fn load(cwd: &Path, path: &str, files: Option<&[(String, String)]>) -> Self {
        if packet::validate_relative(path).is_err()
            || packet::exclusion_reason(Path::new(path)).is_some()
        {
            return Self::Unavailable;
        }
        let mut expected = None;
        if let Some(files) = files {
            let Ok(i) = files.binary_search_by(|(name, _)| name.as_str().cmp(path)) else {
                return Self::Missing;
            };
            if !path.contains('/')
                && files
                    .iter()
                    .any(|(other, _)| other != path && Path::new(other).ends_with(path))
            {
                return Self::Unavailable;
            }
            expected = Some(&files[i].1);
        }
        match packet::read_beneath(cwd, path, packet::MAX_FILE_BYTES) {
            Ok(bytes) if expected.is_some_and(|sha| runtime::sha256(&bytes) != *sha) => {
                Self::Unavailable
            }
            Ok(bytes) => String::from_utf8(bytes).map_or(Self::Unavailable, Self::Text),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
            {
                Self::Missing
            }
            Err(_) => Self::Unavailable,
        }
    }
}

struct Location<'a> {
    path: &'a str,
    start: Option<usize>,
    end: Option<usize>,
}

impl<'a> Location<'a> {
    fn from_row(row: &'a Value) -> Self {
        let location = row["location"].as_str().unwrap_or_default();
        let Some((path, line)) = location.rsplit_once(':') else {
            return Self {
                path: location,
                start: None,
                end: None,
            };
        };
        let (first, last) = line.split_once(['-', '–']).unwrap_or((line, line));
        let start = first.trim_start_matches('L').parse().unwrap_or(0);
        let end = row["end_line"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or_else(|| last.trim_start_matches('L').parse().unwrap_or(0));
        Self {
            path,
            start: Some(start),
            end: Some(end),
        }
    }
}

fn annotate_rows(rows: &mut [Value], cwd: Option<&Path>, files: Option<&[(String, String)]>) {
    let mut last: Option<(String, Source)> = None;
    for row in rows {
        let Location { path, start, end } = Location::from_row(row);
        let (anchor, grounded) = if let Some(cwd) = cwd {
            if last.as_ref().is_none_or(|(previous, _)| previous != path) {
                last = Some((path.to_owned(), Source::load(cwd, path, files)));
            }
            match &last.as_ref().unwrap().1 {
                Source::Text(text) => match (start, end) {
                    (Some(start), Some(end))
                        if start > 0 && end >= start && end <= text.lines().count() =>
                    {
                        let span = text
                            .lines()
                            .skip(start - 1)
                            .take(end - start + 1)
                            .map(str::trim)
                            .collect::<Vec<_>>()
                            .join("\n");
                        (Some(runtime::sha256(span.as_bytes())), Some(true))
                    }
                    (None, None) => (None, Some(true)),
                    _ => (None, Some(false)),
                },
                Source::Missing => (None, Some(false)),
                Source::Unavailable => (None, None),
            }
        } else {
            (None, None)
        };
        let path = json!(path);
        row["ungrounded"] = json!(grounded.map(|valid| !valid));
        row["path"] = path;
        row["start_line"] = json!(start);
        row["source_span_sha256"] = json!(anchor);
        row["match_basis"] = json!(if row["source_span_sha256"].is_string() {
            "source_line_and_summary"
        } else {
            "location_and_summary"
        });
    }
}

struct Candidate<'a> {
    row: &'a Value,
    location: Location<'a>,
    terms: BTreeSet<String>,
}
static SUMMARY_TERMS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"(?P<han>\p{Han}+)|(?P<word>[\p{L}\p{N}--\p{Han}]+)").unwrap()
});

fn different_source_spans(current: &Value, previous: &Value) -> bool {
    matches!(
        (current["source_span_sha256"].as_str(), previous["source_span_sha256"].as_str()),
        (Some(a), Some(b)) if a != b
    )
}

impl<'a> Candidate<'a> {
    fn new(row: &'a Value) -> Self {
        let text =
            crate::canary::LOCATIONS.replace_all(row["summary"].as_str().unwrap_or_default(), "");
        let mut terms = BTreeSet::new();
        for token in SUMMARY_TERMS.captures_iter(&text) {
            if let Some(han) = token.name("han") {
                let chars = han.as_str().chars();
                terms.extend(
                    chars
                        .clone()
                        .zip(chars.skip(1))
                        .map(|(a, b)| String::from_iter([a, b])),
                );
            } else if let Some(word) = token.name("word") {
                let word = word.as_str().to_lowercase();
                if word.chars().count() > 1
                    && !matches!(
                        word.as_str(),
                        "confirmed" | "refuted" | "unclear" | "the" | "is" | "at" | "in"
                    )
                {
                    terms.insert(word);
                }
            }
        }
        Self {
            row,
            location: Location::from_row(row),
            terms,
        }
    }

    fn strength(&self, old: &Self) -> u8 {
        if self.location.path != old.location.path || self.location.path.is_empty() {
            return 0;
        }
        let anchor = self.row["source_span_sha256"].as_str();
        let old_anchor = old.row["source_span_sha256"].as_str();
        let shared = self.terms.intersection(&old.terms).count();
        let similar = (!self.terms.is_empty() && self.terms == old.terms)
            || (shared >= 2 && shared * 3 >= self.terms.len() + old.terms.len() - shared);
        let changed_anchor = different_source_spans(self.row, old.row);
        if anchor.is_some()
            && anchor == old_anchor
            && (self.location.start == old.location.start || similar)
        {
            return 3;
        }
        match (self.location.start, old.location.start) {
            (Some(a), Some(b)) if a > 0 && b > 0 && a.abs_diff(b) <= 3 && similar => 2,
            (Some(a), Some(b)) if a > 0 && a == b && !changed_anchor => 1,
            (None, None) if similar => 2,
            _ => 0,
        }
    }
}

// A weaker suggestion is useful only when it is the unique best candidate on both sides.
fn unique_best(scores: impl Iterator<Item = (usize, u8)>) -> Option<(usize, u8)> {
    let mut best = None;
    let mut tied = false;
    for (index, score) in scores.filter(|(_, score)| *score > 0) {
        match best {
            Some((_, previous)) if score < previous => {}
            Some((_, previous)) if score == previous => tied = true,
            _ => {
                best = Some((index, score));
                tied = false;
            }
        }
    }
    best.filter(|_| !tied)
}

fn compare_findings(
    rows: &mut [Value],
    baseline: &Value,
    prior_fp: &BTreeSet<String>,
    complete: bool,
) -> Value {
    let previous: Vec<_> = baseline["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(Candidate::new)
        .collect();
    let mut possible = BTreeSet::new();
    let matches = {
        let current: Vec<_> = rows.iter().map(Candidate::new).collect();
        current
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let (old_index, strength) =
                    unique_best(previous.iter().enumerate().map(|(i, old)| {
                        let strength = row.strength(old);
                        if strength > 0 {
                            possible.insert(i);
                        }
                        (i, strength)
                    }))?;
                let old = &previous[old_index];
                let (back, _) = unique_best(
                    current
                        .iter()
                        .enumerate()
                        .map(|(i, other)| (i, other.strength(old))),
                )?;
                (index == back).then_some((index, old_index, strength))
            })
            .collect::<Vec<_>>()
    };
    let mut repeated = BTreeSet::new();
    for (index, old_index, strength) in matches {
        repeated.insert(old_index);
        let old_id = &previous[old_index].row["finding_id"];
        rows[index]["matched_baseline_id"] = old_id.clone();
        rows[index]["match_strength"] = json!(match strength {
            3 => "source_span",
            2 => "nearby_terms",
            _ => "exact_location",
        });
        rows[index]["delta_status"] = json!(if strength == 1 {
            "同位置有基线发现，待核对"
        } else if old_id.as_str().is_some_and(|id| prior_fp.contains(id)) {
            if different_source_spans(&rows[index], previous[old_index].row) {
                "源码片段已改动，历史误报需重新核对"
            } else {
                "曾判误报，待核对"
            }
        } else {
            "本轮再次报告"
        });
    }
    let mut unreported = Vec::new();
    let mut ambiguous = Vec::new();
    if complete {
        for (index, old) in previous
            .iter()
            .enumerate()
            .filter(|(i, _)| !repeated.contains(i))
        {
            let row = old.row;
            let mut entry = json!({"finding_id":row["finding_id"],"location":row["location"],"summary":row["summary"]});
            if possible.contains(&index) {
                entry["status"] = json!("存在多个可能对应的发现，待核对");
                ambiguous.push(entry);
            } else {
                entry["status"] = json!("本轮未重报（需区分已修与漏报）");
                unreported.push(entry);
            }
        }
    }
    json!({"baseline_run":baseline["run_id"],"baseline_evidence":baseline["evidence"],
        "complete":complete,"unreported":unreported,"ambiguous":ambiguous})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_grounding_requires_a_matching_snapshot_and_safe_path() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("allowed.rs"), "after").unwrap();
        fs::write(temp.path().join("ignored.rs"), "ignored").unwrap();
        std::os::unix::fs::symlink("allowed.rs", temp.path().join("link.rs")).unwrap();
        let files = [
            ("allowed.rs".to_owned(), runtime::sha256(b"before")),
            ("link.rs".to_owned(), runtime::sha256(b"after")),
        ];
        let mut rows = [
            json!({"location":"allowed.rs:1"}),
            json!({"location":"ignored.rs:1"}),
            json!({"location":"link.rs:1"}),
        ];
        annotate_rows(&mut rows, Some(temp.path()), Some(&files));
        assert!(
            rows.iter()
                .all(|row| row["source_span_sha256"].is_null() && row["ungrounded"] != false)
        );
    }

    #[test]
    fn distinguish_invalid_locations_from_unchecked_sources() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.rs"), "line one\nline two\n").unwrap();
        fs::write(
            temp.path().join("big.rs"),
            vec![b'a'; packet::MAX_FILE_BYTES + 1],
        )
        .unwrap();
        let mut rows = [
            json!({"location":"a.rs:2"}),
            json!({"location":"a.rs:3"}),
            json!({"location":"a.rs:1","end_line":3}),
            json!({"location":"missing.rs:1"}),
            json!({"location":"big.rs:1"}),
            json!({"location":"../outside.rs:1"}),
        ];
        annotate_rows(&mut rows, Some(temp.path()), None);
        assert_eq!(rows[0]["ungrounded"], false);
        assert_eq!(rows[1]["ungrounded"], true);
        assert_eq!(rows[2]["ungrounded"], true);
        assert_eq!(rows[3]["ungrounded"], true);
        assert_eq!(rows[4]["ungrounded"], Value::Null);
        assert_eq!(rows[5]["ungrounded"], Value::Null);
    }

    #[test]
    fn file_scope_ranges_and_long_brief_rows_keep_their_meaning() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("a.rs"), "one\ntwo\nthree\n").unwrap();
        let (report, _) = consensus::align_reports(
            &[("stub".into(), "## CONFIRMED `a.rs` whole file\n".into())],
            &Args::default(),
            true,
        )
        .unwrap();
        assert_eq!(report["rows"][0]["location"], "a.rs");
        let mut rows = [
            report["rows"][0].clone(),
            json!({"location":"a.rs:1-3","summary":"发现".repeat(2500)}),
            json!({"location":"a.rs:1-999","summary":"range invalid"}),
            json!({"location":"missing.rs","summary":"file missing"}),
        ];
        annotate_rows(&mut rows, Some(temp.path()), None);
        assert_eq!(rows[0]["ungrounded"], false);
        assert_eq!(rows[1]["ungrounded"], false);
        assert_eq!(rows[2]["ungrounded"], true);
        assert_eq!(rows[3]["ungrounded"], true);
        rows.swap(0, 1);
        let brief = compact_brief(
            temp.path(),
            &json!({"top_findings":rows,
            "dispatch_status":"incomplete","seats":[{"route":"stub","status":"quota"}]}),
        )
        .unwrap();
        assert!(brief.len() < 4096);
        let brief: Value = serde_json::from_str(&brief).unwrap();
        assert_eq!(brief["top_findings"].as_array().unwrap().len(), 4);
        assert_eq!(brief["failed_seats"][0]["status"], "quota");
    }

    #[test]
    fn brief_keeps_titled_findings_in_source_order_and_groups_extra_locations() {
        let reports = [(
            "reviewer".into(),
            r#"
试验示例：src/a.rs:1 假设无问题。

### 1. [P0 · 确认缺陷] 同位置的新问题被误贴历史误报

1. 示例一处为 src/z.rs:40。
2. 曾判误报的例子也可在 src/b.rs:6 观察。
补充证据：src/m.rs:70。

#### 确认附加说明

另一处源码证据为 src/z.rs:70。

### 2. [P1 · 确认缺陷] 同一文件相邻处是独立问题

证据：src/z.rs:41。

### 3. [P2 · 待验证风险] 暂时没有定位
"#
            .into(),
        )];
        let (index, sources) = consensus::align_reports(&reports, &Args::default(), true).unwrap();
        let rows = index["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(
            index["unaligned"][0]["summary"],
            "### 3. [P2 · 待验证风险] 暂时没有定位"
        );
        let (top, omitted) = brief_findings(rows, &sources);
        assert_eq!(omitted, 0);
        assert_eq!(top.len(), 3);
        assert_eq!(top[0]["location"], "src/z.rs:40");
        assert_eq!(
            top[0]["summary"],
            "### 1. [P0 · 确认缺陷] 同位置的新问题被误贴历史误报"
        );
        assert_eq!(top[0]["verdicts"]["reviewer"], true);
        assert_eq!(top[0]["extra_locations_count"], 3);
        assert_eq!(top[0]["extra_locations"][0]["location"], "src/b.rs:6");
        assert_eq!(top[1]["location"], "src/z.rs:41");
        assert_eq!(top[1]["extra_locations_count"], 0);
        assert_eq!(top[2]["location"], "src/a.rs:1");
    }

    #[test]
    fn brief_ranks_agreement_without_reordering_the_legacy_consensus() {
        let reports = [
            (
                "first".into(),
                "## CONFIRMED src/a.rs:2 single\n\n## CONFIRMED src/z.rs:10 common\n\n## CONFIRMED src/m.rs:4 disputed\n\n## CONFIRMED src/y.rs:5 two seats\n"
                    .into(),
            ),
            (
                "second".into(),
                "## CONFIRMED src/z.rs:10 common\n\n## REFUTED src/m.rs:4 disputed\n\n## CONFIRMED src/y.rs:5 two seats\n"
                    .into(),
            ),
            ("third".into(), "## CONFIRMED src/z.rs:10 common\n".into()),
        ];
        let (legacy, _) = consensus::align_reports(&reports, &Args::default(), false).unwrap();
        assert_eq!(legacy["rows"][1]["location"], "src/a.rs:2");
        let (index, sources) = consensus::align_reports(&reports, &Args::default(), true).unwrap();
        let (top, omitted) = brief_findings(index["rows"].as_array().unwrap(), &sources);
        assert_eq!(omitted, 0);
        let locations: Vec<_> = top
            .iter()
            .map(|row| row["location"].as_str().unwrap())
            .collect();
        assert_eq!(
            locations,
            ["src/m.rs:4", "src/z.rs:10", "src/y.rs:5", "src/a.rs:2"]
        );
    }

    #[test]
    fn brief_preserves_independent_seat_scopes_and_every_conflict() {
        let first = (
            "seat-a".into(),
            "## CONFIRMED 两处缺少校验，见 src/auth.rs:10 和 src/pay.rs:20".into(),
        );
        for (second_body, kind) in [
            (
                "## CONFIRMED src/auth.rs:10 权限检查\n\n## CONFIRMED src/pay.rs:20 资金检查",
                "全部提到",
            ),
            (
                "## REFUTED src/auth.rs:10 已拦截\n\n## REFUTED src/pay.rs:20 幂等重入",
                "结论相反",
            ),
            (
                "## REFUTED 两处都有保护，见 src/auth.rs:10 和 src/pay.rs:20",
                "结论相反",
            ),
        ] {
            let (index, sources) = consensus::align_reports(
                &[first.clone(), ("seat-b".into(), second_body.into())],
                &Args::default(),
                true,
            )
            .unwrap();
            let (top, omitted) = brief_findings(index["rows"].as_array().unwrap(), &sources);
            assert_eq!(omitted, 0);
            assert_eq!(top.len(), 2);
            assert_eq!(top[0]["location"], "src/auth.rs:10");
            assert_eq!(top[1]["location"], "src/pay.rs:20");
            assert!(top.iter().all(|row| row["kind"] == kind));
        }
    }

    #[test]
    fn handoff_keeps_unrelated_file_references_and_ambiguous_colocated_findings_separate() {
        let file_reports = [
            (
                "first".into(),
                "## CONFIRMED `src/config.rs` drops an option".into(),
            ),
            (
                "second".into(),
                "## REFUTED `src/config.rs` verifies a checksum".into(),
            ),
        ];
        let (index, _) = consensus::align_reports(&file_reports, &Args::default(), true).unwrap();
        let rows = index["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row["anchors"].as_array().unwrap().len() == 1)
        );

        let mut reports = [
            ("first".into(), "### [P1] transaction recovery\n\nsrc/logic.rs:7\n\n### [P1] result filter\n\nsrc/logic.rs:7".into()),
            ("second".into(), "## REFUTED src/logic.rs:7 result filter".into()),
        ];
        for _ in 0..2 {
            let (index, _) = consensus::align_reports(&reports, &Args::default(), true).unwrap();
            let rows = index["rows"].as_array().unwrap();
            assert_eq!(rows.len(), 3);
            assert!(
                rows.iter()
                    .all(|row| row["anchors"].as_array().unwrap().len() == 1)
            );
            assert_eq!(index["pending_verification"], json!([]));
            reports.swap(0, 1);
        }
    }

    #[test]
    fn severity_headings_keep_table_evidence_and_conflict_with_refutations() {
        for heading in [
            "[P0]",
            "[P0 - 确认缺陷]",
            "[P0: 缺陷]",
            "P0:",
            "[Critical]",
            "[High]",
            "[Blocker]",
        ] {
            let (index, _) = consensus::align_reports(
                &[
                    (
                        "first".into(),
                        format!(
                            "### 1. {heading} 权限检查缺失\n\n| 现象 | 记录 |\n| --- | --- |\n| 备注 | 上轮曾误报 |\n\n证据：src/auth.rs:10"
                        ),
                    ),
                    ("second".into(), "### [REFUTED] src/auth.rs:10 已有拦截".into()),
                ],
                &Args::default(),
                true,
            )
            .unwrap();
            assert_eq!(index["unaligned"], json!([]), "{heading}");
            assert_eq!(index["rows"][0]["kind"], "结论相反", "{heading}");
            assert_eq!(index["rows"][0]["verdicts"]["first"], true, "{heading}");
            assert_eq!(
                index["rows"][0]["summary"],
                format!("### 1. {heading} 权限检查缺失")
            );
        }
        assert_eq!(
            crate::canary::review_heading_verdict("### [P0] 历史问题\n\n**判定**：REFUTED", "[P0]"),
            Some(false)
        );
        assert_eq!(
            crate::canary::review_heading_verdict("### [P0] 待验证", "[P0]"),
            None
        );
    }

    #[test]
    fn loose_numbered_notes_do_not_inherit_a_later_sections_citations() {
        let (index, _) = consensus::align_reports(
            &[(
                "first".into(),
                "3. 已确认家族过滤组合，需单独检查。\n\n4. 未实测项。\n\n* **引用格式**：例子 src/a.rs:10。".into(),
            )],
            &Args::default(),
            true,
        )
        .unwrap();
        assert_eq!(
            index["unaligned"][0]["summary"],
            "3. 已确认家族过滤组合，需单独检查。"
        );
        let row = &index["rows"][0];
        assert_eq!(row["location"], "src/a.rs:10");
        assert_eq!(row["summary"], "* **引用格式**：例子 src/a.rs:10。");
    }

    #[test]
    fn brief_keeps_coverage_signals_when_its_budget_hides_rows() {
        let rows: Vec<_> = (1..=8)
            .map(|line| {
                json!({"location":format!("src/core.rs:{line}"),"summary":"关键缺陷，需阅读证据。".repeat(40)})
            })
            .collect();
        let unaligned = json!([
            {"seat":"reviewer","summary":"需要阅读全文。".repeat(40)},
            {"seat":"reviewer","summary":"未定位的第二条发现"}
        ]);
        let envelope = json!({
            "complete_seats":1,"target_seats":2,"top_findings":rows,
            "omitted_findings":1,"unaligned_count":4,"top_unaligned":unaligned,
            "delta_unreported_count":1,"delta_ambiguous_count":2,
            "seats":[{"route":"reviewer","status":"ok"},{"route":"second","status":"quota"}]
        });
        let output = compact_brief(Path::new("out/runs/example"), &envelope).unwrap();
        assert!(output.len() < 4096);
        let brief: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(brief["unaligned_count"], 4);
        assert_eq!(brief["top_unaligned"], json!([]));
        assert_eq!(brief["omitted_unaligned"], 4);
        assert_eq!(brief["delta_unreported_count"], 1);
        assert_eq!(brief["delta_ambiguous_count"], 2);
        assert_eq!(brief["read_full_recommended"], true);
        assert_eq!(
            brief["read_full_reasons"],
            json!([
                "omitted_findings",
                "unaligned_findings",
                "incomplete_seats",
                "failed_seats",
                "baseline_delta_attention"
            ])
        );
        let visible = brief["top_findings"].as_array().unwrap().len() as u64;
        assert!(visible < 8);
        assert_eq!(visible + brief["omitted_findings"].as_u64().unwrap(), 9);
        assert_eq!(brief["findings"], "findings.json");
        assert_eq!(brief["reports"], "reports");
    }

    #[test]
    fn brief_recommends_reading_reports_when_no_findings_were_extracted() {
        let output = compact_brief(
            Path::new("out/runs/example"),
            &json!({"complete_seats":1,"target_seats":1}),
        )
        .unwrap();
        let brief: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(brief["read_full_recommended"], true);
        assert_eq!(brief["read_full_reasons"], json!(["no_located_findings"]));
    }

    #[test]
    fn brief_rejects_an_oversized_path_after_exhausting_removable_fields() {
        let path = PathBuf::from("长".repeat(2000));
        let result = compact_brief(&path, &json!({"target_seats":1,"complete_seats":0}));
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("handoff path too long")
        );
    }

    #[test]
    fn ambiguous_candidates_do_not_inherit_a_baseline_verdict() {
        let baseline = json!({"rows":[
            {"finding_id":"prior","location":"a.rs:5","summary":"session lock lost during transaction"}
        ]});
        let mut rows = [
            json!({"location":"a.rs:4","summary":"session lock lost during update"}),
            json!({"location":"a.rs:6","summary":"session lock lost during append"}),
        ];
        let delta = compare_findings(
            &mut rows,
            &baseline,
            &BTreeSet::from(["prior".to_owned()]),
            true,
        );
        assert!(rows.iter().all(|row| row["delta_status"].is_null()));
        assert_eq!(delta["ambiguous"][0]["finding_id"], "prior");
        assert_eq!(delta["unreported"], json!([]));
        let brief = compact_brief(
            Path::new("out/runs/example"),
            &json!({
                "complete_seats":1,"target_seats":1,"top_findings":rows,
                "delta_unreported_count":0,
                "delta_ambiguous_count":delta["ambiguous"].as_array().unwrap().len()
            }),
        )
        .unwrap();
        let brief: Value = serde_json::from_str(&brief).unwrap();
        assert_eq!(brief["delta_ambiguous_count"], 1);
        assert_eq!(brief["read_full_recommended"], true);
        assert_eq!(
            brief["read_full_reasons"],
            json!(["baseline_delta_attention"])
        );
    }

    #[test]
    fn changed_code_at_the_same_location_does_not_inherit_prior_verdict() {
        let baseline = json!({"rows":[{"finding_id":"old","location":"a.rs:42",
            "source_span_sha256":"old-hash","summary":"缺少输入长度校验"}]});
        let mut rows = [
            json!({"location":"a.rs:42","source_span_sha256":"new-hash","summary":"竞争窗口重复写入"}),
        ];
        let delta = compare_findings(
            &mut rows,
            &baseline,
            &BTreeSet::from(["old".to_owned()]),
            true,
        );
        assert!(rows[0]["match_strength"].is_null());
        assert!(rows[0]["delta_status"].is_null());
        assert_eq!(delta["unreported"][0]["finding_id"], "old");
    }

    #[test]
    fn nearby_match_discloses_source_change_before_referencing_prior_verdict() {
        let baseline = json!({"rows":[{
            "finding_id":"old","location":"a.rs:42","source_span_sha256":"old-hash",
            "summary":"未校验输入长度导致越界"
        }]});
        let mut rows = [json!({
            "location":"a.rs:44","source_span_sha256":"new-hash","summary":"未检查输入长度导致越界"
        })];
        compare_findings(
            &mut rows,
            &baseline,
            &BTreeSet::from(["old".to_owned()]),
            true,
        );
        assert_eq!(rows[0]["match_strength"], "nearby_terms");
        assert_eq!(rows[0]["matched_baseline_id"], "old");
        assert_eq!(
            rows[0]["delta_status"],
            "源码片段已改动，历史误报需重新核对"
        );
    }

    #[test]
    fn chinese_summaries_match_without_spaces_across_file_and_moved_line_references() {
        let baseline = json!({"rows":[
            {"finding_id":"file","location":"src/file.rs","summary":"未校验空指针导致崩溃"},
            {"finding_id":"line","location":"src/line.rs:42","source_span_sha256":"same-span","summary":"未校验空指针导致崩溃"},
            {"finding_id":"nearby","location":"src/nearby.rs:42","summary":"未校验空指针导致崩溃"}
        ]});
        let mut rows = [
            json!({"location":"src/file.rs","summary":"未校验空指针导致崩溃"}),
            json!({"location":"src/line.rs:44","source_span_sha256":"same-span","summary":"未检查空指针导致崩溃"}),
            json!({"location":"src/nearby.rs:44","summary":"未检查空指针导致崩溃"}),
        ];
        compare_findings(
            &mut rows,
            &baseline,
            &BTreeSet::from(["file".to_owned()]),
            true,
        );
        assert_eq!(rows[0]["match_strength"], "nearby_terms");
        assert_eq!(rows[0]["delta_status"], "曾判误报，待核对");
        assert_eq!(rows[1]["match_strength"], "source_span");
        assert_eq!(rows[2]["match_strength"], "nearby_terms");
    }

    #[test]
    fn code_and_version_tokens_are_not_file_references() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("src")).unwrap();
        fs::write(temp.path().join("src/a.rs"), "fixture").unwrap();
        fs::create_dir(temp.path().join("docker")).unwrap();
        fs::write(temp.path().join("docker/Dockerfile"), "fixture").unwrap();
        let (report, _) = consensus::align_reports(&[
            ("first".into(),"## CONFIRMED `ctx.save_status` and `v0.2` and `obj.run()` skip check\n\n## CONFIRMED `stdout/stderr` and `application/json` issue\n\n## CONFIRMED `./src/a.rs` missing guard\n\n## CONFIRMED `docker/Dockerfile` issue\n".into()),
            ("second".into(),"## CONFIRMED `src\\a.rs` guard absent\n".into()),
        ], &Args::default(),true).unwrap();
        let mut rows = report["rows"].as_array().unwrap().clone();
        assert_eq!(report["unaligned"].as_array().unwrap().len(), 2);
        assert_eq!(rows.len(), 3);
        annotate_rows(&mut rows, Some(temp.path()), None);
        assert_eq!(rows[0]["location"], "docker/Dockerfile");
        assert_eq!(rows[0]["ungrounded"], false);
        assert_eq!(rows[1]["location"], "src/a.rs");
        assert_eq!(rows[1]["seats"], json!(["first"]));
        assert_eq!(rows[1]["ungrounded"], false);
        assert_eq!(rows[2]["location"], "src/a.rs");
        assert_eq!(rows[2]["seats"], json!(["second"]));
        assert_eq!(rows[2]["ungrounded"], false);
    }
}
