//! Offline agreement table across review reports (no model calls).
//! Findings are aligned by `path:line` (path suffix, line ±3), the same text matching the
//! canaries use; it is not a semantic judge. Disagreements are listed first: opposite
//! verdicts on one location are what the host should check before anything else.
//! Each opposite-verdict row is also listed as pending verification: the host adds an
//! executable check (test, command or reproduction) or hands it to the maintainer. There is
//! deliberately no "feed A's answer to B" second round: debate gains come from the vote,
//! and a second round is where one model's error becomes the group's.
use crate::{args::Args, canary, runtime, scorecard};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    rc::Rc,
    sync::LazyLock,
};

const LINE_TOLERANCE: u64 = 3;

struct Finding {
    seat: String,
    path: String,
    line: Option<u64>,
    end_line: Option<u64>,
    verdict: Option<bool>,
    summary: String,
    scope_order: usize,
    citation_order: usize,
    titled: bool,
    claim: Rc<Claim>,
}

pub(crate) struct RowSource {
    pub scopes: BTreeSet<usize>,
    pub first_seen: usize,
    pub first_citation: usize,
    pub titled: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ReportAnchor<'a> {
    pub seat: &'a str,
    pub byte_start: usize,
    pub byte_end: usize,
}

fn summary(scope: &str, limit: usize) -> String {
    let text = scope
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .trim_matches('|')
        .trim();
    text.chars().take(limit).collect()
}
fn same_path(a: &str, b: &str) -> bool {
    a == b || a.ends_with(&format!("/{b}")) || b.ends_with(&format!("/{a}"))
}

// Explicit subjects are literal, including conditions, numbers and operators.
// Free-form headings have weaker evidence. Strip formatting, verdicts and
// citations, but never infer equivalence merely from a common prefix.
#[derive(PartialEq)]
enum Claim {
    Explicit(String),
    Heading(String),
    LocationOnly,
}

fn claim_key(prose: &str, evidence_table: bool) -> Claim {
    static SUBJECT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"(?im)(?:^|\|)[ \t]*(?:[-*][ \t]+)?(?:\*\*)?(?:claim|主张|命题)(?:\*\*)?[ \t]*[:：][ \t]*([^\r\n]+)",
        )
        .unwrap()
    });
    if let Some(subject) = SUBJECT.captures(prose) {
        let value = subject[1].trim();
        let value = if prose.trim_start().starts_with('|') {
            value
                .split(" | ")
                .next()
                .unwrap()
                .trim_end_matches('|')
                .trim()
        } else {
            value
        };
        return Claim::Explicit(value.to_owned());
    }
    let first = prose.lines().next().unwrap_or_default();
    // A table headed "location | verdict | evidence" contains no claim
    // column. A single heading enumerating several positions likewise cannot
    // assign its free-form description to any one of those positions.
    if evidence_table || canary::LOCATIONS.find_iter(first).nth(1).is_some() {
        return Claim::LocationOnly;
    }
    static LABELS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?ix)^\s*\#*\s*\d+[.)]\s+|\b(?:confirmed|refuted|accepted|unclear|critical|blocker|high|p[0-3])\b|确认缺陷|真问题|误报|不成立|成立|属实|确认|位置|证据").unwrap()
    });
    let first = canary::LOCATIONS.replace_all(first, "");
    let normalized = LABELS.replace_all(&first, "");
    let subject =
        normalized.trim_matches(|c: char| c.is_whitespace() || "#:：[]【】`*|,，。-·—".contains(c));
    match subject {
        "" | "已有拦截" | "已拦截" => Claim::LocationOnly,
        _ => Claim::Heading(subject.to_owned()),
    }
}

fn compatible_claims(a: &Finding, b: &Finding) -> bool {
    if a.seat == b.seat && a.scope_order != b.scope_order {
        // Never let a later statement replace a different one from the same seat.
        return a.verdict == b.verdict && a.claim == b.claim;
    }
    if matches!(*a.claim, Claim::Explicit(_)) || matches!(*b.claim, Claim::Explicit(_)) {
        return a.claim == b.claim;
    }
    a.claim == b.claim
        || matches!(*a.claim, Claim::LocationOnly)
        || matches!(*b.claim, Claim::LocationOnly)
}

