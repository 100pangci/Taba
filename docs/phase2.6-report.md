# Phase 2.6 Linux 候选验收

**尚未达到发行门槛。** 基底为 `d72e6a0a60c78c9ea7acd28d0c8baae0d65dcc71`，依赖分支尚未并入。更新依赖后需要重新构建并对新归档复验。见[证据索引](../evidence/phase2.6/README.md)。

**Linux 自动化结果**：按最终严格规则核对同包整格复测，完整包 64/64、独立终端包 32/32。GUI 鼠标、GUI 键盘、两份 TUI 鼠标和两份 TUI 键盘均为 16/16。33 条命令的 196 个适用组合通过，GUI 两列不含终端鼠标开关。这里不含人工签字、依赖合并或跨平台发行结论。

## 构建与复验

Fedora 45 x86_64，KDE Wayland，XFS，SELinux Enforcing，Rust 1.100.1。以下归档均从中文含空格目录解包，程序目录去除写权限。工作区 137 项通过，单独验证忽略的 PTY 错误与 panic 恢复，精简 CLI 4 项通过。格式、工作区 check 和 Clippy 均通过。按 CI 步骤从本次终端包提取许可，核对 TAFFY 并通过精简 CLI 解包验证。校验本地 actionlint 1.7.12 归档和程序一致后，工作流静态检查通过。

| dist 文件 | SHA-256 |
|---|---|
| Taba-Phase2.6-linux-x86_64.tar.gz | `34bf02a46a106e07f7178311816c3a5adb012a75bd3800dc398cc88a698afc16` |
| Taba-Phase2.6-linux-x86_64-terminal.tar.gz | `89545853a954e218a437e8039cb64e313111a00b23821a57c00035c0c017f75f` |

`Cargo.lock` SHA-256 为 `26118e2e74579136a9f11dc8d9c264d57a238b8c79022336210004a7a27bd816`。工程补丁（不含报告和证据）SHA-256 为 `c4c71426d21a422e270be3487cd807a7798bbd98c6e9823958a9bf756840cef6`。本地已验证反向应用检查，未上传补丁或私有日志。

```sh
(cd dist && sha256sum -c Taba-Phase2.6*.sha256)
export TABA_TEST_PYTHON=target/p2/pty-env/bin/python
out=$(mktemp -d 'target/验收 复查.XXXXXXXX')
scripts/verify-linux.sh --phase26 --virtual-kwin --suite all --out "$out"
python3 -I scripts/test_matrix26.py "$out"
python3 -I scripts/summary26.py "$out" "$out-public"
scripts/verify-linux.sh --phase26 --virtual-kwin --suite ui --package full --route gui-keys --scenario 05 --out "${out}-05"
```

全量验收在任何一格或命令缺证时返回非零。混合键鼠单独计数。`--virtual-kwin` 在独立会话中启动无可见窗口的 KWin，隔离显示不可用时退出。GUI 实窗使用隔离 Xwayland 和 XTest，TUI 使用无显示 PTY。均为自动化操作，未取得人工签字。历史候选的数值不计入本次统计。

## 实测与缺口

`review-26` 曾汇总为 96/96。独立复核发现旧 13 号断言可替代部分新证据，07 和 10 缺少独立读回或状态记录。此轮原始汇总仅保留作历史，不作为最终成绩。已限制 Phase 2.5 判定只服务旧入口，08 要求整包和中间卷证据，07 必须按两个已知文件的内容摘要验收，10 另存去标识化状态序列及交付身份供汇总重新比对。混合输入结果不计入纯输入动作数。最初全量与替换批次均保留在本机。

- 07 用两目录同名文件和六档独立样本验证实际路径及 `rar lt` 输出，另测固实、恢复记录、数据加密、文件名加密和分卷。独立读取用系统 `rar`，仅经匿名管道传递口令。系统 `7z` 未列出 RAR 解码能力，未将其作为 RAR 独立读回器。
- 08 从中间卷打开，先解两项再查找提取一项。移走第二卷、翻转卷内一个字节、还原卷和错密重试分别核对界面及交付。加密夹具单独创建。
- 10 排除一包，取消一个待密码子项，另一个补密完成。更换坏 ZIP 并补回缺卷，经确认仅重试两个失败项。原成功项的设备号、inode、修改时间及 SHA-256 均保持不变。
- 13 用 128 MiB 合成样本分别执行暂停取消和暂停继续。每次连续采样五次进程写入量和暂存大小，继续后独立读 ZIP，界面测试与提取后核对三文件清单。这里的停工指标是磁盘写入，RAR 子进程 CPU 采样另列。

### 独立核心检查

