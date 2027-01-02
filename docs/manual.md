# 准备构建依赖

使用固定的 Rust 1.101.0 和 Python 3.11+。首次直接运行 Cargo 前，在仓库根目录执行 Linux 的 `python3 -I scripts/backend.py` 或 Windows 的 `python -I scripts/backend.py`。常规构建脚本会自动准备。Windows 需要系统 tar.exe。准备脚本按 `.github/engine.sha256` 校验 7-Zip 26.06 源码、许可和 Windows 安装包及 DLL，缺失或损坏的下载会重新获取。安装包缓存于 `.work/download/`，源码与 DLL 缓存在 `engine/`。离线构建前请预热这些文件及 Cargo 缓存。

打包时从 Cargo 锁定依赖生成许可清单、声明和 MPL 源码包，从 rustc 的 sysroot 复制标准库版权页。测试证据保存在本地 `evidence/`、`qa/` 或 `target/`，无需提交。

# 持续集成

[CI 工作流](../.github/workflows/ci.yml) 在推送、面向 main 的拉取请求、合并队列及手动触发时运行，默认分支另有每周二 UTC 03:21 的定时检查。使用固定提交的 checkout 核对源码包与 DLL 摘要，不保存凭据。actionlint 在运行前核验 SHA-256。Rust 依赖缓存仅在推送时写入。

Ubuntu 24.04 和 Windows Server 2025 分开执行 Clippy、工作区测试与 CLI 回归。推送、PR、合并队列、定时和手动运行均单独构建 Linux 包并解包测试，校验和列在运行摘要中。Windows 原生测试还会构建便携 ZIP。可在分支规则中选择“必需检查”作为汇总状态。在 Actions 运行页的 Artifacts 区域下载 Windows 和 Linux 完整包及各自的 SHA-256 文件，保留 14 天。普通分支和 main 不发布 Release。只有推送匹配 v 前缀的版本标签才进入发布作业。CI 不安装官方 RAR。解包后执行 `scripts/verify_transactions.py`，核对嵌套写回、编辑冲突、只读外层、完整内容与 7z 更新。Linux 打包作业在独立 Xvfb 中用完整包操作合成样本，`gpui-evidence` 提供脱敏的真实窗口截图与终端画面，保留 30 天。该作业模拟文档替换保存。真实编辑器、KDE、Dolphin、官方编码器、SSH 与故障注入需另行复验。Dependabot 在默认分支启用配置后每周检查 Cargo 与 GitHub Actions 依赖，不自动合并。

[安全工作流](../.github/workflows/security.yml) 用 CodeQL 检查 Rust、C/C++、Python 和工作流，只有扫描任务获得安全报告写入权限。PR 还会执行依赖审查，新增高危及以上漏洞时检查失败。

## 系统集成复验

在 Linux 隔离终端用 `python -I scripts/verify_integration_pty.py "$exe"` 复验真实按键、鼠标、确认前取消、安装和撤销后的 CLI 读回，以及退出后终端属性恢复。需要本文 PTY 与查看器复验使用的 pyte 和 Pillow。

完整包从“选项 → 系统集成”或 `integration` 子命令管理。操作、脚本、升级和卸载见[系统集成](integration.md)。验收只使用全新的用户数据和合成归档。普通用户的默认应用和现有菜单都不应参与测试。

- 在 Linux 安装发行版的 `desktop-file-utils`。运行 `python3 -I scripts/verify_integration.py "$exe"`，复验旧版登记迁移、并发锁、第三方接管、程序移动及中断保护。运行 `python3 -I scripts/verify_integration_gui.py "$exe" "$lab/integration-x11" x11`，再以新目录和 `wayland` 重测。脚本使用本文的隔离 KWin 环境和 Python Xlib，核对面板操作、转发清单、新窗口、五种表单的取消和实际产物。界面截图只保留不含真实路径的面板和确认页。CI 的 Xvfb 只覆盖 X11。
- Windows x64 在 64 位 Python 及 MSVC 构建环境中运行 `python -I scripts/verify_integration_windows.py "$out/taba.exe"` 和 `python -I scripts/verify_explorer.py "$out/taba_explorer.dll"`。前者在 `HKCU\Software\TabaIntegrationTest\<随机标识>\Classes` 下核对注册表值、修复、旧登记、第三方接管和撤销。后者在临时目录构造系统选择列表，再直接加载 DLL，调用六个 COM 命令。每次只允许新增一个接收程序。核对作业内的实际可执行文件路径、进程号、启动总数、参数和长清单。工作进程和接收程序各自可能带一个系统目录中的控制台宿主，单独核对。夹具不进发行包。自动检查不代表 Explorer 桌面交互已通过。
- 隔离桌面人工复核时，先安装，再移动完整包并修复。分别在 Dolphin、Nautilus、Explorer 中右键多选含空格、中文、百分号、开头短横线的不同归档，逐页核对。Linux 再加入换行和引号。确认先取消不会交付，再执行并独立解包。撤销后检查系统默认和第三方登记原样保留。签名身份包的新式菜单单独验证。

# Linux 构建与复验

Linux 操作见 [linux.md](linux.md)。仓库根目录执行 `scripts/build-linux.sh`，使用 Cargo 锁定版本、C++17、GNU make、tar/xz、Python 3.11+ 和 GPUI 开发依赖。生成包含 GUI、TUI 和 CLI 的完整包，以及 headless 目录下的独立终端包与精简 CLI 包。同名归档已存在时保留旧包，提示新构建目录。`scripts/verify-linux.sh` 依次做格式、检查、Clippy、测试、发行包校验与解包回归；传一个具体包或 ELF 则只跑对应实物。详细日志位于 `target/p2/`。

GPUI 同时启用 Wayland 与 X11，需要链接 libxkbcommon-x11。如果系统只有 `/usr/lib64/libxkbcommon-x11.so.0`，构建脚本在私有目录建立本次链接名。单独执行 Cargo 检查时可将 `LIBRARY_PATH` 指向含该链接的目录。完整包包含 `taba` 与 `engine/7z.so`，请保留相对路径。

在项目根目录复验时，用解包后 `taba` 的绝对路径替换 `$exe`，桌面驱动脚本会以 `--gui` 启动同一个文件。`verify_cases.py` 需要通过兼容性探测的系统 rar 和与临时目录不同设备号的 `/dev/shm`。桌面驱动需要 python-xlib、Xwayland 与 ImageMagick。终端驱动需要 pyte。脚本只操作新建样本，`verify_worker.py` 会中止自身测试用的独立 worker。

```bash
python3 -I scripts/verify_cases.py "$exe"
python3 -I scripts/pty_linux.py "$exe" target/p2/replay rar
python3 -I scripts/pty_linux.py "$exe" target/p2/replay scale
python3 -I scripts/gui_linux.py "$gui" target/p2/replay mouse
```

额外验证：`python3 -I scripts/verify_worker.py target/release/taba` 在新 XDG 空间测试并发幂等、暂停、取消和只终止本测试 worker 的异常恢复。`scripts/verify-ssh.sh target/release/taba` 仅用回环临时 sshd 和临时密钥，不读取个人 SSH 配置，不修改服务或 linger。`python3 -I scripts/pty_linux.py target/release/taba target/p2/screens screen` 需在隔离 Python 环境安装 pyte，使用真实 PTY 与程序注入，不能等同于人工操作。

在 Linux x86_64 解压终端包和精简包后，分别运行以下无图形库复验。需要本机 OpenSSH、可用的非特权用户命名空间和没有 setuid 的 bubblewrap。

```sh
python3 -I scripts/ssh_linux.py "$terminal/taba" --minimal-libs
python3 -I scripts/ssh_linux.py "$cli/taba" --minimal-libs
```

每次连接都为 Taba 建立新的临时挂载环境。仅提供程序、同包 7z.so、动态加载器、libc、libm、libgcc_s 和 libstdc++，不提供宿主链接器缓存、显示服务、外部 RAR 或图形库。工作目录只含合成样本和任务状态。回环 SSH 在外部运行，测试密钥留在挂载环境外。校验口令请求重接、64 MiB 建包中途断开和冲突重接，再用 pidfd 等待同一程序的后台进程自行退出并确认套接字清理。

### 菜单性能和故障注入

`cargo test --locked --release -p taba-classic --no-run` 会输出测试程序位置。将其作为 `python3 -I scripts/menu_metrics.py 测试程序 --require-responsive` 的参数。在本地磁盘依次创建 1、1000、10000 和 100000 个合成文件。每档 20 轮，按最近秩输出 P50 和 P95。首帧包括等待目录枚举。命令计时从激活「添加」到首次构造场景、校验完成，取消计时包含再次激活与立即 Esc。每档还报告最长事件处理、命令阶段最长处理、驻留和进程峰值 KiB。这里测的是共享控制器和 80×24 布局。另用 strace 跑一轮，按线程统计合成文件的 statx 和 newfstatat，不计入计时样本。

下列桌面复验使用完整包和相互独立的临时 KWin。将 `python` 换为含 python-xlib 的解释器，`$lab` 指向自己创建的私有结果目录。后端可换为 `x11` 测试 Xwayland。需要 strace 以及给自己的子进程设延迟的权限。仅延迟指定合成来源，不接触真实网络共享。测量间隔约 2 毫秒，记录输入到 GPUI 输出帧标志的时间，不包含显示器扫描。比较历史包时去掉 `--require-responsive` 可原样记录迟到事件。

```sh
python3 -I scripts/test_kde_exit.py
bash scripts/isolated-kde.sh python -I scripts/measure_desktop_menu.py "$exe" "$lab/desktop" wayland --require-responsive
bash scripts/isolated-kde.sh python -I scripts/measure_menu_io.py "$exe" "$lab/menu" wayland --require-responsive
bash scripts/isolated-kde.sh python -I scripts/verify_slow_io.py "$exe" "$lab/concurrent" wayland
bash scripts/isolated-kde.sh python -I scripts/verify_navigation_io.py "$exe" "$lab/navigation" wayland
bash scripts/isolated-kde.sh python -I scripts/verify_startup_io.py "$exe" "$lab/startup" wayland
bash scripts/isolated-kde.sh python -I scripts/verify_stage_io.py "$exe" "$lab/cleanup" wayland
python3 -I scripts/verify_storage.py "$exe"
```

`test_kde_exit.py` 验证两个桌面测试入口正常退出、子命令失败及收到终止信号后的退出码，并检查私有目录没有被后台配置写入重新创建。清理前等待本次隔离进程组退出及门户挂载释放。超时会报错并保留目录。

`measure_desktop_menu.py` 在同一磁盘使用上述四档规模和 20 轮最近秩，逐次送入真实键鼠输入，约每毫秒检查新的一对 GPUI 帧与布局标志。分别从父目录 Enter、Ctrl+A、右键释放、菜单项左键释放测到对应布局。首次反馈可以是校验中或已完成，校验完成必须出现已填表单。另一次激活后立即按 Esc，取消时间包含这次激活。报告中的最长输入时间取右键、首次反馈和取消的最大值。共享控制器的最长事件耗时由 `menu_metrics.py` 单独测量。`verify_slow_io.py` 在校验阻塞期间先对比主题切换前后图标列的像素和缓存，再切换应用主题与语言并检查取消、选择及滚动位置。

