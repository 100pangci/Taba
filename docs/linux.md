# Taba · Linux x86_64 本地构建

Linux 完整包由 `scripts/build-linux.sh` 生成。用 `TABA_TEST_PYTHON=target/p2/pty-env/bin/python scripts/verify-linux.sh --phase26 --suite all --out "$(mktemp -d target/验收.XXXXXXXX)"` 复验，需 pyte、python-xlib、Xwayland、ImageMagick、Tesseract（eng、chi_sim）、7z、系统 rar 和回环 SSH。单格加 `--package full --route gui-keys --scenario 9`，未测项不计通过。

解开后保留 `engine/7z.so` 与程序的相对位置。交互式终端中运行 `./taba`、`./taba tui /路径` 或 `./taba 压缩包路径`；完整包的桌面用 `./taba --gui -- /路径`。全屏终端需要真实 TTY，建议至少 80×24，中文等宽字体。同一个程序支持 GUI、TUI 和 CLI。无显示会话可运行 TUI 或 CLI，仍需安装 XCB、xkbcommon 和 xkbcommon-x11 运行库。不要以 root 身份运行。仅在可信安装目录使用，不能把随包的引擎目录当作解压目标。

系统 `rar` 不限版本、摘要或 CPU 名。使用顺序：`TABA_RAR`、设置中的绝对路径、安全 PATH、标准安装目录。指定错误时不静默回退；移除环境变量或清空引擎路径、保存并重开设置复检。安装路径、链接链和程序须归 root 所有，普通目录及程序不得允许组或其他用户写入。不从当前目录运行编码器。`engines --json` 的 `rar.available` 表示小样创建、测试和独立读回成功；兼容字段 `official:false` 表示没有验证发行签名，不表示程序一定非官方。`engines` 的 `seven_zip.read` 和 `seven_zip.create` 由随包动态库的实际格式接口探测得出。官方编码程序独立探测。多源 RAR 按各根名称保留层级，重名时需先消歧。暂存盘需要同时容纳来源快照与完整卷组（含恢复记录），可在高级选项更改缓存目录。任务意外中断可能留下未加密来源快照，请在确认身份后清理。跨盘缓存先完成整套卷，再逐卷校验转存，需为两份卷组预留空间。首卷最后发布，多文件交付可能部分完成。请勿在任务运行时移动工作目录或替换其父目录。

## 无头部署

构建脚本同时在 `dist/headless` 生成终端与精简 CLI 测试包。Actions 单独上传 `headless-<提交摘要>`，不进入正式发行汇总。终端包支持 TUI 和 CLI，精简包仅支持 CLI。两者都保留引擎、源码及许可材料。解压前在包目录执行 `sha256sum -c 文件名.tar.gz.sha256`，部署后用 `ldd ./taba` 和 `ldd ./engine/7z.so` 检查运行库，用 `./taba --build-features` 核对 `gui` 和 `tui`。没有桌面启动标记且标准流已重定向时，裸程序打印用法。桌面入口应显式传入 `--gui --` 及单个文件路径。

RAR 能力由后台探测。检测期间仍可使用其他格式，修复项在确认能力后显示。保存设置可复检，`engines --json` 中的 `data.rar.state` 给出最终状态。单进程时限 8 秒，探测子进程共用 15 秒预算。文件系统调用可能额外耗时。

## 使用

- 在“选项”菜单或用 F11 切换主题、F12 切换语言。在“选项 → 设置”中可预览，Esc 取消预览。桌面与终端分别保存主题，语言共用。桌面内置 Microsoft Fluent UI System Icons，许可见包内 `third-party/FLUENT-ICONS.txt`。
- Press F12 to switch languages, or open Options → Settings and select English. F11 cycles themes. In a terminal, use `m` to access the menus if your terminal intercepts function keys. CLI messages follow the language preference or the system locale. JSON fields and command names stay the same.
- 列表用标记列或 Space 多选。右键或顶部“操作”展开命令，终端也可按 `m`。F2 添加，F6 解压，F7 测试，F8 查看任务。Tab 和 Shift+Tab 移动焦点，左右调选项，Esc 返回。密码框不要放入录屏。
- 前台任务由窗口进程持有；关闭它不会转为后台。后台模式需在启动前选定。命令行用 `--background`，回执的 `data.job_id` 只代表已经接收。保留任务 ID，需要幂等重投时第一次就指定 `--request-id`，重投时保持来源及选项不变。
- RAR 创建程序不随包提供。由用户按 RARLAB 许可独立安装对应架构的官方 RAR for Linux（https://www.rarlab.com/download.htm），检查 `./taba engines --json`。没有通过探测时不能新建 RAR，不影响 7-Zip 库读取已有档案。不得用改扩展名方式代替创建。RAR 不支持包内删除或更新。正式使用前先用合成样本试读、试解并核对哈希。

## 脚本示例

