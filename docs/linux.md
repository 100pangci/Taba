# Taba · Linux x86_64 操作与部署

使用 `scripts/build-linux.sh` 生成 Linux 包。用 `bash scripts/verify-linux.sh <完整包路径>` 验证校验值、功能与无显示运行。

解开后保留 `engine/7z.so` 与程序的相对位置。完整包在 KDE Dolphin 中双击 `taba` 即可打开桌面。如有执行确认，请选「启动」。也可在终端运行 `./taba --gui` 或 `./taba --gui -- /路径`。交互式终端中运行 `./taba`、`./taba tui /路径` 或 `./taba 压缩包路径` 进入全屏终端。全屏终端需要真实 TTY，最小 57×15，建议至少 80×24，中文等宽字体。同一个程序支持 GUI、TUI 和 CLI。无显示会话可运行 TUI 或 CLI，仍需安装 XCB、xkbcommon 和 xkbcommon-x11 运行库。不要以 root 身份运行。仅在可信安装目录使用，不能把随包的引擎目录当作解压目标。

系统 `rar` 不限版本、摘要或 CPU 名。使用顺序：`TABA_RAR`、设置中的绝对路径、安全 PATH、标准安装目录。指定错误时不静默回退；移除环境变量或清空引擎路径、保存并重开设置复检。安装路径、链接链和程序须归 root 所有，普通目录及程序不得允许组或其他用户写入。不从当前目录运行编码器。`engines --json` 的 `rar.available` 表示小样创建、测试和独立读回成功；兼容字段 `official:false` 表示没有验证发行签名，不表示程序一定非官方。`engines` 的 `seven_zip.read` 和 `seven_zip.create` 由随包动态库的实际格式接口探测得出。官方编码程序独立探测。多源 RAR 按各根名称保留层级，重名时需先消歧。暂存盘需要同时容纳来源快照与完整卷组（含恢复记录），可在高级选项更改缓存目录。任务意外中断可能留下未加密来源快照，请在确认身份后清理。跨盘缓存先完成整套卷，再逐卷校验转存，需为两份卷组预留空间。首卷最后发布，多文件交付可能部分完成。请勿在任务运行时移动工作目录或替换其父目录。

## 无头部署

构建脚本同时在 `dist/headless` 生成终端与精简 CLI 测试包。Actions 单独上传 `headless-<提交摘要>`，不进入正式发行汇总。终端包支持 TUI 和 CLI，精简包仅支持 CLI。两者都保留引擎、源码及许可材料。解压前在包目录执行 `sha256sum -c 文件名.tar.gz.sha256`，部署后用 `ldd ./taba` 和 `ldd ./engine/7z.so` 检查运行库，用 `./taba --build-features` 核对 `gui` 和 `tui`。没有桌面启动标记且标准流已重定向时，裸程序打印用法。桌面入口应显式传入 `--gui --` 及单个文件路径。

RAR 能力由后台探测。检测期间仍可使用其他格式，修复项在确认能力后显示。保存设置可复检，`engines --json` 中的 `data.rar.state` 给出最终状态。单进程时限 8 秒，探测子进程共用 15 秒预算。文件系统调用可能额外耗时。

## 使用

