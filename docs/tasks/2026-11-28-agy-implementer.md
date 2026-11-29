# 2026-11-28 实施适配器契约与 Antigravity（Gemini）只改文件实施

- 来由：维护者想让 Gemini 4 Hydrogen 写代码。`delegate implement` 只认 `codex-cli` 和带 `anthropic_provider` 的 Claude 外壳通路（`src/implement.rs` 的 `implementer()`），Gemini 只能走 `run` 交文本补丁。11-28 在一个下游仓的一次实测里，Hydrogen High 的字段推断全对，但手写 diff 的 hunk 头算错，`git apply` 与 `patch` 都拒收，只能由宿主手工落地。
- 分支：`codex/agy-implementer`（worktree `../multi-ai-agy-implementer`）。基线是 `codex/cli-model-routing` 的 HEAD a913eac，加上主工作树当时未提交的路由改动（以暂存区形式放进本工作树，树对象 1730bef4c05439939f5695df11479baabe1a260a）。基线 `cargo test --locked` 全绿。

## 根因

不是「缺一个 Gemini 分支」，而是实施入口把两家厂商的启动参数、写入边界、改动归因写死在 `implement.rs` 里：`controlled_route`、`claude_controlled_route`、`edit_events`（只认 Codex 的 `file_change`）。加一家厂商就得在三处再各加一个分支，而且没有地方声明「这家厂商的写入边界靠什么保证、哪个版本验收过」。

所以先抽出**实施适配器契约**，Codex 与 Claude 外壳的行为不变地迁进去，再把 Antigravity 作为第三个适配器接入。

## 2026-11-28 宿主实测（agy 1.5.19，Hydrogen Medium，临时 git 仓库）

证据流在 `tests/fixtures/agy/probe-{1,3,4}.stream.jsonl`，路径和用户名已脱敏。

| 条件 | 结果 |
|---|---|
| `--mode accept-edits`，不放行命令 | 工作目录内 `write_file` 自动放行；写目录外被拒，记入 `result.denied_actions`（`write_file`）；`run_command` 被拒（`command`），进程仍以 exit 0 和 `status: SUCCESS` 结束 |
| `--sandbox`，并且 `--settings` 放行 `command(*)` | 沙箱挡住了写 `.git`（operation not permitted）和本机代理端口的网络；`/private/tmp` 下目录外的写入**放行** |
| 同上，写入 `$HOME` 下目录外的路径 | 沙箱先挡住，随后模型自己给 `run_command` 带上 `BypassSandbox: true` 重跑，**写入成功**。也就是说，一旦放行命令，沙箱可以被模型自行绕过 |
| `--settings` 的 `deny` 写 `search_web` / `search_web(*)` / `read_url_content(*)` | 都没生效，`search_web` 照常执行。服务端的联网工具无法用本地配置关掉 |
| stream-json | `init`（model、cwd、permission_mode、tools）→ 一组 `step_update`（`step_type` 为 tool 时有 `tool_name`、`state` ACTIVE/DONE/ERROR、`tool_info.parameters.Path` 或 `CommandLine`）→ `result`（status、response、usage、denied_actions）。另有大量 `agent_response` 的 text_delta |

结论：Antigravity 只能以**只改文件**的方式接入，不放行任何命令；测试由 multi-ai 或宿主事后跑。联网工具关不掉，要在能力里如实标出，不能宣称「无网络」。

## 方案

1. 适配器契约（`src/implement.rs` 内或新模块，二选一，以改动面小为准）。每个适配器声明：
   - 启动参数：受控 argv，以及 cwd 怎么固定；
   - 写入边界靠什么保证（Codex：workspace-write 沙箱；Claude：`--restricted` 加 deny `.git` 加沙箱；agy：accept-edits 权限加禁止命令）；
   - 事件流里改动的解析，输出被归因的路径和 attribution 是否可用；
   - 越界信号（agy：执行过的 `run_command`、带 `BypassSandbox` 的调用、非空的 `denied_actions`）；
   - 能力：能否跑 shell、能否控制网络（`--network` 是否支持）、联网工具是否可控；
   - 已验收版本与 preflight。
   Codex 与 Claude 外壳迁入时行为、输出 JSON、已有测试全部不变。
2. Antigravity 适配器（所有 `agy` 的 gemini 家族通路，也就是 `Route::is_antigravity()` 且 family 为 gemini 的通路；`google-partner` 池里的 Claude/GPT 通路本轮不开）：
   - argv：`agy -p {prompt} --model <通路模型> --mode accept-edits --sandbox --output-format stream-json --print-timeout <秒>s`，cwd 设为工作树；`--settings` 只写 deny 命令。通路 argv 或用户参数里出现 `--dangerously-skip-permissions`、`--remote-agent`、放行 `command` 时拒绝启动。
   - `init.cwd` 必须等于工作树真实路径，`init.model` 必须等于通路模型，否则按 model/环境错误失败，不碰工作树结果。
   - 改动归因：tool 步骤 `state=DONE`，工具名属于写文件一类（`write_file`、`write_to_file`、`replace_file_content`、`multi_replace_file_content`、`sed_file`、`notebook_edit`；实测事件里出现的是 `write_file`，init 工具表里是 `write_to_file`，两种都认），取 `parameters.Path`（大小写变体也认）。未知工具名带路径参数时，归因记为 `partial`，不当作完整归因。
   - 越界：任何 `run_command` 的 DONE、任何参数里的 `BypassSandbox: true` 都记为 `boundary_violation`（不回滚，和现有语义一致）。`denied_actions` 原样记进状态。
   - 完成判定：`result.status == SUCCESS` 且 `response` 非空才算 final，否则是 diagnostic（实测被拒时 response 为空、exit 仍是 0）。
   - `--network` 对 agy 报错拒绝；能力里写明联网工具不可控（`web_tools_uncontrolled`）。
   - 版本锁定 `agy 1.5.19`：版本不一致时 delegation 不可用，`doctor` 给出提示，和 Kimi/Grok 的处理一致。
   - 家族记录：实施记录写 gemini 家族，现有的同家族评审排除自动生效。