`core-26` 重新解包后 12 项全部通过。跨盘写入测试使用 `/dev/shm` 缓存和独立目标目录，在确认目标暂存非空且复制尚未完成时停止本次进程并注入外部条件。两包取消均无成品，调换目标目录后均返回 `not_found` 且未写入新目录。同名冲突保留旧文件。清理时注入陌生文件，保留原文件与已提交成品，退出码为 4，交付清单与实际成品一致。实测覆盖目录被调换，物理设备断电仍未验证。

两包在 4 MiB 私有文件系统分别触发目标写满、提交前任务库写满和运行中任务库写满。运行中原 worker 退出，释放填充文件后重连显示 `interrupted`，没有发布未登记目标。并发同请求只创建一份任务，竞争答复只接受一次。中断恢复保留 15 项，1 项需人工复核。单独的 systemd 和回退验证使用不同测试批次。

`python3 -I scripts/queue_pressure26.py <解包目录>/taba` 另以两份只读包的 `taba` 为参数分别实测。16 个任务同时等待口令，第 17 个被拒绝。4 个并发客户端重放同一请求 8 次，任务 ID 未变，释放一个名额后能重新提交，累计取消 17 项。加密目录拒绝无口令读取，重新通过管道提供口令后按目录项验证设备号、inode、目标路径摘要和实际内容摘要。未在任务库中检出随机口令和敏感文件名。这是独立只读核验，未验证在界面中重新授权复核中断后的敏感清单。

### 最终汇总依据

`final-26` 运行全部 212 个纯输入流程和三个混合流程。全量调用退出 1，84 格通过、11 格部分通过、1 格失败。期间对 07、10 新增读回及交付证据，已执行的旧流程不能事后补写证据。14 的一次截图识别失败见下。`proof-07`、`proof-10`、`proof-14` 对同一双包分别重新执行该场景的所有六列，三个命令退出码均为 0。`accepted-26` 从全量原始记录出发，按包清单、ELF 和计划校验后替换上述三个场景的整格，未沿用其他候选或跨批次拼接子断言。最终复算全部 212 个流程记录的输入和摘要，无路线混用。16 项矩阵测试通过，包括删除证据、改写 inode、伪造停工采样和共用流程跨场景误计。

```sh
python3 -I scripts/matrix25.py evidence/phase2.6/accepted-26 --phase26
python3 -I scripts/test_matrix26.py evidence/phase2.6/accepted-26
```

### 初次全量与故障记录

`quiet-verified` 全量批次通过 72/96，完整包 48/64，独立终端包 24/32。六列均为 12/16，07、08、10、13 部分通过。十项核心和三项界面调度退出码均为 0，严格汇总未通过。隔离会话退出时私有门户目录一度仍在挂载，清理报错，后续入口增加卸载等待。

`final-26` 的 GUI 键盘 141 号流程在重连时截图能看到“已暂停”，但识别区域截断首字，流程未继续。保留该次失败及画面。核对本轮专属解包路径、UID、启动时刻和失败时段后，通过 pidfd 终止对应暂停 worker。后续扩大裁剪范围以容纳变宽编号，并在识别失败时也通过原界面释放暂停。没有将该次失败判为成功。

首次 RAR 暂停采样遇到已退出的探测进程，读取空命令行触发 IndexError。修复后仅匹配目标分卷建包进程，`quiet-core` 重新执行十项核心检查，全部通过。暂停期间连续五次观察到 CPU 计数 11、输出及进度均为 94 字节，恢复后 CPU 计数 51、输出及进度均为 3932846 字节，再次暂停后取消，无残留。

- 两端帮助页现按编译目标显示平台，已在新包检查 Linux x64。GUI 检查启动 PTY 属性是否保持，TUI 另在退出后比对 termios。KDE 目录选择器使用独立 D-Bus 会话。

- GUI 键盘 05、09 在独立虚拟 KWin 中各连续通过三轮。宿主实窗第二轮 09 曾在打开批处理表单前中断，保留失败记录。05 独立验证 ZIP、7z、加密分卷、重名和读回。09 核对四种布局、真卷归组、输出目录哨兵和交付内容。此前桌面并发测试曾出现空路径和旧画面。新驱动在每个隔离会话内串行使用图形窗口，并对创建结果等待实际画面更新。未将并发认定为唯一根因。
- 系统 PATH 解析到 `/usr/local/bin/rar`，RAR 7.23。发现逻辑按可信路径、帮助和小样实测判断，无固定 CPU、版本或摘要白名单。`official:false` 表示未认证签名。缺引擎时仍能解 RAR，创建提交前复检，失败保留表单，错误详情可返回。旧分卷和安装版 rar.txt 缺证。
- 任务详情只允许在已结束的父记录上确认清除，默认取消。重试关联旧 ID，清除后核对源文件、旧文件、成品内容及身份。交付日志记录 SHA-256 和身份，启动核对上限累计 128 MiB，缺旧摘要或超预算需复核。独立 systemd 与回退 worker 分别保留 52、69 项，分别有 2、1 项待复核。两个包在隔离小盘的目标及状态库均返回 `space`。
- `core-26` 回环 SSH 真实 TTY 断开后输出从 851584 增至 8188544 字节，密码和冲突重接通过。宿主另有 KDE 会话且 linger 已开启。未验证最后注销或无 linger，隔离用户可运行 `scripts/logout25.py before|after`。未改变宿主登录策略。异常提示与输出洪泛、长期满载运行仍缺专项实证。
- 原生 Wayland、X11 人工输入法、Konsole 宿主拦截和高 DPI 尚缺人工验证。业务候选未在 Windows 上本机运行。以下依赖 PR 的 Windows 结果仅适用于各自提交。