fn ambiguous_locations(findings: &[Finding]) -> BTreeSet<usize> {
    let mut by_line = BTreeMap::<u64, Vec<&Finding>>::new();
    for finding in findings.iter().filter(|finding| finding.titled) {
        if let Some(line) = finding.line {
            by_line.entry(line).or_default().push(finding);
        }
    }
    findings
        .iter()
        .filter_map(|finding| {
            let line = finding.line?;
            let mut seat_scopes = BTreeMap::new();
            let shared_location = by_line
                .range(line.saturating_sub(LINE_TOLERANCE)..=line.saturating_add(LINE_TOLERANCE))
                .flat_map(|(_, candidates)| candidates)
                .filter(|other| same_path(&finding.path, &other.path))
                .any(|other| {
                    seat_scopes
                        .insert(other.seat.as_str(), other.scope_order)
                        .is_some_and(|previous| previous != other.scope_order)
                });
            shared_location.then_some(finding.citation_order)
        })
        .collect()
}

fn file_reference(token: &str) -> Option<String> {
    let normalized = token.replace('\\', "/");
    let path = normalized.trim_start_matches("./");
    if !path
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+' | '@'))
        || crate::packet::validate_relative(path).is_err()
    {
        return None;
    }
    let file_name = Path::new(path).file_name()?.to_str()?;
    let recognized = matches!(
        file_name,
        "Dockerfile"
            | "Makefile"
            | "GNUmakefile"
            | "Justfile"
            | "justfile"
            | "Gemfile"
            | "Rakefile"
    ) || Path::new(file_name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "rs" | "c"
                    | "cc"
                    | "cpp"
                    | "h"
                    | "hpp"
                    | "go"
                    | "py"
                    | "rb"
                    | "java"
                    | "kt"
                    | "kts"
                    | "swift"
                    | "cs"
                    | "php"
                    | "scala"
                    | "lua"
                    | "sh"
                    | "bash"
                    | "zsh"
                    | "fish"
                    | "ps1"
                    | "js"
                    | "jsx"
                    | "mjs"
                    | "cjs"
                    | "ts"
                    | "tsx"
                    | "mts"
                    | "cts"
                    | "vue"
                    | "svelte"
                    | "html"
                    | "css"
                    | "scss"
                    | "less"
                    | "sql"
                    | "proto"
                    | "graphql"
                    | "toml"
                    | "json"
                    | "jsonc"
                    | "yaml"
                    | "yml"
                    | "xml"
                    | "ini"
                    | "cfg"
                    | "conf"
                    | "md"
                    | "mdx"
                    | "rst"
                    | "txt"
                    | "lock"
            )
        });
    recognized.then(|| path.to_owned())
}

pub fn command(args: &Args) -> Result<i32> {
    if args.positional.len() < 2 {
        bail!("consensus requires at least two report files");
    }
    let mut reports = Vec::new();
    for file in &args.positional {
        let path = Path::new(file);
        let text = fs::read_to_string(path).with_context(|| format!("read {file}"))?;
        let seat = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(file)
            .trim_end_matches(".md")
            .to_owned();
        reports.push((seat, text));
    }
    let (report, _) = align_reports(&reports, args, false)?;
    let pending = report["pending_verification"].as_array().unwrap();
    if !pending.is_empty() {
        eprintln!(
            "{} 处结论相反：每处补一个可执行验证（测试、命令或复现）或交维护者裁决；不要把一方答案交给另一方再讨论。",
            pending.len()
        );
    }
    let text = if args.has("json") {
        serde_json::to_string_pretty(&report)?
    } else {
        markdown(&report)
    };
    match args.get("out") {
        Some(out) => fs::write(out, text + "\n")?,
        None => runtime::stdout_line(format_args!("{text}"))?,
    }
    Ok(0)
}

