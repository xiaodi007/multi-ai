//! Read evidence directly from one published review generation.
use crate::{args::Args, cli::UsageError, consensus::ReportAnchor, packet, runtime};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;
const MIN_EXCERPT_BYTES: usize = 64;
const INVALID_GENERATION: ReadError = ReadError("INVALID_GENERATION");
const INVALID_ANCHOR: ReadError = ReadError("INVALID_ANCHOR_SPAN");
const REPORT_MISMATCH: ReadError = ReadError("REPORT_HASH_MISMATCH");
const BUDGET_TOO_SMALL: ReadError = ReadError("OUTPUT_BUDGET_TOO_SMALL");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReadError(&'static str);

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for ReadError {}

struct Excerpt<'a> {
    anchor: &'a ReportAnchor<'a>,
    report: &'a str,
    text: &'a str,
}

pub(crate) fn command(args: &Args) -> Result<i32> {
    let [verb, path] = args.positional.as_slice() else {
        return Err(UsageError("handoff show requires a generation handoff.json".into()).into());
    };
    if verb != "show" {
        return Err(UsageError("handoff only supports show".into()).into());
    }
    if args.values.get("finding").is_some_and(|ids| ids.len() > 1) {
        return Err(UsageError("handoff show accepts exactly one --finding".into()).into());
    }
    let finding = args
        .get("finding")
        .filter(|id| !id.is_empty())
        .context(UsageError("handoff show requires --finding ID".into()))?;
    let max_bytes: usize = match args.get("max-bytes") {
        Some(value) => value
            .parse()
            .ok()
            .filter(|max| (512..=16_384).contains(max))
            .context(UsageError(
                "--max-bytes must be an integer from 512 to 16384".into(),
            ))?,
        None => 1536,
    };
    match show(Path::new(path), finding, max_bytes) {
        Ok(output) => {
            runtime::stdout_line(format_args!("{output}"))?;
            Ok(0)
        }
        Err(error) => {
            let reason = error
                .downcast_ref::<ReadError>()
                .copied()
                .unwrap_or(INVALID_GENERATION);
            let mut output = json!({"schema_version":1,"ok":false,"error":{"code":reason.0}});
            if matches!(reason.0, "ANCHORS_UNAVAILABLE" | "AMBIGUOUS_FINDING_ID") {
                output["reports"] = json!("reports");
            }
            eprintln!("handoff show: {error:#}");
            runtime::stdout_line(format_args!("{output}"))?;
            Ok(1)
        }
    }
}

fn generation_at(path: &Path) -> Result<(&Path, &str)> {
    let directory = path.parent().context(INVALID_GENERATION)?;
    let runs = directory.parent().context(INVALID_GENERATION)?;
    let run = directory
        .file_name()
        .and_then(|name| name.to_str())
        .context(INVALID_GENERATION)?;
    if path.file_name().is_none_or(|name| name != "handoff.json")
        || runs.file_name().is_none_or(|name| name != "runs")
        || !Uuid::parse_str(run).is_ok_and(|id| id.to_string() == run)
    {
        return Err(INVALID_GENERATION)
            .context("use the specific runs/RUN_UUID/handoff.json, including for partial reviews");
    }
    let root = runs
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok((root, run))
}

fn artifact(
    root: &Path,
    generation: &str,
    manifest: &Value,
    name: &str,
    max: usize,
    mismatch: ReadError,
) -> Result<Vec<u8>> {
    let bytes = packet::read_beneath(root, &format!("{generation}/{name}"), max)
        .context(ReadError("ARTIFACT_UNAVAILABLE"))?;
    if manifest["artifacts"][name]["sha256"] != runtime::sha256(&bytes) {
        return Err(mismatch).with_context(|| format!("hash mismatch for {name}"));
    }
    Ok(bytes)
}

pub(crate) struct Generation {
    pub root: PathBuf,
    pub manifest: Value,
    pub entries: Value,
    pub digest: String,
}

pub(crate) fn load_generation(path: &Path) -> Result<Generation> {
    let (root, run) = generation_at(path)?;
    // The caller chooses the output directory. Keep everything below it fd-relative.
    let root = fs::canonicalize(root).context(INVALID_GENERATION)?;
    let generation = format!("runs/{run}");
    let bytes = packet::read_beneath(
        &root,
        &format!("{generation}/handoff.json"),
        MAX_ARTIFACT_BYTES,
    )
    .context(INVALID_GENERATION)?;
    let manifest: Value = serde_json::from_slice(&bytes).context(INVALID_GENERATION)?;
    let status = manifest["status"]
        .as_str()
        .filter(|status| ["complete", "partial", "failed"].contains(status))
        .context(INVALID_GENERATION)?;
    if manifest["schema_version"] != 1
        || manifest["run_id"] != run
        || manifest["generation"] != generation
    {
        bail!(INVALID_GENERATION);
    }
    let entries: Value = serde_json::from_slice(&artifact(
        &root,
        &generation,
        &manifest,
        "findings.json",
        MAX_ARTIFACT_BYTES,
        ReadError("ARTIFACT_HASH_MISMATCH"),
    )?)
    .context(INVALID_GENERATION)?;
    if entries["schema_version"] != 1 || entries["run_id"] != run || entries["status"] != status {
        bail!(INVALID_GENERATION);
    }
    Ok(Generation {
        root,
        manifest,
        entries,
        digest: runtime::sha256(&bytes),
    })
}