## Fedora Server 远程复验

[脱敏记录](../evidence/phase2.6/server-26.json)中的双包归档和终端程序摘要均与本机候选一致。Fedora Server 45 x86_64 上的系统 RAR 7.22 与本机 7.23 均通过实测。两包在中文含空格的只读程序目录下分别完成六档建包、固实压缩、恢复记录、文件名加密和五卷 RAR 的中间卷提取验证。

独立终端包通过 systemd 用户服务后台创建 256 MiB 样本的 ZIP。SSH 断开后第一次重连等待 65 秒返回 `partial`（退出码 4），任务仍在运行。再次登录确认 worker 和任务 ID 未变，尝试次数为 1，最终解压流与原件 SHA-256 一致。清理后另行连接确认测试目录、进程和临时服务均已消失。

服务器已有 `Linger=yes`。登录前后均仅见本次活跃用户会话，但另有一个原有会话处于 `closing`。本次验证 SSH 断线续跑，不计为严格最后注销或无 linger 验收。

## 依赖和合并记录

| PR | 内容 | 原 head | 复核 head | 合并提交 |
|---|---|---|---|---|
| [#1](https://github.com/100pangci/Taba/pull/1) | Bump actions/checkout from 6.1.0 to 7.0.1 in the workflows group | `46e6226ced4a20455235a2705627856189f286a6` | `e78f2e851fef4d1e21cda84d7602be0bbc7d1e34` | 未合并，[审查失败](https://github.com/100pangci/Taba/actions/runs/52236997095/job/161537497859) |
| [#2](https://github.com/100pangci/Taba/pull/2) | Bump windows from 0.62.2 to 0.101.0 | `b5e1635dc435b784197ac42fe9794db8b483e9c6` | `e38873749ec552a5988c0b2c5c6033ee9274cf96` | 未合并，[审查失败](https://github.com/100pangci/Taba/actions/runs/52237302601/job/161538472295) |
| [#3](https://github.com/100pangci/Taba/pull/3) | Bump windows-sys from 0.61.2 to 0.101.0 | `5358d3f209c0dc8dc2c13ec683964365e66cc221` | `e812ec5c28bcbfa89f947e853e5021fbc750a17a` | 未合并，[审查失败](https://github.com/100pangci/Taba/actions/runs/52237316587/job/161538605865) |
| [#4](https://github.com/100pangci/Taba/pull/4) | Bump sha2 from 0.10.9 to 0.11.3 | `28fa0c3f9afb001169d3d85c94e91560738598fa` | `6148cc914da745ba75dd8501e430c1346f37bf30` | 未合并，[审查失败](https://github.com/100pangci/Taba/actions/runs/52237321517/job/161538624331) |
| [#5](https://github.com/100pangci/Taba/pull/5) | 修复 Linux 精简 CLI 许可目录来源 | `665b92db2ed4e69207811dd7773dbc797ef27b09` | `665b92db2ed4e69207811dd7773dbc797ef27b09` | 未合并，[审查失败](https://github.com/100pangci/Taba/actions/runs/52236112137/job/161534658979) |
| [#6](https://github.com/100pangci/Taba/pull/6) | 更新 Cargo.lock 中兼容的依赖版本 | `3449b27b88759ac1e1c64c2f448c39cac7cf6f52` | `3449b27b88759ac1e1c64c2f448c39cac7cf6f52` | 未合并，[审查失败](https://github.com/100pangci/Taba/actions/runs/52240951915/job/161550054623) |

六个 PR 的适用 Ubuntu、Windows、CodeQL、格式和 Linux 复验均已成功。六个 PR 的依赖图比较接口均返回 Forbidden，普通分支同样受影响。该错误不构成漏洞结论。现有 contents 只读符合审查动作要求。需管理员确认仓库 Dependency graph、Dependency review 可用性及访问策略，恢复比较接口后重跑。未改权限、未绕过审查。逐个合并前仍须核对最新 base、head、文件和全部适用检查。