`verify_navigation_io.py` 在一次 5 秒的目录属性延迟期间连续进入并取消同一目录 8 次，核对只留下 1 次阻塞查询。切换到另一目录和切换语言、主题必须在原调用返回前完成。切换时间包含按键间隔，仅作为上界。导航最多同时读取两个来源，超额请求只保留最新一次。第二轮在目录属性仍阻塞时切回另一标签。原调用返回后，再核对 64 行、光标、滚动位置和两项勾选。关闭时会等待已进入内核的读取返回，但取消的请求不会继续探测该目录。分别以 `x11` 和 `wayland` 运行。

`verify_storage.py` 需要官方 rar、strace 和 Linux 非特权用户命名空间。先从真实 11 卷组重建两卷，核对所有成员摘要，再分别在组内移动和最终发布时注入 ENOSPC。还在抢救中途发送 SIGINT。空间实测只在独立用户和挂载命名空间中填满 24 MiB 的临时 tmpfs，验证预检失败、写出过程实际耗尽、原包和编辑副本的摘要及腾出空间后的重试。无此能力时单列未测，禁止填满宿主文件系统。

### KDE 中文输入与文件、文字剪贴板

安装 Fcitx 5、Rime 和朙月拼音简化字词库的测试机可复验下列三条路线。每次独立启动 KWin、会话总线和输入法，不继承桌面的输入法服务。原生 Wayland 的 Taba 没有 DISPLAY。仅对测试合成器设置非空的输入法设备排除名单，避免把未具名的虚拟键盘排除在外。参见 [KWin 的输入事件过滤](https://github.com/KDE/kwin/blob/master/src/input.cpp)。`xwayland` 由嵌套 KWin 管理窗口和焦点，`x11` 直接使用独立 Xwayland。这两种都不能代替物理 Xorg。

```sh
for backend in wayland xwayland x11; do
    bash scripts/isolated-kde.sh python -I scripts/verify_ime.py "$exe" "$lab/ime-$backend" "$backend"
done
```

在宽 650 的窗口里复制地址，在隐藏及临时显示的密码框测试复制和剪切，粘贴原地址回车打开。搜索时由 Rime 以拼音提交「中文」，复制、剪切、粘贴，切换主题及语言再确认。只允许提取唯一匹配项并校验实际内容。截图仅截取合成的查询区域。GPUI 0.3 未提供 XIM 就绪回调，有 XIM 配置的 X11 启动会先异步让出四轮事件处理（每轮 8 毫秒）再映射窗口，极慢或启动后才出现的输入法仍可能需要重开窗口。

### Dolphin 与两种显示协议

测试直接 X11 和嵌套 XWayland 的增量剪贴板时，读取器先比对隔离环境记录的显示号及客户授权文件，再读取合成 URI。记录缺失、远程显示或授权文件不匹配时退出，不接触其他桌面的选择。用 `python -I scripts/test_private_display.py` 验证这些边界，使用下文真实文件管理器步骤核对实际字节。

下面的脚本在私有桌面里用真实 Dolphin 测试。使用前创建私有结果目录，依赖与上述桌面路线相同，还需要 Dolphin 和系统 7z。原生 Wayland 拖到 Xwayland 时，用 Tesseract 的 eng 词库识别测试会话中 Dolphin 的复制选项。每个用例独立运行，失败后保留退出码。调试用的坐标针对脚本构建的虚拟显示器，不能用当前桌面替代。

```sh
status=0
for backend in wayland xwayland; do
    bash scripts/isolated-kde.sh python -I scripts/verify_dolphin.py \
        "$exe" "$lab/$backend-double-click" "$backend" double-click || status=1
done
for backend in wayland xwayland x11 xwayland-native native-xwayland; do
    for action in drag-open drag-out drag-fast cancel cancel-copy clipboard many incr clipboard-incr create-zip create-7z; do
        bash scripts/isolated-kde.sh python -I scripts/verify_dolphin.py \
            "$exe" "$lab/$backend-$action" "$backend" "$action" || status=1
    done
done
bash scripts/isolated-kde.sh python -I scripts/verify_dolphin.py \
    "$exe" "$lab/native-xwayland-choice" native-xwayland drag-choice || status=1
bash scripts/isolated-kde.sh python -I scripts/verify_dolphin.py \
    "$exe" "$lab/native-xwayland-ack" native-xwayland clipboard-ack || status=1
test "$status" = 0
```

带连字符时依次为 Taba 和 Dolphin 的后端，`native` 表示原生 Wayland。混合测试只由 KWin 桥接。原生客户端没有 DISPLAY，X11 客户端没有 WAYLAND_DISPLAY。两个客户端共享本次测试专用的总线和文件。原生程序在后台接管剪贴板时，KWin 可在焦点回到 Xwayland 后才把新选择传给 X 客户端。脚本要求 Taba 在发起粘贴前已经收到所有权转移。

`many` 拖入 160 项，`incr` 拖入 2,240 项。均包含空格、中文、井号、百分号和花括号。`clipboard-incr` 将 1,024 项从包内复制到 Dolphin 再复制回来。三者都按实际清单建包并用系统 7z 独立测试、提取和核对摘要。`cancel-copy` 在按住 Ctrl 时按 Esc，要求目标仍为空，然后重试并核对文件和空目录。X11 和 Xwayland 接收端在 Dolphin 复制完成后使用同一私有显示器，再独立请求剪贴板 50 次，每次核对所有字节和顺序。KWin 有时在 Ctrl 松开后才把拖动交给 Xwayland 的 Dolphin。普通拖出、快速松手、取消后的重试及驱动选提都可能出现接收选单。如果目录仍为空，脚本只点击识别为「复制到此处」的选项。另用 `drag-choice` 不按 Ctrl 实测。所有路径仍核对实际落盘清单、空目录或文件摘要。取消时不执行接收操作。普通取消、剪贴板接管、重复粘贴和快速松手分别检查。原生 Wayland 的批量建包测试在输入目标名前用合成器报告的修饰键变更同步 Ctrl+A。可另跑 `clipboard-large` 检查 8,500 项往返。`clipboard-ack` 让同一私有 Xwayland 中的接收端在 15.6 到 16.8 毫秒间交替延迟属性确认，独立读取同样的 8,500 项 50 次，逐字节比较后再检查回传。文件已落盘时 Dolphin 可能仍在分批列出目录。脚本先刷新再全选，X11 接收端另核对 Dolphin 实际给出的完整 URI 清单后再回到 Taba 粘贴。另用 `exit`、`crash`、`stalled` 检查暂存、异常退出和准备中的剪贴板变化。

KWin 可能把原生来源直接送到 X11 主窗口。GPUI 0.3 只读取属性前 4 KiB。Taba 在 X11 线程核对完整的 URI 数据，包括[分块协议](https://xorg.freedesktop.org/archive/current/doc/xorg-docs/icccm/icccm.html)中的最小字节数与结束标记。拒绝远端 URI、超限、跨次混合或不完整数据。拖出时延后声明 X 到 X 的选择，防止合成器先消费 Esc。原生目标由 [KWin 的 Xwayland 拖放桥接](https://github.com/KDE/kwin/blob/master/src/xwayland/drag_x.cpp)处理。同一次拖动若已进入原生桥接，随后转到普通 X 窗口时会停止，避免误投递。此时请直接拖到目标或使用复制粘贴。

Wayland 读写在工作线程等待管道就绪。[KWin 的 Xwayland 桥接](https://github.com/KDE/kwin/blob/master/src/xwayland/transfer.cpp#L125-L213)使用 63 KiB 数据块。若上一块的属性确认恰好落在下一块的几次短读之间，接收端可能读到不完整的清单。Wayland 来源无法辨别接收端是否经过这个桥接。Taba 发布大清单前先用新管道检查可用容量。若此时无法容纳首块，直接提示失败，保留原剪贴板。发布后还会对接收方的实际管道重新检查，按块等待管道排空，块间留出 16 毫秒。遇到 [Linux 管道额度](https://man7.org/linux/man-pages/man7/pipe.7.html)不足时，最多用 600 毫秒尝试扩大当前管道至 64 KiB，不更改系统限制。若仍不足或管道使用分包模式，本次请求不发送任何条目，并保留剪贴板供重试。也可分批选择，或用 F6 直接提取。已经开始的请求在剪贴板换主后继续发送同一份快照。X11 每次粘贴使用独立请求窗口，拒绝无效 INCR 头和少于所声明下限的内容。Wayland 没有目标端落盘确认。程序退出、接收端中途断开或超时后应检查目标内容。接收清单和实际完成落盘是两个步骤。

## Windows Phase 1

# Taba 构建与复验手册

普通使用只需解开完整便携 ZIP，参见[上手说明](../README.md)。本手册的命令需从源码根目录运行。全部写入测试都使用本项目的 `qa`，不要拿真实下载或现有压缩包试验。合成的 INF 与 CAT 均为无害文字，禁止运行或安装。

## 一键构建与自动化

准备 Windows 11 x64、Visual Studio 2022 的 MSVC C++ x64 和 Windows SDK、Rustup、PowerShell 7.3+、Python 3.11+、系统 tar.exe 和可用的 D3D11。测试依赖仅安装到项目。首次完整构建会下载 Rust 依赖并占用较多磁盘，请预留数十 GB。

```powershell
python -m pip install --target .work/py -r scripts/requirements.txt
pwsh -NoProfile -File scripts/build.ps1
pwsh -NoProfile -File scripts/package.ps1
pwsh -NoProfile -File scripts/accept.ps1
python scripts/evidence.py verify
```

每一行都应返回 0。若引擎文件缺失，先运行 `pwsh -NoProfile -File scripts/backend.ps1` 获取并校验官方版本。构建脚本固定 Rust 1.101.0，有项目内工具链时优先使用。手动执行 Cargo 可先在当前 PowerShell 进程设置 `$env:RUSTUP_HOME = (Resolve-Path .work/rustup).Path`。无需修改全局 PATH。无图形设备时可选 `build.ps1 -SkipRender` 和 `accept.ps1 -SkipDesktopProbe`，在报告中注明跳过项。

构建阶段依次执行以下九项检查，日志及依赖树在 `evidence/build`。测试程序有两个环境相关用例，D3D11 离屏绘制由构建脚本另跑，终端异常恢复由验收脚本在 ConPTY 另跑。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked
cargo test --workspace --locked
cargo build --release --workspace --locked --features taba-console/gui
cargo test --locked -p taba-console --no-default-features
cargo tree --locked -p taba-console --features gui -e normal,build
```

打包脚本检查 x64 PE、子系统、导入表与后端，按清单写 `dist/` 下的 Windows 便携 ZIP 和同名 `.sha256`。验收脚本解到新的 `qa/便携 验收 <ID>/完整 Taba`，使用同一个程序复验三种入口。只在测试子进程中将 PATH 缩至 System32。PowerShell 单独捕获 JSON、诊断和退出码。日志、录屏和跨入口哈希在 `evidence/accept`、`evidence/conpty` 与 `evidence/cross.json`。成功运行的 `package.json` 包含 finished 时间与各文件的 SHA-256。测试失败时以首个非零退出码为准，保留对应运行 ID 的目录。

- `scripts/evidence.py verify` 重新核对源码与锁文件摘要、成功日志、实际 ZIP 和展开的文件、程序与录屏版本、无输入的录屏事件、跨入口结果和 JSON 契约。构建和验收分别生成 `evidence/build/manifest.json` 与 `evidence/verified.json`。记录用于发现混用或过期的证据，不具备数字签名效力。
- `scripts/verify.ps1 -Exe <路径>` 单独重放 CLI。只有有意迁移输出契约时才用 `-Samples` 重建三份样例。
- `scripts/interactive.py <新名称> --exe <路径>` 直接启动 Taba 子进程并发送 Windows ConPTY 输入。记录只含输出，遇到口令回显立即失败。`scripts/terminal_edges.py` 覆盖改变尺寸、粘贴、拖动、混合选择和模式恢复。`scripts/console_probes.py` 在子进程发生真实读写后请求 Ctrl+C 取消。`scripts/task_routes.py` 验证解压及完整性测试暂停前后 Windows 进程读入计数。
- `scripts/check_crypto.py` 在内存中生成一次性口令，检查错误口令、字典、卷尺寸、缺失中间卷、文件名加密及错误参数。`scripts/check_files.py` 覆盖真实 RAR、RAR5、独立 ZIP 读取、冲突竞争、危险名称、空目录、长路径及 SHA-256。
- `scripts/disconnect.py` 专门启动独立的 ConPTY 测试宿主和样本进程。模拟 TUI 暂停、CLI 建包和 CLI 解压期间宿主退出，核对无半成品。另强制结束一次本脚本创建的 CLI 测试子进程，检查下次打开时的提示、说明文件预览和直接、递归误打包防护。不会操作其他进程。

- `scripts/range_bench.py <便携版 taba.exe>` 以 `scripts/gpui_data.py` 生成的十万条样本测量三种解压范围的显示时间，检查快速切换至仅当前项及关闭表单后的磁盘状态。
- `scripts/desktop_bench.py` 用程序内部的 GPUI 首帧回调测新进程，测试窗口不抢焦点且自行关闭。`scripts/bench.py` 从 ConPTY 首次含目标行的输出测时间。两者均不清系统缓存，首次样本与后续中位数分开记录。需要冷启动值时，重启测试机，首次启动同版未预热的 EXE 单测一次并单列结果。
- `scripts/check_partial.py <便携版 taba.exe>` 在独立 ConPTY 中中断 2400 个短文件的提取，对比两条输入路线的退出核对清单、CLI 退出码 130 及实际内容。`scripts/extra_routes.py <便携版 taba.exe>` 另测日期字段异常、清单展开、同名建包重试及 F8 回看。
- `python scripts/measurements.py` 根据成功验收生成 `evidence/measurements.md`，添加 `--check` 可复核结果。

## 为四条实机路线准备独立副本

```powershell
$root = & .\scripts\manual.ps1 -Prepare
$run = Split-Path -Leaf $root
$bin = Join-Path $root '中文 便携'
& "$bin\taba.exe" --gui -- "$root\gui-mouse"
& "$bin\taba.exe" --gui -- "$root\gui-keys"
& "$bin\taba.exe" tui "$root\tui-mouse"
& "$bin\taba.exe" tui "$root\tui-keys"
```

后四行分别启动，完成一路后再启动下一路。Windows Terminal 先设置标签页大小到 80 × 24，另用宽屏重试，不改全局配置。启动后鼠标路线只可敲自由文本，键盘路线只用键盘。一次需要快捷键或鼠标补救就将该路线记为未通过，记录版本、宿主、DPI、实际收到的输入、选区、目录与证据。录屏和截图避开口令、隐私路径及其他窗口。

### 1　只取驱动文件

公开驱动及安装容器的样本来源、压缩方法与四项结果见[特殊格式复验](container-formats.md)。

| 路线 | 完整操作 |
| --- | --- |
| GUI 鼠标 | 双击打印机驱动.zip、Drivers、x64，点标记列勾 CAT 与 INF，右击已勾行 → 解压到 → 浏览，在系统选择器点“输出”后确认，核对范围后点确定。关闭摘要，点三次上一级。 |
| GUI 全键盘 | Ctrl+O 输入打印机驱动.zip，Enter。用方向键、Enter 进入 Drivers 和 x64。Space 勾 CAT，下移，Space 勾 INF，Alt+E，Tab 到浏览并 Enter。系统选择器用方向键和 Tab 到“输出”，确认后 Enter。关闭摘要，Backspace 三次。 |
| TUI 鼠标 | 双击同一条路径，滚轮滚动，勾相同两行。点右键菜单或工具栏解压到，点浏览、输出、确定，复核再点确定。关闭摘要并逐级返回。 |
| TUI 全键盘 | 用方向键、Enter、Space 导航和勾选，F6，Tab、Enter 打开浏览。选择输出后 Space、Enter，关闭摘要并返回。再用 m → 选项关闭捕获，限 m、方向键、Tab、Space、Enter 和 Esc，重做并选“第二次”。通过 m → 文件 → 上一级逐层返回。 |

从地址栏点“历史”或按 Alt+↓，选刚访问过的包内 x64 路径。确认只填入地址，点击转到或按 Enter 才切换。用 Ctrl+L 或点地址栏输一段草稿，点历史或按 Alt+↓，取消后核对草稿，再取消编辑。返回时原包应仍获定位，再次进入应恢复仍有效的标记和滚动位置。分别核查四个“输出”仅有 CAT、INF，大小和 SHA-256 匹配 `expected.json`。不可出现子目录或 ARM64 的内容。

### 2　给同事打包

在每路根目录清空标记，勾“素材”目录和旁边“说明.txt”。用添加按钮或 Alt+A 检查建议名为当前文件夹名，第一次创建 ZIP，第二次选择 7z，观察扩展名。确认后核对自动定位，依次测试、查看信息、打开，再返回。键盘用 F7、Alt+Enter 和 Enter。分别完整解出到新目录，与原始“素材”、说明文件按相对路径、文件内容和空目录比较。重用包名应被拒绝，允许改名或返回。

### 3　递归查找与定位

打开大型.zip，用表头或 Tab 到表头再按 Enter 排序，滚轮或 PgDn、End 滚动。查找“目标说明”，确认结果是 `资料/日本語/目标说明.txt`。预览、翻页、复制，关闭后选择命令 → 定位所在目录。仅勾该文件，浏览中新建“定位提取”，输出根部只有目标文件。重开大包，在索引和查找期间分别切到另一目录，等待完成后确认迟到消息没有改变位置。用工具菜单过滤、全选、反选、范围起止，检查筛选不可见项没有写入。

### 4　取消、修改、密码和冲突

1. 记下删除副本.zip 的 SHA-256。进入 x64，勾 INF。请求删除，第二次确认用默认取消返回，取消第一层后核对原件哈希。重新申请，两次主动选删除。验证只有 x64 INF 消失，ARM64 同名文件与其他条目不变。不要对原始驱动包操作。
2. 选随机数据.bin，添加为 7z，进入“更多选项”。选 1 MiB 字典、自定义 8 MiB 分卷，输入两次临时口令并加密文件名。暂停后等“已暂停”，记录读写量，等待 1 秒核对不再增加，继续到完成。应有至少三卷，非末卷各 8 MiB。
3. 打开首卷，试一次错密再重试正确密码。整包测试。解到已有随机数据.bin 的路线根目录，选择自动改名并核对两个文件哈希。另试跳过、冲突取消和应用到后续。为缺卷分支事先复制一组卷到新的测试子目录，只省略第二卷，打开首卷检查明确提示。补齐后重试。自动化使用进程内临时密码，退出后不保存，手工分支请使用本次新建的卷。
4. 再添加为中断试验.zip，暂停后取消，核查无成功产物，原件哈希未变。测试活动任务退出时的返回和取消并等待。鼠标用任务入口和按钮，键盘用 F8、Tab、方向键、Enter、Esc。中途关闭下拉或目录选择器必须保留父表单。

### 5　脚本与交叉打开

```powershell
pwsh -NoProfile -File scripts/verify.ps1 -Exe "$bin\taba.exe" -Run "$run-cli"
$pair = Get-Content -LiteralPath "$root\expected.json" -Raw | ConvertFrom-Json -AsHashtable
foreach ($way in 'gui-mouse','gui-keys','tui-mouse','tui-keys') {
    $out = "$root\$way\输出"
    if (@(Get-ChildItem -LiteralPath $out -Force).Count -ne 2) { throw "额外条目 $way" }
    foreach ($n in $pair.Keys) {
        if ((Get-FileHash -LiteralPath "$out\$n").Hash -ne $pair[$n]) { throw "内容不一致 $way $n" }
    }
}
```

**按场景核对产物。** 在测试结束后用下面的命令核对。只完成部分场景时指定路线和场景号。脚本只检查磁盘结果，不能证明使用了哪种输入方式。若要换版本，请准备新目录。

```powershell
.\scripts\manual.ps1 -Check -Run $run -Route gui-mouse -Scenario 1
.\scripts\manual.ps1 -Check -Run $run
```

核对器使用本次便携包的 CLI，按约定路径查验两件驱动、基础键重跑、两种格式的建议包名、空目录和全部文件哈希、定位后的单件、删除副本、连续卷及冲突改名内容。请保留默认名称 `随机数据.7z.001` 与 `随机数据 (1).bin`。加密卷只检查卷号、长度与无密码列举时的错误。字典、错密重试、暂停是否停止、取消前后的状态与输入证据仍须单独记录。核对结果在本次样本目录的 `文件核对-*.json`，不保存密码。

在两个界面打开 `qa/<运行名>-cli/cli/交付.zip` 与 `交付.7z`、测试并解压。用 CLI 列举、测试、解出四条路线创建的包。空目录要单独核对，压缩包自身的二进制不要求一致。

## 输入与显示追加清单

- 两端各用鼠标与键盘完成右键或操作菜单、全选、反选、范围、单列显隐、调整列宽、重置、地址输入与错误恢复、历史、设置、帮助、子弹窗取消和退出。GUI 测 1000 × 660、800 × 520、最大化与中文输入法组合确认，记录实际 DPI。系统文件夹选择器取消后重新打开。
- 终端测试按键重复、拖出按钮后释放、菜单覆盖、最后一行、缩放至小于 80 × 24 再恢复、`é-😀.txt` 与日文行。从帮助菜单或 F1 查看窗口尺寸和本次会话的按下/松开计数。记录右击一行前后右键的两个数字。只有两个数字都增长才是一次完整事件。用“操作”打开菜单不应增加右键计数。右键由宿主截获时记为该分支未收到事件，另点“操作”。混合路线先用键盘标一行，鼠标勾另一行，F6 后鼠标确认，只能写出两项。
- 在可复制字段中测试 Ctrl+A、Ctrl+C 和粘贴。口令框不得复制。空闲用 q、F10、Ctrl+C 分别退出，检查主屏、光标、回显、滚动和宿主鼠标选择。在任务运行、暂停、等待冲突和密码时分别取消。打开 10 万条目 ZIP 时点任务或按 F8，取消读取后核对上一个视图，再看任务历史。试选覆盖，先用默认动作返回，验证原文件未改，主动确认后比对哈希。从 F8 的历史列表里单击上一条记录或按 ↓ 和 Enter，查看并复制详情，关闭后核对选中行。另用普通 7z 副本重复包内删除流程，目录后代超过 5 项时核对展开和收起，用 ZIP 的设置密码、确认不一致、修正、错密重试、预览和选取解压检查 AES 往返。不要通过系统任务管理器强制终止来替代正常退出测试。

## 发行包命名

`scripts/distribution.py` 中的 PACKAGES 定义平台、架构和变体。构建和验收使用不带版本的包名，主线推送校验全部包及摘要。推送版本标签时，发布任务将标签插入文件名，并按同一份定义生成下载表。带预发布后缀的标签自动标记为预发布。

## 多标签与文件管理

**先选来源，再决定交付方式。** Ctrl+T 从当前包旁边的磁盘目录开始，Alt+Y 复制当前页的浏览状态。Ctrl+Tab 或 Alt+N 切到下一页，Ctrl+Shift+Tab 或 Alt+P 返回上一页。Alt+1 至 9 选中对应标签。Ctrl+Shift+← 或 → 调换位置。终端拦截组合键时用 `m` 打开标签菜单。Ctrl+W 关闭当前页，Alt+R 或 Ctrl+Shift+T 恢复，保留最近 8 个关闭的标签。每个窗口至少留 1 页，最多开 32 页。桌面可拖动标签排序，也可将标签拖到列表主体或用 Ctrl+Shift+N 拆窗。新窗口打开成功后才移除原标签。原窗口仍管理已接收的工作。

- 点面包屑可返回上级。Ctrl+L 编辑地址，`»` 区分包内路径。Alt+↓ 是本页历史，Ctrl+D 添加或移除收藏，Alt+B 查看收藏。选择历史或收藏会先填入地址。按 Enter 确认前往。输入路径时异步补全，也可用 Ctrl+空格请求。用上下键选中，Tab 或点击填入。Alt+D 开关目录树，使用方向键和 Enter 打开节点，Esc 返回列表。磁盘当前目录已被移除时按 F5 返回仍存在的父目录。
- 列表直接键入文件名前缀可以定位。数字按自然顺序排列，例如 `driver2` 在 `driver10` 之前。F3 默认按文件名查找，不区分大小写。磁盘只查本层，包内可选递归。用 `glob:*.cat;*.inf` 选两种后缀，或用 `re:^driver[0-9]+[.]inf$` 匹配带编号的 INF。两种表达式最长 512 字节，复杂度受限。清除筛选、上一级和返回各自保留原位置。文件管理完成写入后按新版本恢复名称编码和当前行，清除原有勾选。外部替换归档后，旧选择和解码记录都不能授权新操作。
- Ctrl+Shift+S 显式保存页面，Alt+U 追加恢复。配置包含路径、查找条件、ZIP 名称编码、列布局、排序、当前行、滚动位置和树开关。历史和勾选只留在当前进程。地址草稿、口令、编辑内容和解密索引不会写入配置。退出加密层、等当前读取结束后再保存。恢复时按需重读，需口令时由用户输入。路径和搜索条件可能敏感，请勿公开配置。
- 终端磁盘列表中先按空格勾选再用 Ctrl+C 复制，未勾选时 Ctrl+C 保留原有中断或退出行为。也可从文件菜单复制光标处的单项。准备复制时可隐藏进度并切页，选区仍绑定原来的来源。
- 一个条目用 Ctrl+R 重命名，不能输入目录。支持磁盘、可写 ZIP 和非固实 7z。只读包可复制出来。用 Ctrl+X 在当前窗口剪切，转到目标后 Ctrl+V 粘贴。Ctrl+C 复制，保留原有包内复制到桌面和终端提取流程。按 Alt+K 复制到另一页，Alt+M 移动。拖选中行到标签默认复制，按 Shift 请求移动。标签目标由预览绑定，若来源或目标变化，刷新后重选。类型不兼容、重命名目标已存在、移动到自身或后代时中止。
- 删除磁盘项会永久移除，确认页可展开核对目录中的文件。磁盘文件仍有写入者、或无法可靠检查写入占用时，先保留来源。移动的目标若已交付，请比较两份内容后再处理。Linux 上中断时私有暂存目录中的 `retired` 可能是磁盘原件，须保留并在副本上核对。包内删除要先勾选且不能删空包。提交前核对来源、目标、影响清单和冲突。跨包移动交付并验证目标后，另行复核并修改源包。同一外包内的两个内包可各用自己的名称编码。若同一层在两页显示的名称不同，请先统一这一层的编码，或先复制到磁盘。出现部分完成时分别检查目标和未删除的来源，避免重复覆盖。加密包请用原有提取命令提供口令，再处理提取出的副本。

### 导航与传输回归

Linux 使用已准备的 Python 环境和一个全新输出目录。脚本自己生成样本。图形路线会在独立 KWin 和私有会话总线中启动，不能改用维护者桌面。终端路线直接使用独立 PTY。产物只含测试步骤、合成文件摘要和程序 SHA-256。

```sh
.venv/bin/python -I scripts/verify_tab_ui.py "$exe" "$out" tui
.venv/bin/python -I scripts/verify_tab_ui.py "$exe" "$out" gui x11
.venv/bin/python -I scripts/verify_tab_ui.py "$exe" "$out" gui wayland
```

在全新临时目录放入合成的打印机驱动包和空的“输出”目录。分别在桌面、终端用键盘和鼠标进入 x64，搜索 CAT、INF，核对结果后只选这两项。用新标签打开输出目录，切回并复制。目标只应出现选中的路径，独立比较字节。返回原页检查勾选、光标、排序、列宽与滚动位置。磁盘空间不足回归使用临时稀疏文件，不填满真实磁盘。Windows 测试先检查 FSCTL_SET_SPARSE 成功才设逻辑长度，相关 windows-sys 功能只在测试中启用。取消覆盖后对比同名目标。更换来源或目标后以旧预览提交，确认拒绝及原件保留。

`cargo test --locked -p taba-core --test navigate --test manage_archive --test manage_files` 复验目录、归档与磁盘事务。用 `cargo test --locked -p taba-classic --lib` 和 `cargo test --locked -p taba-desktop --lib` 检查按键、鼠标、工作中关页和多窗口。对真实程序的验收还需在隔离显示与 PTY 中运行。

## 嵌套归档

双击或按 Enter 进入识别出的内包。未知扩展名可以从文件菜单或右键选择「作为压缩包打开」（Alt+O），F4 使用内置查看器。地址栏的每个 `» \` 表示一层。Backspace 先离开搜索和当前目录，再回父包并定位刚才的成员。Alt+方向键恢复历史位置，F5 重新读取整条链。提取范围、查找和测试作用于当前层。

```sh
taba list bundle.zip --inner docs/chapter.7z --inner attachment.zip --json
taba test bundle.zip --inner docs/chapter.7z
taba extract bundle.zip --inner driver.cab --dest output --entry driver.inf
```

每个 --inner 使用所在层的完整相对路径。最多八层（含最外包），每进一层只提取指定的普通文件。私有暂存合计上限 8 GiB，还受可用空间、活跃暂存数量及并行打开数约束。最后一个读者释放后清理。只读内包与复合流的独立临时根在 Linux 为 `taba-layers-用户编号`，Windows 为 `Taba-Layers`。限同一系统临时目录。异常退出后，界面启动时或进程首次展开时检查至多 1024 个目录。没有完整登记、身份不符、附加文件、改动和活动读者都不会触发自动删除。分卷内包应先提取整组。嵌套测试和提取在当前进程内异步运行，不交给 SSH 持久队列。多层密码相同时 CLI 可用 --password-stdin。层间密码不同且需要同时解密时请逐层提取。

用 python3 -I scripts/verify_nested.py target/release/taba 复验，依赖官方 rar 和 7z。可追加[格式样本](container-formats.md)目录，核验真实 CAB 子包和用 ZIP 封装原始 CAB 后的 CAT、INF 选提。

## 向已有包写入

普通单卷 ZIP 和非固实 7z 可追加或替换。运行下列第一条命令只列计划。默认遇到任何同名普通文件就停止。明确指定 --replace 才允许替换。目录合并保留已有属性和未选中的后代。每次执行重新读取源文件及目标包，计划输出本身不能授权后续进程写入。

```sh
taba update work.zip --at docs text.txt images --plan --json
taba update work.zip --at docs text.txt images --replace
taba update outer.zip --inner folder/work.7z --at docs text.txt --replace
```

每层都要通过能力和路径检查。加密、固实、分卷、签名、安装包、RAR、链接、重名歧义、未知附加数据、ZIP64 或无法保真的属性需要另存。ZIP 只处理单磁盘标准布局，中央目录不超过 64 MiB，目录与本地头合计不超过 128 MiB。保留原有名称编码、注释、时间和属性。替换内容由 SDK 重新压缩，未修改的本地记录原样复制。非固实 7z 通过 SDK 按原索引复制和替换。新建普通 7z 关闭固实模式。Linux 还检查原文件所有者、硬链接、权限和安全标签。不丢弃额外 ACL 或不识别的扩展属性。

在最外层包所在目录生成私有候选，按从内到外的顺序比对清单、保留元数据、所有文件的 SHA-256，并独立整包测试。最终复核输入、原件摘要、版本及父目录，只有最外层进行一次提交。Linux 预检在只读句柄上检查有效写权限。只有获得排他锁的提交者才用读写方式打开原件确认权限，随后关闭写句柄再检查是否有其他写入者。交换后通过原文件描述符再次计算摘要，并核对权限与版本。若发现写入竞争，只在两个文件仍匹配时撤回交换。新件也被修改时保留两份并报冲突，按提示核对备份。清理前对被替换的旧文件再次检查写入占用，即使此时文件大小和时间都没变。有写入者时保留备份和交付清单。Windows 用禁止原位写入的句柄复核后调用 ReplaceFileW。对支持 [POSIX 删除语义](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntddk/ns-ntddk-_file_disposition_information_ex) 的文件系统，已核对的私有暂存文件可以在旧版本仍有共享读者时移除，已有读者可继续读取旧内容。若清理失败，按提示检查已发布的路径和保留的备份。提交前取消不会发布候选。提交过程中系统中断应先保留原件和暂存说明，在副本上校验后恢复。请勿把暂存目录加入其他包。

Linux 上运行 `python3 -I scripts/verify_update.py target/release/taba --faults`，依赖官方 rar、系统 7z 和 strace。仅对测试进程注入 ENOSPC 与两处 renameat2 失败。延迟交换，分别测试保留原时间和长度的改写、路径替换、撤销写权限、旧描述符写入及新旧文件同时被改动。还会在检查后和交换后分别打开写入句柄或移动整个父目录。移动目录时核对已回滚的原包、原路径下无关的新文件和错误提示中实际保留的恢复目录。另检查 Ctrl+C、意外中断和重试。独立用 Python zipfile 与系统 7z 校验内容、注释、附加字段和未改成员的压缩记录。

## 内置查看器

在磁盘目录或任意归档层选中一个普通文件，按 F4。TXT、INF、INI、LOG、JSON、XML 等文件以纯文本显示，页面左侧是行号。不会解释脚本或激活链接。Esc 返回原来的列表，保留勾选。内容编码和 ZIP 成员名编码分别设置。

| 目的 | 在查看器内操作 |
| --- | --- |
| 查找驱动文件名 | Ctrl+F 输入文本，Enter 定位，F3 找下一处。区分大小写，查找可跨读取块 |
| 定位一行或某段字节 | Ctrl+G 输入从 1 开始的行号。F2 可填从 0 开始的十进制字节偏移 |
| 纠正乱码 | F2 选择文本模式与内容编码。支持 UTF-8、UTF-16LE/BE、GBK、GB18030、Shift_JIS、Big5 和 Windows-1252。自动判断有误时请手选 |
| 阅读长行 | F2 切换换行。左右键平移文本，PgUp、PgDn 滚动，Ctrl+←/→ 换页。终端未传递组合键时用上一项、下一项按钮 |
| 看原始字节 | 按 H 切换十六进制。每行 16 字节，左侧为文件偏移，右侧为可打印 ASCII |
| 校验 | F6 流式计算整个文件的 CRC32、MD5、SHA-256。可以复制结果，或在 F2 填入 8、32、64 位十六进制值进行比对 |
| 浏览图片 | Ctrl+←/→ 按当前列表顺序切换 PNG、JPEG、WebP。桌面用加减键缩放、R 顺时针旋转、方向键平移。终端显示格式、尺寸、元数据和文件头字节 |

磁盘文件按页读取，首次按行号跳转或查找可能需要扫描前面的内容。普通界面每页最多 256 个显示行，关闭换行后仍将超长单行分段。复制当前页文本不带行号。出现替换字符时，核对原始字节后再选择内容编码。遇到文件被替换或归档版本变化，请退出查看器并刷新。

包内成员需要先解压到受限的私有临时目录。超过 8 MiB、大小未知或来自加密层时，界面会先提示成本。单项最多暂存 1 GiB，空间不足或文件太大时请改用 F6 提取到有足够空间的磁盘，再打开该文件。临时内容为明文，关闭并释放读取者后回收。只读预览不占编辑副本名额。选择“外部打开”时需另行确认。打开磁盘文件会将原文件交给已识别的系统程序，打开包内图片会建立可恢复的明文编辑副本。没有合适的关联程序时仍可查看元数据与十六进制。

桌面解码限制为文件 24 MiB、原图 1200 万像素、单边 16384 像素。预览最长宽高为 1920 × 1440，过大的图像会按比例缩小。只显示首帧。图片已损坏或超出限制时可检查原始字节。元数据读取成功只说明文件头可识别，不能证明所有像素都能解码。

```console
taba view setup.inf --content-encoding gbk --find CatalogFile --rows 10
taba view driver.zip --entry x64/setup.inf --line 35 --wrap 80 --checksum --json
taba view outer.zip --inner 内层.zip --inner-encoding gbk --encoding cp932 --entry 日本.txt --content-encoding gb18030
taba view sample.bin --hex --offset 65536 --rows 4
taba view file.txt --compare 352441c2 --json
```

`view` 接受明确的文件或成员路径，CLI 调用本身授权本次临时展开。多个 `--inner` 可按顺序重复 `--inner-encoding`，中间用 `auto` 表示沿用探测结果。末层名称仍由 `--encoding` 决定。加密读取按现有规则使用 `--password-stdin`。`--rows` 默认 32，行数与可选的 `--wrap` 宽度均限 1 到 1024。JSON 的 `data.offset`、`data.next` 为起点和下一页字节偏移。`hit` 为空表示没有命中。比对不一致时请检查 `data.matches`，成功完成读取不等于摘要相同。CRC32 与 MD5 仅供核对旧清单，文件来源和提交仍按原有规则核验。

在源码目录运行 `python -I scripts/verify_viewer.py <程序路径>` 可复验内容编码、嵌套路径、校验值与图片元数据。Windows 和 Linux 的脚本均用 UTF-8 输出结果和报错，重定向日志时请按 UTF-8 打开。

大目录复测见文末的真实 ZIP 示例。查看器还需核对 F4 返回位置和提取内容。

## 编辑副本与恢复

可编辑的成员先单独取到用户私有目录。Linux 使用 XDG_STATE_HOME 下的 taba/edits，未指定时用 ~/.local/state/taba/edits。Windows 使用 LOCALAPPDATA 下的 taba/edits。副本是明文，记录包含源包位置、归档链、索引和校验信息，绝不存口令。最多 64 份，单份取出上限 512 MiB，取出时合计上限 8 GiB。外部编辑器自己写入的备份和后续增长不由 Taba 控制。

退出、退回父目录、启动器退出、成功写回或写回失败均保留副本。可以再次修改并确认更新。停止编辑，核对成功写回或另存后，明确放弃才会删除。目录还有编辑器备份时拒绝删除。Linux 放弃时会先整体移走私有目录，再检查编辑器是否还在写入并重新核对内容。在此期间中断，若文档仍在，可按 Ctrl+E 或用 `edit list` 找到新编号。文件系统不支持文件租约时会拒绝自动删除，请先另存。异常记录保留供核对。删除不保证物理介质、文件系统快照或编辑器历史中的数据被擦除。

```sh
taba edit checkout bundle.zip --inner docs.zip --entry chapter/notes.txt --json
taba edit list --json
taba edit check ID --json
taba edit apply ID --sha256 HASH
taba edit save ID --output new-file.txt
taba edit discard ID --sha256 HASH
```

ID 和 HASH 分别使用当前副本标识和最近一次检查返回的 SHA-256。checkout 不启动程序，返回私有文件路径，仅供本人使用。请勿把这些命令的原始输出放入公开日志。只读外层可另存文件。自动打开限识别出的普通文档、受支持的处理器及安全权限，其他类型可提取或尝试 F4。复验命令为 `python3 -I scripts/verify_edits.py target/release/taba`，只在合成目录内用真实 Vim 测试，禁用个人启动文件与历史。使用 strace 时加 --faults，在外包交换前、交换刚完成、旧件已改名三个时间点分别中断合成任务。交换前要求原件的内容和 inode 均未变，重启两次后可以安全重试。交换后保留原件备份，旧副本只能另存，不能凭过期记录再提交。加 --concurrent 75 可对 ZIP 和非固实 7z 各执行 75 轮四进程同步写回，需系统 7z。每轮仅允许一份副本提交，独立读回后另存并核对其余三份。

若进程在外包交换后中断，新件可能已在正式路径，旧件可能位于同级私有暂存区内的 updated-0.zip、updated-0.7z 或 restore.archive。先确认任务已停止，复制并测试各版本，检查实际内容与摘要。不要凭文件名判断新旧。Ctrl+E 或 edit list、edit check 可找回仍在的编辑记录，先用 edit save 导出最后的编辑内容。若记录未更新，原来的确认无法再次授权覆盖已变化的包。

桌面在文件列表按 Enter 或双击可用默认程序打开已识别的文档。Alt+W 选择处理程序，F4 仍为内置预览。Linux 当前支持 KWrite、Kate、GNOME Text Editor 等受支持的系统程序，执行参数不解释关联里的命令行。TUI 在 VISUAL 或 EDITOR 已设置时要求确认终端编辑器。无此设置时 Enter 预览，Alt+W 可填 vim、nvim、vi 或 nano。不要填写 shell 命令。Taba 会交还终端并在编辑器退出后恢复。

保存稳定后可选择写回、另存、稍后或放弃。若编辑器又把文件改回原文，当前提示会撤下写回按钮。内容相同的替换保存会更新文件身份，不会再次打扰选择了「稍后」的用户。多份同名副本在恢复列表里显示简短编号和大小，单独检查时显示修改时间。核对和放弃前可用同一编号辨认。Ctrl+E 手动检查、重新打开或定位未决编辑，重启后仍可用。写回使用相同的逐层验证。磁盘源或编辑副本再次改变时先保留两边内容，重新检查，必要时另存。只有明确二次确认才清理副本。要导入已有磁盘文件或目录，在目标层使用 Alt+I，确认前核对清单和替换数。

按 Ctrl+E 打开编辑副本表格。表头或数字键 1 到 5 按来源、标识、大小、状态、可写性排序，再按切换升降序。Ctrl+F 筛选路径或副本标识，Enter 回到表格。上下键定位，空格或点击复选区多选。按确定单独检查当前行，或用“检查”在后台核对勾选的可见行。未勾选时检查全部可见行。打开表格后尚未读取内容的行会明确标为待检查。

检查结果中的 `[-]` 表示不能批量清理。勾选已核验的行，或在行号框输入用逗号分隔的当前可见行号。两种方式不能混用。改动排序或筛选条件会清空手填的行号，已勾选项依完整副本标识保留，隐藏项不参加本次清理。请逐一关闭编辑器并核对确认页中的文件、数量和大小。提交时再次核对版本，期间重新保存、占用或出现冲突的文件会保留，已清理部分单独报告。

用带 pyte 和 python-xlib 的 Python 运行 `scripts/verify_edit_ui.py 程序 输出目录 keyboard`（或 mouse）验证 Vim 和重启。运行 `bash scripts/isolated-kde.sh python -I scripts/verify_editor_gui.py 程序 输出目录 wayland`（或 x11）验证 KWrite。Wayland 路线使用独立 KWin，只有合成器的虚拟显示器使用隔离 Xwayland 输入设备，两个被测应用均没有 DISPLAY。

在独立 KWin 会话中启动 `scripts/verify_handler.py 程序 输出目录 wayland`（或 `x11`）。脚本只在一次性配置中设置不可用的文本关联。默认打开与手动指定不支持的程序均不得调用该关联、改变源包或留下明文编辑副本。如果在副本建立后启动失败，按 Ctrl+E 可另存或明确放弃。

使用同一套隔离桌面执行 `scripts/verify_editor_recovery.py 程序 输出目录 wayland conflict` 和 `rar-export`，另一后端为 `x11`。前者在 KWrite 保存后只终止本次 Taba，在编辑器中再次保存，重启后核对同名同时间外部替换、拒绝覆盖、另存和只读层清理。后者以真实 RAR 包含 ZIP，核对不提供写回、可另存且输入未变。两者均另开 CLI 验证活动浏览层保持有效。

### 恢复列表和读取重试复验

在 Linux 运行 `python3 -I scripts/verify_edit_quota.py target/debug/taba`。脚本使用临时状态目录，在 63 份时让两个进程争最后一个名额，再加入一条损坏记录。此时 `edit list --json` 返回 partial 和非零退出码，仍可按编号导出正常副本。64 份限制用于取出，已有记录超过上限时仍可检查。

外部保存稳定后最多同时核验三份副本。连续读取失败时，每份分别等待 1、2、4、8、16 秒，之后每次等待 30 秒，第三次失败提示一次。可按 Ctrl+E 选择副本直接检查。`persistent_snapshot_failure_is_bounded_under_noise` 模拟十分钟的调度，不测实际磁盘吞吐量。

### 同包文档连续写回

对每个解包后的程序运行 `python3 -I scripts/verify_edit_encodings.py "$exe"`。脚本生成不带 UTF-8 标志和 Unicode 路径附加字段的两个 ZIP，分别以 GBK 和 CP932 保存名称，再放进同一外包。每次取出、检查和写回都启动新进程。先后跑 A/B/A 和 B/A/B，再用 ASCII 同名文件重复两种顺序。同一层的 `left/file.txt` 和 `right/file.txt` 分别测试默认解码和 GBK、CP936 两种写法，确认同名不串项。Python zipfile 独立检查中央目录与本地头的原始名、内容、CRC、注释和未改动文件，并验证同一成员的另一副本只能另存。

执行 `cargo test --locked -p taba-core --test transactions sibling_edits` 验证 ZIP、非固实 7z、两个内包、重启、来源替换和缺少版本记录。Linux 可运行 `python3 -I scripts/verify_edits.py "$exe" --concurrent 2`，用 Vim 保存并通过系统 7z 独立测试和提取。运行 `bash scripts/isolated-kde.sh python -I scripts/verify_sibling_editor.py "$exe" "$lab"` 在私有 Xwayland 同时打开两个 KWrite 窗口，通过 CLI 依次写回 A、B、A。

私有编辑目录下的 history 文件按副本清单摘要和版本记录已核验的外包身份与摘要。仅在写回事务验证每层未修改成员、发布后重新核对归档后推进其他独立文档的版本。另一份副本的文件和清单保持原样。写回时重新解析路径和索引，复核原文摘要。如果版本证据丢失、同一成员已被写回或外部替换归档，请先另存，再重新打开归档。不能通过删除历史文件来解决冲突。

Ctrl+E 会显示已知明文大小、剩余额度和异常数。存在无法核验的记录时，剩余容量显示为问号。接近上限的提醒从九成开始。外部编辑器扩大文件后，下次取出按实际逻辑长度重新计算。加密文档的打开窗口显示明文位置和保留规则，默认焦点为关闭。旧清单可能没有加密来源标记，应将所有恢复副本视为明文。

### 编辑副本故障复验

若写回已通过归档校验，只有恢复记录未能保存，可在保留副本后重试。程序核对写入者的旧记录、提交凭据、逐层来源和文档摘要。一致时只更新记录。缺少凭据、来源又变动或编辑器再次保存时，先另存并人工比较。不要删除或自行改写恢复记录。

以下 Linux 脚本的“程序”参数使用同一解包目录中的可执行文件。用独立测试目录并保留脚本退出码。

- 用 `python3 -I scripts/verify_edit_restart.py 程序` 注入中断和空间不足，需要 strace。覆盖交换原件、保留备份、写入归档历史和写入副本清单。每个场景重启两次。缺少已发布版本证明时拒绝再次写回，核对另存结果。
- 用 `python3 -I scripts/verify_edit_capacity.py 程序 临时目录` 实写边界数据。所在卷至少留出 24 GiB 可用空间。常规回归用 verify_edit_quota.py，稀疏文件不代表实际分配量。
- 在装有 pyte 的环境运行 `python3 -I scripts/verify_edit_soak.py 程序 --seconds 3600`。记录终端进程资源、临时占用、明文和退出恢复。短时冒烟使用 12 秒，不计作一小时验收。
- 右键或按菜单键后，进入“选择与高级操作”再执行“切换标记”。用方向键进入子菜单，Esc 逐级返回。第 2 格验收同时检查两层菜单画面、标记数、列宽和混合输入。


### Linux 补充回归

以下命令使用已有的测试 Python 环境。真实满盘用例需要允许无特权用户和挂载命名空间，只写入私有的 16 MiB tmpfs。桌面脚本沿用前述隔离 KDE 环境。长测的输出目录与日志路径应为本次测试专用。

```sh
unshare -Urnm python -I scripts/verify_edit_storage.py "$exe"
python -I scripts/verify_zip_records.py "$exe"
bash scripts/isolated-kde.sh python -I scripts/verify_editor_gui.py "$exe" "$lab/watch" wayland --no-watch --unavailable-at-start
for style in light dark; do
    bash scripts/isolated-kde.sh python -I scripts/verify_zip_preview.py "$exe" "$lab/preview" "$style"
done
bash scripts/isolated-kde.sh python -I scripts/verify_gpui_soak.py "$exe" "$lab/soak" wayland 3600 > "$lab/soak.log"
```

- `verify_edit_storage.py` 用旧版清单、同一份文件的替换保存、过期摘要、写满磁盘后的写回与另存、并发提交不同成员测试重启恢复。不会填满宿主文件系统。
- `verify_zip_records.py` 交叉测试三种数据描述符布局、三种原始名字节、两种压缩方式和两种归档注释长度。每格拒绝一次未确认覆盖，执行四次写回，并用系统 7z 独立测试。
- `--no-watch` 通过 strace 对测试进程的 inotify_add_watch 注入 ENOSPC，确认实际副本目录的注册失败后仍能在 KWrite 保存、撤销和再次替换。
- `clipboard-ack` 每轮用 50 个独立请求窗口逐块延迟确认，检查所有权及完整字节。另在独立测试用户的新管道为 8192 字节且扩容返回 EPERM 时，运行 `clipboard-constrained` 验证发布前拒绝和空目标目录。拒绝不计入正常传输成功数。
- `verify_gpui_soak.py` 循环进入 128 项 ZIP、预览编码、打开菜单、返回列表和切换主题与语言。时长含输入间隔和渲染等待，不能当作单帧耗时。每轮记录进程 RSS、内存高水位、线程、文件描述符、子进程、CPU 时间和临时目录字节。结束时要求正常退出且临时目录为空。

运行 `python3 -I scripts/check_resources.py` 对照共享命令、翻译与操作表，并注入缺失、重复、未知命令验证检查器。

Linux 文件回收测试在独立进程内验证最后一个句柄关闭后的行为，避免并行测试在 fork 与 exec 之间暂时持有同一把锁。损坏清单用例还会复制锁句柄，核对持锁时跳过且文件保留，释放后明确拒绝回收。可运行 `cargo test --locked -p taba-core --lib`。

跨协议拖入时，如果桥接端在写入任何字节之前关闭了管道，Taba 只会在原拖放仍处于悬停状态时向同一个来源再请求一次相同格式。不会拼接两个流。松开鼠标后不再请求，读取失败或清单无效时不导入。可用 `cargo test --locked -p taba-desktop only_an_empty_live_drag` 检查空管道、坏清单、松手和完整交付。

运行整套交互测试前，在 Linux 上用 `quota -s` 和 `df -h /tmp` 分别检查用户配额和磁盘余量。多个并行任务会同时生成 128 MiB 的输入、归档和输出，另有后台建包样本。请使用有足够余量的短路径临时目录。前台暂停用例将 GPUI 事件写入匿名内存文件，避免诊断日志自身跨磁盘块改变进程写入计数。用磁盘目录运行以下回归，两种输入都应在暂停期间保持五次采样的进程写入量和暂存字节数不变。

```sh
for mode in mouse keyboard; do
    TMPDIR=/var/tmp bash scripts/isolated-kde.sh python -I scripts/gui_engine25.py "$exe" "$lab/pause-$mode" "$mode" 131
done
```

## 压缩预设与同步

### 输入与交付边界

包含与排除模式使用文件列表的通配符规则，按名称匹配，含 `/` 的模式按包含来源根的相对路径匹配。可重复指定，也可用分号分隔。排除优先，排除目录同时保护其后代。选择 `*.inf;*.cat` 时保留所需的父目录。最多输入 128 项、合计 8192 字节。脚本要引用通配符，避免本机 shell 预先展开。

默认保留来源。压缩后删除源文件分成两次操作。先检查目标和完整的来源快照，确认交付与删除清单后才创建。交付段不能中途打断，期间收到的取消会阻止后续删源。卷组逐卷发布，首卷最后发布。如果其中一步失败，按错误附带的已交付清单核对目标，勿直接重试覆盖。完整交付后重新读回、校验已发布卷及对应条目内容，重验源文件身份、目录树和摘要，逐组提交源删除。过滤时只删除打包并验证过的匹配文件，保留目录。取消、跳过、警告、部分交付或来源改变时不启动源删除。删除过程中权限变化可能只删掉部分项目，请核对成功和失败清单。

### 从当前选择新建

在磁盘列表中勾选来源，按 F2。检查输出目录、格式和等级，进入「更多选项」打开兼容表单，选择方法、线程、固实、字典、分卷、加密、筛选和完成后测试。自定义容量可用字节、KiB、MiB 或 GiB。TAR 不加密，ZIP 不能加密文件名。参数不可用时先检查格式与引擎探测结果。成功后可进入成品所在目录。新建不覆盖同名包或同组分卷。

保存预设时可选择在本机记住目标路径。添加对话框可导入独立 JSON，选中已有预设后可导出到新文件。导出不携带口令、目录、缓存位置、后台模式、删除授权或自解压选择。含加密意图的预设须再次输入口令。最多保存 32 项，每个独立文件最多 64 KiB。同名或含无法识别字段时拒绝导入。在设置中另选新建归档的默认预设，取消设置不改变已保存内容。CLI 不自动读取界面默认预设。

```sh
taba engines --matrix --json
taba create 交付.7z 驱动 --algorithm lzma2 --threads 2 --dict-size 8MiB --include '*.inf;*.cat' --exclude '旧版' --test-after
taba create 模板.tar.xz 驱动 --dict-size 1MiB --export-preset 归档.json
taba create 备份.tar.xz 驱动 --preset 归档.json --test-after
taba create 已核验.zip 驱动 --delete-sources --plan --json
```

导出只写预设。最后一行只预览，核对 `delete_sources` 后才可把 `--plan` 换成 `--confirm-delete` 和本次的 `confirm_delete` 值。预览过期时重新检查。切勿直接将预览输出接入自动删除脚本。

### 修改已有归档

在可写 ZIP 或非固实 7z 中按 Alt+I，选择来源、模式和过滤条件。操作针对当前包内目录。CLI 用 `update`，`--at` 指定包内目录。未显式选择模式或过滤条件时保留原命令的参数与 JSON。

| 模式 | 新文件 | 已有同路径文件 | 归档中独有的文件 |
| --- | --- | --- | --- |
| 添加 `add` | 添加 | 确认替换 | 保留 |
| 替换 `replace` | 不添加 | 确认替换 | 保留 |
| 更新 `update` | 添加 | 只有两侧时间可判定且磁盘文件严格较新才替换 | 保留 |
| 同步 `sync` | 添加 | 以选定来源为准 | 只在指定来源根和筛选范围内列出待删项，单独确认 |

同名目录合并。大小写拼写冲突或类型冲突时停止，不把内容相同当作同一成员。排除项和保护它们所需的父目录不会因同步而删除。请先运行 `taba update 交付.zip 驱动 --mode sync --exclude '备忘' --plan --json` 检查 `targets` 与 `deletions`。真正替换需要 `--replace`，有删除时还需 `--confirm-sync` 和本次 `confirm_sync` 的值。预览后来源、包或清单发生变化会拒绝旧确认。没有删除时不要传删除确认。

同时选择多个来源，删除范围只取各自的根，不会扩展到共同父目录。已扫描但暂时没有匹配项的子目录也会复核。若预览后在其中添加了文件，请重新预览。

### 智能解压与冲突

宽窗并排比较已有文件和待写文件，窄窗及终端上下对照。取消前台提取时，结果中的“未处理”列出未交付且未跳过的成员。取消不会撤回已交付文件。

压缩和提取表单异步查询目标盘与暂存盘的可用空间。默认在目标盘暂存，RAR 另选缓存时也要为该缓存预留空间。容量显示是打开表单时的快照，程序会在实际写入前再次检查。慢挂载可能延迟返回，改路径或关表单会丢弃旧结果。

F6 默认严格按所选路径提取。输入目录前缀后用“位置”、Ctrl+Space 或 Alt+/ 查看当前目录、同名目录、会话历史与目录补全。选中一项后仍可修改，按 Esc 返回原输入。切换智能布局时，目的地改为父目录，只允许写入新目录。完成后可在结果窗点“打开目录”，在 Taba 内查看实际输出。勾选智能解压，先核对父目录、最终目录、成员映射和空间。只有一个根目录时保留该目录，包名与根名相同也只创建一层。单根异名按根名取用。若含散件、多个根或根旁的隐藏文件，按归档名建独立目录。修改最终目录名后等待自动预览，核对数量、变化示例和空间再应用。刷新按钮用于手动重试。同一父目录内已有同名或仅大小写不同的目标时，单包首次预览会建议一个可用编号。可查看详情核对全部映射，改名后按 Enter 应用。确认时如果目标发生变化，会停止交付。多包智能布局自动为预览中的重复目标添加编号。可逐包改名或取消勾选。修改后等待成员映射和冲突统计刷新，再决定是否执行。提交时只尝试预览的目标，已被占用时停止。

```sh
taba extract 游戏.zip --dest 输出 --smart --plan --json
taba extract 游戏.zip --dest 输出 --smart --target 输出/游戏副本 --plan --json
taba batch extract 游戏.zip 驱动.zip --dest 输出 --layout smart --dry-run --json
```

确认后移除 `--plan` 或 `--dry-run`。CLI 每次调用都会重新读取来源，跨进程需要固定落点时为每包显式指定 `--target`。密文目录不能在多包预览中公开，先解锁后在单包前台操作。嵌套、加密文件名和特殊容器策略也请使用前台智能提取。严格模式和显式的重名、跳过链接策略仍按原规则区分，跳过链接是部分成功。

冲突对话框同时列出来源、目标、大小、时间。可以逐项或对本次的同类冲突应用选择。脚本 `--on-conflict newer` 只有来源严格较新才覆盖普通文件。目标较新、时间相同或未知以及类型不同时跳过并报告。全局设置不能默认覆盖。

### 压缩与提取复验

使用 Python 3.12 以上版本，在仓库根目录对解包后的程序运行以下测试。压缩参数的独立读回需要系统 7z。Linux 交互用例需要仓库桌面验证环境和 pyte。脚本只使用合成输入，另有 RAR 测试使用独立安装的 RAR。

```sh
python3 -I scripts/verify_compression.py "$exe"
python3 -I scripts/verify_smart_update.py "$exe"
python3 -I scripts/verify_smart_worker.py "$exe"
python3 -I scripts/verify_packing_ui.py "$exe" "$out" tui
python3 -I scripts/verify_packing_ui.py "$exe" "$out" x11
python3 -I scripts/verify_packing_ui.py "$exe" "$out" wayland
```

前两项也可用于 Windows 便携包。Windows 和 Linux 的前台批次都通过 RAR 卷头识别同一组缺卷，只按文件名伪装成分卷的单包会分别列出。后台脚本限 Linux，检查任务号复用、相同目标、加密目录拒绝、换源、冲突和进程退出。X11、Wayland 在私有 KWin 中运行。桌面和终端按成品内容、操作前后清单和设置文件逐项核对。正式使用时先在可恢复的副本上试用同步与删源。

## 任务进度和中断保护

当前文件与整个阶段各有一组进度。阶段切换后重新估算速度和剩余时间，暂停和等待答复的时间不计入速度。引擎没给出总量时只显示实际处理量，时间样本不足时没有预计完成时间。引擎的累计读写量可能包含多次读取和回查，不能据此反推源文件大小。压缩率是本次编码输出字节与输入字节之比，可能超过 100%。分卷及归档最终大小以落盘并通过校验的文件为准。

完整性测试、压缩和提取共用控制器。可用 `cargo test --locked -p taba-core --lib progress` 检查已知大小、未知大小、阶段重置、实际 ZIP 读写及各类引擎回调。真实 ZIP 进度回归在 Linux 上运行。

移动分两次提交。第一步交付并核验目标。第二步重新核对来源及刚才交付的目标，才会删除源项。文件替换期间发出的取消会在安全边界生效，阻止后面的删源。若已交付而未删源，报告会同时列出目标交付情况和未完成的来源。请先核对两份内容，再决定保留哪份。多个对象在不同时间落盘，已经完成的提交不会被整体回滚。

用 `cargo test --locked -p taba-core --test manage_files cancelling_the_second_move_step` 检查磁盘间、磁盘与归档双向、跨包和同包的第二步取消。另用 `cargo test --locked -p taba-core --lib cancellation_during_destination_publication` 检查替换期间收到取消时原件是否保留。

## 后台任务中心

支持后台的测试、新建归档、提取和批次可在启动前勾选“后台提交”，或在 CLI 加 `--background`。等待接收回执再关闭窗口。回执只确认已保存计划，请保留任务号。前台操作可以隐藏进度，退出时可返回继续或取消并等待。嵌套写回、需要当前解密会话的操作和删源授权留在前台。关闭标签不等于取消任务。

### 监视和接管

按 F8 查看任务。有后台记录时自动连接，按 M 在本地历史和后台管理间切换。单击记录或用 ↑↓、Enter 查看父任务或子项详情。按 A 打开操作菜单，S 在时间、状态、已处理字节之间切换，R 刷新。Esc 逐层返回并关闭任务面板，M 在两个列表之间切换。打开操作菜单仍可查看完成动作倒计时。空格暂停或继续，C 取消，T 重试。选中等待答复的编号子项，再按 P 补充口令或按 V 处理文件冲突。在父任务上按这两个键时，界面会提示选择子项，不会替您答复。若子项请求已过期，按 R 刷新后核对当前请求。暂停和继续以整个批次为单位，选中子项时取消只作用于该项。

```sh
./taba test ./driver.zip --background --request-id printer-check --json
./taba jobs status --json
./taba jobs list --sort bytes --json
./taba jobs show ID --json
./taba jobs wait ID --timeout 30 --json
./taba jobs limit --parallel 2 --json
./taba jobs export ID --output failed.json --json
```

用接收回执的 `data.job_id` 替换 ID。等待超时不会取消工作。默认允许两个后台工作项，可在管理菜单选择并发上限 1 到 8，本次后台进程有效。降低限额不会强行中止已有线程。暂停中的线程和仍在等待冲突答复的线程占用名额。等待口令的请求不保留工作线程。批内按次序处理，等待用户输入时，能证明落点互不相交的其他子项可前进。

相同归档和相交目录的写入会排队。调度时会合并路径中的 `..`、大小写差异和 Windows 普通路径与扩展路径的等价前缀，避免同一目标的等待者占住空闲名额。Windows 还会在后台查询已有父目录的长文件名，把新文件未创建的部分接回去，同时保留原路径的锁。在区分大小写的磁盘上，仅大小写不同的两个目标也可能先后执行。真实读写和提交校验仍使用原路径。其他程序、不同挂载点或系统无法展开的别名可能绕开这种协调。请勿手动删除正在使用的锁文件。

`jobs status` 返回 `parallelism`、`invalid_records`、`completion` 和 `jobs`。列表支持 `newest`、`oldest`、`status`、`bytes`。子项显示阶段、当前文件、整体和当前进度、速率、剩余秒数、压缩率、目标及是否能重试。压缩开始时先显示输出包名，引擎报告成员后再显示正在写入的文件。外部 RAR 创建期间显示请求的包名和实测已写入卷的字节数。它没有报告当前输入文件和已读量时，不估算压缩率或剩余时间。数值未提供时相应字段为空。字节进度是处理量，不是已经发布的文件大小。提交或取消过程中不能暂停。Windows 上外部 RAR 进程运行期间也不能暂停，可请求取消并等待子进程停止。等待冲突或密码时，从 `jobs show` 读取当前子项的 `request_id`，不能用提交去重键代替。

提交后连接断开，客户端会按原请求号和计划摘要查询回执，不会再次提交。仍无法核实时，请在 F8 或 `jobs list` 中查找请求号，核对来源、目标及交付记录。旧记录如无法唯一确定重试对应的原项，会保守阻止可能重复的交付。请求或响应超过 8 MiB 时会报告大小限制，可分批提交或改用 `jobs show ID` 查询单项。

### 重试、历史与隐私

- 同一操作首次提交就指定 `--request-id`。来源和选项相同的重复提交返回原记录。使用 `jobs retry ID --failed-only` 重试失败或中断项，或用 `--child N` 指定可重试的子项，包括尚未交付的已取消项。重复请求返回已接收的尝试。若子项已分别重试，请打开对应的新任务查看。确认来源确实要换为现在的文件后，才能使用 `--confirm-changed`。
- `jobs export` 或父任务的“导出失败项”将失败、中断、取消、部分完成和跳过的子项写到新的 JSON 文件。导出包括来源和目标路径，供本机核查，不要公开。已存在的文件不覆盖。确认不再需要该记录、去重依据和交付日志时才用详情里的“清除记录”或 `jobs clear ID`。清除不会删除已交付的成品。
- 关闭客户端后，另一个同用户、同状态目录的客户端能接管同一后台任务。进程中断后重开时核验任务记录和交付日志。同次启动丢失工作进程标为 `worker_lost`，系统启动标识变更为 `reboot`，无法确定时为 `unknown`。Windows 的启动标识依赖系统提供的只读记录。恢复后按完整子项重新执行，不能从任意压缩流偏移接续。
- 交付清单损坏、缺少证据或已有部分交付时，请在 F8 打开子项详情，逐条核对待审查路径、目标文件和来源。每次恢复都会重新校验，保留原始结果和失败原因。命令行 `jobs show ID --json` 中的 `verification` 给出当次核实、未定位数量和清单是否不完整，`review` 列出仍需人工核对的路径。没有可定位路径也可能有未确认交付。程序会阻止不确定的自动重放。无法解析的任务记录留在原处并计数。不要在核对前清理记录或暂存区。仅保留于内存的口令不会随重启恢复。
- Linux 使用同用户 Unix 套接字，详见 [SSH 和持久化边界](linux.md#ssh-和持久化边界)。Windows 后台进程不继承提交者的重定向管道和其他可继承句柄，启动时使用自己的状态目录作为工作目录。客户端和后台进程使用限本机和同一用户 SID 的命名管道，在 `%LOCALAPPDATA%\taba\jobs-v1` 保存任务，`locks` 子目录协调写入。新建目录时直接设置仅本人可访问的受保护 DACL。已有 `taba` 可保留系统、管理员和本人写权限及其他用户只读权限。权限记录截断、访问控制项类型无法识别、外部用户可写、任务子目录权限异常或遇到重解析点时，停止操作并保留原权限。命名管道不用于远程访问。此功能不安装系统服务。注销、用户服务退出或回收会话进程仍可能中止工作。
- 两个平台的任务号和答复标识直接使用已在依赖树中的 getrandom 0.4（MIT 或 Apache-2.0），从操作系统取随机字节。未加入外部可执行文件或新的运行库。Windows 管道、权限、锁和启动标识使用现有 windows-sys 绑定。以对应包的许可清单和实测大小为准。

### 完成后的动作

默认不执行任何动作。选中本次运行的父任务，进入“任务管理操作”中的“完成后”，明确选择动作和 30 到 3600 秒的倒计时。关机和休眠另需确认，确认框默认返回。命令行用 `jobs arm ID --after notify --countdown 60` 请求通知。电源选项 `poweroff` 和 `hibernate` 另需 `--confirm`。操作只绑定当前指定的一个队列，不能在其他队列仍活动时安排。请先保存其他工作。

全部成功才开始倒计时。用 F8 查看剩余时间，在操作菜单撤销，或执行 `jobs disarm ID`。失败、跳过、部分完成、暂停、取消、等待答复、新任务和恢复旧会话都会使待执行动作失效。安排电源动作时还会检查同一任务状态目录下的前台归档工作。在倒计时期间启动这类工作也会撤销电源动作。其他用户、不同状态库、旧版程序和其他应用不在检查范围内。撤销请以收到成功回执为准。状态仅保留在该进程内。Linux 需要通知服务和 notify-send，电源请求经 systemctl 交给系统策略。Windows 使用当前会话通知和系统电源工具。缺少组件、无权限或系统拒绝时报告失败，不提权。已提交给系统的动作不能在 Taba 中撤回。

### 复验任务中心

Linux 运行 `python3 -I scripts/verify_task_center.py "$exe"` 和 `python3 -I scripts/verify_task_progress.py "$exe"`。进度测试在临时目录创建 36,000 个空文件和 192 MiB 数据，分别观察准备阶段未知总量和写入阶段的读写量，再用 Python 解包核对文件数及摘要。用 pyte 运行 `python3 -I scripts/verify_task_ui.py "$exe" "$out" tui`，完整包另以 x11 或 wayland 进入隔离的 KDE 桌面复验。每次使用新的输出目录。Windows 用 `python -I scripts/verify_worker_windows.py "$exe"` 在独立本地应用数据目录测试。执行 `cargo test --locked -p taba-core --lib queue::` 用注入时钟与模拟后端验证完成动作。Linux 另可[在私有总线上复验通知](linux.md#复验后台任务)。不要在开发电脑执行电源命令。

### Linux 大列表和稳定性复验

使用隔离的测试账号或私有显示会话。把完整包的绝对路径设为 `EXE`，私有空目录设为 `OUT`。使用项目虚拟环境中已安装的 python-xlib。样本仅包含合成文本。百万项样本需要充足的内存与磁盘空间，逐个生成、顺序运行。

```sh
.venv/bin/python -I - "$OUT" <<'PY'
from pathlib import Path
import runpy, sys
f = runpy.run_path('scripts/fixtures.py')
for n in (100000, 1000000):
    f['make_zip'](Path(sys.argv[1]) / f'docs-{n}.zip', f['large_files'](n))
PY
for n in 100000 1000000; do
    bash scripts/isolated-kde.sh "$PWD/.venv/bin/python" -I scripts/measure_archive_ui.py "$EXE" "$OUT/docs-$n.zip" "$n" "$OUT/frames"
done
bash scripts/isolated-kde.sh "$PWD/.venv/bin/python" -I scripts/verify_gpui_soak.py "$EXE" "$OUT/soak" x11 3600
```

大列表脚本在已有窗口里从最后一个按键发出开始计时，分别等到包内行数匹配、End 抵达末行、按名称倒序后原成员移到目录之后、搜索 `099998` 只剩一行。每 4 毫秒轮询一次布局，报告包含调度和探针延迟。程序冷启动和屏幕实际呈现时间需要另测。比较两份程序时请核对样本 SHA-256，固定机器、缩放、CPU 范围与后台负载。报告轮数、中位数、P95 和最大值，小样本的 P95 可能就是最大值。

桌面长测每轮进出真实 ZIP，穿插 F4 阅读、名称编码预览、菜单、语言和主题切换。输出的 cycle 包含输入间隔，不能当作单帧停顿。退出后核对原件、进程及私有读取目录。日志与画面放在仓库外。

独立终端包可用 `.venv/bin/python -I scripts/verify_terminal_soak.py "$EXE" "$OUT/terminal" 3600`。输出目录必须为空。脚本使用私有 PTY，每秒采样，验证切换期间的预览正文、标题和偏好，退出后检查终端模式、进程、临时内容和原件。先传 `--self-test` 可单独验证测量工具。SSH、任务重连和磁盘故障需另测。

跨包粘贴验收分开检查两条路径。复制包内成员到另一归档时，检查剪贴板发布、原始选择解析、两次确认之间的源文件以及写回后的成员哈希。Dolphin 互操作另检系统剪贴板双向传输。修复测试把运行时锁目录与交付目录分开，交付目录中出现任何额外文件仍算失败。

同名标签优先折叠公共中间目录，保留来源和文件名。空间不足时，# 编号按当前同名标签的不同来源路径排序，左侧数字仍表示标签位置。悬停可查看完整路径。

解压时打开“位置”，选中起点后打开“目录树”。桌面按层级显示上级与子目录，终端可逐层进入。可在当前目录新建文件夹，按 Esc 收起选择器并保留原路径。

遇到文件冲突时，留空名称并选“改名”可自动编号。也可输入单个新文件名，核对预览位置后按 Enter，仅改本项。名称已被占用时请换名，不能输入目录。

添加到压缩包时，切换格式会在当前对话框中分别保留压缩等级和高级参数。应用预设会重置这些草稿，预设不含密码。自动生成的名称随格式变化，手填名称保留，扩展名冲突时请修改名称或切回相应格式。

### 添加到压缩包

在磁盘目录选择输入后按 F2。常规页可直接创建，点「设置密码」输入两次，确定返回，Esc 放弃本次密码编辑。使用 Ctrl+PageUp / Ctrl+PageDown 或点击页签切换。高级页设置方法、线程和格式专用参数，文件页设置包含和排除规则、导入导出预设，备份页可选交付后测试或申请验证后删除来源。删除仍需单独预览确认。时间筛选和归档注释尚未开放。

| 写入格式 | 当前模型开放的参数 |
| --- | --- |
| ZIP | Deflate、Deflate64、BZip2、LZMA、PPMd，支持内容加密 |
| 7z | LZMA2、LZMA、BZip2、PPMd，支持分卷、固实、文件名加密 |
| RAR | 依独立官方工具探测，分卷、恢复记录、恢复卷、固实、SFX 分别受能力和组合限制 |
| TAR | 仅存储 |
| TAR.GZ、TAR.BZ2、TAR.XZ | 按流压缩，XZ 可设置字典，无归档加密 |

以上是 crates/taba-core/src/model.rs 中 Format::algorithms、Format::capabilities 和 CreateOptions::validate 的配置范围。实际执行还受引擎和级别限制。写入已有压缩包请使用包内追加命令，按添加、仅替换、更新较新项或同步预览后再提交。新建对话框不覆盖同名成品。

底栏显示格式和异步枚举所得的有效条目数（含目录）。文件页提供筛选结果样本，最多取前 12 项，显示长度受窗口限制。预览只读，变更输出或过滤条件会丢弃旧结果。实际交付重新枚举，删源仍以单独的清单和明确确认为准。

在 Linux 90×28 PTY 中用单个 text.txt 测试默认 ZIP，从选中输入到提交，旧版与新版均为 F2、Enter，零滚动。100×32 PTY 中同一输入切到 7z 并设置内容密码，旧版点击高级入口、密码输入框、确定，新版点击设置密码、确定。两次均使用 7 个按键、2 次粘贴、零滚动，返回后按 Enter 提交。以系统 7z 独立解出并比对内容。

在创建窗口按帮助快捷键（默认 F1）或点桌面底栏的帮助按钮，可查看翻页、筛选和密码说明。存在错误时 F1 优先显示详情。窄终端的标题栏标明当前页、序号及 Esc 返回方式。

## 大目录交互测量

在私有目录用 `scripts/fixtures.py` 的 `make_zip(path, large_files(n))` 分别生成 100000 和 1000000 项 ZIP。用同一套发行构建参数和引擎，在隔离 KDE 中运行以下命令，每轮换用空输出目录。

```sh
bash scripts/isolated-kde.sh .venv/bin/python -I scripts/measure_archive_ui.py "$exe" "$zip" "$n" "$out"
```

从 XTEST 按键到新布局按 4 ms 间隔采样。启动包含测试框架的窗口激活和轮询。排序验证末项移至目录后的第二行。filter_ms 是 F3 递归查找 099998 到只剩一行，不能当作当前目录过滤或纯字符串匹配时间。initial、opened、sorted、found 分别记录初始目录、打开、排序和查找后的 Linux 进程数据。VmHWM 是截至该点的累计 RSS 峰值，单位 KiB。CPU 时间单位为系统时钟滴答。

目录索引保留原始成员身份。SDK 路径与显示路径不同时单独保存原名，CRC 在输出时恢复为八位大写十六进制。位置表只存从 1 开始的行号，哈希命中后仍核对完整路径。同一目录实例、位置、过滤条件及排序列下切换方向时分别反转目录和文件，重映射前缀位置。非递归过滤仅访问本层子项。桌面端用容量一的通知唤醒事件循环，结果仍由原导航通道接收和校验。

缩小终端或桌面窗口时，检查原本可见的当前项仍在列表内，行号、选区和状态栏一致。若此前已经用滚轮将当前项滚出视口，调整窗口不应强制跳回。终端可在 64 项目录按 End，再将 120×32 缩至 80×24 复验。

## 导航历史

每个标签合计保留最近 128 步后退和前进记录。位置记录超过上限时，清理历史中已不可达的光标和选区，保留本次返回的位置。
每个标签的来源身份、排序记录分别超过 320 条或编码记录超过 2560 条时，保留当前、历史、最近访问和已保存位置仍引用的数据及其上层编码。