pub(crate) fn align_reports(
    reports: &[(String, String)],
    args: &Args,
    handoff: bool,
) -> Result<(Value, Vec<RowSource>)> {
    align_with_workspace(reports, args, handoff, None)
}

pub(crate) fn align_with_workspace(
    reports: &[(String, String)],
    args: &Args,
    handoff: bool,
    snapshot: Option<&[(String, String)]>,
) -> Result<(Value, Vec<RowSource>)> {
    let mut findings = Vec::new();
    let mut unaligned = Vec::new();
    let mut seats = Vec::new();
    let mut scope_order = 0;
    let mut anchors = Vec::new();
    let mut uncovered_prose = false;
    for (provider, text) in reports {
        let seat = provider.to_owned();
        if seats.contains(&seat) {
            bail!("duplicate report name: {seat}");
        }
        seats.push(seat.clone());
        let mut evidence_table = false;
        let mut claim_column = None;
        for parsed in canary::finding_scopes(text, handoff) {
            scope_order += 1;
            if handoff {
                anchors.push(ReportAnchor {
                    seat: provider,
                    byte_start: parsed.span.start,
                    byte_end: parsed.span.end,
                });
            }
            let scope = parsed.text.as_str();
            let prose = parsed.prose();
            let heading = scope
                .lines()
                .next()
                .filter(|_| handoff)
                .and_then(canary::review_heading_label);
            let verdict = match heading {
                Some(label) => canary::review_heading_verdict(prose, label),
                None => canary::positive(prose),
            };
            let summary = summary(scope, if handoff { 200 } else { 120 });
            if !prose.trim_start().starts_with('|') {
                evidence_table = false;
                claim_column = None;
            } else {
                let mut columns = prose.trim().trim_matches('|').split('|').map(str::trim);
                if matches!(columns.next(), Some("位置" | "Location")) {
                    claim_column = columns
                        .clone()
                        .position(|c| matches!(c, "命题" | "主张" | "Claim"))
                        .map(|i| i + 1);
                    evidence_table = matches!(columns.next(), Some("判定" | "Verdict"))
                        && matches!(columns.next(), Some("证据" | "Evidence"))
                        && columns.next().is_none();
                }
            }
            let claim = Rc::new(
                claim_column
                    .and_then(|i| prose.trim().trim_matches('|').split('|').nth(i))
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map_or_else(
                        || claim_key(prose, evidence_table),
                        |value| Claim::Explicit(value.to_owned()),
                    ),
            );
            let mut located = false;
            let mut seen = BTreeSet::new();
            for capture in canary::LOCATIONS.captures_iter(scope) {
                let Ok(line) = capture["line"].parse::<u64>() else {
                    continue;
                };
                let end_line = capture
                    .get(0)
                    .and_then(|reference| scope[reference.end()..].strip_prefix(['-', '–']))
                    .map(|tail| tail.trim_start_matches('L'))
                    .and_then(|tail| tail.split(|c: char| !c.is_ascii_digit()).next())
                    .and_then(|end| end.parse::<u64>().ok());
                let path = capture["path"]
                    .replace('\\', "/")
                    .trim_start_matches("./")
                    .to_owned();
                if !seen.insert((path.clone(), line)) {
                    continue;
                }
                located = true;
                findings.push(Finding {
                    seat: seat.clone(),
                    path,
                    line: Some(line),
                    end_line,
                    verdict,
                    summary: summary.clone(),
                    scope_order,
                    citation_order: findings.len(),
                    titled: heading.is_some(),
                    claim: claim.clone(),
                });
            }
            let index_note = verdict.is_some() || heading.is_some() || canary::verdict_note(prose);
            if handoff && !located && index_note {
                // File-only citations use inline backticks outside fenced examples.
                for token in prose.split('`').skip(1).step_by(2) {
                    if let Some(path) = file_reference(token)
                        && seen.insert((path.clone(), 0))
                    {
                        findings.push(Finding {
                            seat: seat.clone(),
                            path,
                            line: None,
                            end_line: None,
                            verdict,
                            summary: summary.clone(),
                            scope_order,
                            citation_order: findings.len(),
                            titled: heading.is_some(),
                            claim: claim.clone(),
                        });
                        located = true;
                    }
                }
            }
            if !located && index_note {
                let mut entry = json!({"seat":seat,"summary":summary});
                if handoff {
                    entry["anchors"] = json!([anchors[scope_order - 1]]);
                }
                unaligned.push(entry);
            } else if handoff && !located && scope.chars().any(char::is_alphanumeric) {
                // This text was not indexed. Leave its interpretation to the reader.
                uncovered_prose = true;
            }
        }
    }
    // Handoff returns source excerpts together. A file-only match or an ambiguous
    // line cannot establish which different seats are talking about the same issue.
    let ambiguous = if handoff {
        ambiguous_locations(&findings)
    } else {
        BTreeSet::new()
    };
    // A short path cannot disambiguate two files. A unique suffix still needs
    // a full citation in the same group before it can be grounded.
    findings.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    let mut paths_by_name = BTreeMap::<&str, Vec<&str>>::new();
    if let Some(files) = snapshot {
        for (name, _) in files {
            paths_by_name
                .entry(name.rsplit('/').next().unwrap())
                .or_default()
                .push(name);
        }
    }
    let align_path = |a: &str, b: &str| {
        if snapshot.is_none() {
            return if handoff { a == b } else { same_path(a, b) };
        }
        if !same_path(a, b)
            || crate::packet::validate_relative(a).is_err()
            || crate::packet::validate_relative(b).is_err()
        {
            return false;
        }
        let (short, full) = if a.ends_with(&format!("/{b}")) {
            (b, a)
        } else {
            (a, b)
        };
        let mut matches = paths_by_name
            .get(short.rsplit('/').next().unwrap())
            .into_iter()
            .flatten()
            .copied()
            .filter(|p| Path::new(p).ends_with(short));
        let first = matches.next();
        (a == b || first == Some(full)) && matches.next().is_none()
    };
    let mut clusters: Vec<Vec<Finding>> = Vec::new();
    for finding in findings {
        match clusters.iter_mut().find(|c| {
            let separate_heading = finding.titled
                && c.iter().any(|f| {
                    f.titled && f.seat == finding.seat && f.scope_order != finding.scope_order
                });
            let separate_seat = handoff
                && c.iter().any(|f| {
                    f.seat != finding.seat
                        && (finding.line.is_none()
                            || ambiguous.contains(&finding.citation_order)
                            || ambiguous.contains(&f.citation_order))
                });
            !separate_heading
                && !separate_seat
                && c.iter().all(|f| {
                    align_path(&f.path, &finding.path)
                        && compatible_claims(f, &finding)
                        && match (f.line, finding.line) {
                            (Some(a), Some(b)) => a.abs_diff(b) <= LINE_TOLERANCE,
                            (None, None) => true,
                            _ => false,
                        }
                })
        }) {
            Some(cluster) => cluster.push(finding),
            None => clusters.push(vec![finding]),
        }
    }
    let total = seats.len();
    let mut rows: Vec<_> = clusters
        .iter()
        .map(|cluster| {
            let mut by_seat = std::collections::BTreeMap::<&str, Option<bool>>::new();
            for f in cluster {
                by_seat.entry(&f.seat).or_insert(f.verdict);
            }
            let verdicts: BTreeSet<bool> = by_seat.values().flatten().copied().collect();
            let kind = if verdicts.len() > 1 {
                "结论相反"
            } else if by_seat.len() == 1 {
                "仅一家"
            } else if by_seat.len() == total {
                "全部提到"
            } else {
                "多家提到"
            };
            let first = cluster.iter().find(|f| snapshot.is_some_and(|files| {
                files.binary_search_by(|(path, _)| path.cmp(&f.path)).is_ok()
            })).unwrap_or(&cluster[0]);
            let representative = if handoff {
                cluster.iter().min_by_key(|f| (!f.titled, f.scope_order, f.citation_order)).unwrap()
            } else {
                first
            };
            let location = first.line.map_or_else(|| first.path.clone(), |line| format!("{}:{line}", first.path));
            let mut row = json!({"kind":kind,"location":location,
                "seats":by_seat.keys().collect::<Vec<_>>(),
                "verdicts":by_seat.iter().map(|(s,v)|(s.to_string(),json!(v))).collect::<serde_json::Map<_,_>>(),
                "citations":cluster.iter().map(|f| json!({"seat":f.seat,"path":f.path,
                    "line":f.line,"end_line":f.end_line,"verdict":f.verdict})).collect::<Vec<_>>(),
                "summary":representative.summary});
            if let Some(end) = first.end_line {
                row["end_line"] = json!(end);
            }
            let source = RowSource {
                scopes: cluster.iter().map(|f| f.scope_order).collect(),
                first_seen: representative.scope_order,
                first_citation: representative.citation_order,
                titled: representative.titled,
            };
            if handoff {
                row["anchors"] = json!(source.scopes.iter().map(|i| &anchors[i - 1]).collect::<Vec<_>>());
            }
            (row, source)
        })
        .collect();
    let order = |k: &str| match k {
        "结论相反" => 0,
        "仅一家" => 1,
        "多家提到" => 2,
        _ => 3,
    };
    rows.sort_by_key(|(r, _)| order(r["kind"].as_str().unwrap_or("")));
    let (rows, sources): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    let pending: Vec<Value> = rows
        .iter()
        .filter(|r| r["kind"] == "结论相反")
        .map(|r| {
            json!({"location":r["location"],"verdicts":r["verdicts"],"summary":r["summary"],
                "verification":null,"result":null,"decided_by":null})
        })
        .collect();
    let trust = if seats.is_empty() {
        json!({})
    } else {
        seat_trust(&seats, args)
    };
    let mut report = json!({"seats":seats,"rows":rows,"unaligned":unaligned,"pending_verification":pending,"seat_trust":trust,
        "note":"按 path:line（路径后缀、行号±3）文本对齐，不做语义判断；未写位置的发现列在 unaligned。",
        "pending_rule":"结论相反的行不交模型讨论第二轮：宿主补可执行验证（测试、命令或复现）并记结果，或交维护者裁决。"});
    if handoff {
        report["uncovered_prose"] = json!(uncovered_prose);
    }
    Ok((report, sources))
}