- 在“选项”菜单或用 F11 切换主题、F12 切换语言。在“选项 → 设置”中 F11、F12 只预览，Esc 还原。确认时一次保存整个草稿，不同字段合并，同一字段冲突会提示。只读配置下外观可在当前会话切换。替换配置、已有输出文件或原包时，Taba 会检测仍有写权限的打开句柄。检测到写入者或文件系统不支持所需的文件租约时保留原件，请先关闭写入程序再重试，或选择新位置。桌面与终端分别保存主题，语言共用。桌面内置 Microsoft Fluent UI System Icons，许可见包内 `third-party/FLUENT-ICONS.txt`。
- Press F12 to switch languages, or open Options → Settings and select English. F11 cycles themes. In a terminal, use `m` to access the menus if your terminal intercepts function keys. CLI messages follow the language preference or the system locale. JSON fields and command names stay the same.
- 列表用标记列或 Space 多选。右键或顶部“操作”展开命令，终端也可按 `m`。F2 添加，F6 解压，F7 测试，F8 查看任务。Tab 和 Shift+Tab 移动焦点，左右调选项，Esc 返回。密码框不要放入录屏。
- 前台任务由窗口进程持有；关闭它不会转为后台。后台模式需在启动前选定。命令行用 `--background`，回执的 `data.job_id` 只代表已经接收。保留任务 ID，需要幂等重投时第一次就指定 `--request-id`，重投时保持来源及选项不变。
- RAR 创建程序不随包提供。由用户按 RARLAB 许可独立安装对应架构的官方 RAR for Linux（https://www.rarlab.com/download.htm），检查 `./taba engines --json`。没有通过探测时不能新建 RAR，不影响 7-Zip 库读取已有档案。不得用改扩展名方式代替创建。RAR 不支持包内删除或更新。正式使用前先用合成样本试读、试解并核对哈希。

## 用标签工作

桌面和全屏终端中按 Ctrl+T 新建磁盘页，Alt+Y 复制当前页，Alt+P、Alt+N 切换。Ctrl+W 关闭，Alt+R 重新打开。终端收不到组合键时从 `m` 菜单进入“标签”。Alt+D 展开目录树，Ctrl+L 输入路径并用 Tab 接受补全，Alt+↓ 查看历史。Ctrl+D 切换当前位置的收藏，Alt+B 选择收藏。保存会话会将路径、查询与显示偏好写入设置，Alt+U 可重新载入。加密层请先退出，口令不会保存。

终端磁盘列表中先按空格勾选再用 Ctrl+C 复制，未勾选时 Ctrl+C 保留原有中断或退出行为。也可从文件菜单复制光标处的单项。

在包内用 F3 输入 `glob:*.inf;*.cat` 或 `re:[.](inf|cat)$`。勾选后按 Alt+K 复制到另一标签，Alt+M 移动，桌面也可拖到目标标签。Ctrl+R 重命名，Ctrl+X 剪切后用 Ctrl+V 粘贴，范围限当前窗口。写入前核对清单。移动先提交并验证目标，若源删除失败，请分别检查已交付和保留项。删除磁盘文件不进回收站。只读包用复制或 F6 提取。

## 进入内层与取出文件

1. 打开外包，选中内包按 Enter 或双击。Alt+O 显式按归档试开，F4 在 Taba 中分页查看文本、图片或原始字节。只解析容器，不运行安装程序。地址栏用 `»` 分层，Backspace 先退目录，再退回上层的原条目。内层失败可留在外层继续操作。
2. 按 F3 递归查找，勾选需要的文件，右键选择“解压到”或按 F6。确认范围，核对目标。未勾选时 F6 的默认范围为当前目录。只取光标处的一项需在表单选择“仅当前项”。
3. 命令行按外到内顺序重复 `--inner`，每层使用相对该层根部的完整路径。`--base` 和 `--entry` 针对最后一层。这种操作在前台进行。最多 8 层，包含最外层，暂不打开分卷内包。打开内层和复合流的暂存共用最多 8 GiB，并受当时可用空间一半和已有预留限制。展开按实际写出量检查，关闭仍被任务引用的层不会释放其数据。

```sh
./taba list outer.zip --inner packages/drivers.7z --inner payload.zip --json
./taba extract outer.zip --inner packages/drivers.7z --inner payload.zip \
  --base drivers --entry device.cat --entry device.inf --dest selected
```

## 交给编辑器和更新原包

桌面双击或按 Enter 可用已识别的关联应用打开普通文档。Alt+W 可以指定打开方式。允许已知文本、PDF、PNG、JPEG、WebP 及匹配的系统应用，例如 KWrite、Okular 和 Gwenview。可执行文件、脚本、快捷方式、伪装类型和未知处理器会被拒绝。在终端明确选择 vim、vi、nvim 或 nano 之一编辑文本，只输入程序名，不拼接参数。没有可用程序时可用 F4、F6。SSH 上编辑和另存都发生在远端。