fn show(path: &Path, finding: &str, max_bytes: usize) -> Result<String> {
    let Generation {
        root,
        manifest,
        entries,
        ..
    } = load_generation(path)?;
    let run = &manifest["run_id"];
    let status = &manifest["status"];
    let generation = manifest["generation"]
        .as_str()
        .context(INVALID_GENERATION)?;
    let mut matches = ["rows", "unaligned"]
        .into_iter()
        .flat_map(|key| {
            entries[key]
                .as_array()
                .into_iter()
                .flatten()
                .map(move |row| (key, row))
        })
        .filter(|(_, row)| row["finding_id"] == finding);
    let entry = matches.next();
    if matches.next().is_some() {
        bail!(ReadError("AMBIGUOUS_FINDING_ID"));
    }
    if entries["anchor_schema"] != 1 {
        bail!(ReadError("ANCHORS_UNAVAILABLE"));
    }
    let (kind, entry) = entry.context(ReadError("FINDING_NOT_FOUND"))?;
    let anchors =
        Vec::<ReportAnchor<'_>>::deserialize(&entry["anchors"]).context(INVALID_ANCHOR)?;
    if anchors.is_empty() {
        bail!(INVALID_ANCHOR);
    }

    let mut reports = BTreeMap::new();
    let mut remaining = MAX_ARTIFACT_BYTES;
    for anchor in &anchors {
        if reports.contains_key(anchor.seat) {
            continue;
        }
        packet::validate_relative(anchor.seat).context(INVALID_ANCHOR)?;
        if anchor.seat.contains('/') {
            bail!(INVALID_ANCHOR);
        }
        let name = format!("reports/{}.md", anchor.seat);
        let report_path = format!("{generation}/{name}");
        let seat = manifest["seats"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|seat| seat["status"] == "ok" && seat["report"] == report_path)
            .context(INVALID_ANCHOR)?;
        if seat["report_sha256"] != manifest["artifacts"][&name]["sha256"] {
            bail!(REPORT_MISMATCH);
        }
        let body = artifact(
            &root,
            generation,
            &manifest,
            &name,
            remaining,
            REPORT_MISMATCH,
        )?;
        remaining -= body.len();
        let body = String::from_utf8(body).context(INVALID_ANCHOR)?;
        reports.insert(anchor.seat, (name, body));
    }
    let mut excerpts = Vec::new();
    for anchor in &anchors {
        let (name, text) = &reports[anchor.seat];
        let excerpt = text
            .get(anchor.byte_start..anchor.byte_end)
            .filter(|excerpt| !excerpt.is_empty())
            .context(INVALID_ANCHOR)?;
        excerpts.push(Excerpt {
            anchor,
            report: name,
            text: excerpt,
        });
    }

    let output = json!({
        "schema_version":1, "ok":true, "run_id":run, "generation_status":status,
        "complete_seats":manifest["complete_seats"].as_u64().context(INVALID_GENERATION)?,
        "target_seats":manifest["target_seats"].as_u64().context(INVALID_GENERATION)?,
        "finding_id":finding, "entry_type":if kind == "rows" { "located" } else { "unaligned" },
        "excerpts":[], "omitted_excerpts":excerpts.len(), "truncated":false,
    });
    render_excerpts(output, excerpts, max_bytes)
}

fn render_excerpts(
    mut output: Value,
    excerpts: Vec<Excerpt<'_>>,
    max_bytes: usize,
) -> Result<String> {
    let mut seen = BTreeSet::new();
    let (first, extra): (Vec<_>, Vec<_>) = excerpts
        .into_iter()
        .partition(|excerpt| seen.insert(excerpt.anchor.seat));
    let total = first.len() + extra.len();
    append_excerpts(&mut output, first, max_bytes)?;
    if output["excerpts"].as_array().unwrap().is_empty() {
        bail!(BUDGET_TOO_SMALL);
    }
    append_excerpts(&mut output, extra, max_bytes)?;
    let excerpts = output["excerpts"].as_array().unwrap();
    let omitted = total - excerpts.len();
    let truncated = omitted > 0 || excerpts.iter().any(|entry| entry["truncated"] == true);
    output["omitted_excerpts"] = json!(omitted);
    output["truncated"] = json!(truncated);
    let text = serde_json::to_string(&output)?;
    if text.len() >= max_bytes {
        bail!(BUDGET_TOO_SMALL);
    }
    Ok(text)
}

