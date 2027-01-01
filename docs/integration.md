# 系统集成、菜单和卸载

完整包的桌面和全屏终端都有“选项 → 系统集成”。用 F9 打开菜单，方向键移到“选项”，选择“系统集成”。勾选扩展名和动作，选择“安装”或“应用”，核对后确认。Esc 返回。安装后可以单独修改选择、刷新状态、修复或撤销。另一窗口改过登记时，先刷新再操作。独立终端和精简 CLI 不提供登记功能。

Taba 只添加当前用户的候选打开方式，初次启动不登记。要更换默认程序，请在操作系统的“默认应用”或文件的“打开方式”里自行选择。撤销时也保留用户和其他程序选定的默认值。

## 脚本操作

在完整包所在目录执行。Windows PowerShell 将 `./taba` 换成 `.\taba.exe`。先查状态，按需执行其中一条写操作。

```sh
./taba integration status --json
./taba integration install --extensions .zip,.7z --menus open,extract-here,extract-named,extract,add,quick-add --json
./taba integration install --extensions none --menus open,add --json
./taba integration repair --json
./taba integration uninstall --json
```

首次安装省略的组采用全选，之后省略的组沿用登记选择。指定某一组时提交该组完整清单。用逗号分隔，不能重复，`none` 清空一组。两组都不要时使用 `uninstall`。候选扩展名包括 `.zip .7z .rar .rar5 .tar .gz .bz2 .xz .zst .tgz .tbz2 .txz .tzst .cab .iso .wim .lzh .arj .cpio .deb .rpm`。登记候选不改变引擎的读写能力。

| 菜单动作 | 打开后 |
| --- | --- |
| `open` | 每个文件或文件夹一个标签 |
| `extract-here` | 预览解压到各源包所在目录 |
| `extract-named` | 预览解压到各源包旁的同名目录 |
| `extract` | 在批量提取窗口选择目标和布局 |
| `add` | 进入添加窗口，核对输入、预设和目标 |
| `quick-add` | 以第一项在原目录建议一个 ZIP 名，核对后创建。选择已有 ZIP 时建议追加扩展名 |

菜单只发起操作。检查表单中的目标、格式、冲突处理和来源后再确认。输入含不可用成员名时应换名或改用其他操作。来自文件管理器的添加操作在当前窗口的工作线程执行，暂不交给持久化队列。表单内取消不会提交。转发成功只表示接收了打开请求，压缩和解压结果请查看操作报告和 F8。

## 移动、升级和卸载

1. 退出旧版本，保留引擎、许可目录和用户状态。将完整包解压到新目录，运行新程序的 `integration status --json`。不要同时从两个副本反复登记。
2. `data.registered` 表示有登记记录，`installed` 表示当前程序可匹配登记。用 `exe`、`moved`、`outdated`、`missing` 和 `interrupted` 区分位置变化、需要更新、缺失和未完成的写入。运行 `repair` 复用原选择并重验系统中的值。旧版 `scripts/association.py` 的登记文件请随包保留，只有能核对原始登记时才可接管。升级后使用内置入口统一管理。
3. 删除程序前运行 `uninstall`。只撤销仍与记录一致的值，只尝试清理自己新建且仍空的目录或键。若有其他程序接管，保留这些条目。不要手动删除整个注册表分支、桌面目录或状态目录。
4. 查看退出码和 JSON。参数错误为 2，冲突或状态已变化为 3。部分完成为 4，检查 `data.foreign` 及 `refresh_failed`，刷新桌面缓存或重新打开文件管理器。检查失败时不要用其他文件覆盖登记。意外中断后先查看状态，再修复或撤销。

撤销中断时，在面板选择“撤销登记”核对范围，确认后继续。范围合并中断前和原计划的扩展名及菜单，包含可能已经移除的项。程序会再次检查每个值，只移除仍归 Taba 的登记。脚本里的 `status` 保持显示原计划，撤销计划的选择为空，`interrupted` 为真时不能据此判断已经清空。此时不带新选择的 `repair` 会继续撤销。

