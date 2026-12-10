# 2026-12-02 Grok CLI 与 multi-ai 更新

维护者要求升级 Grok CLI 并恢复 multi-ai 的 Grok 受限委派。当前 Grok 1.0.89，安装器的稳定通道给出 1.0.98。本轮沿用该通道，保留上一轮完成的 agy 适配。multi-ai 仍只接受经核验的精确版本和构建号。

预计修改 Grok 版本门禁、依赖该版本的回归用例、版本说明与 Cargo 版本。先用现有本地模拟协议核验已安装 Grok 的工具限制和材料读取，再更新本机 multi-ai。验证使用虚构输入和本机回环服务。

## 验收

- 官方安装器将 Grok 更新到 `grok 1.0.98 (11c359439e88)`。旧二进制已备份。指定版本安装会关闭自动更新，本次恢复原来的开启状态。更新器随后确认稳定通道的已装版本与最新版本一致。
- `cargo test --locked --test delegate_cli installed_grok -- --ignored` 和 `cargo test --locked --test delegate_cli installed_vendors -- --ignored` 均通过。工具白名单、拒绝测试、授权材料 list/search/read 及包外路径拒绝均实际执行。模拟服务使用虚构凭据。
- `cargo fmt --all -- --check`、`git diff --check` 和 `cargo clippy --locked --all-targets -- -D warnings` 通过。
- `cargo test --locked --test delegate_cli --test grok_refresh --test updates --test implement_agy` 通过 24 项。另运行的两个安装版模拟测试均通过。
- 归档和解包文件的 SHA256 校验通过。multi-ai 0.2.4 已安装，0.2.3 和配置文件的 SHA256 与安装前相同。Codex 与 Claude Code 的 runner 都报告 Grok 调查、抽取与挑战和 agy 实施通路可用。程序安装备份在 `~/.local/state/multi-ai/backups/install-20261202T031510Z-1ijNPO`，旧 Grok 备份在 `~/.local/state/multi-ai/backups/grok-cli-1.0.89-J0BPDP`。

## 交接

别重做 1.0.98 同一构建的工具限制和材料读取测试。版本与构建号保存在 `src/delegate_cli.rs`，实际登录、额度和线上推理本轮未测试。升级后若再次变更构建，以新的本地实测更新精确版本门禁。源代码和前一轮 agy 适配一并留在本机 `codex/agy-1.5.21` 工作树。
