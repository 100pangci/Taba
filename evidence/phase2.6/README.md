# Phase 2.6 证据索引

[候选报告](../../docs/phase2.6-report.md)给出归档 SHA-256、依赖门禁和未测条件。[六列矩阵与命令附表](matrix.md)和[结构化结果](matrix.json)仅包含验收汇总。[核心摘要](core-summary.json)列出 12 项检查、两包队列读回和连续三轮专项。路径相对于本机对应批次。原始屏幕、终端文本、任务日志和本地补丁仅保存在本机。

## 本地复核

- 最终矩阵来源为 `accepted-26`。`final-26` 从新目录运行 212 个纯输入流程与三个独立混合流程，原始严格结果为 84 格通过、11 格部分通过、1 格失败。07、10 的证据要求在该批次执行期间加严，GUI 键盘 14 的暂停状态识别失败。保留原始非零退出结果。
- `proof-07`、`proof-10`、`proof-14` 分别单独重新解包运行，三次均退出 0。整格复验目录为 `07-all`、`10-all` 和 `14-all`，六列全部替换。`accepted-26/runs.json` 保留原始调度（含 GUI 失败），复验调度见各子批次 `ui-runs.json`。`accepted-26/matrix.json` 的 `previous` 指向原始证据。最终矩阵 96/96、196 个适用命令组合通过；16 项反例测试通过。`review-26` 和更早批次不是最终证据。
- [Fedora Server 远程复验](server-26.json)：系统 RAR 7.22、双包读回、SSH 断线续跑、清理复查及登录会话限制。
- `core-26/runs.json` 记录 12 项核心检查，各项同名 JSON 记录双包 CLI、写满、跨盘、中断、RAR 和回环 SSH 的实测结果。`core-26/{full,terminal}-reauth.json` 另记满队列、重复提交、取消、重授权和敏感名扫描。`help-service` 单列 systemd 与回退 worker。`isolated-{1,2,3}-{05,09}` 保存 GUI 键盘连续三轮结果。
- `full-files.json`、`terminal-files.json` 绑定归档与程序摘要。`matrix.json` 的 `cells` 按包、路线和编号检索。`command_audit` 与 `command_evidence` 对照具体流程。每个 `run.json` 同目录有该流程的原始屏幕。`mixed/` 单列交替输入，动作计数独立。
- `quiet-full` 保留首次 RAR 暂停采集异常。`quiet-verified` 保留最初未完成断言，`selection-verified` 的首次汇总曾因局部计数变量冲突失败。旧候选和调试探针不计入最终统计。

复验命令见候选报告。缺少原始证据时应从发行包重新执行，不能将脱敏矩阵作为原始输入。所有 GUI 流程在隔离显示中执行，未签署人工验收。