用户状态文件为 Linux 的 `$XDG_STATE_HOME/taba/integration.json`（缺省 `~/.local/state/taba`）或 Windows 的 `%LOCALAPPDATA%\taba\integration.json`。其中包含程序路径、选择和登记摘要，不包含口令或编辑副本。卸载后保留空登记记录和锁以区分旧版迁移，用户设置、队列和编辑副本原样保留。程序不会接管无凭据的同名登记。写入记录时遇到强制退出，状态目录可能保留带暂存说明的私有 `.taba-…` 子目录。请先核对登记状态及备份，勿将暂存文件当成安装脚本。

## Linux

在 `$XDG_DATA_HOME`（缺省 `~/.local/share`）登记 `applications/taba.desktop`、`kio/servicemenus/taba.desktop` 和 `nautilus/scripts/Taba/` 下选定的动作。候选由系统的 MIME 类型匹配，共用一个 MIME 的扩展名可能同时显示。桌面应用需要能访问安装目录。安装路径含百分号时还需要可执行的 `/usr/bin/setsid`。使用标准桌面数据库工具刷新缓存。

Dolphin 在“操作 → Taba”提供服务菜单。Nautilus 在“脚本 → Taba”中列出动作。不同版本可能需要重开窗口。适用本地文件，远程 URI 请先复制到本地。Dolphin 使用独立的文件参数。Nautilus 脚本只调用固定程序和动作，文件名来自系统传入的 URI，并与原始本地路径清单逐字节核对。文件名中含换行、空格或百分号时也保留边界。系统可能在启动前因参数或环境过大而拒绝请求，请分批选择。

从源码目录用 `python3 -I scripts/verify_integration_pty.py 程序路径 --interrupt` 可在私有目录复测撤销确认、取消及多次中断恢复。测试需要 pyte、Pillow 和支持系统调用故障注入的 strace。

## Windows

普通 x64 便携包在 `HKCU\Software\Classes` 下登记 `Taba.Archive`、选定扩展名的 `OpenWithProgids` 以及已选菜单。打开“显示更多选项”可找到经典菜单。目录支持打开、添加和快速添加。解压动作适用于文件。保留程序旁边的 `taba_explorer.dll`，该组件通过 `IExplorerCommand` 收集本地路径，把有长度边界的清单交给同目录 `taba.exe` 的标准输入，不处理归档。没有转发组件时，可只装候选打开方式。登记需要系统支持本地注册表事务。Explorer 正占用旧 DLL 时请关闭相关窗口，换目录部署新版并修复登记。

Windows 11 顶层新式菜单需要包身份及受信任的签名和注册。包内附六个按动作选用的清单片段和合并说明，供有部署条件的发行者集成。便携包不会自行签名或注册身份包。安装过身份包时还需用系统的应用管理卸载该包。详见 [Microsoft 的文件资源管理器集成说明](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer)。

## 窗口与路径

```sh
./taba --gui --new-tab --action open -- "-first.zip" "资料 包.zip"
./taba --gui --new-window -- "驱动"
./taba --gui --action extract-named -- "驱动.zip"
```

同一用户和图形会话、同一份程序通常转发到活动窗口。界面忙、正在编辑输入法组合文字或已有弹窗时另开窗口。CLI、交互终端及 SSH 会话独立。Linux 非 Unicode 本地名称不跨进程重编码。每窗口最多 32 个标签，超出时整批拒绝。需要保留多份窗口时显式传 `--new-window`。

新窗口可以独立使用 Home 和 End 定位。关闭新窗口后，原窗口的活动标签、光标和滚动位置保持不变。Linux 的 `scripts/verify_integration_gui.py` 分别跟踪两个窗口的布局，在新窗口按键后再检查原窗口的位置。

脚本可在指定 `--action` 后以 `--paths-stdin` 代替 `-- 路径…`。使用二进制流，开头为 ASCII `TABAPTH1` 和小端无符号 32 位项数，每项为小端无符号 32 位字节长度和 UTF-8 绝对路径，最后关闭输入。限 1 到 100000 项、每项 1 MiB、整帧 16 MiB。禁止尾随数据、空路径、截断或伪造计数。不能把其他程序的任意输出直接送入该入口。