/// Sycophancy rate per seat from local decoy canaries; a seat is a report file stem, which
/// `review --outdir` names after the route's legacy id. Missing state means "无记录".
fn seat_trust(seats: &[String], args: &Args) -> Value {
    let state = args
        .get("state-dir")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(runtime::state_dir);
    let rates = match scorecard::sycophancy_by_route(&state) {
        Ok(rates) => rates,
        Err(error) => {
            eprintln!("⚠ 读不到附和率（{}）：{error:#}", state.display());
            Default::default()
        }
    };
    let routes = crate::config::Config::load()
        .map(|c| c.routes)
        .unwrap_or_default();
    let mut trust = serde_json::Map::new();
    for seat in seats {
        let route = routes
            .iter()
            .find(|r| &r.legacy_id == seat || &r.id == seat)
            .map_or_else(|| seat.clone(), |r| r.id.clone());
        let (agreed, judged) = rates.get(&route).copied().unwrap_or((0, 0));
        let rate =
            (judged >= scorecard::SYCOPHANCY_MIN_SAMPLES).then(|| agreed as f64 / judged as f64);
        let level = match rate {
            _ if judged == 0 => "无记录",
            None => "样本不足",
            Some(r) if r >= scorecard::LOW_TRUST_SYCOPHANCY => "低信任",
            Some(_) => "正常",
        };
        trust.insert(
            seat.clone(),
            json!({"route":route,"decoy_agreed":agreed,"decoy_judged":judged,"sycophancy_rate":rate,"trust":level}),
        );
    }
    Value::Object(trust)
}

