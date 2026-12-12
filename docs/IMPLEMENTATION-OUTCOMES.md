# 受控实施的验收、返工和分支对账

对同一份交付，先核对运行状态和差量，再分开记录技术验收、业务决定、Git 证据。历史记录没有的字段留空。所有示例使用虚构任务，真实委派需事先确认模型、材料、调用次数和预算。

| 要确认的事 | 依据 | 不能自动推出的结论 |
|---|---|---|
| 适配器是否完成 | `execution_status`、`response.complete`、`response.exitCode` | 技术通过或业务采纳 |
| 哪些文件有变化 | Git 前后快照的 `changed_files`，结合 `attribution` 和 `attributed_files` | 所有改动均由模型造成 |
| 宿主验证是否通过 | `verification.status` 和失败时的 `verification.json` | 人工确认 |
| 技术验收和业务决定 | 分别填写 `--technical`、`--adoption`，提供实际核验依据 | 已进入目标分支 |
| 目标分支有哪些证据 | `outcome reconcile` 的目标 SHA、运行分支、关联提交及文件 | 内容完全等价或未返工 |

## 派发前后检查

项目维护者可在工作树的 `.multi-ai/hooks.json` 配置预检，脚本归项目管理。例如在宿主授权前先审阅脚本及依赖，确认预检会核对基线和编号，且不会写工作树。

```json
{"pre_delegate_implement":[{"cmd":["sh","scripts/check-brief.sh"],"required":true}]}
```

```sh
multi-ai delegate implement codex-cli --cwd WORKTREE --prompt-file brief.md \
  --out /tmp/example-delivery/summary.md --expect-changes --trust-hooks \
  --verify-cmd '["sh","scripts/check-registration-and-tests.sh"]'
```

`--trust-hooks` 授权宿主运行项目脚本。宿主验证脚本可核对新增文件登记、基线同步、共享编号唯一性和行为测试，失败时向 stderr 给出规则名和文件位置。保持 Git 可见内容不变。验证失败会保留上一份完整交付，查看本次 status 中的 `verification_details`。项目规则、名单和编号分配留在下游。

预期必须写代码时才加 `--expect-changes`。若 Git 快照没有差量，stderr 出现 `zero_delta`，status 标记 `zero_delta_warning=true`，不改变退出码。未开启或无可用快照时不补零。Codex 仅把明确完成的 `file_change` 事件记为工作树内写入，Antigravity 沿用原事件解析。写入路径与净差量可能不同，shell 重定向、并发写入、缺失或不完整的事件流都可能影响归因。

## 正式报告的反馈

```sh
multi-ai feedback --run RUN --report ATTEMPT \
  --technical passed --adoption deferred --screen-min 8 \
  --evidence '宿主用例通过，产品范围待下一轮确认'

multi-ai feedback --run RUN --report ATTEMPT \
  --adoption partial --rework-items 2 --rework-min 12 \
  --defect-tags catalog-unregistered,id-collision \
  --evidence '仅采用解析逻辑，修复遗漏登记和编号冲突后复跑通过'
```

`--technical` 取 `passed` 或 `failed`。`--adoption` 取 `adopted`、`partial`、`deferred` 或 `discarded`。只填已知项，默认 `source=agent`，明确的用户决定才用 `--source human --human-confirmed`。沿用报告哈希核验、追加更正与各字段最后已知值规则。旧批量 TSV 可选追加 `technical` 和 `adoption` 列。

旧 `--outcome merged|merged-after-rework|discarded` 单独保留。只有获得该项依据后才填写。业务暂缓不记弃用，单纯 `merged` 不补零返工。新字段不改变旧推荐分数。上述两次反馈合并后仍是同一报告，筛选 8 分钟、返工 12 分钟。

## 超时后挽回差量

```sh
multi-ai outcome salvage --run RUN --report ATTEMPT --adoption partial \
  --delta '采用解析器分支，舍弃未完成的界面改动' \
  --evidence '宿主检查文件差量并复跑解析用例和边界反例'
```

这里的 `--report` 指失败尝试 ID。仅接受已结束的超时实施，必须有记录的文件变化、无已登记报告，且已由宿主核实采用全部或部分差量。使用 `adopted` 或 `partial`，来源规则同反馈。记录追加到 `runs/RUN/salvage.jsonl`，绑定本次状态的 SHA-256。对账只显示身份和哈希匹配的最后一条结论，按事件 ID 查本地账本可见差量与验证依据。该记录不会生成完整报告或进入报告级反馈，不会把超时变成成功。

## 离线对账

```sh
multi-ai outcome reconcile --run RUN --report ATTEMPT --into refs/heads/main --json
multi-ai outcome reconcile --all --into refs/heads/main --json
multi-ai scorecard --task-type implement --json
```

对账覆盖已填写结局的各实施通路，禁止 `--apply`，不 fetch、不提交，不写入反馈或 Git。读取真实历史时先确认目标分支名称；`--all` 对每个仓库都使用同一个 ref。可核验的完整报告才进入 Git 推断，`evidence.ref` 与可解析的 `target_commit` 表示此次本地检查依据。逐项查看 `legacy_outcome`、`technical`、`adoption`、`decision_sources`、`salvage` 以及 Git 推断 `outcome`。

- `consistent` 表示已登记合入，唯一关联的运行后提交已在目标历史中，提交和净差量都能对应实施文件。
- `needs_review` 提示可能矛盾。例如已登记合入，但候选提交仍只在功能分支，目标差量没有这些路径。只给线索，不推断弃用。
- `insufficient_evidence` 包括缺少可比记录、缺工作树或已删除分支、多个提交、压缩合并、关联不明和报告不完整等情况。逐条查看 `evidence.reason`。无完整报告时 Git 结局保持 `unknown`。

旧 `outcome suggest --apply` 仍限 Codex，跳过已有 `outcome` 的报告。它与只读对账具有不同用途，旧判据见[完整参考](REFERENCE.md#从-git-建议实施-outcome)。

## 看实施成绩单

`verification_statuses` 统计已知宿主验证结果，`delta_samples` 为有 Git 后快照和文件列表的调用数，`changed_attempts` 为其中发生变化的次数。`technical`、`adoptions` 分别有 `technical_samples`、`adoption_samples` 覆盖数。核验和返工总分钟为 `screen_minutes`、`rework_minutes`，覆盖数为 `screen_min_samples`、`rework_min_samples`，无记录时总分钟为 null。

`tagged_reports` 为带有效标签的不同报告数。`defect_tags` 保留归并同义词后的各标签，`rework_categories` 对明确标签分组，每个报告在同一类别最多贡献一次。不同类可重叠，不将各类相加当作报告总数。自定义标签保留在明细里。

| 类别 | 推荐标签 |
|---|---|
| 任务书问题 `brief` | `brief-gap` |
| 遗漏登记 `registration` | `catalog-unregistered` |
| 基线漂移 `baseline` | `catalog-baseline-not-updated`、`baseline-drift` |
| 编号冲突 `collision` | `id-collision` |
| 行为缺陷 `behavior` | `behavior-defect` |

分支与标签同名时不推断 Git 结局。请使用完整引用，例如 `--into refs/heads/main`。运行后分支明确丢失时仍保留未知。
