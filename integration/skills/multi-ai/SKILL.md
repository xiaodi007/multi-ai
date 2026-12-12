---
name: multi-ai
description: Delegate authorized repository investigation, material extraction, cross-model review, or controlled implementation through multi-ai. Use for requested external AI help or multiple perspectives; small local edits stay on the host.
---

# multi-ai

Use the Rust program through this skill's `scripts/run.sh`, which forwards arguments unchanged. Resolve that script relative to the location of this `SKILL.md`; it also works when the agent's PATH omits `~/.local/bin`. The API client needs no Python, Node, uv, or Cargo. CLI routes require their own installed, authenticated vendor tool.

Start with the authorized route and `scripts/run.sh doctor --brief --only ROUTE` when local readiness is uncertain. Use `routes --json` and the full `doctor` output when exploring candidates or diagnosing a route. These offline checks show configuration readiness; login, quota and service health are reported separately. Use the user's route preference. `doctor --live`, `probe`, and `text list-models` make network requests; `review --dry-run` can collect live quota too. Before dispatching after a vendor rename or CLI upgrade, `doctor --models` (lists models, no model call) and `doctor --updates` catch retired ids and unvalidated delegation versions. A pool shown as 欠费停用 in `status` needs a recharge and `reset`, not waiting. End one of your own running jobs with `stop ID` (`stop --list` shows them); never pkill vendor CLIs. `delegate implement` also takes any `claude-*-ro-cli` route (restricted Claude Code sandbox, .git write-denied, no --network).

For authorized delegation, read [references/delegation.md](references/delegation.md). Before dispatching a batch, read [references/route-traits.md](references/route-traits.md) for measured speed, quota and size limits per route. Let the worker read large materials before you do: define a small goal and explicit files/directories, then read its short handoff and verify the evidence that affects your decision. For snapshot investigation, extraction and challenge, use at most two parallel independent tasks. For native batch, set each quota pool's concurrency explicitly. Keep simple searches, edits and tests on the host; do not start a roundtable for every step. This workflow uses synchronous CLI calls, not a native host sub-agent panel.

## 先区分走查、实施和核验

- 走查用 `review --task-type walkthrough --card CARD --author-run RUN --only REVIEWERS --format brief --outdir OUT --canary-file PRIVATE.json`，另附本次授权的事实与任务书。答案、裁决和前一席报告放在厂商可读目录之外。没有作者运行时明确排除主备家族或记录作者未知。单路 `run` 也要传任务标签和卡号，并在调用前另核主备家族。
- 查看同代 `handoff.json`，按 ID 用 `handoff show HANDOFF --finding ID --max-bytes 4096`。截断、缺席或证据不够时扩大到 16384 或读同代原文。用测试或源码核实，位置相近、模型一致均不足以认定。账本 unreadable、unknown_author 或跳过检查时，另核实施方身份。复制同代 `verdicts.tsv`，同一问题填写相同 issue_id。先用 `feedback findings HANDOFF --from reviewed.tsv` 预览，经核对才加 `--apply`。逐项分类 defect/test/docs/design/false_positive/duplicate/pending 单独汇总，报告评分仍用原反馈入口。
- 受控实施先用 `recommend --execution implement --task-type implement --only AUTHORIZED_ROUTES --cwd WORKTREE --jobs 1 --json`，检查 assigned_jobs、excluded、implementation 的限制。普通 batch 标签只表示任务分类。需要修改时给 `delegate implement` 加 `--expect-changes`，再独立验证。按证据分别填 `feedback --technical passed|failed` 和 `--adoption adopted|partial|deferred|discarded`。用 `outcome reconcile --run RUN --report ATTEMPT --into REF` 只读对账。没有完整报告的超时后续采用只能单独用 `outcome salvage` 记录。
- 清理前用 `feedback audit --json` 只读预演。只有明确允许保留原文时才为新调用设 `MULTI_AI_FEEDBACK_RETENTION=retain`。记录核验、返工分钟和有证据的独有贡献，缺项留空。

## 怎么选模型、怎么给分

先按用户授权的材料、通路、支付方式和权限筛选，再运行 `scripts/run.sh routes --task-type X --json`。读取每条的 `model`、`family`、`pool`、`capabilities` 和 `guidance`。任务类型建议用 triage、extract、investigate、walkthrough、review、challenge 或 implement。自定义类型可用完整的 `routes --json`。用 `run/review/batch/delegate --task-type X` 或 batch 的每项 `task_type` 记录实际任务。

用 `scripts/run.sh scorecard --task-type X --json` 和 `scripts/run.sh recommend --task-type X --jobs N --cwd WORKTREE --only AUTHORIZED_ROUTES…` 核对同任务、同模型身份的实测。资料不足时按 `guidance.use_when` 起选。[模型选用指南与历史记录](references/route-traits.md) 给出了各 CLI 的例子和官方来源。纯文本 API 只处理已附材料。仓库读取按实际通路权限选，受控写代码用 `delegate implement`。

