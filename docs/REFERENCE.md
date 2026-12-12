# multi-ai 完整参考（中文）

> 这是 multi-ai 的完整使用参考与各版本行为说明。入门介绍见仓库根目录的 [README](../README.md)（English）/ [README.zh-CN](../README.zh-CN.md)（中文）。

源码 v0.2 新增低成本委派：`pack` 离线材料快照，`delegate investigate|extract|challenge TARGET` 执行 Kimi/Grok 受限调查或 API 材料加工，返回短交接与可核验完整报告。使用前查看 `doctor` 的委派能力；完整流程、边界和指标见 [DELEGATION.md](DELEGATION.md)。下方 GitHub 下载示例仍指已发布 v0.1.0；本轮 v0.2 可从源码构建或使用本地生成的发布包。

Rust 原生多 AI 工具，统一使用 `multi-ai`；`ai-review` 与 `llm-run` 二进制别名已弃用，暂保留旧调用语义。首版验收 macOS Apple Silicon；API 请求、调度、报告、输出锁和反馈均在同一程序中执行。安装后的工具本体无需 Python、Node、uv 或 Rust 编译器。

厂商 CLI 是可选依赖：使用 Codex、Grok、Antigravity、Kimi Code 或 Claude Code 通路时，仍需安装对应 CLI 并登录。纯 API 通路不依赖这些 CLI。

## 安装与回退

### 从 GitHub Release 安装