只签出所选单个文档（最多 512 MiB）。保存后等变化提示，或按 Ctrl+E 检查更新。可更新原包、另存为新文件、稍后处理或放弃。保存多次请核对最后一次修改。如原包已改变，请另存并在刷新后自行合并。关闭应用、离开该目录、重启 Taba 或写回成功都保留明文副本。Ctrl+E 可找回副本并明确放弃。最多保留 64 份，记录位于 `$XDG_STATE_HOME/taba/edits`，默认 `~/.local/state/taba/edits`。请保护这个目录。外部编辑器自己生成的备份文件由使用者管理，不要公开包含路径的 JSON。

```sh
./taba edit checkout outer.zip --inner inside.zip --entry a/notes.txt --json
./taba edit list --json
./taba edit check "$id" --json
./taba edit apply "$id" --sha256 "$sha256" --json
./taba edit save "$id" --output saved.txt --json
./taba edit discard "$id" --sha256 "$sha256" --json
```

`id` 取自 checkout 的 `data.id`，用可信编辑器修改 `data.file`，核对 check 返回的 `data.sha256` 后再决定 apply、save 或 discard。放弃前请先关闭编辑器，核对摘要和备份。

Alt+I 向当前包内目录追加来源，确认前检查目标、替换清单及所需空间。脚本用 `update`，`--at` 指现有包内目录。遇到文件重名，默认拒绝，明确传 `--replace` 才会替换。`--plan` 只显示计划，下一次命令会重新检查。

```sh
./taba update outer.zip --inner inside.zip --at a notes.txt assets --plan --json
./taba update outer.zip --inner inside.zip --at a notes.txt assets --replace --json
```

仅用于浏览的内层包和复合格式中间文件位于临时目录的 `taba-layers-用户编号` 下。最后一个使用者释放后清理。非正常退出时，下次启动 GUI、TUI 或再次展开内包会检查同一位置中已完整登记的只读副本，只删除未被占用、文件身份与清单仍一致的副本。未完成、被修改或无法确认归属的目录会保留。此规则不清理编辑、剪贴板及写回事务的备份。

打开归档时，导航线程检查包的布局、外层限制、文件属性和可用操作。权限或硬链接发生改变后按 F5 更新菜单。执行写入时会再次检查来源和权限。ZIP 含无法识别的附加字段或隐藏记录时，删除也会被禁用。

写回和追加要求每层均为可安全更新的普通单卷 ZIP 或非固实 7z。RAR、加密、固实、分卷、签名容器、含链接或重名歧义、未知附加元数据和 ZIP64 均有限制。可另存文档或另建包。候选逐层测试并比对清单和文件内容，最后只在原文件系统替换最外包。发生中断、冲突或空间不足时，请先核对原包、编辑副本和程序提示的恢复目录。`.taba-` 开头的暂存目录可能有明文，请在所有相关任务结束后核对并清理。

## 桌面登记与移除

完整包运行 `./taba integration status --json` 可查看当前用户的登记。用“选项 → 系统集成”选择候选格式和右键动作。安装后 Dolphin 在“操作 → Taba”下显示服务菜单，Nautilus 在“脚本 → Taba”下显示所选动作。只对本地文件使用。按桌面环境需要重新打开文件管理器。移动解压目录后从新路径运行 `./taba integration repair`，删除前运行 `./taba integration uninstall`，检查退出码和保留项。无需 Python 或 root。独立终端与精简包不管理桌面登记。详见完整包中的 `docs/integration.md`。

## 与文件管理器交换文件

