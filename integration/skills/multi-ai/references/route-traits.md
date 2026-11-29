# Model selection and route measurements

## 2026-11-28 模型选用指南

`routes --task-type X --json` 返回配置中的用途建议。按授权、能力、额度池和模型家族筛选，用当前身份的 `scorecard` 复核历史表现。下表的任务匹配是基于官方定位的起选建议。账户短请求只验证通路连通和模型选择。

| Antigravity 通路 | 适合的任务 |
|---|---|
| `agy-cli`（Hydrogen Medium） | 日常代码和材料调查，沿调用链定位，汇总进展 |
| `agy-gemini-4-hydrogen-low-cli` | 快速定位、简单分类、固定格式提取 |
| `agy-gemini-4-hydrogen-high-cli` | 跨文件复核、有状态流程和多步骤调试 |
| `agy-gemini-4-hydrogen-xhigh-cli` | 复杂依赖、难查的根因、复核业务不变量和找反例 |
| `agy-gemini-3.8-flash-low-cli` | 历史同款快筛、简短提取 |
| `agy-gemini-3.8-flash-medium-cli` | 历史同款日常读代码、摘要和定位 |
| `agy-gemini-3.8-flash-high-cli` | 原默认模型，复跑历史对照或做需要较多推理的调试 |
| `agy-claude-sonnet-4-6-cli` | 以另一家族复核多文件改动、测试覆盖或设计约束 |
| `agy-claude-opus-4-6-thinking-cli` | 对复杂设计、长期状态和难判的改动查找反例 |
| `agy-gpt-oss-120b-medium-cli` | 纯文本分类、结构化提取或补一份独立推理 |