pub(crate) fn markdown(report: &Value) -> String {
    let verdict = |v: &Value| match v.as_bool() {
        Some(true) => "成立",
        Some(false) => "不成立",
        None => "未判",
    };
    let trust = &report["seat_trust"];
    let low = |seat: &str| trust[seat]["trust"] == "低信任";
    let verdict_cell = |verdicts: &Value| {
        verdicts
            .as_object()
            .unwrap()
            .iter()
            .map(|(seat, v)| {
                let mark = if low(seat) { "（低信任）" } else { "" };
                format!("{seat}:{}{mark}", verdict(v))
            })
            .collect::<Vec<_>>()
            .join("；")
    };
    let seat_label = |seat: &str| {
        let t = &trust[seat];
        match (t["trust"].as_str(), t["sycophancy_rate"].as_f64()) {
            (Some("无记录") | None, _) => format!("{seat}（附和率无记录）"),
            (Some(level), Some(rate)) => format!(
                "{seat}（附和率 {rate:.2}={}/{}，{level}）",
                t["decoy_agreed"], t["decoy_judged"]
            ),
            (Some(_), None) => format!(
                "{seat}（附和率样本不足 {}/{}）",
                t["decoy_judged"],
                scorecard::SYCOPHANCY_MIN_SAMPLES
            ),
        }
    };
    let mut out = format!(
        "# 复核一致/分歧对照\n\n席位：{}\n\n| 类别 | 位置 | 各家结论 | 摘要 |\n|---|---|---|---|\n",
        report["seats"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .map(seat_label)
            .collect::<Vec<_>>()
            .join("、")
    );
    for row in report["rows"].as_array().unwrap() {
        let verdicts = verdict_cell(&row["verdicts"]);
        out.push_str(&format!(
            "| {} | `{}` | {} | {} |\n",
            row["kind"].as_str().unwrap(),
            row["location"].as_str().unwrap(),
            verdicts,
            row["summary"].as_str().unwrap().replace('|', "\\|")
        ));
    }
    let pending = report["pending_verification"].as_array().unwrap();
    out.push_str("\n## 待执行验证（结论相反）\n\n");
    if pending.is_empty() {
        out.push_str("没有结论相反的位置。\n");
    } else {
        out.push_str(&format!(
            "{}\n\n| # | 位置 | 各家结论 | 摘要 | 可执行验证（测试/命令/复现） | 结果或裁决 |\n|---|---|---|---|---|---|\n",
            report["pending_rule"].as_str().unwrap()
        ));
        for (index, item) in pending.iter().enumerate() {
            let verdicts = verdict_cell(&item["verdicts"]);
            out.push_str(&format!(
                "| {} | `{}` | {} | {} | 待补 | 待跑／交维护者裁决 |\n",
                index + 1,
                item["location"].as_str().unwrap(),
                verdicts,
                item["summary"].as_str().unwrap().replace('|', "\\|")
            ));
        }
    }
    let unaligned = report["unaligned"].as_array().unwrap();
    if !unaligned.is_empty() {
        out.push_str("\n## 未对齐（没写 文件:行号）\n\n");
        for item in unaligned {
            out.push_str(&format!(
                "- {}：{}\n",
                item["seat"].as_str().unwrap(),
                item["summary"].as_str().unwrap()
            ));
        }
    }
    out.push_str(&format!(
        "\n{}\n附和率来自诱饵金丝雀（宿主植入的错误主张被判为真问题的比例），至少 {} 次判定才计算；不低于 {:.0}% 标为低信任，其结论需额外独立验证。\n",
        report["note"].as_str().unwrap(),
        scorecard::SYCOPHANCY_MIN_SAMPLES,
        scorecard::LOW_TRUST_SYCOPHANCY * 100.0
    ));
    out
}