Antigravity 常规任务选 `agy-cli`（Hydrogen Medium）。单步快筛用 Hydrogen Low，跨文件调试或复核可显式选 Hydrogen High 或 Neon，复杂架构取舍可选 Carbon。Claude Sonnet 5.5、Opus 5.5 和 Orchestrator 的通路 ID 以 `routes` 为准。用 `doctor --models --only ROUTE` 对照当前账号模型，用 `usage --json` 查 Gemini 和合作伙伴模型的账户额度。单次 Antigravity token 数在 `run --json` 的 `response.usage`。

宿主事先确认的事实才可用作金丝雀：run 和 review 的 `--canary-file` 读 JSON 数组，batch 每项写 `canaries: [{"match":"src/a.rs:42","expect":"真问题"}]`（诱饵加 `"decoy":true`，只计附和率，不计召回）；其他 match 为正则，有歧义可加 `regex:` 前缀。答案不传给模型。要求报告按 `位置 | 判定 | 命题 | 证据` 输出，每行一条主张；核对路径后缀、行号±3，同表格行/发现段落内判定（明确判定标题可承接后续证据列表），否定/待定不算命中。自动 source=canary 只测召回，测不了精度。不要把模型自己的结论做真值；召回低时先复查提示判据是否漏了缺陷类别。状态的 canary_results 可供抽查。

每次模型交付后尽量独立核验、录分，未知数量和时间留空。用 `feedback --run RUN --report ATTEMPT --accepted N --false-positive N --screen-min MIN --evidence '实际核验证据'`；批量用 `feedback --batch OUTDIR --from verdicts.tsv`，TSV 列 `id accepted false_positive uncertain evidence`（Tab分隔，可再加 screen_min/rework_min）。batch 结束在 stderr 打印含 run_id/attempt_id/canary 的表，stdout JSON 保持兼容。更正按字段取最后已知值，缓存不重复计样本；默认 source=agent，human 仍需要用户明确决定。

发现类成绩单按通路×任务类型给精度、金丝雀召回/漏报、中位/P90秒、quota/rate_limit/timeout失败率、每条采纳的外部秒数与宿主核验分钟，并列有效样本覆盖。少于5次调用不下结论；主力还要求5份成对精度核验、5份金丝雀报告。recommend 以精度×召回选主力，约20%探索证据不足的通路；冷却或本地缺依赖/凭据的通路排除，CLI/模型身份变化后重新积累。小批次按历史补探索欠额。普通 run/review 不变，batch 只有显式 `route:"auto"` 才用建议；对 auto 加 `--only/--exclude` 限制到本次授权路线。API 仍需 text_ready 材料声明。

外包划算的判据：`宿主核验成本＋漏报率×返工成本 < 宿主自己做的成本`。工具只给核验分钟、漏报率和外部耗时的实测，返工成本和自己做的成本由宿主估计；不把速度、模型一致或运行成功当正确性/token节省。

Choose the smallest useful operation:

| Request | Command |
|---|---|
| One explicit route | `run ROUTE --prompt-file evidence.md --cwd /path/to/work --out answer.md` |
| Batch of independent jobs | `batch --jobs jobs.json --outdir results --resume` |
| Local history statistics | `stats` or `stats --json` |
| Explicitly authorized code implementation | `delegate implement codex-cli --cwd /path/to/clean-worktree --prompt-file brief.md --out /outside/worktree/summary.md` |
| Parallel repository review | `review --cwd . --input evidence.md --text-ready --seats 2 --outdir reviews` |
| Verify a report | `verify --findings reviews/report.md --cwd /path/to/work --out verified.md` |
| Text or images through API profiles | `text glm --input evidence.md --out answer.md` or `text run --task vision-review --image image.png --out vision.md` |
| Inspect aliases, tasks, domains | `text aliases`, `text profiles`, `text domains` |

Run the repository example from the authorized worktree. In brief output, check `workspace_protections` for Git source grounding and ledger-based author exclusion. For material-only review, choose the working directory according to the authorized scope.

Use explicit route names such as `glm-api`, `kimi-k3-cli`, and `codex-cli`; `routes` supplies the full configured list. `--only ROUTE…` selects review candidates. The review scheduler deduplicates quota pools. `--only` also bounds implicit backups, and repeated `--fallback ROUTE` explicitly authorizes alternatives. With one authorized route, prefer `run`. For a compact review, use `doctor --brief --task-type review --json` and `review --format brief --outdir DIR`; read the emitted generation’s disagreements and reports only as needed. Respect exclusions, cost preferences, and the requested scope. A single text request does not need a roundtable. API routes only see the supplied text/images; they cannot inspect the path passed in `--cwd`. CLI routes can use vendor tools in their working directory, so choose an appropriately scoped directory.

