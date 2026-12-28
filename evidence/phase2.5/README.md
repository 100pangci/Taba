# Phase 2.5 证据索引

[报告](../../docs/phase2.5-report.md) · [逐格表和共享命令附表](matrix.md) · [机器可读矩阵](matrix.json) · [主机](host.txt) · [基线](baseline.txt) · [工作区检查](checks.txt) · [旧 HEAD 工作流](ci-head.json)

| 范围 | 证据 | 边界 |
|---|---|---|
| 发行 | [完整清单](full-files.json)、[终端清单](terminal-files.json)、[核心复验](runs.json) | 清单同时记录压缩包和程序摘要 |
| CLI | [完整](full-cli.json)、[终端](terminal-cli.json)、[精简](cli-minimal.json)、[完整样例](full-cases.json)、[终端样例](terminal-cases.json) | 独立核验，不能代替界面 |
| RAR | [停工采样](rar-pause.json)、[跨盘与换目录](rar-faults.json) | 系统安装仅一种版本 |
| 队列 | [默认启动](worker-manager.json)、[回退](worker-fallback.json)、[SSH](ssh.json) | 两次均为 independent，早期 worker.json 的服务类型判定作废 |
| 宿主 | [原生首帧](wayland.json)、[PTY 缩放](pty-scale.json)、[十万条目](pty-screen.json)、[跨 PTY](pty-rar.json) | 专项观察，不计入四路替代验收 |
| 界面 | [完整版](full/)、[终端版](terminal/)、[首轮](initial/)、[第二轮](initial2/)、[第三轮](initial3/) | 目录后缀是脚本流程号，验收编号以矩阵为准。每个 run.json 对应同目录的截图或终端文本 |

同一任务的图形和终端证据可对照 [GUI 提取](full/gui-mouse-1/mouse-result.png)、[GUI 返回](full/gui-mouse-1/mouse-return.png)、[TUI 提取](full/tui-mouse-1/)、[GUI 创建](full/gui-keys-7/keyboard-result.png)、[TUI 创建](full/tui-keys-7/engine-keyboard-result.txt)。`matrix.json` 中的动作计数按整段流程记录，文本计数在 GUI 表示字符，在 PTY 表示粘贴次数。失败时未取得的计数为 null。`initial*` 不参与当前计分。共享命令附表仅对独立验收计分。