- 在桌面把单个归档拖到列表上方的打开区域。磁盘视图中，拖到“添加”可强制建包。拖到磁盘列表会识别单个归档或为其他来源填入建包表单。在可写包内拖到列表则加入当前目录。看高亮提示确认目标。
- 勾选包内文件或目录后，从勾选行拖到 Dolphin，或在列表按 Ctrl+C 到 Dolphin 粘贴。拖出时按住按钮等准备完成，Esc 可取消。若 Dolphin 在松手后询问操作，请选择“复制到此处”。也可在 Dolphin 复制后回到列表按 Ctrl+V 建包或追加。只接收本地文件，按复制处理，不删除来源。在地址、搜索和编辑框中保持文字语义，密码框禁止复制。
- 桌面文件传输使用可以重复读取的明文暂存。退出前请完成粘贴或另存，退出后剪贴板可能失效。目录位于 `$XDG_RUNTIME_DIR/taba/transfers`，没有该变量时使用 `$XDG_CACHE_HOME/taba/transfers` 或 `~/.cache/taba/transfers`。上限 32 组、合计 8 GiB。最后使用后预留约 20 分钟，运行或再次启动时检查回收。正在占用、发生更改、未完成或无法确认归属的内容可能保留，请先检查并保存有用的数据。
- TUI 的文件复制限本次会话。从包内标记后 Ctrl+C，导航到同一主机的磁盘目录，按 Ctrl+V 确认提取。终端模拟器拦截按键时改用菜单。不通过 SSH 同步本机剪贴板。

## RAR 修复、重建与抢救

选择 RAR 或 REV，再用工具菜单检查卷组。确认缺卷、坏卷、可用恢复材料、输出和空间。常规修复以及仍有唯一缺卷时可以输出新的单卷文件。可核对的 RAR5 或部分 RAR3 旧式卷组能从数据卷或 REV 进入，支持程度取决于真实引擎和恢复材料。多个结果一并交付到全新目录，不合并已有目录。普通修复、重建和抢救需要分别发起。

```sh
./taba repair damaged.rar --output checked.rar
./taba repair set.part01.rev --plan --json
./taba repair set.part03.rar --group --output recovered
./taba repair damaged.rar --salvage --output readable --json
```

Alt+S 或 `--salvage` 只将能核对路径、大小和整文件 CRC 的普通文件交给新目录。查看 `data.salvage` 内逐项结果。部分成功退出码为 4。没有通过核对的内容时不发布目录。缺首卷、目录无法解析或跨卷残片可能无法抢救。加密包可在支持的命令上通过 `--password-stdin` 向内置解码器输入口令，禁止将口令写进命令行。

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

后台由本机同用户的 `taba __worker` 管理，仅使用本机 Unix 套接字。客户端先按任务库重连，再考虑启动。存在有效运行目录时优先尝试 `systemd-run --user`，把实际状态路径传给服务；没有用户管理器或启动失败时直接另建会话。未设置或留空运行目录时直接启动。无图形环境可用独立终端包和精简 CLI。

| 用途 | 位置与使用条件 | 遇到故障时 |
| --- | --- | --- |
| 桌面单实例、会话连接 | `$XDG_RUNTIME_DIR/taba`。运行根须已存在、归本人所有、可进入，父路径可信且不可被他人替换。0700 和符合条件的 0755 均可用，应用子目录须私有。变量未设置或为空时，桌面使用 `/tmp/taba-用户编号` 下的私有目录 | 检查登录会话及变量指向。相对路径、链接、非目录、可被他人写入的根或无权创建套接字时，不在该处启动服务。Taba 不创建或修改外部运行根 |
| 状态与协调 | `$XDG_STATE_HOME/taba`，未设或为空时为 `$HOME/.local/state/taba`。首次写入创建私有目录。目标锁为 `targets.lock`，任务记录、交付日志、进程锁和重连入口 `worker.sock` 在 `jobs-v1` | 确认挂载仍在，原目录归本人且可访问，任务写入还要求可写。不要改指空目录、删除活动套接字或锁，或手工修改任务记录 |
| 编辑明文 | 同一状态目录下的 `edits`，与登录会话无关。`edit list` 和 `edit check` 不初始化副本库 | 保留原目录，恢复访问后重试 Ctrl+E 或 `edit list --json`，按 ID 核对，必要时先另存 |
| 内层归档和预览 | 系统临时目录（`TMPDIR`，默认 `/tmp`）下的私有 `taba-layers-用户编号` | 检查临时盘可写性和空间。不要清理占用中或身份未确认的暂存 |
| 桌面剪贴板 | `$XDG_RUNTIME_DIR/taba/transfers`；仅在变量未设或为空时才用 `$XDG_CACHE_HOME/taba/transfers` 或 `~/.cache/taba/transfers` | 包含明文。检查对应私有目录，或直接用 F6 提取 |
| 配置 | `$XDG_CONFIG_HOME/taba`，默认 `~/.config/taba`；便携模式见下文 | 保留原配置。切换运行目录无需更改设置 |
| 输入与输出 | 归档及分卷按来源路径读取，写入在目标卷暂存并在交付前复核 | 区分来源不可读、密码错误、校验失败和目标不可写。检查具体路径及空间后再试 |