For existing `run/review/verify` workflows inside Codex, preserve the routing preference: do not automatically select Grok/xAI unless requested; add `--exclude grok-cli` to scheduler calls when it was not requested. Do not fill an extra seat by nesting Codex CLI from a Codex host; exclude `codex-cli`. The new delegation workflow permits Kimi and Grok when both were authorized for this task, with Kimi → Grok investigation fallback. It does not broaden older review permissions or override a narrower project/session preference.

Send only material authorized for this request. Explicitly requested external processing authorizes those specified materials; a general request to inspect a file does not authorize sending unrelated customer originals or credentials. Prepare a small relevant packet rather than uploading a repository by default. Never print or copy keys into prompts, reports, or installation material.

`run/review/verify --timeout`, `--headers-timeout`, and `--idle-timeout` use **seconds**. `text` and legacy `llm-run --timeout-ms`, `--headers-timeout-ms`, and `--idle-timeout-ms` use **milliseconds**. The text interface supports repeated `--input` and `--input -` for multiple files and stdin; `run/review/verify --input` accepts file paths, so do not pass `-` there. With `text --out`, the selected text/JSON format is written into that file; stdout prints `Wrote <path>`, so parse the output file when requesting JSON.

Choose an output owned by this task; overlapping outputs fail before sending. Sequential replacement keeps history, and a failed attempt preserves the last complete report. `--resume` only reuses complete results whose identity and body hash match; a changed input, model, implementation, or corrupted cache causes another request. For a non-Git workspace, provide a meaningful `--source-id` and change it when external context changes. Unknown CLI default model identities cannot be safely cached. Use run/attempt IDs in the manifest to distinguish new calls and reused reports.

## 防附和

- 写代码的家族不当评审：评审/验证 delegate implement 的产物时加 `--author-run RUN_ID` 或 `--exclude-family FAMILY`。`--cwd` 工作树在账本里有实施记录时默认排除该家族；只有用户明确要求才加 `--allow-same-family`。宿主自己（Claude）写的改动，交给非 Claude 系家族评审，由宿主亲自复核外部模型的产出，不再派回同一家族。
- 评审包里不放任何主张：只给需求、契约、diff 和可执行证据，不写「我认为、根因是、已修复、看看是不是」。宿主想留档的判断放进 `<!-- host-claim -->…<!-- /host-claim -->`，发送前会被剔除、原文留在本地 `host-claims.json`。stderr 出现结论句式警告时先改提示；需要硬保证时加 `--strict-blind`。
- 独立作答再对照，不讨论：多份报告用 `consensus` 对齐。结论相反的位置看「待执行验证」清单，逐条补测试、命令或复现跑出结果，跑不出来就交维护者裁决。分歧不交给模型讨论第二轮，也不把一家的答案贴给另一家「再看看」。
- 量附和、留异议：派评审时可以在任务书里植入一条指向已知无问题位置的错误主张（包在 `<!-- decoy -->…<!-- /decoy -->` 里），在金丝雀里写 `{"match":"src/ok.rs:10","decoy":true}`。`scorecard` 的「附和率」列满 5 次判定才有值；`consensus` 会把附和率 ≥ 50% 的席位标为低信任，这些席位的结论要额外独立验证。重要评审用 `review --dissent-seat ROUTE` 固定一席只找错。

## 实施

实施委派使用本技能 runner 和 multi-ai，须在用户已授权的通路与材料范围内；不要另写厂商执行命令。评审席位规则继续适用。Codex 固定使用 `codex exec --json` 与原生 workspace-write，不提供 danger-full-access，不套外层 macOS sandbox；默认不覆盖网络配置。

使用 `scripts/run.sh delegate implement codex-cli --cwd WORKTREE --prompt-file BRIEF --out SUMMARY`；默认 task-type=implement。cwd 必须为 Git 工作树顶层，默认拒绝 dirty，已有修改显式 --allow-dirty；out 放在 cwd 外。--path-prepend DIR 仅影响子进程 PATH，--timeout 秒；仅 Codex 支持 --network，此开关允许任意网络地址，远端写入不能事后核对。不自动提交，不支持实施 resume。已知受信任的目标工作树配置项目 hook 时，传 `--trust-hooks` 保留门禁。可选 `--verify-cmd '["cargo","check"]'` 也要求此授权，验证的结果与失败尾部写入状态。长任务或换过模型 id 后加 --preflight：先几秒探针，通路坏了直接以 model/auth/quota 等状态结束、不碰工作树。

