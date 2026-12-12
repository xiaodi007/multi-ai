use crate::{args::Args, config::Config, runtime};
use anyhow::{Context, Result, bail};
use clap::{Arg, Command};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct UsageError(pub String);
impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for UsageError {}
fn parse_args(tokens: &[String]) -> Result<Args> {
    Args::parse(tokens).map_err(|error| UsageError(error.to_string()).into())
}
/// Options each command accepts beyond help/json/quiet; validation and help share it.
fn command_options(command: &str, implement: bool) -> Option<&'static [&'static str]> {
    Some(match command {
        "batch" => &[
            "only",
            "exclude",
            "jobs",
            "outdir",
            "pool-limit",
            "rate-limit-retries",
            "retry-delay-ms",
            "timeout",
            "resume",
            "source-id",
            "task-type",
            "preflight",
            "preflight-timeout",
        ],
        "run" => &[
            "prompt-file",
            "prompt",
            "cwd",
            "out",
            "timeout",
            "input",
            "text-ready",
            "idle-timeout",
            "headers-timeout",
            "max-tokens",
            "resume",
            "source-id",
            "ignore-cooldown",
            "fallback",
            "rate-limit-retries",
            "retry-delay-ms",
            "task-type",
            "canary-file",
            "strict-blind",
            "stable-prefix",
            "background",
        ],
        "review" | "dispatch" => &[
            "canary-file",
            "task-type",
            "rate-limit-retries",
            "retry-delay-ms",
            "prompt-file",
            "prompt",
            "kind",
            "seats",
            "only",
            "exclude",
            "agentic",
            "no-metered",
            "dry-run",
            "cwd",
            "outdir",
            "progress-dir",
            "timeout",
            "input",
            "text-ready",
            "idle-timeout",
            "headers-timeout",
            "max-tokens",
            "resume",
            "source-id",
            "no-quota",
            "exclude-family",
            "author-run",
            "allow-same-family",
            "strict-blind",
            "dissent-seat",
            "fallback",
            "format",
            "with-consensus",
            "since-run",
            "prior-fp",
            "stable-prefix",
            "background",
        ],
        "verify" => &[
            "task-type",
            "rate-limit-retries",
            "retry-delay-ms",
            "findings",
            "by",
            "exclude",
            "cwd",
            "out",
            "timeout",
            "input",
            "text-ready",
            "idle-timeout",
            "headers-timeout",
            "max-tokens",
            "resume",
            "source-id",
            "no-metered",
            "no-quota",
            "exclude-family",
            "author-run",
            "allow-same-family",
            "strict-blind",
        ],
        "probe" => &["only", "timeout"],
        "stats" => &["state-dir", "task-type"],
        "consensus" => &["out", "state-dir"],
        "handoff" => &["finding", "max-bytes"],
        "scorecard" => &["state-dir", "task-type", "since"],
        "recommend" => &["task-type", "execution", "jobs", "only", "exclude", "cwd"],
        "usage" | "status" => &[],
        "reset" => &["all"],
        "routes" => &["task-type"],
        "doctor" => &[
            "live",
            "models",
            "updates",
            "json",
            "only",
            "timeout",
            "brief",
            "task-type",
        ],
        "outcome" => &[
            "run",
            "report",
            "into",
            "all",
            "apply",
            "adoption",
            "delta",
            "evidence",
            "source",
            "human-confirmed",
        ],
        "stop" => &["list"],
        "feedback" => &[
            "apply",
            "state-dir",
            "batch",
            "from",
            "run",
            "report",
            "source",
            "human-confirmed",
            "accepted",
            "false-positive",
            "duplicate",
            "uncertain",
            "screen-min",
            "rework-min",
            "outcome",
            "technical",
            "adoption",
            "rework-items",
            "rework-rounds",
            "defect-tags",
            "evidence",
        ],
        "install-config" => &["from"],
        "pack" => &["root", "input", "scope", "outdir"],
        "delegate" if implement => &[
            "task-type",
            "cwd",
            "out",
            "prompt-file",
            "timeout",
            "path-prepend",
            "watch",
            "allow-dirty",
            "expect-changes",
            "network",
            "trust-hooks",
            "hook-timeout",
            "verify-cmd",
            "verify-timeout",
            "preflight",
            "preflight-timeout",
        ],
        "delegate" => &[
            "task-type",
            "packet",
            "prompt-file",
            "outdir",
            "fallback",
            "timeout",
            "resume",
        ],
        "_broker" => &["packet", "audit"],
        _ => return None,
    })
}
fn validate_review_args(command: &str, args: &Args) -> Result<()> {
    let common = &["help", "json", "quiet"];
    let implement = args.positional.first().is_some_and(|v| v == "implement");
    let Some(specific) = command_options(command, implement) else {
        return Ok(());
    };
    for flag in [
        "apply",
        "human-confirmed",
        "expect-changes",
        "network",
        "trust-hooks",
        "with-consensus",
        "brief",
        "stable-prefix",
    ] {
        if args.values.contains_key(flag) {
            return Err(
                UsageError(format!("--{flag} is a flag and does not accept a value")).into(),
            );
        }
    }
    for key in args.values.keys().chain(args.flags.iter()) {
        if !(common.contains(&key.as_str())
            || specific.contains(&key.as_str())
            || key == "card" && crate::ledger::tracked(command))
        {
            return Err(UsageError(format!("Unknown argument --{key} for {command}")).into());
        }
    }
    if command == "run" && args.positional.is_empty() {
        return Err(UsageError("run requires a route".into()).into());
    }
    if command == "verify" && !args.has("findings") {
        return Err(UsageError("verify requires --findings FILE".into()).into());
    }
    Ok(())
}

