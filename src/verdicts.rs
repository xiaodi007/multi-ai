//! Generation-local adjudication. An anchor identifies a claim, the host identifies
//! the issue. Neither the location nor a majority of seats establishes correctness.
use crate::{args::Args, consensus::ReportAnchor, evidence, handoff_show, packet, runtime};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const MAX_HISTORY_BYTES: usize = 32 * 1024 * 1024;
const HEADER: &str =
    "finding_id\tseat\tbyte_start\tbyte_end\tissue_id\tverdict\tevidence\tscreen_min";
const TYPES: [&str; 7] = [
    "defect",
    "test",
    "docs",
    "design",
    "false_positive",
    "duplicate",
    "pending",
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Claim {
    finding_id: String,
    seat: String,
    byte_start: usize,
    byte_end: usize,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Decision {
    #[serde(flatten)]
    claim: Claim,
    attempt_id: String,
    report_sha256: String,
    issue_id: String,
    verdict: String,
    evidence: String,
    source: String,
    screen_min: Option<f64>,
}

fn claims(manifest: &Value, entries: &Value) -> Result<BTreeSet<Claim>> {
    ensure!(entries["anchor_schema"] == 1, "missing review anchors");
    let mut ids = BTreeSet::new();
    let mut claims = BTreeSet::new();
    for key in ["rows", "unaligned"] {
        for row in entries[key].as_array().context("missing findings")? {
            let id = row["finding_id"].as_str().context("missing finding ID")?;
            ensure!(ids.insert(id), "ambiguous finding ID");
            let anchors = Vec::<ReportAnchor<'_>>::deserialize(&row["anchors"])?;
            ensure!(!anchors.is_empty(), "missing anchor");
            for a in anchors {
                let name = format!(
                    "{}/reports/{}.md",
                    manifest["generation"]
                        .as_str()
                        .context("missing generation")?,
                    a.seat
                );
                let seat = manifest["seats"]
                    .as_array()
                    .context("missing seats")?
                    .iter()
                    .find(|s| s["report"] == name && s["status"] == "ok")
                    .context("missing seat")?;
                if seat["cached"] == true {
                    continue;
                }
                let claim = Claim {
                    finding_id: id.into(),
                    seat: a.seat.into(),
                    byte_start: a.byte_start,
                    byte_end: a.byte_end,
                };
                ensure!(claims.insert(claim), "ambiguous anchor");
            }
        }
    }
    Ok(claims)
}

pub(crate) fn template(manifest: &Value, entries: &Value) -> Result<String> {
    use std::fmt::Write;
    let mut tsv = format!("{HEADER}\n");
    for c in claims(manifest, entries)? {
        writeln!(
            &mut tsv,
            "{}\t{}\t{}\t{}\t\t\t\t",
            c.finding_id, c.seat, c.byte_start, c.byte_end
        )?;
    }
    Ok(tsv)
}

type Reports = BTreeMap<String, (String, String)>;
type Decisions = BTreeMap<Claim, Decision>;

fn verify_reports(
    g: &handoff_show::Generation,
    dir: &Path,
    m: &Value,
    claims: &BTreeSet<Claim>,
) -> Result<(Reports, Vec<Value>)> {
    let mut reports = Reports::new();
    let mut reused = Vec::new();
    for seat in g.manifest["seats"]
        .as_array()
        .context("missing seats")?
        .iter()
        .filter(|s| s["status"] == "ok")
    {
        let r = m["reports"]
            .as_array()
            .context("no reports")?
            .iter()
            .find(|r| r["attempt_id"] == seat["attempt_id"])
            .context("seat is not registered")?;
        let id = r["attempt_id"].as_str().context("missing attempt")?;
        let provider = r["result"]["provider"]
            .as_str()
            .context("missing provider")?;
        let hash = r["report_sha256"].as_str().context("missing hash")?;
        let path = format!(
            "runs/{}/reports/{provider}.md",
            m["run_id"].as_str().unwrap()
        );
        ensure!(
            seat["report"] == path
                && seat["report_sha256"] == hash
                && seat["cached"] == r["cached"]
                && evidence::inspect(dir, m, r).usable(),
            "report identity or evidence mismatch"
        );
        let body = packet::read_beneath(&g.root, &path, 32 * 1024 * 1024)?;
        ensure!(runtime::sha256(&body) == hash, "report hash mismatch");
        let text = std::str::from_utf8(&body)?;
        if r["cached"] == true {
            reused.push(json!({"seat":provider,"reused_from":r["result"]["reused_from"]}));
            continue;
        }
        for c in claims.iter().filter(|c| c.seat == provider) {
            ensure!(
                text.get(c.byte_start..c.byte_end)
                    .is_some_and(|t| !t.is_empty()),
                "invalid anchor span"
            );
        }
        ensure!(
            reports
                .insert(provider.into(), (id.into(), hash.into()))
                .is_none(),
            "ambiguous report"
        );
    }
    Ok((reports, reused))
}

fn validate(d: &Decision, claims: &BTreeSet<Claim>, reports: &Reports) -> Result<()> {
    ensure!(
        claims.contains(&d.claim)
            && reports
                .get(&d.claim.seat)
                .is_some_and(|(id, hash)| *id == d.attempt_id && *hash == d.report_sha256),
        "unknown claim or report"
    );
    ensure!(
        runtime::safe_id(&d.issue_id)
            && TYPES.contains(&d.verdict.as_str())
            && !d.evidence.trim().is_empty()
            && matches!(d.source.as_str(), "agent" | "human")
            && d.screen_min.is_none_or(|v| v.is_finite() && v >= 0.),
        "invalid issue, verdict, evidence, source or time"
    );
    Ok(())
}

fn parse(
    text: &str,
    source: &str,
    reports: &Reports,
    claims: &BTreeSet<Claim>,
) -> Result<Decisions> {
    let mut lines = text.lines();
    ensure!(
        lines.next() == Some(HEADER),
        "use the generation's verdicts.tsv header"
    );
    let mut decisions = Decisions::new();
    let mut seen = BTreeSet::new();
    for (i, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').map(str::trim).collect();
        let [id, seat, start, end, issue, verdict, evidence, mins] = fields.as_slice() else {
            bail!("invalid TSV row {}", i + 2)
        };
        let claim = Claim {
            finding_id: id.to_string(),
            seat: seat.to_string(),
            byte_start: start.parse()?,
            byte_end: end.parse()?,
        };
        ensure!(
            claims.contains(&claim) && seen.insert(claim.clone()),
            "unknown or repeated claim at row {}",
            i + 2
        );
        if fields[4..].iter().all(|v| v.is_empty()) {
            continue;
        }
        let (attempt_id, report_sha256) = reports.get(*seat).context("unknown seat")?;
        let d = Decision {
            claim,
            attempt_id: attempt_id.clone(),
            report_sha256: report_sha256.clone(),
            issue_id: issue.to_string(),
            verdict: verdict.to_string(),
            evidence: evidence.to_string(),
            source: source.into(),
            screen_min: if mins.is_empty() {
                None
            } else {
                Some(mins.parse()?)
            },
        };
        validate(&d, claims, reports).with_context(|| format!("invalid TSV row {}", i + 2))?;
        decisions.insert(d.claim.clone(), d);
    }
    Ok(decisions)
}

fn counts<'a>(items: impl Iterator<Item = &'a Decision>) -> Value {
    let mut groups: BTreeMap<_, BTreeSet<&str>> =
        TYPES.into_iter().map(|t| (t, BTreeSet::new())).collect();
    for d in items {
        groups
            .get_mut(d.verdict.as_str())
            .unwrap()
            .insert(&d.issue_id);
    }
    json!(
        groups
            .into_iter()
            .map(|(k, v)| (k, v.len()))
            .collect::<BTreeMap<_, _>>()
    )
}

fn summarize(reports: &Reports, claims: &BTreeSet<Claim>, latest: &Decisions) -> Result<Value> {
    let mut useful = BTreeMap::new();
    for d in latest
        .values()
        .filter(|d| matches!(d.verdict.as_str(), "defect" | "test" | "docs"))
    {
        let (kind, seats) = useful
            .entry(&d.issue_id)
            .or_insert((&d.verdict, BTreeSet::new()));
        ensure!(
            *kind == &d.verdict,
            "conflicting useful categories for one issue"
        );
        seats.insert(&d.claim.seat);
    }
    let mut issues: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for d in latest.values() {
        issues.entry(&d.issue_id).or_default().push(json!({
            "claim": d.claim, "verdict": d.verdict, "source": d.source, "screen_min": d.screen_min
        }));
    }
    let mut seats = json!({});
    for (name, (attempt, hash)) in reports {
        let rows = latest.values().filter(|d| d.claim.seat == *name);
        let minutes: Vec<_> = rows.clone().filter_map(|d| d.screen_min).collect();
        let total = minutes.iter().sum::<f64>();
        ensure!(total.is_finite(), "invalid total screen time");
        let unique: Vec<_> = useful
            .iter()
            .filter(|(_, (_, s))| s.len() == 1 && s.contains(name))
            .map(|(id, _)| id)
            .collect();
        seats[name] = json!({"attempt_id":attempt,"report_sha256":hash,"counts":counts(rows.clone()),
            "unique_useful":unique,"screen_min":(!minutes.is_empty()).then_some(total),"screen_samples":minutes.len(),
            "unreviewed":claims.iter().filter(|c|c.seat==*name).count()-rows.count()});
    }
    Ok(
        json!({"counts":counts(latest.values()),"useful_issues":useful.len(),"unreviewed":claims.len()-latest.len(),
        "reports":seats,"issues":issues,"scored":false}),
    )
}

pub(crate) fn command(args: &Args) -> Result<i32> {
    let [_, path] = args.positional.as_slice() else {
        bail!("feedback findings HANDOFF [--from TSV] [--apply]")
    };
    ensure!(
        args.values
            .keys()
            .all(|k| matches!(k.as_str(), "from" | "source") && args.values[k].len() == 1),
        "invalid findings option"
    );
    let apply = args.flags.contains("apply");
    ensure!(!apply || args.has("from"), "--apply requires --from TSV");
    let source = runtime::feedback_source(args)?;
    let g = handoff_show::load_generation(Path::new(path))?;
    let run = g.manifest["run_id"].as_str().context("missing run ID")?;
    let dir = runtime::state_dir().join("runs").join(run);
    let log = dir.join("finding-verdicts.jsonl");
    let _lock = apply
        .then(|| runtime::OutputLock::acquire(&[(log.clone(), true)]))
        .transpose()?;
    let m: Value = serde_json::from_slice(&packet::read_beneath(
        &runtime::state_dir(),
        &format!("runs/{run}/manifest.json"),
        128 * 1024 * 1024,
    )?)?;
    ensure!(
        m["run_id"] == run
            && m["command"] == "dispatch"
            && m["current_status"]["handoff_sha256"] == g.digest,
        "unbound or changed review generation"
    );
    let claims = claims(&g.manifest, &g.entries)?;
    let (reports, reused) = verify_reports(&g, &dir, &m, &claims)?;
    let mut latest = Decisions::new();
    let mut history_bytes = 0;
    if log.try_exists()? {
        let records = packet::read_beneath(&dir, "finding-verdicts.jsonl", MAX_HISTORY_BYTES)?;
        history_bytes = records.len();
        ensure!(
            records.is_empty() || records.ends_with(b"\n"),
            "incomplete verdict history"
        );
        for line in std::str::from_utf8(&records)?.lines() {
            let event: Value = serde_json::from_str(line)?;
            ensure!(
                event["run_id"] == run && event["handoff_sha256"] == g.digest,
                "verdict history identity mismatch"
            );
            for d in Vec::<Decision>::deserialize(&event["decisions"])? {
                validate(&d, &claims, &reports)?;
                latest.insert(d.claim.clone(), d);
            }
        }
    }
    let mut changes = Vec::new();
    if let Some(file) = args.get("from") {
        for (key, mut d) in parse(&fs::read_to_string(file)?, source, &reports, &claims)? {
            if let Some(old) = latest.get(&key) {
                d.screen_min = d.screen_min.or(old.screen_min);
                if *old == d {
                    continue;
                }
            }
            changes.push(d.clone());
            latest.insert(key, d);
        }
    }
    let mut summary = summarize(&reports, &claims, &latest)?;
    summary["run_id"] = json!(run);
    summary["generation_status"] = g.manifest["status"].clone();
    summary["complete_coverage"] = json!(
        g.manifest["status"] == "complete"
            && reused.is_empty()
            && claims.len() == latest.len()
            && !latest.values().any(|d| d.verdict == "pending")
            && g.entries["uncovered_prose"] == false
    );
    summary["reused_reports"] = json!(reused);
    summary["changes"] = json!(changes.len());
    summary["applied"] = json!(apply);
    if !changes.is_empty() {
        let event = json!({"event_id":uuid::Uuid::new_v4().to_string(),"run_id":run,"handoff_sha256":g.digest,
            "created_at":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),"decisions":changes});
        // append_feedback_locked writes compact JSON plus one newline. Keep the
        // resulting generation readable, including after repeated corrections.
        ensure!(
            serde_json::to_vec(&event)?.len() < MAX_HISTORY_BYTES - history_bytes,
            "verdict history would exceed 32 MiB"
        );
        if apply {
            runtime::append_feedback_locked(&log, &event)?;
        }
    }
    runtime::stdout_line(format_args!("{}", serde_json::to_string_pretty(&summary)?))?;
    Ok(0)
}