Google 将 Hydrogen 用作快速执行模型，并用思考档位调节深度。上表的 Flash 3.8、Claude 4.6 和 GPT-OSS 路线计划于 2026-11-30 从 Antigravity 下线。复跑前用 `doctor --models --only ROUTE` 核对。Google 账上有两个额度组，Gemini 路线共用 `google`，Claude/GPT 路线共用 `google-partner`，后者的模型家族仍分别是 Anthropic 和 OpenAI。[Google Antigravity](https://antigravity.google/docs/models) · [Anthropic 模型](https://www.anthropic.com/news/models) · [GPT-OSS 模型卡](https://deploymentsafety.openai.com/gpt-oss/architecture)

| 其他 CLI 通路 | 适合的任务 |
|---|---|
| `codex-cli` | 本机配置 GPT-6.2 Sol，适合日常写代码、修复并跑测试。GPT-6.2 Astra 适合复杂工程和多阶段实施，GPT-6.1 Terra 侧重视觉与电脑操作，GPT-6 Luna 适合明确的小型高频任务。后面三项取决于当前 Codex 配置和账号。 |
| `grok-cli` | 本机账号默认 Grok 4.7，适合仓库探索、多步分析和证据复核。列表中的 Grok 4.7 Build Fast 适合时效优先的同类工作，消耗额度较多。Grok 4.6 和 4.5 可用于复跑既有基线，4.6 支持更高的思考档。已有批量归类及表格提取成绩仅供对应模型身份参考。 |
| `kimi-cli-default` | 本机 Kimi Code 默认 K3.1 Pro，适合长材料、连续多步调查和跨目录代码取证。若换到 K2.8 Preview，可用于常规调查或提取。 |
| `kimi-k3-cli` | 固定 K3，适合大仓库调用链、跨模块理解和长材料。K3 256K 适合单文件或范围明确的小任务；K3.1 Pro Highspeed 适合时效重要的长任务；K2.7 Code Highspeed 适合快速处理边界清楚的代码任务。速度档使用前核对套餐和剩余额度。 |
| `claude-deepseek-cli`、`claude-deepseek-ro-cli` | Claude Code 工具调用 DeepSeek V4 Pro，适合跟踪复杂后端逻辑、数据与接口契约，调查时可用只读通路。 |
| `claude-kimi-ro-cli` | Claude Code 工具调用 Kimi，适合读大仓库、迁移前梳理和跨文件提取。 |
| `claude-glm-ro-cli` | Claude Code 工具调用 GLM，适合中文材料与仓库代码对照、定点调查和 diff 复核。 |

模型快照或厂商账号变化后，以 `routes --json` 当前解析的模型及实际权限为准。受控实施入口是 `delegate implement`。[OpenAI 模型选择](https://developers.openai.com/api/docs/guides/model-selection) · [Grok 4.7 与 Fast](https://docs.x.ai/developers/grok-4-7) · [Grok 推理档](https://docs.x.ai/developers/model-capabilities/text/reasoning) · [Kimi Code 模型](https://www.kimi.com/code/docs/en/kimi-code/models) · [DeepSeek 模型](https://api-docs.deepseek.com/quick_start/pricing/) · [GLM 5.3](https://z.ai/blog/glm-5.3)

## 历史批量实测

Measured on 2026-10-17/18 in one Keel session: about 60 calls over three rounds (summarising 102 commits, classifying 46 issues, replaying 12 blind walkthroughs, judging 12 results). This reflects one account's quotas at that time, not vendor guarantees. Remeasure whenever a plan, CLI version or default model changes.

Implementation update on 2026-10-18 (offline, no new model measurements): native `batch` now handles per-pool concurrency, explicit fallback, backoff and exact-result resume. `stats` summarizes local history; `delegate implement codex-cli` provides the controlled code-writing route. The measurements below retain their original dates and workload.

## 怎么选模型、怎么给分（每次派活前）

以下历史偏好需要结合任务类型和本机成绩，不能当永久排名。先看 `scorecard --task-type X --json`，再 `recommend --task-type X --jobs N --cwd WORKTREE --only AUTHORIZED_ROUTES…`；始终收窄到用户授权的通路和材料。每次 run/review/delegate 带 `--task-type X`，batch 逐项写 task_type。recommend 不联网，只检查本地依赖、配置和冷却；就绪不代表登录或额度健康。

2026-10-18 宿主甄别反馈（用户提供，未在本轮重新调用模型）：Kimi 判真5条，核实5条属实；Grok 判真2条，核实0条属实。金丝雀0/2来自宿主提示判据漏了“冗余”类别，不能直接归罪模型。这里是发现条数，不能冒充5份独立核验报告；本轮没有将这些文字重复导入本地反馈。它提示了历史“Grok 主力”的结论需要按任务重新验，尚不足以宣布模型普遍优劣。

先从宿主确认的事实制作已知答案，用 `run --canary-file canaries.json` 或 batch 每项 canaries。格式 `[ {"match":"src/a.rs:42","expect":"真问题"} ]`；match 也可为正则（有歧义时加 `regex:` 前缀），位置按路径后缀/行号±3，要求同表格行或同发现段落有判定；明确判定标题可承接后续证据列表。答案留在本地，报告生成后自动写 source=canary。金丝雀只能测召回，测不了精度；不要用模型自己的结论当真值。召回异常先检查提示判据和输出格式，再评模型。

宿主核验后录 `feedback --accepted N --false-positive N --screen-min MIN --evidence TEXT`，未知项留空。批量可 `feedback --batch results --from verdicts.tsv`；TSV 首5列 id/accepted/false_positive/uncertain/evidence，以Tab分隔，可加screen_min/rework_min。更正追加但不重复相加，缓存反馈归回原调用。source=agent 是默认；human 必须有用户明确决定。

发现类 scorecard 按通路×任务类型显示精度、召回、失败率、秒数中位/P90和每采纳发现成本。调用不足5标样本不足；主力比较还需5份成对精度反馈及5份含金丝雀报告。模型/CLI指纹变化后，recommend 只使用新身份样本；以精度×召回选主力，约20%给未测充分通路，无主力则均匀探索，小批次按历史补欠额。冷却、缺CLI或无API凭据的路线排除。batch route:auto 按类型、cwd和text_ready分组，仍可用--only/--exclude限范围。

是否外包由宿主判断：`宿主核验成本＋漏报率×返工成本 < 宿主自己做的成本`。工具给外部秒数/采纳、宿主核验分钟/采纳和漏报率及有效样本数；返工成本、自己做的成本需要宿主估计，不自动宣称省token。

## 2026-10-24 本机累计记录复盘（stats/scorecard，约 800 次运行，未新调用模型）

- **当时的 agy-cli（Gemini 3.8 Flash High）**：未标任务类型的 64 次里精度 0.174，宿主核对样本仍少（scorecard 仍判样本不足）。这批成绩对应当时的模型和 CLI。
- **kimi-k3-cli**：69 次调用里 quota 17 次、因冷却跳过 162 次。只放第二意见席位，最多 2 并发；批量派活加 `--preflight`。
- **grok-cli**：triage 117 次失败率 0.026，仍是批量主力；复核 15 次精度 0.72、金丝雀 11/13。
- **codex-cli**：实施 148 次（gpt-6.1-sol，含按会话日志回填的旧记录）全部合入，约一半需宿主返工；复核时专查撞号、判据写两份、排序无兜底。

## Which route for which job (historical observations)

| Job | First choice | Second choice | Avoid |
|---|---|---|---|
| Read the repository and find problems (needs `--cwd`) | `grok-cli` | `kimi-k3-cli` | API routes, which cannot see `--cwd` |
| Fill a fixed table from a ≤100 KB packet | `grok-cli`, `kimi-k3-cli` | `text glm` | `run glm-api` on large input |
| Judge or merge short outputs (≤40 KB in, one table out) | `text glm` | `grok-cli` | — |
| Second opinion on the same packet | the family that did not write the first answer | — | the same family twice |

## Per route

**grok-cli** is the workhorse: 15 parallel jobs and no quota hits.
- Timing: a 100 KB table batch takes 7–9 min. A repository walkthrough takes 11–21 min with 4 running at once.
- Output: 3–16 KB.
- Limits: four at once was fine. Seven hours of continuous use did not hit a limit.
- It writes progress narration before the numbered list, so parse from the first `1.`.

**kimi-k3-cli** is slower, and its 5-hour window runs out.
- Timing: 2–14 min per job.
- Limits: after about 10 large jobs in one window it returned `403 You've reached your 5-hour usage limit`. Starting 4 at once then made all 14 remaining jobs fail within seconds.
- Run at most 2 at once, and budget about 8 large jobs per window. Use it for the second-opinion seat, not the bulk.
- In the 10-17/18 build, the status file's `error` could hold unrelated git status lines. The 10-18 implementation selects the matching diagnostic line; old records still need the `.log` tail.

**kimi-k3-api** returned `429 insufficient balance`. Treat it as unavailable until it is topped up.

**glm-api / `text glm`** does not read the repository and fails on long output.
- `run glm-api` with about 130 KB input ended with `finish_reason=length`. `text glm --effort low --max-tokens 32000 --timeout-ms 1800000` succeeded on 100 KB.
- Ask for one short table. Long free-form answers get cut.
- With 6 at once, 2 of 12 got `429 code 1302` (rate limit). Run at most 4 at once, and retry failures one at a time.
- The client-data guard refuses text that looks like contract amounts. Replacing the numbers did not help. Pass `LLM_RUN_ALLOW_CLIENT_DATA=1` per call, only when the user has authorised that material.
- Text routes need `--text-ready`, otherwise they fail with `missing_input`.

**codex** (the MCP server) was disconnected that day. Untested via `codex-cli`.

## Sizing rules

- Split input into packets of ≤100 KB. Cap each item in a packet at about 3 KB of diff and 3 KB of task text, so one huge item cannot crowd out the others.
- Ask for a fixed table with a fixed first column, such as a commit hash. Then merge and count with a script, not with the host reading every answer.
- Size the output, not only the input. For GLM, ≤8 KB of output is reliable.
- For slow routes, give fewer and larger jobs instead of many parallel ones.

## Saving host tokens

- The host writes prompts and scripts, and reads only final tables and 2–3 spot checks. Raw packets and per-batch answers stay on disk.
- Have one model produce and a different one judge. The host then checks a couple of verdicts against the source: in the replay, 2 of 12 GLM verdicts needed correcting.
- Use `multi-ai batch --jobs jobs.json --outdir results --resume`, with one prompt per job and explicit per-pool limits. Complete results are reused only when identity and body hash still match; unknown model identities are rerun. The historical batch used a shell wrapper and per-route `xargs -P` limits.
- On a quota error, configure another pool in the job's `fallback` list (or `run --fallback ROUTE`). The 10-18 scheduler switches immediately and skips a cooled pool. Rate-limit errors such as 1302 retry with backoff. The historical run required the wrapper to perform this switch.
- The historical zsh `xargs` wrapper could fail with "command line cannot be assembled" when embedding long strings. Native `batch` reads prompt files and avoids that shell assembly path.


## 实施结果

Gemini 写代码用显式授权的 `delegate implement agy-cli`（或其它 agy Gemini 路由），不要用 `run` 当成受控实施。只验收 agy 1.5.19，`routes --json` / `doctor` 显示可用性，Antigravity 上的 Claude/GPT 路由不参与实施。此适配器只改文件，不执行命令，验证由宿主跑；拒绝 --network，但服务端联网工具不可控。看到 `attribution=partial`、`denied_actions` 或 `boundary_signals`，先核对工具证据再采用改动，不把空正文或失败结果当成完成。没有新增模型质量测量。

implement 默认类型不必重复传参。派活后先检查 attribution、boundary_warnings、summary_kind；快照警告只表示观测到外部变化，不能仅凭快照归因给实施方。完整归因越界诊断报告仍可 feedback，执行失败/partial 不算完整报告。

用 --outcome merged|merged-after-rework|discarded、--rework-items N、--rework-rounds N、--defect-tags tag1,tag2 和 --evidence 录宿主结论，未知数留空，沿用 --screen-min/--rework-min（分钟）。建议标签 criterion-duplicated/id-collision/comment-format-churn/pagination-clears-data/sort-tiebreak/performance/browser-only。TSV 增加同名下划线列；更正按字段最后已知值，标签整体替换。

实施成绩单按历史 model 区分身份，以已知 outcome 算合入率、返工后合入率、弃用率，按已知数计算平均返工条数/轮数，给缺陷直方图及中位/P90 秒，不计算 precision。警告/归因单列，不计执行失败；越界同时执行失败仍按内层原因计失败。主力比较需至少5次调用、5份 outcome 和5份返工条数，合入率优先、低返工次序。换模型、身份未知或样本不足继续探索。旧快照误报可离线重判后补录；只认完整内层 response exit 0 和与 last-message 对应的完整摘要，不猜历史 model。