`list`、`engines`、帮助和版本不启动任务进程。前台测试、查看、编辑、提取、更新、建包、修复和批处理保留电源互斥，使用同一状态目录协调，不要求会话套接字。首次只读在已有上级目录上临时锁定一个字节，不留下文件。写入使用空的 `targets.lock`，内核随句柄关闭释放锁。已安排的电源操作会因前台工作而被阻止或撤销，派发前还有一次独占检查。

在同一主机、同一用户下保持**同一个状态目录**，即使 SSH 与桌面使用不同的运行目录，或首次登录目录已重建，也可通过 F8 或 `jobs status --json` 找回原任务。长路径经目录句柄连接，不截短文件名。原会话另有兼容套接字，两个入口属于同一个进程。不同状态库彼此独立，不能用来同时写同一目标。不要跨主机共用活动队列。存储需支持本地文件锁和 Unix 套接字。

错误时查看 `error.code`、`error.path` 和提示，或在本机用 `namei -l -- 路径` 逐级核对。只在本机检查原始路径，分享前遮盖用户名和私有位置。先恢复原挂载或修正当前会话的路径设置，再重试命令、重新打开 Ctrl+E 或刷新 F8。

桌面提示未检测到图形会话时，请在图形终端中启动。若提示无法连接显示服务器，检查当前会话的 `WAYLAND_DISPLAY` 或 `DISPLAY` 是否仍有效。纯 SSH 会话请用 TUI 或 CLI。无需更改任务目录权限。

断开客户端与最后一次注销不同。通过 `systemctl --user is-system-running` 和 `loginctl show-user "$UID" -p Linger` 检查策略。用户管理器退出或会话 cgroup 被回收时不保证继续；如有需要请管理员评估用户服务与 linger。应用不修改这些策略。进程丢失后不续写旧卷，保留暂存，先核查成品，再决定是否按包重试。多文件不是一次原子提交。

## 依赖与许可

构建基于 Fedora 45、glibc 2.44、x86_64。其他系统要检查 `ldd ./taba`、`ldd ./engine/7z.so`，桌面需 GPUI 支持的图形会话、驱动与中文字体。未声明跨发行版静态便携。

随包的 7-Zip 26.06 动态库可用兼容构建替换。`engine/7z2606-src.tar.xz` 是上游原包。Linux 版在构建时替换一个函数以修复多个线程同时读取 ZIP 时间的竞争。重建时先解开源码包，用随附 `engine/linux-time.inc` 的全文替换 `CPP/Common/MyWindows.cpp` 中的整个 `static LONG TIME_GetBias()` 函数。转到 `CPP/7zip/Bundles/Format7zF`，执行 `make -f makefile.gcc CXX_WARN_FLAGS=-Wno-error`。版权 Igor Pavlov 等，见 `engine/License.txt`、`COPYING.txt`、`unRarLicense.txt`。含受 unRAR 限制的解码代码，不得用于开发 RAR 兼容压缩程序。Rust 依赖来源、版本、校验值和许可证见 `third-party/cargo-licenses.tsv` 和 `cargo-notices.txt`；相关源码链接为对应版本 crate。HarfRust 许可来自上游提交 efdae3142ab76a2f1524d72cff9e3dfdc5afd7ca。本地测试构建不决定 Taba 自身许可证。