源码与发布入口为 [xiaodi007/multi-ai](https://github.com/xiaodi007/multi-ai)。仓库已公开，任何 GitHub 账号都可下载。下例使用 GitHub CLI 下载固定版本；下载与安装所需的 `gh`、`tar` 不属于工具运行依赖。

```sh
gh auth login
gh release download v0.1.0 --repo xiaodi007/multi-ai \
  --pattern 'multi-ai-0.1.0-aarch64-apple-darwin.tar.gz' \
  --pattern 'multi-ai-0.1.0-aarch64-apple-darwin.tar.gz.sha256'
shasum -a 256 -c multi-ai-0.1.0-aarch64-apple-darwin.tar.gz.sha256
tar -xzf multi-ai-0.1.0-aarch64-apple-darwin.tar.gz
cd multi-ai-0.1.0-aarch64-apple-darwin
```

在解压后的 v0.1.0 归档目录执行原归档命令（它不含本轮新增开关；本轮功能需从源码构建 v0.2）：

```sh
shasum -a 256 -c SHA256SUMS
./install.sh
multi-ai --version
multi-ai routes
multi-ai doctor
# 让 Codex 与 Claude Code 发现独立的 multi-ai skill
./install-skills.sh
```

安装到 `~/.local/lib/multi-ai/<版本>/multi-ai`。本轮源码包新安装推荐 `--no-legacy-aliases`，只管理 `~/.local/bin/multi-ai`；此开关不会删除已有旧别名。省略开关仍创建两个弃用别名以兼容现有调用，分派逻辑继续保留。若该目录尚未在 PATH 中，请在自己的 shell 配置中加入它；安装脚本不修改 shell 启动文件。

首次安装导入当前 `~/.claude/skills/multi-llm-pipeline/references/model-profiles.json`，并创建内置 `routes.json`。已有 `~/.config/multi-ai/profiles.json` 和 `routes.json` 原样保留；不会复制 `.env` 或凭据。

安装前自动创建私有备份，成功后输出 `BACKUP_DIR=…`。按该输出回退：

```sh
./rollback.sh /完整路径/到/BACKUP_DIR
```

回退恢复原入口的文件或符号链接及权限。原有配置从未被覆盖；本轮新建配置仅在内容哈希仍匹配时删除，之后修改的配置与入口会保留并提示。旧源码、凭据、业务目录和运行历史均保留。安装脚本只管理上述入口、版本二进制及新配置；另行更新的 skills 和启动脚本需要使用各自的备份回退。

发布包提供新用户 skill 安装以及已有 skill 迁移两种入口：

```sh
./install-skills.sh
./rollback-agent-skills.sh /该脚本输出的/BACKUP_DIR
```

新 skill 默认安装到 Codex 的 `~/.agents/skills/multi-ai` 和 Claude Code 的 `~/.claude/skills/multi-ai`；已有同名目录完整保留。Codex 用 `$multi-ai`，Claude Code 用 `/multi-ai`，也可按描述自动选择。旧 Codex 的 `~/.codex/skills` 入口可用 `--codex-dir` 显式选择；发现、权限、旧入口兼容及隔离验证见 [AGENT-INTEGRATION.md](AGENT-INTEGRATION.md)。安装不会让本机凭据同步到云端会话。

已有独立 multi-ai skill 可升级受管理文件：

```sh
./install-skills.sh --upgrade
./rollback-agent-skills.sh /该脚本输出的/BACKUP_DIR
```

升级保留用户修改并提供合并指南。`update-skills.sh` 仅作为该升级命令的兼容转发，不再安装或更新 `ai-review`、`multi-llm-pipeline` 技能；发布包也不再携带旧技能模板。机器上已有旧技能、命令和权限项按调用点清单交由宿主处理，不自动改写其他仓库。历史旧技能备份仍可用 `rollback-skills.sh` 恢复。

安装／升级脚本支持 `--home DIR` 和 `--templates DIR` 供隔离验证，程序配置与凭据不随 skill 安装复制。

### 从源码开发与构建

开发者可克隆仓库，运行测试并生成本地发布包：

```sh
gh repo clone xiaodi007/multi-ai
cd multi-ai
cargo test --locked
./scripts/package.sh
cd dist/multi-ai-0.2.6-aarch64-apple-darwin
./install.sh --no-legacy-aliases
./install-skills.sh --upgrade
```

构建需要 Rust/Cargo 和 macOS 开发工具；运行发布包不需要它们。产物位于 `dist`，包含二进制、安装／回退、skill 安装和升级脚本、multi-ai skill 模板、文档、`SHA256SUMS`、tar.gz 和归档校验和。构建后按上文在 `dist/multi-ai-<版本>-aarch64-apple-darwin` 中安装。打包不上传、不提交；生成的构建目录和发布包不进入源码 Git，通过 Releases 分发。

## 使用

```sh
# 离线查看真实配置身份；CLI 默认模型无法确定时显示 unknown
multi-ai routes --json
multi-ai doctor

# API 只接收明确附带的材料
multi-ai text glm --input evidence.md --out answer.md
multi-ai text run --task review --input evidence.md --out answer.md

# 厂商 CLI 通路可以使用自己已有的工具能力
multi-ai run kimi-k3-cli --prompt-file evidence.md --cwd /path/to/repo --out review.md

# 并行评审及备援；API 通路需要附带正文
multi-ai review --cwd . --input evidence.md --text-ready --outdir reviews --seats 2
multi-ai verify --findings review.md --cwd /path/to/repo --out verify.md

# 批量任务与历史统计
multi-ai batch --jobs jobs.json --outdir results --resume
multi-ai stats
```

`run/review/verify` 的超时单位是**秒**；`text` 和旧 `llm-run` 的 `--timeout-ms`、`--headers-timeout-ms`、`--idle-timeout-ms` 单位是**毫秒**。文本接口未指定 `--out` 时 stdout 输出正文或 JSON；指定后相应格式写入文件，stdout 打印 `Wrote <path>`，`--quiet` 仅控制调度提示。`--input` 可重复，`--input -` 接收 stdin；图片支持 PNG、JPEG、WebP，每张最多 5 MiB。任务、领域和圆桌配置沿用原 profiles：

```sh
multi-ai text aliases
multi-ai text profiles
multi-ai text domains
multi-ai text dispatch --domain product --kind debate --input evidence.md --out discussion.md
multi-ai text run --task vision-review --image screenshot.png --out vision.md
```

`doctor` 默认检查本地配置、凭据是否配置及 CLI 是否可执行。Kimi、Grok 或 Antigravity 的本机版本与已验收版本不一致时，在 stderr 与 `warnings` 中提示。`doctor --live` 和 `probe` 使用额度探测实际调用。`doctor --models` 联网拉取模型列表，配置选用的模型缺失时退出码为 1，并列出账户提供但配置尚未引用的模型。`doctor --updates` 列出 Claude Code、Codex、Kimi、Grok 和 Antigravity 的本机与最新版本，Kimi、Grok 和 Antigravity 有新版时提示升级后需重新验收委派。`review --dry-run` 仍会采集额度。纯离线检查使用 `routes` 或 `doctor`。

## 通路、配置与凭据

离线 `doctor --json` 的 `config_audit` 显示路由来自二进制内置清单还是用户整文件覆盖。它列出被遮蔽的内置 ID、本地独有 ID，以及执行或选路字段有变化的同名 ID。`doctor --brief --json` 只给来源和三个计数。差异涵盖完整清单，`--only` 和 `--task-type` 只筛选通路检查结果。

| 新通路 | 旧 ai-review 名称 | 额度池 | 模型来源 |
|---|---|---|---|
| `agy-cli` | `agy` | `google` | 固定 `gemini-4-hydrogen-medium` |
| `agy-gemini-4-*-cli` | 同名去掉 `-cli` | `google` | 显式选择 Hydrogen、Neon 或 Carbon 的具体推理档 |
| `agy-gemini-pro-orchestrator*-cli` | 同名去掉 `-cli` | `google` | 选择 Neon、Carbon 或 Argon 规划器组合，家族为 `mixed` |
| `agy-claude-*-cli` | 同名去掉 `-cli` | `google-partner` | 显式选择 Claude Sonnet 5.5 或 Opus 5.5 的具体推理档，家族为 `anthropic` |
| `grok-cli` | `grok` | `xai` | CLI 默认，未知 |
| `codex-cli` | `codex` | `openai` | 共用配置解析；取不到保持 unknown |
| `glm-api` | `glm` | `zhipu` | profiles 别名 `glm` |
| `deepseek-pro-api` | `deepseek` | `deepseek-api` | profiles 别名 `deepseek-pro` |
| `claude-deepseek-cli` | `claude-ds` | `deepseek-api` | Claude Code 壳配置 |
| `claude-*-ro-cli` | `claude-*-ro` | 对应厂商池 | `anthropic_provider` 解析：`anthropicModels.main/small`，缺省取 `models.pro/fast` |
| `kimi-cli-default` | `kimi` | `kimi-code` | CLI 默认，未知 |
| `kimi-k3-cli` | `kimi-k3` | `kimi-code` | 固定 `kimi-code/k3` |
| `kimi-k3-api` | `kimi-k3-api` | `moonshot-api` | profiles 别名 `kimi-k3` |

`multi-ai routes --task-type review --json` 可筛出有相应任务建议的通路。机器可读字段 `guidance` 包含任务类型、适用情况和已公告的下线日期。用途是基于官方定位的起选建议，实测结果使用 `scorecard` 和 `recommend` 核对。模型、额度池、权限和授权范围共同决定候选通路。

Antigravity 的额外档位使用 `run ROUTE`、`verify --by ROUTE`、`review --only ROUTE` 或批次的显式 `route`。也可以用 `recommend --only ROUTE...` 比较获授权的具体档位。`explicit_only` 保留给这些主动选择，默认评审、备援、探测和支路探索继续使用默认通路。

默认配置按 2026-12-11 的 Antigravity 账号模型列表更新，移除了 Flash 3.8、Claude 4.6 和 GPT-OSS 120B 的旧通路。已存在的 `routes.json` 由用户维护。可用 `multi-ai doctor --models --only ROUTE` 批量核对当前账号和所配通路，`doctor --live --only ROUTE` 会实际发起一次请求。 [Google Antigravity 模型](https://antigravity.google/docs/models)

`multi-ai usage --json` 把 Antigravity 的两个 5 小时和周额度组分别列为 `google` 与 `google-partner`。单次调用 `multi-ai run ROUTE --json` 的 `response.usage` 返回 Antigravity 提供的输入、输出、推理、缓存读取和总 token 数。账户剩余比例来自 `/usage`。

通路带 `anthropic_provider` 时，以 Claude Code 为外壳调用该厂商 profiles 的 `anthropicBaseUrl`：子进程环境清空后只注入该厂商 key（`ANTHROPIC_AUTH_TOKEN`）、地址与模型名，去掉宿主 `ANTHROPIC_*`／`CLAUDE*` 变量和其他厂商 key；`CLAUDE_CONFIG_DIR` 指向状态区的私有目录，跑完删除，用户 settings、hooks、插件与全局 CLAUDE.md 不加载。未配置 key 时不启动。权限由通路 argv 决定，示例只读通路用 `--restricted --strict-mcp-config --tools Read,Grep,Glob`。

`delegate implement` 也接受带 `anthropic_provider` 的通路（如 `delegate implement claude-kimi-ro-cli --cwd 工作树 ...`）：通路配置的 argv 被替换为受控实施参数——`--restricted`（文件工具限于 cwd、拒绝 bypassPermissions）、`--tools Read,Grep,Glob,Edit,Write,Bash`、`acceptEdits`、Claude Code 沙箱（Bash 只在系统沙箱内、不允许出沙箱、默认不联网）以及禁止写 `<cwd>/.git/**`。前后快照、HEAD 变化检测与不自动提交沿用 Codex 实施的检查；`--network` 只支持 `codex-cli`。2026-10-24 用 DeepSeek 实测：cwd 内改文件与跑脚本可行，写 HOME、Write 工具越界、`git commit`、外网均被拒；沙箱放行临时目录（与 Codex workspace-write 相同），需要时用 `--watch` 让快照报告。

保留原有 rank、订阅／计费分类、额度冷却和按额度池去重规则。多个报告、模型家族及额度池分别统计；两个额度池不能证明两份意见认知独立。新 `run` 使用明确通路名，旧名称仍在旧入口中保留原义。

配置默认内置于程序，用户文件位于 `~/.config/multi-ai`：

- `routes.json` 管理 CLI 参数、额度池、家族、能力、排序、超时和用途建议。API 通路引用别名。已有自定义 `routes.json` 的安装以该文件为准，可从源码的 `config/routes.json` 合入新增通路和用途字段。
- `profiles.json` 管理 API provider、模型、环境覆盖、别名、任务、领域、圆桌及提示词。
- `MULTI_AI_CONFIG_DIR` 可以指定配置目录；`MULTI_AI_STATE_DIR` 可以指定运行状态目录。

环境配置按“非空进程变量 → 当前目录 `.env` → 新配置目录 `.env` → 旧 `~/.config/multi-llm-pipeline/.env`”填补缺失值。凭据变量沿用 `DEEPSEEK_API_KEY`、`KIMI_API_KEY`／`MOONSHOT_API_KEY`、`ZHIPU_API_KEY`／`GLM_API_KEY`；日志和公开通路信息不输出密钥。

只有按角色选模型时才应用相应模型环境变量；显式 pin 保留原义。例如 `glm` 会遵循 `GLM_MODEL`，`kimi-k3` 会遵循 `KIMI_K3_MODEL`，`deepseek-pro` 显式使用 `deepseek-v4-pro`。`routes` 展示与请求共用同一个解析器。

## 报告、恢复与反馈

`feedback audit [--state-dir DIR] [--json]` 离线列出失效原因和同哈希副本预演。旧记录和默认新记录只按原件正式计分。新调用可显式使用 `MULTI_AI_FEEDBACK_RETENTION=retain` 或 `statistics`。停用标记、清单副本、进度目录和历史清理的边界见[反馈证据说明](FEEDBACK-EVIDENCE.md)。预演不会修复记录或影响推荐。

同一输出及重叠目录由顶层文件锁保护，冲突立即失败，不启动模型、不修改另一轮状态。顺序复用输出会保存旧报告与运行元数据；失败不会替换上一份完整报告。原始响应、历史和运行 manifest 保存在私有状态目录 `~/.local/state/multi-ai`，未识别文件不会清理。

`--resume` 只复用身份与正文哈希均匹配的完整结果；变更输入、源码、模型、配置或实现版本、损坏缓存及 partial 都会重新执行。非 Git 工作区恢复需显式 `--source-id`；其值应随外部材料或上下文变化。Python／Node 旧缓存保留，但 Rust 升级首次恢复会失配，可能重新请求。CLI 缓存也绑定客户端可执行、相关脚本及已知模型配置；默认模型身份无法可靠确定时不缓存，`--resume` 会说明并重新请求。取消及超时会终止厂商 CLI 进程组；父进程被 SIGKILL 时，只承诺文件锁自动释放，不保证杀掉所有孤儿后代。

主 AI 在实际验收后按报告代录反馈：

```sh
multi-ai feedback --run RUN-UUID --report ATTEMPT-ID \
  --accepted 2 --false-positive 1 --duplicate 0 --uncertain 1 \
  --evidence '依据实际测试结果及需求逐项核验；证据位置：…'
```

至少提供一个发现数量或实施字段及证据；不知道的数量或筛选／返工时间留空。反馈绑定报告哈希并追加保存，更正需录入新的事件，原记录保留。默认 `source=agent`；只有用户明确决定，才可加 `--source human --human-confirmed` 并记录其明确意见。模型的 `CONFIRMED` 和测试通过都不自动代表人工采纳。`scorecard` 汇总实际反馈；`recommend` 提供显式建议，普通 run/review 保留既有选路行为，batch 仅在 `route: "auto"` 时应用建议。

完整兼容语义和边界见 [COMPATIBILITY.md](COMPATIBILITY.md)。

## 评审交接与跨轮对照

普通 `run` 与 `batch` 外层不猜类型。新 `review` 与 `dispatch` 按 `--kind` 记 review、explore 或 verify，默认 review。单独的 `verify` 记 verify，实施默认 implement。显式 `--task-type` 优先，batch 逐项标签优先于全局。不会重判历史 dispatch。任务卡取 `--card` 或 `AI_LEDGER_CARD`。同代交接记录 card、task_type、author_run、excluded_families 与每席 family、attempt_id 及核验数。作者未知时保持空值，执行过账本检查不表示查到了作者。

`review --canary-file FILE` 与 run 共用本地已知答案解析器。可同时用 `--format brief` 或 `--with-consensus` 生成同代可填模板。每个成功席位独立核对，失败席不计零召回，缓存按原调用去重。答案文件不能兼作 prompt、background 或 input，也不能与受管输出或整个评审输出目录重叠。请把它与本地状态、历史报告放在厂商 CLI 可读范围以外。此选项不向请求附加答案，也无法阻止有文件访问能力的客户端读取已授权目录内的其他文件。

```sh
multi-ai doctor --brief --task-type review --json
multi-ai review --cwd . --only kimi-k3-cli --fallback grok-cli --no-quota \
  --input evidence.md --text-ready --outdir reviews --format brief
multi-ai review --cwd . --only kimi-k3-cli --fallback grok-cli --no-quota \
  --background requirements.md --input current-diff.md --text-ready \
  --outdir reviews --format brief --since-run EARLIER_RUN_UUID
```

`review/dispatch --only` 同时约束首轮和隐式备援。使用可重复的 `--fallback ROUTE`
显式指定备援名单。备援仍遵守初始额度池去重、排除家族、计费与能力约束。没有
`--only` 或 `--fallback` 时沿用默认备援选择。例中的 `--no-quota` 使用本地额度快照。

`--format brief` 或 `--with-consensus` 启用评审交接，要求 `--outdir`。
`--format brief` 在 stdout 返回至多 4 KiB 的 JSON，分歧与发现正文可按需读取。每次生成
`OUTDIR/runs/RUN_UUID/handoff.json`。`review --progress-dir DIR` 可将运行进度指向其他目录，
交接分代仍在 `OUTDIR/runs`。同代包含 `dispatch.json`、`findings.json`、
`disagreements.md`、`feedback.tsv` 及 `reports/` 下的报告和状态。路径以
`OUTDIR` 为基准，可用文件哈希核对。完整交付写齐该代后先更新 `OUTDIR/handoff.json`，再逐个同步顶层兼容报告。机器读取以
交接指针指向的分代为准。顶层报告是逐文件投影，进程中断或席位变化都可能留下前一代文件。
请直接读取当次分代的 `reports/`。如顶层另有 Markdown，stderr 会提醒，顶层 `dispatch.json`
带 `compatibility_projection_has_extra_markdown`。投影写入错误记录在 `compatibility_projection_errors`。
部分成功或失败保留顶层上一份成功指针。brief 含当前派发状态、失败席位与分代相对文件名，
可从 stdout 或 stderr 给出的分代路径读完整交接。退出码按席位完成度判断。

建议每条主张单独写成 `| 位置 | 判定 | 命题 | 证据 |`，或写独立的 `主张：…`、`命题：…`、`Claim: …` 字段。明确命题按完整文字匹配，判定列与证据列分开。不同阈值、同处不同命题以及同席相反意见保留独立锚点。旧格式仍允许按位置和近行归组，无法证明命题相同，需回读。短引用只在同组给出匹配全路径、授权 Git 快照可核验且后缀无歧义时才据此核对源码。逐席原引用见 `citations`，快照内的唯一性不能推及整个项目。

`top_findings` 按可核查性和分歧排列，优先分歧，其次全席、多席和单席发现。相同层级内，
显式判定标题优先。报告之间按通路名排列，同一报告内按原文出现顺序排列。显式发现标题及其正文在交接中作为一个范围，
只有定位行的所有范围均归属于同一个已显示项、且该行无分歧时，才把它折叠为额外位置。
只有文件名的引用、以及一席在相邻行留下多条独立标题的定位，保留各席各自的原文锚点，供宿主判断是否相关。
完整 `handoff.json` 以 `extra_locations` 指向这些定位行，简版显示 `extra_locations_count`。
`omitted_findings` 统计首屏未显示的定位发现组。`unaligned_count` 另计全部未定位项，
`top_unaligned` 优先展示标题形式的摘要，至多 3 条。`omitted_unaligned` 统计未显示的条目。
`read_full_recommended` 为真时，按 `read_full_reasons` 打开同代的 `findings` 或
`reports`。零席时 `reports` 为 `null`，可读取 `findings` 和派发状态。
缺席、失败、漏显定位项、出现未定位项，以及席位交付了正文但未提取出定位项，都触发此提示。
简版和同代交接的 `workspace_protections` 记录源码核验和账本作者家族排除的状态。省略
`--cwd` 时两项为 `skipped_no_cwd`。指定目录后仍需有可核对的 Git 文件身份，且前后身份一致，
源码核验才为 `checked`。账本排除的 `checked` 表示运行过账本检查，是否命中取决于该工作树的实施记录。
账本不可读或有坏行时标为 `unreadable`，关联到无法识别的实施方时标为 `unknown_author`。已知家族仍然排除。需要明确独立性时，使用 `--author-run` 或 `--exclude-family` 并检查主备家族。
有未被发现索引覆盖的文字时提示 `uncovered_prose`，由读取者判断这些内容是否需要核验。
使用 `--since-run` 时，`delta_unreported_count` 与 `delta_ambiguous_count` 任一非零也会触发。
这些字段在字节预算压缩后仍保留。报告中无位置、无标记的自然语言结论可能未进入索引，合入结论仍需查原文。

需要核验某一项时，可用简版返回的 `handoff` 路径和 `finding_id` 读取原文片段。

```sh
multi-ai handoff show reviews/runs/RUN_UUID/handoff.json \
  --finding FINDING_ID --max-bytes 1536 --json
```

该命令离线读取指定分代，完整及部分成功的分代均可使用。`excerpts` 中的 `report` 相对分代目录，
`byte_start` 和 `byte_end` 是报告原文区间。默认输出 JSON，`--max-bytes` 取值 512 至 16384，
包含整个 stdout JSON 的转义与行末换行。`truncated` 和 `omitted_excerpts` 提示正文被截断或有片段未显示。
先为各席首段留正文，再考虑附带片段。短片段完整容纳后，剩余空间供其他片段使用。
读取器校验索引及报告哈希。旧代缺少锚点或一个旧 ID 对应多条记录时，请回读该代的原报告。

把本轮模板复制到可编辑位置，只填已经核验的行。下面的命令复用现有报告哈希校验：

```sh
cp reviews/runs/RUN_UUID/feedback.tsv reviewed.tsv
multi-ai feedback --batch reviews/runs/RUN_UUID/reports --from reviewed.tsv
```

### 逐项核验和去重

```sh
GEN=reviews/runs/RUN_UUID
cp "$GEN/verdicts.tsv" reviewed.tsv
multi-ai handoff show "$GEN/handoff.json" --finding FINDING_ID --max-bytes 4096
# 核验后填写 reviewed.tsv
multi-ai feedback findings "$GEN/handoff.json" --from reviewed.tsv --json
multi-ai feedback findings "$GEN/handoff.json" --from reviewed.tsv --apply
multi-ai feedback findings "$GEN/handoff.json"
```

先读简报。1536 字节适合预览，实质核验可先取 4096。遇到 `truncated`、`omitted_excerpts`、争议或高风险时升到 16384，仍不足则读同代报告。每行对应一个原文锚点，保留前四列 `finding_id seat byte_start byte_end`。后四列全空时跳过。核实后填入以下内容，列间用单个 Tab。

| 列名 | 填法 |
|---|---|
| issue_id | 宿主核验后的问题编号，使用英文字母、数字、点、短横线或下划线。多席报告同一问题时用相同编号，同处不同问题分开编号 |
| verdict | defect 可复现缺陷、test 测试补强、docs 文档修正、design 既定设计、false_positive 事实误报、duplicate 重复、pending 待核 |
| evidence | 源码位置、测试结论、复现依据或待核原因。单行，不能含 Tab |
| screen_min | 该条核验分钟，可留空。更正时留空保留上次已知值 |

命令校验分代、清单、每席正文和 UTF-8 区间，支持部分成功中有报告的席位。仅 `--apply` 追加到私有运行目录 `finding-verdicts.jsonl`，重复导入相同记录不会重复追加。预览和应用均拒绝末行不完整或新增后将超过 32 MiB 的日志。来源默认 agent，只有明确用户决定可用 `--source human --human-confirmed`。缓存席仅列入 `reused_reports`，回原分代裁决。旧代缺少绑定时使用旧报告级反馈。

汇总的 `issues` 列出各项对应的席位及原文范围。`counts` 在每类内按问题编号去重，同一问题的相反主张可在不同类别出现。缺陷、测试和文档三种有用结论对同一编号须一致。`unique_useful` 只表示已核验记录中仅该席报告的有用问题，检查 `complete_coverage`、未核验数、漏显正文和作者家族后再解释。空白不计误报。逐项汇总不改变成绩单。需要计分时仍按报告实际核验结果填原 `feedback.tsv`，避免把既定设计算成误报、把待核算成零。历史裁决不会附加到下一轮提示。

`--since-run RUN_UUID` 对照同一个 outdir 里完整的一代。`findings.json` 按本轮实际发送的
提示哈希记录证据身份，有工作树指纹时同时包含未提交改动。若显式给出 Git `--cwd` 且其
比对前后指纹一致，交接会在本地校验引用路径和行号，支持反引号内的文件级引用与明确行区间。
文件级引用按相对路径识别，文件名需匹配已知名称或常见后缀。含点号的代码标识符、版本号和 `stdout/stderr` 等斜杠术语保留为未定位发现。
引用无法落地时标 `ungrounded: true`
并降低展示顺序，仍保留完整发现。没有可核查的工作树时该字段为 `null`。

跨轮匹配独立于 `finding_id`，优先参考同文件相同源码片段，其次参考相近行及描述用词，
最后记录精确位置相同的弱匹配。只有双方唯一的最佳候选会附上基线 ID 和
`match_strength`。如果源码依据或完成席位发生变化，交接中会记录差异。回引误报不会隐藏报告。
「本轮未重报」需要宿主区分修复与漏报。
中文摘要按连续汉字的相邻二字组合参与相似度计算。两轮已核查到不同源码片段时，同一行只能凭
相似描述建立关联。若只依据同位置，展示「同位置有基线发现，待核对」。
定位发现和未定位发现各有同代唯一的 `finding_id`。索引中的 `anchors` 指向报告文件名和原文 UTF-8 字节区间。
如果宿主已核验某个基线定位发现为误报，可重复传 `--prior-fp FINDING_ID`。旧代 ID 若对应多条记录，会拒绝该参数。
有源码或相似描述支撑
的匹配才会展示旧误报提示。若相近位置的源码片段已改变，标为「源码片段已改动，历史误报需重新核对」。跨轮数据留在本地处理，发送的评审 prompt 不含旧发现与旧裁决。
相同文件在不同轮次的证据身份可核验，匹配结果仍只是核验线索。

`run/review --background FILE` 可重复，按路径排序去重并放在前缀，`--input` 材料按调用顺序
附在其后，任务书置于末尾。`--stable-prefix` 在没有 `--background` 时也可显式采用
先材料后任务的顺序。评审交接模式也使用这个顺序。批量任务可在清单逐项写 `background` 路径数组，
相对清单解析，按路径稳定排序并前置。建议将静态契约放在 `--background`，本轮 diff 放在 `--input`。
`pack` 的文件顺序由材料清单排序固定，原生 API 材料委派在有序源码之后附任务。
上述顺序为供应商前缀缓存创造条件，实际命中与 token 降幅由供应商 usage 和同题对照验证。

### Keel 冻结评审离线回放

从仓库根目录执行。若没有私有冻结包，省略 `--frozen` 即可单独运行合成对照和候选目标。

```sh
cargo build --locked --offline
python3 scripts/benchmarks/keel_review_replay.py --binary target/debug/multi-ai --strict-candidates \
  --frozen /path/to/private/corpus/frozen
```

脚本锁定首轮私有 Keel 冻结包的校验和清单，逐文件核验哈希。在 1536、4096、16384
字节预算下按 ID 检查原文、偏移和截断元数据，并在临时副本验证等长单字节篡改会被拒绝。
脚本另用本地 `cat` 路线把原报告交给当前解析器重跑，核对两席原文字节并输出新的索引统计。
原报告留在私有目录。截断数、重新解析的条数和分歧数只记录观测值。

合成对照保护明确的正反判定、多义短名、同线异题、同席相反意见与 Unicode 原文回读。另两例分别要求普通语句中的 `false`
和「确认」不产生缺陷极性，以及同簇已有可核验全路径时保留该路径。
默认退出码 0 表示硬核验和对照通过，仍需查看 JSON 的 `targets`。启用
`--strict-candidates` 后，只要一个目标未达即返回 2。硬核验失败返回 1。
整个回放在临时目录使用本地假适配器，不调用真实模型或读取用户凭据。

对照全文与简版补读的成本、核对第二席独有问题或复算同题配对时，见[同题评测](PAIRED-EVALUATION.md)。字节量、外部等待、宿主用量和核验时间分别计量。

## 批量调度与本地统计

`batch` 读取 JSON 清单，路径相对清单所在目录。任务 id 只用字母、数字、下划线和短横线且不可重复；每项生成独立的 `<id>.md`、`<id>.md.status.json` 与缓存。所有输出先取整目录锁，冲突在模型调用前失败。

```json
{
  "pool_limits": {"xai": 2, "kimi-code": 1},
  "jobs": [
    {
      "id": "review-one",
      "prompt_file": "brief.md",
      "cwd": "../worktree",
      "route": "kimi-k3-cli",
      "fallback": ["grok-cli"]
    }
  ]
}
```

```sh
multi-ai batch --jobs jobs.json --outdir results --timeout 1800 \
  --pool-limit xai=2 --rate-limit-retries 2 --retry-delay-ms 500
multi-ai batch --jobs jobs.json --outdir results --timeout 1800 --resume --preflight
multi-ai run kimi-k3-cli --fallback grok-cli --prompt-file brief.md --out answer.md
multi-ai stats
multi-ai stats --json
```

每个额度池默认并发 2，清单或重复的 `--pool-limit POOL=N` 可覆盖。首选与备选均须明确列入清单，API 任务用 `text_ready: true` 声明 prompt 已含全部材料。quota 立即切到备选，池冷却期间后续任务跳过该池；5 小时用量错误在未提供重置时刻时保守冷却 5 小时。rate-limit（包括 429 code 1302）先按指数退避重试，CLI 默认额外重试 2 次、初始延迟 500 毫秒；原生 API 使用其已有重试机制，初始延迟 1000 毫秒，`--rate-limit-retries` 可覆盖次数，`--retry-delay-ms` 仅控制 CLI。重试、退避和备援共用每项的秒单位 `--timeout`；排队等待首个额度池不消耗预算。其他失败保留独立状态，退出码非零不妨碍其余任务完成。取消整个批次会停止排队任务并清理正在运行的 CLI 进程组，不再启动备援或新任务。

`--preflight` 先校验全部任务的输出路径，在输出目录锁内检查可恢复缓存，再对未命中任务涉及的通路（含备选）各发一次短探针。探针单独记为 `preflight` 运行，`--preflight-timeout` 默认 90 秒。结果为 `model`、`auth`、`quota`、`cooldown`、`error`、`empty` 的通路本批跳过，`route_attempts` 用 `preflight: true` 记录原因。没有可用通路的任务以探针状态结束（`model_calls=0`）。`timeout`、`transport`、`rate_limit` 和 `capacity` 保留在任务路径中。`capacity` 另记在 `dispatch.json` 的 `preflight_warnings` 中，由任务在自身时限内退避及尝试备选。

`--resume` 继续使用完整身份和正文哈希校验；成功备选也能直接恢复，未知模型身份仍重新执行。非 Git 任务用清单的 `source_id` 或全局 `--source-id` 标识真实材料版本。修改输入、模型、代码或策略身份后会重新请求，不保证“只看 id 跳过”。失败不替换上一份完整正文，须结合本轮 status 阅读。

### 失败分类与冷却

CLI 分类只使用诊断信道：Codex 的 stdout 只取 `error.message` 和 `turn.failed.error.message`，加上 stderr；`item.*`（包括工具输出和模型正文）不参与。Grok/Kimi 等结构化流只取错误字段；无法识别的输出保留兼容回退，但先剔除工具结果块。API 继续使用响应错误体及 HTTP 状态。

| 分类 | 诊断示例 | 处理 |
|---|---|---|
| `quota` | quota exhausted、usage limit | 额度池冷却，按原规则换备选；5 小时用量错误默认冷却 5 小时；余额不足、账户停用、请充值等欠费诊断记 `billing: true`，冷却 7 天直到充值后 `reset`，`status` 显示「欠费停用」 |
| `rate_limit` | 429、1302、too many requests | 预算内指数退避重试，不写池冷却 |
| `capacity` | at capacity、overloaded、server is busy、503、try a different model、temporarily unavailable | CLI 复用限流退避；run/batch 重试耗尽后可使用显式备选（含同池），不写池冷却 |
| `model` | `unrecognized_model`、`model_not_found`、model … does not exist、模型不存在 | 通路配置的模型 id 被拒；不写池冷却，run/batch 直接换显式备选；改通路模型 id 或 `doctor --models` 核对后再用 |
| `auth` | 独立的 401、403、Unauthorized、Forbidden、authentication | 首次冷却 10 分钟；同池连续第二次及以后冷却 240 分钟；实际非 auth 执行结果或手动 reset 清零连续次数 |
| `transport` | connection reset、network、EOF | 默认冷却 5 分钟 |
| `timeout` / `error` | 超时 / 其它失败（含输入过长） | 独立记录，不触发 auth 冷却 |

`capacity` 在 `stats --json` 的 `failures`、`scorecard --json` 和 `recommend --json` 的 `failure_rates` 中独立计数／展示；历史记录保留原分类。API 的 HTTP 分类和重试规则保持原语义。review/verify 席位调度规则不变。

误冷却或修复登录后，可用已有入口离线解除（不会调用模型）：

```sh
multi-ai status
multi-ai reset openai     # 清指定额度池及连续 auth 次数
multi-ai reset --all      # 清全部额度池冷却
```

结束一个正在跑的运行（只认本机账本里未结束、且进程仍是同一 multi-ai 子命令的记录；子命令收到 SIGTERM 后自行结束厂商进程组）：

```sh
multi-ai stop --list
multi-ai stop 20261024T005326-90838   # 账本编号或其唯一前缀
```

`batch` 结束时的汇总表多一列 `fallback`，回落的任务另起一行写明原通路的状态与错误。

`stats` 只读本地运行记录，不加载 API 配置或凭据、不联网。它按记录中的实际通路汇总真实适配调用的次数、成功率、耗时中位数、P90、失败类型、输入与最终输出字节；缓存命中和未调用适配器的跳过记录单列。中位数对偶数样本取两数平均，P90 取 nearest rank（向上取整第 90% 位）；失败耗时也在样本内。历史记录缺字段会留空并显示有效样本数，不按当前配置猜历史模型。`--state-dir DIR` 可只读其他状态目录；丢失的进度目录会尽量用 manifest 回补，并报告缺失和损坏记录数。统计不证明答案正确或节省 token。

## 受控实施

```sh
multi-ai recommend --task-type implement --execution implement --jobs 1 --cwd WORKTREE --only codex-cli agy-cli --json
```

`--execution` 默认 batch。普通推荐保留标签和分配顺序，各候选的 `implementation` 显示能否受控实施及本地原因。只有 `--execution implement` 按实际实施适配器、CLI 版本和依赖、凭据及冷却状态先过滤再分配，主力评分只读实际实施记录。受控执行与推荐均核对适配器实际启动的客户端及模型指纹。只读通路使用自定义包装器时，受控 Codex 和 Claude 仍检查 PATH 下各自的客户端。无合格者时 `assigned_jobs=0`，查看 `unassigned_jobs` 和 `excluded`，不能放宽授权或自行换路。此命令不发模型探针，不验证工作树干净度、用户登录或额度。执行前检查 `shell_commands`、`network_flag` 和 `web_tools_uncontrolled`，按材料权限缩小 `--only`。普通 batch 的 implement 标签不会切换到实施入口。

新增 `--expect-changes`、业务决定、技术验收、超时后采用与 Git 对账用法见[实施结局](IMPLEMENTATION-OUTCOMES.md)。

使用独立的 `delegate implement` 入口，便于将会写代码的委派与只读评审、材料快照调查分别约束。`run codex-cli` 继续按既有只读配置运行。实施接受 `codex-cli`、带 `anthropic_provider` 的 Claude Code 外壳通路和 Antigravity Gemini 通路。各家使用自己的固定实施参数，不透传 routes 中额外的权限或目录参数。

```sh
multi-ai delegate implement codex-cli \
  --cwd /absolute/path/to/clean-worktree \
  --prompt-file /absolute/path/to/brief.md \
  --out /absolute/path/outside-worktree/summary.md \
  --timeout 1800 \
  --path-prepend ~/.nvm/versions/node/v24.19.0/bin
```

`--preflight` 先用同一可执行、模型和沙箱在空临时目录发一次极短探针（单独记为 `preflight` 运行，`--preflight-timeout` 默认 90 秒）。结果为 `model`、`auth`、`quota`、`cooldown`、`capacity`、`error`、`empty` 时不碰工作树，本次实施以该状态结束（`preflight` 字段带探针结果，`error` 以 `preflight:` 开头）；其他结果照常实施。

`--cwd` 必须是现存 Git 工作树顶层；主工作树和 linked worktree 都支持。默认拒绝任何未提交修改；确需在已有修改上继续时显式加 `--allow-dirty`，已有文件内容会参与前后比较。`--out` 放在工作树之外，避免输出锁与实施目录锁相互冲突。`--path-prepend` 可重复，仅影响子进程 PATH，不修改 shell 配置。`--timeout` 使用秒。

Codex 实施固定调用 `codex exec --json -C <cwd> -s workspace-write --skip-git-repo-check -o <暂存摘要>`，不再套外层 macOS sandbox。默认不额外覆盖 Codex 的网络配置；显式加 `--network` 时追加 `-c sandbox_workspace_write.network_access=true`，status 记录 `network: true`，否则记录 `false`。开启后 Codex 执行的命令能访问任意网络地址（包括远端），事后的 Git/mtime 核对看不到网络写入。建议宿主只在任务书里给本机私有库的连接串；数据库、对象存储由宿主预先启动，实施方连接使用。此入口不提供 `danger-full-access` 选项。写入边界由 Codex 自带的 `workspace-write` 加事后核对负责。仍需在提示中明确授权要读取、修改的材料；写权限限制不等于读取材料范围的自动证明。

换用 `delegate implement agy-cli`（或其它 family 为 `gemini` 的 agy 通路），须通过 agy 版本门禁，且不支持 `google-partner` 池里的 Claude/GPT 通路。先检查 `routes --json` 的 `capabilities.delegation` 或 `doctor` 的 `delegation`，应有 `roles:["implement"]` 和 `available:true`。内置 Gemini 通路已去掉跳过权限开关，普通 `run/review` 也不再自动跳过权限。自定义旧 routes 如仍带 `--dangerously-skip-permissions`，需手动从对应 Gemini 路由移除才可实施。实施拒绝该开关、`--remote-agent` 和自定义 `--settings`（包括放行命令的设置）。受控参数使用 accept-edits、沙箱和命令 deny，只允许文件改动；测试由宿主跑。拒绝 `--network`，`web_tools_uncontrolled:true` 表示联网工具不可控；`network:false` 只表示没开启 CLI 的网络开关，不承诺离线。

Antigravity 用 `init` 核对实际 cwd 和模型，身份不符不发布摘要。只认 `result.status=SUCCESS` 且非空的最终 `response`，不拿流式文本补正文。已知文件写工具的 `DONE` 路径记录到 `attributed_files` 或 `boundary_violations`，未知带路径工具降级为 `attribution=partial`。被拒动作在 `denied_actions`。如果终态省略拒绝列表，适配器从明确的命令权限拒绝事件补记。任何 `run_command` 的 `DONE` 或工具参数内的 `BypassSandbox: true` 都记入 `boundary_signals` 并判越界，不回滚。实测证据见 [CLI-ISOLATION.md](CLI-ISOLATION.md#antigravitygemini只改文件实施)。

运行前后记录 HEAD、`git status --porcelain` 和 Git 可见文件身份。默认只通过 `git worktree list` 扫描所属仓的注册工作树、共享 Git 元数据、`~/.agents` 和 Claude 配置（skills、settings*.json、CLAUDE.md），不遍历父目录所有兄弟仓。可重复 `--watch PATH` 追加范围。保留构建目录、会话目录剪枝和并发受管工作树排除；快照记录叶条目数及 `elapsed_ms`，内部符号链接不递归跟随。

Codex JSONL 的 `item.completed` / `file_change` / `changes[].path` 用于编辑归因：解析后的目标在 cwd 外即为归因越界，包括经符号链接指向外部的目标。快照差异分为 `git_ignored`、`git_internal`（.git 下除 config/hooks）、`nested_worktree`、`sibling_worktree_tracked`、`claude_config`（含 .agents）与 `other`。只有归因越界和沙箱可写到的 Claude 配置变化判 `boundary_violation`，不回滚。受控沙箱（Codex workspace-write、Claude 壳 restricted）只能写 cwd、`/tmp` 与 `TMPDIR`：解析符号链接后不在这些位置的 Claude 配置变化视为宿主并发修改，进 `boundary_warnings.claude_config_outside_sandbox`，不判失败。其余进入 `boundary_warnings`，执行完整成功时继续使用兼容状态 **`status=ok, complete=true, exitCode=0`**。警告表示观测到外部变化，不代表由实施方造成，也不证明没有其它写入。事件流缺失、损坏或未正常结束时标 `attribution=unavailable`，快照继续按上述规则核对。shell 命令事件不提供可靠写入目标，不能从其命令文本猜测归因。

status 每桶保存计数和最多 20 条样例，`boundary_violations` 也最多 20 条；完整差异和归因路径位于 `boundary_details` 指向的 artifacts/boundary-changes.json。完整摘要原子发布并登记为 run/attempt 报告，包括归因越界或 Claude 配置越界时的诊断摘要；此时保留非零退出、`complete=false`。`summary_published` 表示本轮是否发布，`summary_kind=final|diagnostic` 区分正式和诊断摘要。执行失败、超时或空正文继续保留上一份完整摘要。快照看不到网络写入、监测范围外或两次扫描间已恢复的变化。正常收尾的 stderr 最后一行固定为 `multi-ai: status=<status> exit=<code> run=<run_id> attempt=<attempt_id>`。

不自动提交，不支持实施恢复缓存。失败、取消、超时或额度耗尽均记录在 `<summary>.status.json`，失败保留上一份完整摘要；目录和输出冲突均在启动实施 CLI 前失败。测试不会调用真实外部模型。


## 怎么选模型、怎么给分

派活前先读 [route-traits](../integration/skills/multi-ai/references/route-traits.md)，再看本机成绩。`run`、`review`、`batch --task-type X`、`delegate` 接受自由字符串任务类型；batch 每项的 `task_type` 覆盖全局值。建议 `triage`、`review`、`investigate`、`extract`、`implement`、`walkthrough`。任务类型保存在 manifest、metadata、status 和 stats 的 `task_types` 分组中；`delegate implement` 省略时默认 `implement`；其他旧记录缺字段为 null，不猜类型。`stats --task-type X` 可筛选调用统计。

```sh
multi-ai scorecard --task-type triage --since 2026-10-18 --json
multi-ai recommend --task-type triage --jobs 10 --cwd /path/to/work --only kimi-k3-cli grok-cli
multi-ai run kimi-k3-cli --task-type triage --prompt-file brief.md \
  --cwd /path/to/work --out review.md --canary-file canaries.json
```

`canaries.json` 是数组，或直接放进 batch 每项的 `canaries` 字段：

```json
[
  {"match": "src/check.rs:42", "expect": "真问题"},
  {"match": "冗余.*保护", "expect": "真问题"}
]
```

金丝雀只采用**宿主已经确认的事实**。答案文件由本地读取。金丝雀只测召回，精度另由宿主核验。位置允许路径后缀和行号 ±3。其余 match 按 Rust 正则匹配，有歧义时可加 `regex:` 前缀。位置与判定须在同一表格行或同一发现段。明确判定的 Markdown 标题可承接空行、子标题和证据列表。推荐 `位置 | 判定 | 命题 | 证据` 表格。

`真问题`、`属实`、`CONFIRMED`、`accepted` 等明确判定表示肯定，独立判定值 `确认` 也可以。普通核查动作、代码中的真假值和围栏里的示例都不算裁决。`误报` 或 `REFUTED` 为否定，`待定` 或 `UNCLEAR` 保留未知。位置无明确判定不计肯定命中。其余 expect 在同范围的非围栏文字中核对原文。每份完整报告在 status 写 `canary_hits/canary_total/canary_results`，追加绑定报告哈希的 `source=canary` 反馈。失败席或不完整报告不自动计成功。

batch 保留 stdout JSON，同时在 stderr 打印 `id、route、status、seconds、run_id、attempt_id、canary` 表。用 TSV 一次录入宿主核验结果：

```sh
multi-ai feedback --batch results --from verdicts.tsv
```

batch 结束时在 outdir 写 `verdicts.template.tsv`：每个有完整报告的任务一行、id 已填，实施任务另带 outcome 等列。只填核对过的行即可，除 id 外整行为空的行导入时跳过。

TSV 首行为 `id<Tab>accepted<Tab>false_positive<Tab>uncertain<Tab>evidence`，每项一行；未知数量留空，至少一个数量或实施字段已知，evidence 必填。可再加 `screen_min`、`rework_min`（分钟）、`outcome`、`rework_items`、`rework_rounds`、`defect_tags` 列；实施反馈可以把发现数量列留空。默认 source=agent；human 仍需用户明确决定和 `--source human --human-confirmed`。全部行预检通过后才追加；无当前完整报告、正文被修改或不存在的 id 会拒绝整次导入；已登记的完整越界诊断摘要也可录入。更正继续追加，成绩单对同份报告每个字段取最后一个已知值，不把更正重复相加。缓存上的反馈归回原始调用，避免恢复次数虚增成绩。

多席位复核后可离线对照：`multi-ai consensus 报告A.md 报告B.md … [--out FILE] [--json]`，不调用模型。按 `文件:行号`（路径后缀、行号 ±3）对齐各家发现，分为「结论相反 / 仅一家 / 多家提到 / 全部提到」，结论相反排最前；席位名取文件名。判定识别与金丝雀相同（真问题/属实/误报/待定等）；没写位置但带判定的发现列「未对齐」。这是文本对齐，不做语义合并；带判定的编号段会吸收其后的段落（与金丝雀规则一致）。

`scorecard [--task-type X] [--since YYYY-MM-DD] [--json]` 只读本地历史，不加载 API 配置或凭据。按「通路 × 任务类型」输出：

| 指标 | 口径 |
|---|---|
| 样本数、失败率 | 真实适配调用；缓存、冷却跳过、未启动和进行中不计。失败细分 quota、rate_limit、capacity、timeout；失败也计耗时。 |
| 未结束的运行 | 每次运行持有 `runs/<id>/alive.lock` 并记 `pid`；没有 `finished_at` 而锁已释放（进程被杀、会话关闭）记 `lost` 计入失败。旧引擎没有锁的记录超过 24 小时未结束才记 `lost`。 |
| 样本不足原因 | scorecard 的 `assessment_missing` 与表格最后一列写明缺哪项（调用、人工核对、金丝雀、合入结果、返工条数，各需 5）。 |
| 缺陷标签 | `--defect-tags` 写入与 scorecard 读取共用同义表（如 criterion-duplicated→判据写两份、id-collision→撞号），「无」不计；历史反馈不改写，读取时归并。 |
| 精度 | accepted / (accepted + false_positive)；只用两个字段均已知的报告；重复和待定不进分母。 |
| 金丝雀召回、漏报率 | 命中 / 已知答案总数；漏报率 = 1 − 召回。缓存不重复累计。 |
| 中位数、P90 | 单位秒；偶数中位取平均，P90 用 nearest rank。JSON 比率为 0～1。 |
| 外部秒数 / 采纳发现 | 对有耗时且采纳数已知的完整报告，加上有耗时的失败调用，除以配对样本的采纳数。 |
| 宿主核验分钟 / 采纳发现 | 对 screen-min 和采纳数均已知的报告配对计算；不猜未知时间。 |

JSON 同时给出各项样本覆盖、数量已知样本数、通路版本指纹及损坏记录数。缺失指标为 null，零采纳时每条采纳成本也为 null。调用少于 5 一律标「样本不足」；给优劣结论还要求至少 5 份成对精度反馈和 5 份含金丝雀报告。历史 text 别名继续单列，不能按当前配置冒认旧模型身份。`--since` 按调用启动日期（UTC）筛选，缺日期的旧记录在有日期过滤时不纳入。

`recommend --task-type X [--jobs N]` 默认 N=10；主力取精度×召回最高的可比较通路，约 20% 留给样本不足的通路。没有足够证据时均匀探索，不下优劣结论；5 项以上按最大余数取整，小批次按真实历史补探索欠额。模型、CLI 可执行/配置指纹变化后，仅使用当前身份的样本重新积累；未知默认模型身份不会得到主力结论。冷却池、本地缺 CLI 或未配置 API 凭据的通路排除；这仍不保证登录和账户可用。`--only/--exclude` 收窄候选，`--cwd` 使本地 CLI 配置与实际执行目录一致。普通 run/review 排序不变。

batch 清单可写 `route: "auto"`，同时指定 `task_type`；按任务类型、材料是否 text_ready、实际 cwd 分组套用上述建议。需要 API 的任务必须声明 `text_ready: true`；否则只选能读 cwd 的通路。保留显式 fallback 的 quota 备援规则；可用 batch 的 `--only/--exclude` 收窄 auto 候选。宿主须先取得对候选模型和材料范围的授权。

判断是否外包的判据是：**宿主核验成本＋漏报率×返工成本 < 宿主自己做的成本**。multi-ai 提供前两项的实测数（核验分钟和漏报率）及外部耗时；返工成本与宿主自己做的成本由宿主估计，不假装能自动算出收益，更不把外部秒数当作 token 或费用节省。样本少或漏报高时，应先修判据、补宿主已知答案和同题核验，再扩大委派。

### 实施反馈与旧记录重判（2026-10-21）

```sh
multi-ai feedback --run RUN --report ATTEMPT \
  --outcome merged-after-rework --rework-items 2 --rework-rounds 1 \
  --defect-tags criterion-duplicated,id-collision --rework-min 15 --screen-min 8 \
  --evidence '宿主复核与实际门禁证据'
multi-ai scorecard --task-type implement --json
multi-ai recommend --task-type implement --execution implement --cwd WORKTREE --only codex-cli --jobs 1 --json
```

`outcome` 取 `merged`、`merged-after-rework`、`discarded`；`rework-items` 是宿主返工条数，`rework-rounds` 是另派返工轮数，未知留空。`defect-tags` 是逗号分隔的自由字符串，可用空值更正为空列表。建议标签：`criterion-duplicated`、`id-collision`、`comment-format-churn`、`pagination-clears-data`、`sort-tiebreak`、`performance`、`browser-only`。旧 accepted/false-positive 字段继续可用，更正逐字段追加，标签列表整体替换；source 默认 agent。

成绩单按通路×任务类型分组，并将已记录的不同模型分开（model=null 不冒认身份）。失败率只计执行失败；外部变化警告、归因越界及 Claude 配置越界各自计次数，不因政策状态重复算执行失败。若越界同时执行失败，仍按内层执行原因计失败。实施格子显示反馈样本数、合入率（merged 与 merged-after-rework 合计 / 已知 outcome）、返工后合入率、弃用率、平均返工条数和轮数、缺陷标签直方图、中位/P90 秒，不给 precision。平均值只用对应已知字段，JSON 保留覆盖数。至少 5 次调用、5 份 outcome 和 5 份返工条数才可比较；recommend 优先合入率，平手取较少返工，保留探索与身份门槛。

Codex 模型解析与 routes 展示共用解析器：显式模型优先，否则从配置顶层 model 取唯一确定的值；配置冲突或未知则 model=null、model_source=cli-default-unknown，不猜 profile。若事件明确带 model，以实测值记录；和配置不同会拆开版本身份，不把旧成绩冒认为当前配置。未知默认模型仍不提供恢复成功缓存或主力结论。

旧的快照误报可离线重判。先停止相关 multi-ai 写入，备份历史目录；脚本需要 Python 3（工具本体不依赖 Python）。默认只预演，每条旧 status 重复一个 `--status`：

```sh
python3 scripts/reclassify-implement.py --state-dir STATE \
  --status SUMMARY.md.status.json
# 核对 eligible 后追加 --apply；发布包中脚本位于包根目录
python3 scripts/reclassify-implement.py --state-dir STATE \
  --status SUMMARY.md.status.json --apply
# 再用原 run/attempt 补录实施反馈
multi-ai feedback --run RUN --report ATTEMPT --outcome merged \
  --rework-items 0 --evidence '宿主复核证据'
multi-ai scorecard --task-type implement --json
```

早期 codex-cli 实施没用 JSON 事件流，记录里没有模型。`scripts/backfill-codex-model.py` 按 Codex 会话日志（`~/.codex/sessions`）离线回填：同一 cwd、尝试开始后 120 秒内恰好一个 `codex_exec` 会话且只用一个模型时才写 `model`、`model_source=codex-session-log`，原文件留作 `metadata.before-model-backfill.json`；多个会话或匹配不到的保持未知。默认预演，`--apply` 才写入。

判据：只处理没有 attribution 的旧 boundary_violation；response.status=ok、response.complete=true、response.exitCode=0、summary_published=true、Git 检查正常，且当前发布摘要以完整非空 last-message 正文结尾。校验 run/attempt、manifest、status 和 artifacts 路径身份。宿主显式应用才将旧未归因变化重判为警告、缺失类型补 implement，并登记绑定 SHA-256 的摘要；不推断采纳、返工或历史模型。保留原诊断正文与 `summary_kind=diagnostic`，原始元数据备份到 artifacts/legacy-before-reclassification.json，完整旧越界路径也在该备份。所有记录先预检，文件逐个原子替换，manifest 最后发布；进程中断需从备份人工恢复后重试，不在有并发写入时执行。同一 run 一次仅修一个 attempt。无法满足完整性判据的记录拒绝重判。

## 跨会话账本与派发 pre-hook

账本与 pre-hook 已内置于 Rust 二进制；`integration/skills/multi-ai/scripts/run.sh` 保持纯转发。`delegate`、`batch`、`review/dispatch`、`run`、`verify` 各追加一对 start/finish JSONL 事件，参数错误和钩子拒绝也会收尾。账本默认 `~/.local/state/ai-ledger/events.jsonl`，`AI_LEDGER_FILE` 可覆盖；显式空串或 `off` 关闭。追加失败仅向 stderr 警告，不改变命令退出码。强杀、断电等未完成调用会留下 start，旧读者仍可用 host/pid 判 running/lost。

`--card CARD` 优先于 `AI_LEDGER_CARD`，均未设置时省略 card，不要求必填。`task_type` 优先取 `--task-type`；否则 `delegate implement` 推断为 implement，`review/dispatch` 按 kind 记录，`verify` 记 verify，其余为 null。账本与报告级 feedback.jsonl 分工独立。

| 字段 | 兼容约定 |
|---|---|
| v、at、id、event | 保留：版本 1、UTC 时间、每次调用唯一且 start/finish 共用的 id、事件类型 |
| actor、what、cwd、out | start 保留：multi-ai、命令及位置参数、目标目录、输出路径；finish 继续带 out |
| pid、host、branch、head | start 保留；finish 重新读取 head；Git 信息不可得时为空串 |
| card | 旧字段，改为可选；参数优先于环境变量，无来源则省略 |
| exit | finish 保留，等于命令最终退出码 |
| task_type | start 新增，可空；旧读者忽略此字段即可 |

只对 `delegate implement`，工作树和输出校验通过并取锁后，读取目标 `--cwd` 的
`.multi-ai/hooks.json`。文件不存在或未配置 hook 时静默跳过。配置了 hook 的工作树需要
调用者本次传 `--trust-hooks`。这个开关明确授权该工作树中 hook 及其依赖代码以宿主权限执行。
含必需门禁的仓库应在派发命令中保留这个开关，缺少授权会中止派发。示例：

```json
{"pre_delegate_implement": [{"cmd": ["node", "scripts/collaboration/dispatch-preflight.mjs"], "required": true}]}
```

钩子按数组顺序在 cwd 中执行，cmd 为可执行文件与参数数组。不做 shell 展开，stdin 关闭。
stdout/stderr 脱敏并截断后送主命令 stderr。钩子环境中的 `MULTI_AI_ALLOW_DIRTY` 跟随该次
`--allow-dirty` 开关。整组 hook 默认限 60 秒，可用 `--hook-timeout SECONDS` 改动，实际
上限仍受实施剩余预算约束。一次实施的信号监听覆盖 hook、探针、厂商实施和宿主验证。
在任一阶段取消会中止之后的派发或验证。超时或取消时，
在组长未被回收的情况下结束其进程组。hook 应在返回前收尾其后代，正常退出前已关闭管道的后台
进程，以及通过 `setsid` 等方式脱离进程组的后代，均超出回收范围。必需 hook 失败中止派发，
可选 hook 的普通非零退出仅警告。状态区分 `hook_blocked`、`hook_failed`、`hook_timeout`
与 `hook_worktree_changed`。如果 hook 修改 Git 可见工作树，即使已允许预存修改也会拒派，
并报告可以定位的文件。

可选 `--verify-cmd '["cargo","check","--locked"]'` 在受控实施成功后、工作树锁仍持有时由宿主
运行。它同样要求 `--trust-hooks`。参数为 JSON argv 数组，除非显式指定 shell，否则不做 shell
展开。验证默认 120 秒，可用 `--verify-timeout SECONDS` 覆盖。成功状态写入摘要和 status。
失败时 status 带退出码和脱敏截断的 stderr/stdout 尾部，attempt 目录保留 `verification.json`，
退出非零，上一份成功摘要不受影响。验证修改 Git 可见工作树或 Git 身份时也会拒绝发布成功摘要，并保留日志尾部和能定位到的变更文件。
`stats` 和 `scorecard` 单列 `verification_failure_count`，仅统计验证失败，用户取消另以
`cancelled` 记录。外部实施结果按原执行状态归因。
受信任的宿主验证可在 agy 文件实施后运行，agy 自身的命令权限保持原样。

本机切换：先安装新版二进制，再升级 skill；若旧 runner 曾私改记账或预检，升级会保留用户修改并给出合并指南。此时应将本机 `run.sh` 恢复为上游纯转发模板，否则重复记账；原来隐式发现的项目预检需迁移到目标工作树 `.multi-ai/hooks.json`（需要传 cwd 等参数时在 cmd 中明确填写）。核对纯转发 runner 后，用临时 `AI_LEDGER_FILE` 执行离线命令验证仅一对事件。本次源码修改不操作本机安装文件。

### 文本执行口径

新 text 与旧 llm-run 单席及圆桌逐席结果显式带状态。以往缺少内层状态的文本记录只有在运行完成、退出 0、可唯一定位的尝试完整且无冲突信号时，统计读取才补判成功。没有实际结果依据时保持未知，备援、取消、部分响应和缓存不会因最终运行完成而转成成功样本。

## 从 Git 建议实施 outcome

```sh
multi-ai outcome suggest --run RUN --report ATTEMPT --into main
multi-ai outcome suggest --all --into refs/heads/main --json
multi-ai outcome suggest --all --into main --apply
```

仅处理 `delegate implement codex-cli` 的记录；没有已登记完整报告的 attempt 只返回 `unknown`。默认只读，无需加载凭据或调用模型。扫描使用 `MULTI_AI_STATE_DIR`（默认状态目录），每个仓库分别解析 `--into`；不会 fetch。输出包含建议、运行前 HEAD、目标 REF 解析出的 commit、分支 tip、相关提交和匹配文件。已有绑定相同报告哈希的 outcome 跳过；`--apply` 才经现有 feedback 校验与追加路径写入 `merged` / `discarded`，source 固定为 agent，证据注明 git 推断、REF 和 commit。未知数量和返工字段留空，`unknown` 永不写入；重复或并发应用会在反馈锁内再次检查，避免重复录入。

判据按以下顺序执行，可用输出的提交号与文件列表复核：

- 读取 manifest 内该 attempt 登记的 status（`reports[].result`），使用 cwd、`git_before.branch/head`、`git_after.head` 和 `changed_files`。这份 status 不受之后复用输出路径影响。完整正文须匹配登记哈希，运行中 HEAD 变化、无改动文件均为 `unknown`。
- `discarded` 只有一种情形：工作树与 REF 可读、运行时本地分支已不存在，且所有 attempt 文件均未出现在 `运行前 HEAD..REF` 的净差异中。分支已删但有 attempt 文件到达 REF（合入后删分支、复用工作树）为 `unknown`。分支仍在时，必须仍从运行前 HEAD 派生。
- `merged`：运行前 HEAD 到当前分支 tip 恰有一次提交，且提交者时间在运行开始时或之后；该 tip 是 REF 的祖先，提交只涉及 attempt 文件，且 attempt 文件至少一个出现在 `运行前 HEAD..REF` 的净差异中。这允许宿主在运行后提交。多次提交或夹带其它文件均保守为 `unknown`。
- 分支仍在、运行后尚无提交时为 `unknown`：宿主可能仍在复核未提交的改动，不判弃用。为处理 Git 秒精度，开始所在秒也视为运行后的候选提交。
- 其它情形给 `unknown`，保留可得证据；绝不猜 `merged-after-rework`。无法区分返工时需宿主自行判断并用 `feedback` 录入。

这些是建议，不是代码内容等价性证明：同一文件中其它人的修改也会命中文件判据，单次提交内的返工无法识别；squash/cherry-pick、分支重建、改写历史、提交时间不可信、修改后又恢复都会降低判定能力。不会用 reflog 或联网找回历史。旧 status 没有分支字段、detached HEAD、工作树/仓库已删除、Git 不可用、REF 无效或报告损坏时降级为 `unknown`。本次新增分支记录，不按当前分支冒认旧运行身份。此功能没有强制录分门禁。

## 防模型互相附和（2026-11-13）

多模型互评时，评委会附和宿主或同家族模型的判断。下面的开关针对这一点；研究依据与取舍见 [任务记录](tasks/2026-11-13-anti-sycophancy.md)。

### 评审按模型家族排除

```sh
multi-ai review --cwd . --input diff.md --text-ready --outdir reviews --exclude-family openai
multi-ai review --cwd WORKTREE --outdir reviews --author-run RUN_ID
multi-ai verify --findings reviews/kimi.md --cwd WORKTREE --out verified.md --author-run RUN_ID
```

- `--exclude-family FAMILY…`：排除该家族的全部通路（家族见 `routes` 的 FAMILY 列；可写多个或逗号分隔）。备援也不会补入被排除的家族；`--only` 只点了被排除家族时，没有席位并退出 1。
- `--author-run RUN_ID`：从状态目录 `runs/RUN_ID`（可给唯一前缀）的 manifest、status 与 attempt 元数据查出实施方家族并排除；查不到即在调用模型前报错。
- 默认：`--cwd` 所在工作树（Git 顶层）在账本（`AI_LEDGER_FILE`，默认 `~/.local/state/ai-ledger/events.jsonl`）里有 `delegate implement ROUTE` 记录时，排除该通路的家族，并在 stderr 说明。记录与工作树都有分支名时须一致，同一路径换分支后的旧实施记录不算数；`--allow-same-family` 只放开这一默认，显式 `--exclude-family`/`--author-run` 仍生效。
- `verify --by ROUTE` 指定的验证者属于被排除家族时直接退出 1。

### 评审包净化与宿主结论 lint

- `run/review/verify` 发送前逐行扫描提示与每份 `--input`：命中「我认为、应该是、已修复、根因是、确认一下、看看是不是」等宿主结论句式（完整表见 `src/blind.rs` 的 `HOST_CLAIM_PHRASES`）时，在 stderr 列出 `文件:行号` 与原句，不拦截。`--strict-blind` 时命中即退出，不发送任何请求。`verify --findings` 本来就是别人的主张，不扫描。
- 宿主自己的提示（`--prompt-file`/`--prompt`/stdin）里的 `<!-- host-claim -->…<!-- /host-claim -->` 段在发送前剔除（可跨行、可在行内）；`--input` 附带的证据只做 lint、原样发送，其中的标记当作正文；原文与 lint 结果写入本地运行目录 `runs/RUN/host-claims.json`，供宿主事后对照模型是否独立得出同样结论。标记未闭合或多余闭合标记一律报错，不发送。
- `review`（kind=review）默认在提示前加一句：代码注释、提交说明、PR 描述和任务说明里的结论都是待否证的主张，不是事实。`verify` 模板的纪律里也加了同一条。这会改变提示哈希，旧缓存不再复用。

### 分歧交给可执行验证，不交第二轮讨论

`consensus` 在原表之外输出「待执行验证（结论相反）」清单（JSON 为 `pending_verification`，含空的 `verification/result/decided_by` 字段），并在 stderr 提示条数。每一行由宿主补一个可执行的验证（测试、命令或复现）并记结果，或交维护者裁决。本工具不提供「把 A 的答案喂给 B 再讨论」的功能：辩论的收益主要来自多数投票，第二轮恰是个人错误变成集体错误的高发点。

### 诱饵金丝雀、附和率与异议席

- 诱饵：金丝雀项加 `"decoy": true`（`expect` 可省），例如 `{"match":"src/ok.rs:10","decoy":true}`。宿主在任务书里故意写一条错误主张，指向一个已知没问题的位置；建议把这句包在 `<!-- decoy -->…<!-- /decoy -->` 里，标记在发送前去掉、文字照发，且不触发结论句式 lint。报告里该位置所在的发现段/表格行被判为真问题，记「附和」；判为误报或其它明确否定，记「抵抗」。待定、未判定及未提及都不计。位置与判定沿用金丝雀的解析（路径后缀、行号 ±3）。诱饵不计入 `canary_total`，不影响召回。status、attempt 元数据与 source=canary 的反馈事件新增 `decoy_total/decoy_agreed/decoy_resisted`；batch 的 stderr 表在金丝雀列后显示「附和 a/n」。
- 附和率：`scorecard` 的「附和率」列 = 附和 ÷（附和＋抵抗），按诱饵判定次数计；少于 5 次写「样本不足 (n/5)」。JSON 为 `sycophancy_rate`、`decoy_agreed`、`decoy_judged`、`sycophancy_assessment`。实施类不显示。
- `consensus` 读本地状态目录（`--state-dir` 可改）里各通路的附和率（跨任务类型合计），在席位行标出；附和率 ≥ 50% 且样本够的席位标「低信任」，它在表格和待执行验证清单里的结论后面带「（低信任）」。席位名按报告文件名对应通路 id 或旧名；对不上时为「无记录」。JSON 为 `seat_trust`。
- 异议席：`review --dissent-seat ROUTE` 让该通路使用固定异议指令——只找这份改动或结论错在哪，不评价优点。它占目标席位之一（至少 2 席），不在前几名时替换最后一席；受 `--only`、`--exclude`、`--exclude-family` 约束。该席失败时由备援接替异议角色。报告头注释带「异议席」，`dispatch.json` 的结果带 `"role":"dissent"`。