fn append_excerpts(
    output: &mut Value,
    candidates: Vec<Excerpt<'_>>,
    max_bytes: usize,
) -> Result<()> {
    let start = output["excerpts"].as_array().unwrap().len();
    let mut visible = Vec::new();
    for Excerpt {
        anchor,
        report,
        text: full,
    } in candidates
    {
        let (prefix, used) = escaped_prefix(full, MIN_EXCERPT_BYTES);
        output["excerpts"].as_array_mut().unwrap().push(json!({
            "seat":anchor.seat,"report":report,"byte_start":anchor.byte_start,"byte_end":anchor.byte_end,
            "excerpt":prefix,"truncated":false,
        }));
        if json_line_size(output)? > max_bytes {
            output["excerpts"].as_array_mut().unwrap().pop();
            continue;
        }
        visible.push((full, used));
    }
    let mut remaining = max_bytes.saturating_sub(json_line_size(output)?);
    let mut order: Vec<_> = (0..visible.len()).collect();
    // Short excerpts release their share before longer excerpts are clipped.
    order.sort_by_cached_key(|&index| {
        let (full, reserved) = visible[index];
        escaped_prefix(full, max_bytes).1 - reserved
    });
    for (position, &index) in order.iter().enumerate() {
        let (full, reserved) = visible[index];
        let (prefix, used) = escaped_prefix(full, reserved + remaining / (order.len() - position));
        remaining -= used - reserved;
        output["excerpts"][start + index]["excerpt"] = json!(prefix);
        output["excerpts"][start + index]["truncated"] = json!(prefix.len() < full.len());
    }
    Ok(())
}

fn json_line_size(value: &Value) -> Result<usize> {
    Ok(serde_json::to_vec(value)?.len() + 1)
}

fn escaped_prefix(text: &str, budget: usize) -> (&str, usize) {
    let mut used = 0;
    for (offset, ch) in text.char_indices() {
        let size = match ch {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            '\0'..='\u{1f}' => 6,
            _ => ch.len_utf8(),
        };
        if used + size > budget {
            return (&text[..offset], used);
        }
        used += size;
    }
    (text, used)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_fixture(inputs: &[(&str, &str)], budget: usize) -> Value {
        let run = "00000000-0000-4000-8000-000000000001";
        let anchors: Vec<_> = inputs
            .iter()
            .map(|&(seat, text)| ReportAnchor {
                seat,
                byte_start: 100,
                byte_end: 100 + text.len(),
            })
            .collect();
        let names: Vec<_> = anchors
            .iter()
            .map(|anchor| format!("reports/{}.md", anchor.seat))
            .collect();
        let excerpts = anchors
            .iter()
            .zip(&names)
            .zip(inputs)
            .map(|((anchor, report), &(_, text))| Excerpt {
                anchor,
                report,
                text,
            })
            .collect();
        let output = json!({
            "schema_version":1, "ok":true, "run_id":run, "generation_status":"complete",
            "complete_seats":2, "target_seats":2, "finding_id":format!("{run}:1"),
            "entry_type":"located", "excerpts":[], "omitted_excerpts":inputs.len(),
            "truncated":false,
        });
        let rendered = render_excerpts(output, excerpts, budget).unwrap();
        assert!(rendered.len() < budget);
        serde_json::from_str(&rendered).unwrap()
    }

    #[test]
    fn metadata_cannot_consume_the_entire_budget() {
        let text = "甲🧪\"".repeat(60);
        let value = render_fixture(&[("alpha-seat", &text), ("bravo-seat", &text)], 512);
        assert_eq!(value["excerpts"].as_array().unwrap().len(), 1);
        assert_eq!(value["omitted_excerpts"], 1);
        assert!(value["excerpts"][0]["excerpt"].as_str().unwrap().len() >= 64);
    }

    #[test]
    fn primary_text_fits_before_extra_anchor_metadata() {
        let primary = "primary proof ".repeat(28);
        let extra = "extra proof ".repeat(35);
        let mut inputs = vec![("first", primary.as_str())];
        inputs.extend([("first", extra.as_str()); 6]);
        let value = render_fixture(&inputs, 1536);
        assert_eq!(value["excerpts"][0]["excerpt"], primary);
        assert_eq!(value["excerpts"][0]["truncated"], false);
        assert!(value["omitted_excerpts"].as_u64().unwrap() > 0);
        assert!(value["excerpts"].as_array().unwrap().iter().all(|entry| {
            entry["excerpt"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        }));
    }

    #[test]
    fn a_shorter_later_seat_releases_its_budget_to_the_first_seat() {
        let first = "a".repeat(900);
        let second = "b".repeat(50);
        let value = render_fixture(&[("first", &first), ("second", &second)], 1536);
        assert_eq!(value["excerpts"][0]["excerpt"], first);
        assert_eq!(value["excerpts"][1]["excerpt"], second);
        assert_eq!(value["truncated"], false);
    }
}