3. `routes`/`doctor` 的 delegation 能力：agy 的 gemini 通路显示 `supported/available/roles:["implement"]` 和不可用原因；`capability()` 里那句「只支持 Kimi 和 Grok」要按角色区分，不能再误导。
4. 测试：
   - 确定性假 `agy` 脚本回放 fixtures，至少覆盖：目录内改动被归因；目录外写入被拒并进入 denied；`run_command` 执行过就是越界；带 BypassSandbox 就是越界；model 或 cwd 不符就失败；response 为空就是 diagnostic；版本不符就不可用；argv 带危险参数就拒绝启动。
   - `installed_agy` 设为 `#[ignore]`：真实 CLI，会发一次真实请求，只做目录内一处改动。
5. 文档：`docs/CLI-ISOLATION.md` 新增 agy 一节（上表证据加日期加版本）；REFERENCE、`integration/skills/multi-ai/SKILL.md` 的实施段、`references/route-traits.md`；本任务记录补「已做」与验证。

## 不做

- 不放行 agy 的命令执行，也不套外层 `sandbox-exec`：后者要处理 agy 的登录、HOME 和到 Google 的网络，另起一项。
- 不改 Kimi/Grok 的调查适配器。
- 不安装覆盖本机二进制，不推送，不发版。

## 已做

- 将 Codex、Claude 外壳、Antigravity 的启动、写入边界、事件归因、版本与预检集中到实施适配器。共享工作树快照、输出锁、状态和摘要发布仍在 `implement.rs`。
- 内置七条 Gemini 通路去掉绕过权限开关；保留 partner 通路的普通调用配置，不开放其实施。自定义旧设置不自动迁移。离线 `routes` 与 `doctor` 用同一份角色和版本规则解释不可用原因。
- 增加假 agy fixture 回放及单独忽略的真实单文件冒烟测试。原测试和脱敏 fixtures 未改动。

## 设计上要留意的地方

- probe-1 中被拒的命令仍报 `DONE` 且没有执行输出，本契约仍保守判越界。被拒的写文件动作只记 `denied_actions`，不冒认为写入成功。
- probe-4 记录了成功重试，但其结构化参数中没有 `BypassSandbox`。用真实流验证 DONE 判据，再注入布尔参数单独验证 bypass 判据，不从模型正文猜工具参数。
- 锁定的是已验收 CLI 的原生约束，不是外层系统沙箱。联网工具不可控，有限快照无法证明没有其它写入；身份核对失败不会采用或发布摘要，也不能撤销已经发生的改动。
- `attribution=partial` 表示不能完整归因，与是否收到完整最终正文分开记录。实施不支持恢复缓存。

## 验证

- `cargo fmt --all -- --check`、`cargo clippy --locked --all-targets -- -D warnings`、`sh tests/test-agent-skills.sh` 均通过。
- `cargo test --locked` 已执行，但在旧 `api_native` 的本机回环监听处被沙箱以 `Operation not permitted` 拒绝。补跑 `cargo test --locked --no-fail-fast`，共 202 项通过、36 项受环境限制失败、5 项忽略。库单测 45 项、原 `implement` 集成测试 22 项和新增 agy 回放 9 项全部通过。补跑还确认 `delegation`、`lifecycle` 受同一回环限制，原 `ledger_hooks` 有一项受 `/bin/ps` 执行限制。未修改或跳过这些旧测试来令门禁变绿。
- 为遵守工作树写入边界，隔离运行将 Cargo 缓存、临时目录和测试状态指向工作树内；Git 搜索上界让旧用例的临时目录不被误认作本仓工作树。串行重跑避免 CPU/IO 并发干扰旧超时用例。
- `installed_agy` 仍为 `#[ignore]`，未执行。没有访问外网、调用真实模型、安装或改动暂存区。全量门禁待在允许本机回环监听和进程查询的环境重跑。

## 第二阶段（命令执行）

- 维护者定（11-29）：暂不做。先让 Gemini 只改文件实施攒满 5 次 outcome，看 scorecard 的返工原因再决定。
- 触发条件：返工主要来自「不能自己跑测试」时，只为 agy 加一档「改文件且能跑测试」：外层 srt 限写工作树、隐藏凭据目录、网络只放行 Google。
- 不做按任务类型的命令放行清单：放行 `cargo test`/`pytest` 就等于放行任意代码，真正的边界是写入范围、网络和凭据可见性。