fn help_app() -> Command {
    let mut app=Command::new("multi-ai").version(env!("CARGO_PKG_VERSION"))
        .disable_help_subcommand(true)
        .about("Rust 原生多 AI 工具：明确通路、并行复核、可追溯报告")
        .after_help("API 本体不依赖 Python/Node；CLI 通路按需安装登录。\n旧 ai-review / llm-run 二进制别名已弃用，暂保留分派语义。help/routes/doctor 默认离线。");
    for (name, about) in [
        ("run", "指定通路；--timeout 单位秒"),
        (
            "batch",
            "批量任务；--jobs FILE --outdir DIR --pool-limit POOL=N；--resume；--preflight 先探测通路，坏通路本批跳过",
        ),
        (
            "pack",
            "离线材料快照；--root DIR --input FILE/--scope DIR --outdir 新目录",
        ),
        (
            "delegate",
            "受限委派；ROLE TARGET --packet DIR --prompt-file FILE --outdir DIR",
        ),
        (
            "review",
            "并行复核；--kind review|explore|verify；按额度池备援；--exclude-family/--author-run 排除实施方家族；--dissent-seat ROUTE 固定异议席",
        ),
        ("dispatch", "review 的兼容同义入口"),
        ("verify", "复核 --findings FILE"),
        (
            "handoff",
            "离线读取复核原文片段；show RUN_HANDOFF --finding ID [--max-bytes N]",
        ),
        ("text", "llm-run 原生文本功能；--timeout-ms 单位毫秒"),
        ("routes", "离线通路与模型用途；--task-type X 可筛选；--json"),
        (
            "doctor",
            "离线配置与依赖检查；--live 才探测；--models 联网核对模型名；--updates 查厂商 CLI 新版",
        ),
        (
            "feedback",
            "audit [--state-dir DIR] [--json] 只读预演。findings HANDOFF [--from verdicts.tsv] [--apply] 核对逐项裁决。按报告代录反馈可用 --run ID --report ID --evidence TEXT",
        ),
        (
            "outcome",
            "suggest|reconcile --run RUN --report ATTEMPT --into REF（或 --all）。仅 suggest 可 --apply。salvage --run RUN --report ATTEMPT --adoption adopted|partial --delta TEXT --evidence TEXT 记录超时后采用",
        ),
        ("probe", "显式探测通路并调用模型"),
        ("usage", "查看已有账户额度"),
        ("status", "查看冷却，不代表已经验证健康"),
        ("stats", "离线汇总本地运行记录；--json / --state-dir DIR"),
        (
            "consensus",
            "离线对照多份复核报告：按 文件:行号 对齐，结论相反排最前并列出待执行验证清单；REPORT... [--out FILE] [--json]",
        ),
        (
            "scorecard",
            "通路 × 任务类型成绩单；--task-type X --since DATE --json",
        ),
        (
            "recommend",
            "默认按普通批次标签分配，受控实施加 --execution implement。--task-type X --jobs N --json",
        ),
        ("reset", "清指定额度池冷却"),
        ("stop", "按账本编号结束本机一个未结束的运行；--list 列出"),
        ("install-config", "导入配置，不覆盖已有文件、不复制凭据"),
        ("help", "离线帮助"),
    ] {
        app = app.subcommand(
            Command::new(name).about(about).arg(
                Arg::new("arguments")
                    .num_args(0..)
                    .trailing_var_arg(true)
                    .allow_hyphen_values(true),
            ),
        );
    }
    app
}
fn print_help(topic: Option<&str>, legacy: Option<&str>) -> Result<()> {
    let mut app = help_app();
    if let Some(topic) = topic {
        let topic = if topic == "dispatch" { "review" } else { topic };
        if let Some(sub) = app.find_subcommand_mut(topic) {
            sub.print_long_help()?;
        } else {
            app.print_long_help()?;
        }
    } else {
        app.print_long_help()?;
    }
    println!();
    if let Some(topic) = topic.map(|t| if t == "dispatch" { "review" } else { t }) {
        for implement in [false, true] {
            if implement && topic != "delegate" {
                continue;
            }
            let lookup = if topic == "review" { "dispatch" } else { topic };
            if let Some(options) = command_options(lookup, implement) {
                let mut list: Vec<String> = Vec::new();
                for option in options.iter().chain(["json", "quiet"].iter()) {
                    let flag = format!("--{option}");
                    if !list.contains(&flag) {
                        list.push(flag);
                    }
                }
                if crate::ledger::tracked(lookup) {
                    list.push("--card".into());
                }
                let label = if implement {
                    "delegate implement"
                } else {
                    topic
                };
                println!("{label} 可用参数：{}", list.join(" "));
            }
        }
        println!();
    }
    if topic == Some("feedback") {
        println!(
            "逐项核验可复制同代 verdicts.tsv，再用 feedback findings runs/RUN_UUID/handoff.json --from reviewed.tsv [--apply]。前四列保留原值，另填 issue_id、verdict、evidence 和可选 screen_min。分类取 defect/test/docs/design/false_positive/duplicate/pending。默认预览，不改变报告级评分。"
        );
    }
    if topic == Some("batch") {
        println!(
            "multi-ai batch --jobs jobs.json --outdir results [--pool-limit POOL=N] [--timeout SECONDS] [--resume]\n清单为 {{\"jobs\":[{{\"id\":\"one\",\"prompt_file\":\"task.md\",\"cwd\":\"repo\",\"route\":\"grok-cli\",\"fallback\":[]}}],\"pool_limits\":{{\"xai\":2}}}}；路径相对清单，默认每池并发2。\n每项独立 .md / .md.status.json；仅复用身份与正文哈希一致的完整报告。task_type 为自由字符串；canaries 为 [{{\"match\":\"src/a.rs:10\",\"expect\":\"真问题\"}}]，诱饵加 \"decoy\":true（只计附和率）；route:auto 按成绩分配，可用 --only/--exclude 收窄。"
        );
    } else if topic == Some("outcome") {
        println!(
            "multi-ai outcome suggest --run RUN --report ATTEMPT --into REF [--json] [--apply]\nmulti-ai outcome suggest --all --into REF [--json] [--apply]\n只读 git 建议；--apply 仅追加确定的 merged/discarded，跳过已有 outcome。unknown 永不写入，不推断 merged-after-rework；旧记录缺分支时 unknown。"
        );
    } else if topic == Some("scorecard") || topic == Some("recommend") {
        println!(
            "multi-ai scorecard [--task-type X] [--since YYYY-MM-DD] [--state-dir DIR] [--json]\nmulti-ai recommend --task-type X [--execution batch|implement] [--jobs N] [--cwd DIR] [--only ROUTE…] [--exclude ROUTE…] [--json]\n按真实调用、绑定报告的宿主反馈及金丝雀汇总。至少5次调用、5份成对核验和5份金丝雀报告才可比较；否则不下结论。附和率=诱饵被判真问题÷（附和＋抵抗），少于5次判定写样本不足。约20%探索；冷却/本地缺失通路排除。小批次按历史样本补探索欠额。"
        );
    } else if topic == Some("pack") || topic == Some("delegate") {
        println!(
            "材料快照：\n  multi-ai pack --root DIR --input FILE --scope DIR --outdir NEW-DIR\n委派：\n  multi-ai delegate investigate kimi-cli-default --packet DIR --prompt-file TASK --outdir DIR --fallback grok-cli\n  multi-ai delegate extract deepseek-flash --packet DIR --prompt-file TASK --outdir DIR --resume --json\n角色：investigate|extract|challenge；--timeout 默认300秒（含备援）。\n--input/--scope/--fallback 可重复；默认stdout短交接，完整报告路径随结果返回。\n调查只开放快照的list/search/read；doctor展示隔离与版本可用性。\npack输出必须是新目录，快照immutable；--resume只复用身份完整匹配结果。"
        );
        println!(
            "实施：\n  multi-ai delegate implement codex-cli --cwd WORKTREE --prompt-file BRIEF --out SUMMARY [--timeout SECONDS] [--path-prepend DIR] [--allow-dirty] [--network] [--watch PATH] [--preflight]\n  multi-ai delegate implement claude-kimi-ro-cli ...  # 任一 anthropic_provider 通路：受控 --restricted＋Claude Code 沙箱，禁写 .git，无 --network\n  multi-ai delegate implement agy-cli ...  # agy 已验收版本，Gemini 只改文件，禁命令，无 --network，联网工具不可控\n仅macOS；cwd须为Git工作树顶层，默认拒绝未提交修改；SUMMARY置于cwd之外。\nCodex 固定受控 workspace-write；--network 仅 Codex 支持，允许命令访问任意网络地址，网络写入无法事后核对。运行前后记录HEAD/status/文件变化；不提交，不支持resume。 "
        );
    } else if legacy == Some("llm-run") || topic == Some("text") {
        println!(
            "文本接口：\n  multi-ai text <alias> [prompt] --input FILE --out FILE [--json]\n  multi-ai text run --task NAME [--domain NAME] --input FILE\n  multi-ai text dispatch --domain NAME [--kind review|map|debate] --input FILE\n  multi-ai text profiles|domains|aliases [--json]\n  multi-ai text list-models [--json]  # 联网，需凭据\n\n--input 可重复，--input - 接收stdin；--image支持png/jpg/webp。\n--thinking auto|on|off，--effort low|high|max，--max-tokens N。\n--timeout-ms / --headers-timeout-ms / --idle-timeout-ms 单位毫秒。\n--stream / --no-stream；--quiet；--legacy。\n--resume 需 --out，同身份完整结果才复用；非Git恢复需 --source-id。\nstdout完整正文或JSON；stderr进度；partial不证明成功。"
        );
    } else {
        println!(
            "示例：\n  multi-ai routes --json\n  multi-ai run kimi-k3-cli --prompt-file evidence.md --cwd /path/to/repo --out review.md\n  multi-ai review --input evidence.md --text-ready --outdir reviews --seats 2\n  multi-ai verify --findings review.md --cwd /path/to/repo --out verify.md\n  multi-ai text glm --input evidence.md --out answer.md\n\nrun/review/verify：--timeout、--headers-timeout、--idle-timeout 单位秒。\n--only ROUTE… / --exclude ROUTE…；--no-metered；--agentic；--resume。\nreview/verify：--exclude-family FAMILY… / --author-run RUN_ID 排除实施方家族；账本里 --cwd 有实施记录时默认排除，--allow-same-family 放开。\nrun/review/verify：发送前 lint 宿主结论句式（stderr 警告，--strict-blind 拦截）；<!-- host-claim -->…<!-- /host-claim --> 段剔除后发送，原文留在运行目录 host-claims.json。\nAPI只读实际附带的正文，不能读取cwd路径；客户原件仅在明确授权范围使用。\n反馈：multi-ai feedback --run UUID --report ATTEMPT-ID --accepted N --evidence TEXT\n  [--false-positive N --duplicate N --uncertain N --screen-min N --rework-min N]\n实施反馈：[--technical passed|failed] [--adoption adopted|partial|deferred|discarded] [--outcome merged|merged-after-rework|discarded --rework-items N --rework-rounds N --defect-tags tag1,tag2]\n批量反馈：multi-ai feedback --batch OUTDIR --from verdicts.tsv（id accepted false_positive uncertain evidence；Tab分隔；可选 screen_min rework_min outcome rework_items rework_rounds defect_tags）\nrun/review/verify/batch/delegate 接受 --task-type X 与可选 --card CARD；run/review --canary-file FILE 接收本地已知答案 JSON 数组，不发送给模型。\n默认source=agent；人工决定需 --source human --human-confirmed 与明确用户证据。\n顺序复用自动保留历史；同输出并发立即失败；旧引擎缓存失配可能重新请求。\nreview --dry-run 保留额度采集行为；需要纯离线检查使用 routes 或 doctor。"
        );
    }
    Ok(())
}
fn find_executable(command: &str, config: &Config) -> Option<PathBuf> {
    let candidates = if command.contains('/') {
        vec![PathBuf::from(command)]
    } else {
        config
            .environment()
            .get("PATH")
            .map(|s| std::env::split_paths(s).map(|p| p.join(command)).collect())
            .unwrap_or_default()
    };
    candidates
        .into_iter()
        .find(|p| p.is_file() && fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0))
}
fn doctor(config: &Config, args: &Args) -> Result<i32> {
    let audit = config.routes_audit()?;
    let mut rows = Vec::new();
    let mut versions = crate::implement::VersionCache::default();
    let only = args.all("only");
    for name in &only {
        config.route(name, false)?;
    }
    for route in &config.routes {
        if (!only.is_empty() && !only.contains(&route.id))
            || args.get("task-type").is_some_and(|task| {
                !(route.fits_task(task) || args.has("brief") && task == "implement")
            })
        {
            continue;
        }
        let mut row =
            json!({"route":route.id,"pool":route.pool,"family":route.family,"live_checked":false});
        row["delegation"] = crate::delegate::capability_with_versions(config, route, &mut versions);
        if let Some(alias) = &route.api_alias {
            let meta = config.alias_metadata(alias, &Args::default())?;
            let provider = meta["provider"].as_str().context("provider missing")?;
            let available = !config.first_key(config.provider(provider)?).1.is_empty();
            row["kind"] = json!("api");
            row["credentials_configured"] = json!(available);
            row["ready_to_attempt"] = json!(available);
        } else {
            let executable = route.argv.first().context("missing route executable")?;
            let available = find_executable(executable, config).is_some();
            row["kind"] = json!("cli");
            row["executable_available"] = json!(available);
            row["login_verified"] = json!(false);
            row["ready_to_attempt"] = json!(available);
            if let Some(shell) = config.claude_shell(route)? {
                let configured = !shell.key.is_empty();
                row["anthropic_provider"] = json!(shell.provider);
                row["credentials_configured"] = json!(configured);
                row["ready_to_attempt"] = json!(available && configured);
            }
        }
        rows.push(row);
    }
    if args.has("brief") {
        let ready: Vec<_> = rows
            .iter()
            .filter(|row| {
                if args.get("task-type") == Some("implement") {
                    row["delegation"]["roles"] == json!(["implement"])
                        && row["delegation"]["available"] == true
                        && row["pool"]
                            .as_str()
                            .is_some_and(|pool| crate::review::blocked(pool).is_none())
                } else {
                    row["ready_to_attempt"] == true
                }
            })
            .map(|row| {
                json!({
                    "id": row["route"], "pool": row["pool"], "family": row["family"],
                    "kind": row["kind"], "delegate": row["delegation"]["roles"],
                    "network_flag": row["delegation"]["network_flag"],
                    "web_tools_uncontrolled": row["delegation"]["web_tools_uncontrolled"],
                })
            })
            .collect();
        let value = json!({
            "offline":true,"unavailable":rows.len() - ready.len(),"routes":ready,
            "config_audit":{
                "routes_source":audit.routes_source,
                "shadowed":audit.shadowed_builtin_ids.len(),
                "non_builtin":audit.non_builtin_ids.len(),
                "modified":audit.modified_builtin_ids.len(),
            },
        });
        return runtime::stdout_line(format_args!("{value}")).map(|_| 0);
    }
    let warnings = version_warnings(&rows);
    for warning in &warnings {
        eprintln!("⚠️  {warning}");
    }
    if !args.has("json") {
        eprintln!("路由配置来源：{}", audit.routes_source);
        for (label, ids) in [
            ("被遮蔽的内置通路", &audit.shadowed_builtin_ids),
            ("本地独有通路", &audit.non_builtin_ids),
            (
                "执行或选路配置有变化的内置通路",
                &audit.modified_builtin_ids,
            ),
        ] {
            if !ids.is_empty() {
                eprintln!("{label}：{}", ids.join(", "));
            }
        }
    }
    let value = json!({"engine":"multi-ai-rust","version":env!("CARGO_PKG_VERSION"),"platform":format!("{}-{}",std::env::consts::OS,std::env::consts::ARCH),
        "offline":true,"python_node_required":false,"warnings":warnings,"routes":rows,"config_audit":audit});
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(0)
}
/// An upgraded vendor CLI silently disables delegation; one line per vendor version says so.
fn version_warnings(rows: &[Value]) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    rows.iter()
        .filter(|row| row["delegation"]["version_validated"] == false)
        .filter_map(|row| {
            let d = &row["delegation"];
            let (actual, expected) = (d["version"].as_str()?, d["validated_version"].as_str()?);
            let revalidate = d["revalidate"]
                .as_str()
                .unwrap_or("cargo test --locked --test delegate_cli installed_ -- --ignored");
            seen.insert((actual.to_owned(), expected.to_owned())).then(|| {
                format!(
                    "{} 等通路的受限委派已停用：本机 {actual}，已验收 {expected}。重新验收：{revalidate}（见 docs/CLI-ISOLATION.md）",
                    row["route"].as_str().unwrap_or("-")
                )
            })
        })
        .collect()
}
fn install_config(args: &Args) -> Result<i32> {
    let directory = std::env::var_os("MULTI_AI_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| runtime::home().join(".config/multi-ai"));
    runtime::private_dir(&directory)?;
    let profiles = if let Some(path) = args.get("from") {
        let value =
            fs::read_to_string(path).with_context(|| format!("read configuration {path}"))?;
        let parsed: Value = serde_json::from_str(&value)?;
        if !parsed["providers"].is_object() || !parsed["aliases"].is_object() {
            bail!("source is not a model profile configuration");
        }
        value
    } else {
        include_str!("../config/profiles.json").into()
    };
    let mut created = Vec::new();
    let mut skipped = Vec::new();
    for (name, content) in [
        ("profiles.json", profiles.as_str()),
        ("routes.json", include_str!("../config/routes.json")),
    ] {
        let path = directory.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(content.as_bytes())?;
                file.sync_all()?;
                created.push(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => skipped.push(path),
            Err(error) => return Err(error.into()),
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(
            &json!({"created":created,"preserved":skipped,"credentials_copied":false})
        )?
    );
    Ok(0)
}

pub async fn main_entry(argv: Vec<String>) -> Result<i32> {
    let ledger = crate::ledger::Ledger::start(&argv)?;
    let result = main_entry_inner(argv).await;
    if let Some(ledger) = ledger {
        ledger.finish(match &result {
            Ok(code) => *code,
            Err(error) if error.downcast_ref::<UsageError>().is_some() => 2,
            Err(_) => 1,
        });
    }
    result
}

async fn main_entry_inner(argv: Vec<String>) -> Result<i32> {
    let executable = argv
        .first()
        .and_then(|p| Path::new(p).file_name())
        .and_then(|p| p.to_str())
        .unwrap_or("multi-ai");
    let legacy = match executable {
        "ai-review" => Some("ai-review"),
        "llm-run" => Some("llm-run"),
        _ => None,
    };
    let tokens = &argv[1..];
    if tokens
        .first()
        .is_some_and(|s| s == "--version" || s == "-V")
    {
        println!(
            "multi-ai {} (Rust native, macOS arm64 first release)",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(0);
    }
    if tokens.is_empty() || tokens[0] == "help" || tokens[0] == "--help" || tokens[0] == "-h" {
        print_help(tokens.get(1).map(String::as_str), legacy)?;
        return Ok(0);
    }
    if legacy == Some("llm-run") {
        let command = &tokens[0];
        let raw = &tokens[1..];
        let args = if ["codex", "grok"].contains(&command.as_str()) {
            Args {
                raw: raw.to_vec(),
                ..Args::default()
            }
        } else {
            parse_args(raw)?
        };
        if args.has("help") {
            print_help(Some("text"), legacy)?;
            return Ok(0);
        }
        return crate::api::text_command(&Config::load()?, command, &args).await;
    }
    let command = &tokens[0];
    if command == "text" {
        let sub = tokens.get(1).map(String::as_str).unwrap_or("help");
        let raw = if tokens.len() > 1 { &tokens[2..] } else { &[] };
        let args = if ["codex", "grok"].contains(&sub) {
            Args {
                raw: raw.to_vec(),
                ..Args::default()
            }
        } else {
            parse_args(raw)?
        };
        if sub == "help" || args.has("help") {
            print_help(Some("text"), None)?;
            return Ok(0);
        }
        return crate::api::text_command(&Config::load()?, sub, &args).await;
    }
    let args = parse_args(&tokens[1..])?;
    if args.has("help") {
        print_help(Some(command), legacy)?;
        return Ok(0);
    }
    validate_review_args(command, &args)?;
    if command == "stats" {
        return crate::stats::command(&args);
    }
    if command == "consensus" {
        return crate::consensus::command(&args);
    }
    if command == "handoff" {
        return crate::handoff_show::command(&args);
    }
    if command == "scorecard" {
        return crate::scorecard::command(&args);
    }
    if command == "install-config" {
        return install_config(&args);
    }
    if command == "outcome" {
        return crate::outcome::command(&args);
    }
    if command == "stop" {
        return crate::ledger::stop_command(&args);
    }
    if command == "feedback" {
        if args.positional.first().is_some_and(|v| v == "findings") {
            return crate::verdicts::command(&args);
        }
        if args.has("apply") {
            bail!("--apply is only for feedback findings");
        }
        return runtime::feedback_command(&args);
    }
    if command == "pack" {
        return crate::delegate::pack_command(&args);
    }
    if command == "_broker" {
        crate::broker::serve(
            Path::new(args.get("packet").context("missing --packet")?),
            Path::new(args.get("audit").context("missing --audit")?),
        )
        .await?;
        return Ok(0);
    }
    let config = Config::load()?;
    match command.as_str() {
        "recommend" => crate::scorecard::recommend_command(&config, &args),
        "routes" => {
            let mut value = config.public_routes(args.get("task-type"))?;
            let mut versions = crate::implement::VersionCache::default();
            for entry in value.as_array_mut().context("routes not array")? {
                let route = config.route(entry["id"].as_str().unwrap(), false)?;
                entry["capabilities"]["delegation"] =
                    crate::delegate::capability_with_versions(&config, &route, &mut versions);
            }
            if args.has("json") {
                runtime::stdout_line(format_args!("{}", serde_json::to_string_pretty(&value)?))?;
            } else {
                runtime::stdout_line(format_args!(
                    "{:<24} {:<17} {:<13} MODEL / SOURCE / USE WHEN",
                    "ROUTE", "POOL", "FAMILY"
                ))?;
                for route in value.as_array().context("route list is not an array")? {
                    let delegation = &route["capabilities"]["delegation"];
                    let implementation = if delegation["roles"] == json!(["implement"]) {
                        if delegation["available"] == true {
                            " [implement: ready to attempt]".into()
                        } else {
                            format!(
                                " [implement: unavailable — {}]",
                                delegation["reason"].as_str().unwrap_or("unknown")
                            )
                        }
                    } else {
                        String::new()
                    };
                    runtime::stdout_line(format_args!(
                        "{:<24} {:<17} {:<13} {} / {}{}{}{}",
                        route["id"].as_str().unwrap_or("?"),
                        route["pool"].as_str().unwrap_or("?"),
                        route["family"].as_str().unwrap_or("?"),
                        route["model"].as_str().unwrap_or("unknown"),
                        route["model_source"].as_str().unwrap_or("CLI default"),
                        route["guidance"]["use_when"]
                            .as_str()
                            .map_or_else(String::new, |guide| format!(" / {guide}")),
                        route["guidance"]["sunset"]
                            .as_str()
                            .map_or_else(String::new, |date| format!(" [计划下线 {date}]")),
                        implementation,
                    ))?;
                }
            }
            Ok(0)
        }
        "doctor" => {
            if args.has("brief")
                && ["updates", "models", "live"]
                    .iter()
                    .any(|key| args.has(key))
            {
                bail!(
                    "doctor --brief is offline and cannot be combined with --updates, --models or --live"
                );
            }
            if args.has("updates") {
                crate::updates::command(&config, args.has("json")).await
            } else if args.has("models") {
                crate::api::models_check(&config, &args).await
            } else if args.has("live") {
                crate::review::command(&config, "probe", &args, legacy.is_some()).await
            } else {
                doctor(&config, &args)
            }
        }
        "delegate" if args.positional.first().is_some_and(|v| v == "implement") => {
            crate::implement::command(&config, &args).await
        }
        "delegate" => crate::delegate::command(&config, &args).await,
        "batch" => crate::batch::command(&config, &args).await,
        "run" | "review" | "dispatch" | "verify" | "probe" | "usage" | "status" | "reset" => {
            crate::review::command(
                &config,
                if command == "review" {
                    "dispatch"
                } else {
                    command
                },
                &args,
                legacy.is_some(),
            )
            .await
        }
        _ => bail!("Unknown command: {command}. Use multi-ai help."),
    }
}
