# 六道虚构同题试验的离线准备

[同题方案](PAIRED-EVALUATION.md#待授权的真实试验)的首轮候选题已固定为 v1。六题只用新编的 CSV 与 Python 源码。脚本不派发模型，不填成绩，不修改运行历史。**当前授权的外部启动次数为零。** 公开材料和验收材料需要分开保管。

| 题目 | 类别 | 阶段顺序 | 公开任务 | 交付白名单 |
|---|---|---|---|---|
| relay | lookup | ABC | 从乱序事件中回查指定运行 | answer.json |
| ticket | lookup | BAC | 从尝试记录和修订表中查契约 | answer.json |
| parcel | cross_file | BCA | 兼容新旧包裹格式 | reader.py、writer.py |
| palette | cross_file | ABC | 增加一种输出格式并注册 | formats.py、registry.py |
| sketch | state | BAC | 切换、保存、清空画板 | sketch.py |
| beacon | state | BCA | 处理异步完成和重置 | beacon.py |

## 在隔离的准备环境生成清单

需要 Python 3.9 及以上版本，仅用标准库。从源码仓库根目录执行。以下目录都属于准备人员，不能把它们的共同父目录暴露给任一参试者。

```sh
umask 077
KIT=scripts/benchmarks/paired_tasks.py
PRIVATE=$(mktemp -d)
python3 -B scripts/benchmarks/test_paired_tasks.py
python3 -I -B "$KIT" plan > "$PRIVATE/plan.json"
TASK=relay
python3 -I -B "$KIT" prepare "$TASK" "$PRIVATE/a"
python3 -I -B "$KIT" prepare "$TASK" "$PRIVATE/b"
python3 -I -B "$KIT" verify "$TASK" "$PRIVATE/a"
python3 -I -B "$KIT" verify "$TASK" "$PRIVATE/b"
```

两次导出都只生成 `CONTRACT.md` 和题内材料，路径必须为新目录。四条命令输出的哈希应与清单内该题的 `snapshot_sha256` 一致。复制到隔离环境后，先在干净材料目录复核，再为需要受控实施的任务准备独立 Git 工作树。A、B 使用全新上下文，关闭历史复用。检索任务只读，宿主将返回的 JSON 正文另存为 `answer.json`。

生成器、测试文件、此说明和完整 `plan.json` 都含试验设计或隐藏答案。不要在本源码仓库运行 A、B、C，不把上述文件、其他题、历史对话或结果目录放入参试者可读范围。临时路径本身无法限制本机客户端的读取权限。无法保证隔离时停止。

## 冻结 B 交付后准备 C

由准备人员检查交付内容，排除身份线索、评语、日志、凭据和清单外文件。将白名单内的最终文件按原始字节复制到一个独立目录。示例约定该目录为 `$PRIVATE/delivery`，必须等实际交付形成后再使用。

```sh
HASH=$(python3 -I -B "$KIT" digest "$TASK" "$PRIVATE/delivery")
python3 -I -B "$KIT" challenge "$TASK" "$PRIVATE/delivery" "$HASH" "$PRIVATE/c"
python3 -I -B "$KIT" verify-challenge "$TASK" "$PRIVATE/c" "$HASH"
```

先将首次返回的哈希单独存入私有记录。后续步骤使用这份固定值，文件发生变化即停止。没有 B 交付则跳过 C。C 目录只含公开契约、B 的交付和检索题的原始 CSV。脚本核对白名单、文件类型、哈希和 64 KiB 上限，不会识别源码注释等处的身份泄露。挑战席只能看到这一题的 C 目录，使用与作者不同的模型家族，仅查反例。再次核对 C 中白名单文件的哈希与 B 一致，将同一个 `artifact_sha256` 记入这两臂。

## 独立核验与计分

准备人员先用已冻结的交付哈希执行下列命令。对 A 的最终交付另算哈希并独立执行同一验收。随后只给核验者匿名交付、对应公开材料、该题的检查条件和测试记录。核验者在看不到路线和顺序的情况下独立复查，再由准备人员解盲。

```sh
python3 -I -B "$KIT" check "$TASK" "$PRIVATE/delivery" "$HASH"
```

检索题比较各 JSON 字段，拒绝多余字段和重复键。代码题先编译，再逐例在新临时目录运行候选代码，使用隔离 Python、空白 HOME 和每例 5 秒时限。**这一步会执行交付代码。** 仅在独立断网、没有凭据与生产数据的临时环境中核验已审阅的代码。`-I` 不提供操作系统沙箱。检查不通过或材料变化时命令退出非零。

- 私有 `rubric.checks` 的每项依次为主证据要核对的行为、次证据所用的触发表达式或字段、预期结果。检索题还要查对应 CSV 行。普通路径 `normal` 必须通过，但不作为关键漏报编号。
- 保留核验命令、实际结果和证据。将 `task`、`version`、`size`、`order`、三个冻结哈希及 `critical` 转入[计分输入](PAIRED-EVALUATION.md#计分器的输入)。按真实独立裁决填写发现和采纳。不能凭对照用例通过就推断某席发现过问题，不能把未运行记为零成本。
- SHA-256 先对每个文件原始字节计算，再对按文件名排序的哈希表计算快照或交付哈希。`scope_sha256` 绑定 `[proposal, scope]`，`rubric_sha256` 绑定每题验收命令、检查逻辑哈希和反例。结构化数据统一使用 UTF-8、键排序、无多余空白的 JSON。脚本内的 `PLAN_SHA256` 固定整份清单，材料、边界或判据变化需另开版本。

本地回归只验证题目、候选交付对照和隔离导出。真正开跑前仍需按[授权方案](PAIRED-EVALUATION.md#待授权的真实试验)确认 Claude Code 宿主固定版本、账户、允许通路与上限。候选上限为 B、C 各 6 次，单次 300 秒，新增付费 0 元。禁止预探、重试和备援。任何模型身份变化、越界风险或预算不确定均应停止。