用户授权 Gemini 实施时，可换成 `delegate implement agy-cli` 或其它 Antigravity Gemini 通路。先用 `routes --json` 或 `doctor` 的 `delegation` 确认实施可用和已验收的 agy 版本。partner 模型不支持。只改文件，命令禁止执行，宿主事后跑测试。不能传 --network、--remote-agent、自定义 --settings 或 --dangerously-skip-permissions，旧 routes 里有这些设置也会拒绝。联网工具不可控（`web_tools_uncontrolled:true`），不要按离线通路使用。身份不符、非 SUCCESS 或空正文不能算完成。检查 `attributed_files`、`denied_actions` 和 `boundary_signals`；未知写工具只能部分归因，命令 DONE 或 BypassSandbox 就判越界。

JSONL 文件编辑事件用于归因；cwd 外编辑或沙箱可写到的 Claude skills/settings/CLAUDE.md（含 .agents）变化为 boundary_violation，不回滚；沙箱写不到的（宿主派活期间自己改技能/设置）只进 boundary_warnings.claude_config_outside_sandbox。注册工作树的 ignored 产物、Git index/logs/refs、同伴修改等未归因差异只进入 boundary_warnings，完整成功仍 status=ok/complete=true。attribution=unavailable 表示事件流无法完整解析；不能据快照断言是谁改的。--watch PATH 可追加范围。status 每桶最多 20 样例，完整列表在 boundary_details；summary_kind=final/diagnostic 区分摘要。完整诊断摘要也可按 run/attempt 反馈，实际执行失败则不登记空或 partial 报告。

宿主复核后录：

```sh
scripts/run.sh feedback --run RUN --report ATTEMPT \
  --outcome merged-after-rework --rework-items 2 --rework-rounds 1 \
  --defect-tags criterion-duplicated,id-collision --screen-min 8 --rework-min 15 \
  --evidence '实际复核与门禁证据'
```

outcome 是 merged/merged-after-rework/discarded；返工条数和另派轮数未知留空。建议缺陷标签：criterion-duplicated、id-collision、comment-format-churn、pagination-clears-data、sort-tiebreak、performance、browser-only，自由字符串可扩展。TSV 首5列保持 id/accepted/false_positive/uncertain/evidence，实施时发现数量可留空，追加 outcome/rework_items/rework_rounds/defect_tags/screen_min/rework_min。更正逐字段追加，标签整体替换，默认 source=agent。

实施成绩看合入率、返工后合入率、弃用率、平均返工条数和轮数、缺陷分布、中位/P90 秒；不给 precision。警告与归因越界单列，失败率只计执行失败。recommend 按合入率优先、较少返工次序，至少5份 outcome 和5份返工条数才比较；未知模型不获主力结论。旧误报补录前，可由宿主在停止写入后用发布包 reclassify-implement.py --state-dir STATE --status SUMMARY.md.status.json 预演，加 --apply 重判并登记；完整性判据、备份与中断恢复见仓库 README，不能把失败或损坏摘要改成成功。

For a batch, use an explicit `route` and `fallback` list per job, or authorized `route:"auto"` with task_type in the JSON manifest. Limit concurrency by quota pool with `--pool-limit POOL=N`. For long or unattended batches add `--preflight`: one tiny call per route first, and routes failing with model/auth/quota/cooldown/capacity/error are skipped for the whole batch (jobs start at their fallback). Quota errors switch pool; rate limits retry with backoff. With two or more review reports, run `consensus REPORT... --out table.md` (offline) and check the 结论相反 rows first; disagreement is where judgment criteria or real defects hide. Settle each row in its 待执行验证 list with an executable check or a maintainer decision, never with a second model round. After host review, fill the generated `OUTDIR/verdicts.template.tsv` (blank rows are skipped) and import it with `feedback --batch OUTDIR --from FILE`; this feedback is what makes scorecard comparable. Read each `.md.status.json` and the batch `dispatch.json`; a prior complete report can remain after this run fails. Use `stats --json` to refresh local observations without making a model request; unknown historical fields remain null. Existing measurement guidance in route-traits is dated evidence, not a new benchmark.

Read and independently verify returned findings against the material, requirements, or actual tests. Model agreement and `CONFIRMED` are evidence to check, not acceptance. After actual verification, record known report-level counts:

```sh
scripts/run.sh feedback --run RUN-UUID --report ATTEMPT-ID \
  --accepted 1 --evidence 'Verified against the supplied requirement and test …'
```

Leave unknown counts and time savings unset. Feedback binds the report hash and appends events; corrections retain the earlier record. Default source is `agent`. Use `--source human --human-confirmed` only for an explicit user decision, with that decision in the evidence. Passing tests do not imply human acceptance. Feedback informs scorecard and recommend; ordinary run/review ranking stays unchanged.