```bash
./taba list ./sample.zip --json
./taba extract ./sample.zip --base Drivers/x64 --entry 打印机.inf --entry 打印机.cat --dest ./selected --json
./taba create ./new.7z ./input --volume-size 8MiB --json
./taba batch test ./a.zip ./b.7z --json
./taba batch extract ./incoming --recursive --dest ./unpacked --layout per-archive --on-conflict rename --dry-run --json
./taba batch extract ./incoming --recursive --dest ./unpacked --layout per-archive --on-conflict rename --background --json
./taba jobs list --json
./taba jobs show "$job_id" --json
./taba jobs wait "$job_id" --timeout 30 --json
```

传目录时用 `--scan` 仅扫当前层，或 `--recursive` 递归。`per-archive` 独立子目录，`beside` 放在原包旁，`preserve` 保留扫描根下相对层级，`merge` 显式合并。冲突默认 `fail`，另有 `skip`、`rename`、`overwrite`，后台还可选 `ask`。授权覆盖会改变目标普通文件，先核对来源和目标。建包不覆盖。预览不写目标，不锁定此后可能变化的文件。

任务管理：`jobs pause ID`、`jobs resume ID`、`jobs cancel ID [--child 编号]`、`jobs resolve ID --request 请求ID --action rename`、`jobs password ID --request 请求ID --password-stdin`、`jobs retry ID --failed-only`、`jobs retry ID --child 编号`。请求 ID 取自 `jobs show` 的 `children[].request_id`，不是父任务提交去重键。来源变更后检查替换物，确认再加 `--confirm-changed`。不要对不明的部分交付直接重试。`jobs clear ID` 仅清除已结束任务的记录和交付日志，不删除成品。`jobs show` 中的 `review` 是中断恢复时定位到的待复核路径；未找到的位置仍需人工核对。旧日志没有内容摘要、文件身份或内容变化、启动时累计复核读取超过 128 MiB 时，不自动确认交付；先核对成品，再决定是否清除记录。交付日志保存内容指纹，请保护状态目录及备份。`--password-stdin` 必须从非终端输入 UTF-8 首行，保留首尾空格；用能通过匿名管道交付秘密的调用方，不要在命令行、脚本、环境或历史中写密码。

JSON v1 保持 `schema_version / command / status / data / error`。退出 0 成功或提交成功，1 操作失败，2 参数错误，3 冲突或变更，4 部分完成、警告或等待需要输入/超时，130 取消。`jobs wait` 不会因超时取消任务；`jobs show` 成功指成功查询，操作结果读 `data.status`。

## SSH 和持久化边界

后台由本机同用户的 `taba __worker` 管理，优先 `systemd-run --user`，不可用时另建会话。仅本机 Unix socket，无网络端口。重新登录后需保持相同用户和 XDG 目录。配置 `$XDG_CONFIG_HOME/taba`，记录 `$XDG_STATE_HOME/taba/jobs-v1`，运行目录 `$XDG_RUNTIME_DIR/taba`。默认分别回退到 `~/.config`、`~/.local/state` 下的应用目录和本人私有临时目录。不要手工编辑活动任务文件。目录包含来源及目标位置，应按私人数据保护。

断开客户端与最后一次注销不同。通过 `systemctl --user is-system-running` 和 `loginctl show-user "$UID" -p Linger` 检查策略。用户管理器退出或会话 cgroup 被回收时不保证继续；如有需要请管理员评估用户服务与 linger。应用不修改这些策略。进程丢失后不续写旧卷，保留暂存，先核查成品，再决定是否按包重试。多文件不是一次原子提交。

## 依赖与许可

构建基于 Fedora 45、glibc 2.44、x86_64。其他系统要检查 `ldd ./taba`、`ldd ./engine/7z.so`，桌面需 GPUI 支持的图形会话、驱动与中文字体。未声明跨发行版静态便携。

随包的 7-Zip 26.06 动态库从 `engine/7z2606-src.tar.xz` 中未修改的上游源码构建，可用兼容构建替换。版权 Igor Pavlov 等，见 `engine/License.txt`、`COPYING.txt`、`unRarLicense.txt`。含受 unRAR 限制的解码代码，不得用于开发 RAR 兼容压缩程序。Rust 依赖来源、版本、校验值和许可证见 `third-party/cargo-licenses.tsv` 和 `cargo-notices.txt`；相关源码链接为对应版本 crate。HarfRust 许可来自上游提交 efdae3142ab76a2f1524d72cff9e3dfdc5afd7ca。本地测试构建不决定 Taba 自身许可证。

在 F8 后台任务列表中选择已结束的父任务，进入详情后可用“清除记录…”。默认取消，确认只清除该任务及其子项的历史记录和交付清单，保留源文件和成品。进行中或等待口令、冲突的任务不能清除。

混合输入专项可用 `scripts/verify-linux.sh --phase26 --suite mixed --out <空目录>`，单独记录 GUI 和两个包的 PTY 操作，不计入纯输入成绩。