在 F8 后台任务列表中选择已结束的父任务，进入详情后可用“清除记录…”。默认取消，确认只清除该任务及其子项的历史记录和交付清单，保留源文件和成品。进行中或等待口令、冲突的任务不能清除。

跨盘故障专项运行 `.venv/bin/python -I scripts/cross26.py <程序路径>`，需要独立临时盘和至少 128 MiB 的样本空间。

### 文件清单和管道容量

Wayland 接收端提供的管道容量会随系统负载改变。Taba 在发送前检查实际容量，即使清单小于 KWin 的桥接块，也必须能容纳首批完整数据。空间不足且无法扩容时会拒绝本次传输。可以分批选择，或用 F6 直接解压。收发超时按最后一次进展计算。切换剪贴板来源后，旧请求失效。X11 在读取完成后再次核对所有者。文件清单被读取不代表目标程序已经完成文件复制，仍须检查接收端的实际文件。

## 批量提取和创建参数

三种 Linux 包均可用 `./taba engines --matrix --json` 查询引擎并运行 [压缩、筛选和智能解压示例](manual.md#压缩预设与同步)。`batch extract` 的 `--layout smart` 逐包计算落点。先用 `--dry-run --json` 核对，再选择前台或移除预览参数后加 `--background`。后台按提交时的目的地执行，重连时用 F8 或 `jobs list --json` 检查。同一任务的询问可以用 `jobs resolve` 选择 `newer` 或 `newer-all`。压缩后删除源文件只在前台逐次确认。内层包和加密目录使用单包前台智能解压，避免把解密后的目录名保存在队列中。

官方 RAR 需要另行安装。实际可用的线程、字典、恢复记录、REV 和自解压由本机能力决定。[恢复材料和许可范围](recovery.md#创建恢复材料和自解压文件)包含命令与未启用时的处理办法。不要把授权文件或密码放进便携包。

### 后台请求重放与升级

给脚本的同一次提交指定相同的 `--request-id`。来源、筛选、编码和目标相同的请求返回已有任务。批量智能布局自动分配的编号用第一次的结果，重复请求不会继续创建新目录。改动参数或来源后请核对清单，重新提交需要新的请求号。旧目标已被占用时选择其他名称。

当前程序提交的任务在本地任务库使用版本 3，仍能读取版本 1 和 2。任务目录名 `jobs-v1` 与命令行 JSON `schema_version` 1 不变。旧后台会拒绝新提交。先等已有任务安全结束，再等旧进程空闲退出，再用新程序重试。回退前也要完成或安全停止新任务。旧程序会跳过不认识的记录。保留状态目录和成品，不要在不同版本之间重投同一操作。

用 `./taba jobs status --json` 看当前并发、损坏记录计数和任务。断开 SSH 后，重新连接同一台主机、同一用户和同一任务状态目录。任务仍活动时可继续观察或答复。后台进程丢失时会核对原有记录，能读到启动标识时分别报告同次开机的进程中断和系统重启。见[后台任务中心](manual.md#后台任务中心)。

升级时不要混用不同版本的写入端。旧 worker 持有独占进程锁时，新版只允许通过可核验的原会话入口查询任务。无法重连或需要写入时，请先在原会话用原版本检查任务、撤销电源动作、处理等待中的询问。待任务安全结束、旧进程空闲退出，再用新版本重试。无需删除任何锁文件或重启登录会话。

## 查看与校验

三个 Linux 包均支持 `taba view`。终端包和精简 CLI 不需要图形解码或桌面会话。完整包的 GPUI 图片预览需要图形会话。SSH 内使用 F4，无法发送组合键时可用“查看选项”和翻页按钮。查看器内的 F6 计算摘要，回到列表后 F6 才执行提取。参见[查看器操作与开销](manual.md#内置查看器)。

用 `python3 -I scripts/verify_viewer.py 程序` 对每个包执行 JSON、嵌套编码、图片元数据和摘要验证。实际交互回归需要 pyte、python-xlib 和 Pillow，仅供测试。运行 `python -I scripts/verify_viewer_pty.py 程序 输出目录` 或 `python -I scripts/verify_viewer_gui.py 程序 输出目录 x11`。后一条也支持 `wayland`，会启动私有 KWin 会话。测试使用合成图片，检查渲染方向和颜色、重新保存后的清理范围、源包与暂存目录。

隔离 X11 环境还可以运行 `bash scripts/isolated-kde.sh python -I scripts/verify_kwrite_replace.py 程序 输出目录 x11`。该脚本依赖项目的私有 1800 × 1050 显示及 KDE 文件对话框布局。先检查普通保存和另存覆盖的文件身份，再从原生文件选择器改名保留旧件并按原名另存。它分开报告覆盖时是否改变 inode 和新建文件被识别后的写回结果。改名后另存包含文件名短暂不存在的窗口，不能作为原子替换的证据。原子替换另用真实 Vim 的替换保存和文件系统故障测试验证。

### 复验后台任务

在仓库根目录用隔离的测试环境运行 `python -I scripts/verify_task_ui.py 程序 输出目录 tui`。将最后一个参数换成 `x11` 或 `wayland` 可用完整包在独立的虚拟 KDE 桌面同时连接 GUI、PTY 和命令行。每次使用新的输出目录。脚本核对断线前后的任务号、取消后的原件、冲突改名的实际内容以及失败清单的覆盖保护。F8 面板用 M 切换历史和管理操作，Esc 逐层关闭。电源相关回归只使用模拟接口。

运行 `python -I scripts/verify_task_notify.py 程序` 可检查实际通知命令。此项测试需要系统的 dbus-daemon、notify-send、dbus-python 和 PyGObject。它创建私有总线和测试接收端，在第一轮倒计时内撤销，下一轮等待 30 秒，核对只收到一条通知、内容无测试文件名和路径，并独立解压比对两轮输出。它不连接当前桌面，不测试真实关机或休眠。

隔离界面脚本只连接本次 Xwayland 或 Xvfb 分配的本地显示号。服务器和客户端分别使用私有的认证文件。脚本最多等 10 秒读完显示号与换行符，分次到达时不会提前关闭管道，截断或格式错误立即失败。若服务器仍在启动且连接暂被拒绝，最多等待 3 秒。认证错误和服务器退出直接报错。运行 `python -I scripts/test_private_display.py` 可以单独检查这些连接规则，键鼠行为仍须用真实应用复验。

## 候选包的升级与回退

完整包附带 `docs/preview.md`、`docs/manual.md`、`docs/appearance.md` 和格式、恢复、集成指南。文档中的源码和测试脚本链接用于开发复验。独立终端包与精简包仅附本指南和运行所需材料。三种程序都叫 `taba`，请解到各自的空目录中，保留原目录直至验证完成。先停写、退出前端并确认后台任务结束，再备份设置和仍待处理的编辑副本。回退前不要让旧版改写新任务或恢复清单。若启用过桌面集成，换路径后用完整包核对登记，再显式修复或撤销。

需要随身保存偏好时用 `TABA_PORTABLE=1 ./taba`，移动时带上同目录的 `taba.settings.json`。配置副本不能替代待写回的文档。跨机器移动前先从 Ctrl+E 另存重要内容，确认目标字节，避免把编辑区和含私有路径的任务日志一起分享。

PR、合并队列与分支推送均须通过 Linux 独立打包、解包和成品交互检查。仅 main 或版本标签推送汇总发行材料。
