# Taba 验收证据索引

[验收报告](../docs/phase1-report.md) 给出本次结果，[操作手册](../docs/manual.md) 给出独立样本、运行命令和复现步骤。所有落盘检查均使用合成文件或 [libarchive 授权样本](../crates/taba-core/tests/data/libarchive/README.md)。录屏使用项目内测试路径。不要把未校验的终端事件流直接写入当前 shell。

## 确认版本

1. [部署记录](accept/package.json) 的 `run` 标识本次使用的独立测试目录。只有出现 `finished` 才表示脚本执行至成功结束。文件大小以字节为准。
2. [构建清单](build/manifest.json) 记录参与构建的源码、锁文件、二进制、日志和渲染图片哈希。[验收清单](verified.json) 逐项关联便携 ZIP 内容、驱动目标对、跨入口读回数、CLI 检查数和录屏事件数。源码根目录运行 `python scripts/evidence.py verify` 可核对本地文件，需保留 `dist`。
3. [构建日志](build/) 的 01–09 对应指定的 Cargo 命令，10–14 分别为 Release GPUI、D3D11、真实后端暂停与修改保护、第三方许可清单和 [Classic 控制器回归](build/14-classic.log)。[依赖隔离](build/isolation.txt) 同时列出缓存编译及保留的独立全编译日志。[PE 导入表](pe-imports.json) 核查目标架构、子系统和动态依赖。

## 源码副本

`dist/Taba-Phase1-source.zip` 单独保存工程、锁文件、测试样本、分发依赖、文档和本轮证据。开发缓存、Git 元数据、可执行程序、偏好与 `qa` 不进入源码 ZIP。引擎 DLL 及对应的源码包在 `engine`。普通使用仍请直接解开 `dist/Taba-Phase1-windows-x64.zip`。

`python scripts/export_source.py` 在便携部署验收完成、报告与回放已生成后运行。脚本核对构建和验收清单，按文件清单在 NTFS 卷上创建新归档。已有同名文件时用 `--check` 核对或 `--tag` 加入额外标识。对仅收到源码 ZIP 的用户，可以先校验旁边的 SHA-256，再按[手册](../docs/manual.md)重新构建和验收。复现不需要开发机上的 `qa`，实际耗时、任务标识和截图会变化。

## 桌面

| 记录 | 说明 |
| --- | --- |
| [初版选择](initial-gui-selection.jpg)、[解压表单](initial-gui-extract.jpg)、[完成](initial-gui-result.jpg)、[返回](initial-gui-return.jpg) | 首轮真实桌面窗口。鼠标导航、勾选、右键、系统文件夹选择与解压结果。只代表早期版本 |
| [初版键盘](initial-gui-keyboard.jpg) | 真实窗口的键盘路线进行到解压表单，后续处理 Tab 焦点问题。桌面控制在物理 Esc 中止后停止 |
| [GPUI 测试平台](accept/gpui-cross.log) | 使用 GPUI 事件和真实组件树，配合 DLL 读写测试副本。[分组事件计数](accept/gpui-input.json) 检查鼠标与键盘单一路线，文本只统计次数。系统选择器在回调处提供结果。原生窗口焦点、真实输入法和系统对话框不在该覆盖范围 |
| [D3D11 渲染](gpui-d3d11/) | 隐藏测试窗口用实际 Direct3D 设备渲染本程序图层并读回纹理。按文件名区分 1000 × 660、800 × 520 逻辑尺寸，缩放和纹理像素见 [绘制日志](build/11-d3d11.log)。这些图片只能验证布局、字形、图标与显示状态 |
| [桌面启动](desktop-benchmark.json) | 解压后的真实 EXE，等待列表就绪的下一帧，附进程工作集。未清理系统缓存 |

常用画面可直接查看[磁盘](gpui-d3d11/main-1000.png)、[包内列表](gpui-d3d11/folder-1000.png)、[地址历史](gpui-d3d11/history-800.png)、[选择解压](gpui-d3d11/extract-800.png)、[添加](gpui-d3d11/add-800.png)、[7z 参数](gpui-d3d11/seven-800.png)、[暂停](gpui-d3d11/progress-800.png)、[同名冲突](gpui-d3d11/conflict-800.png)、[损坏文件](gpui-d3d11/error-800.png)、[重名改写表单](gpui-d3d11/retry-800.png)、[覆盖确认](gpui-d3d11/overwrite-800.png)、[设置](gpui-d3d11/settings-800.png)、[任务列表](gpui-d3d11/tasks-800.png)和[单条记录](gpui-d3d11/task-record-800.png)。

## 终端

打开[离线终端回放](terminal-replay.html)可切换 14 份录屏并逐帧查看。默认定位到 x64 两项勾选，章节按画面文字第一次出现的时间标注。页面按事件时间合并连续绘制片段，用本地字体重绘终端单元格，颜色和字形可能与宿主有别。播放器不联网，不还原输入，不执行终端指令。点顶部“对照桌面”可并排查看 GPUI 渲染图。勾选“跟随终端步骤”按操作类型匹配，可手动选择 22 个状态与两档逻辑尺寸。两端原始画面来自独立副本，按各自样本核对。未命中的终端画面会明确提示并保留上一张图。`python scripts/replay.py` 校验录屏和图片哈希后在本地重新生成该页。无图形测试时自动省略画面对照。`python scripts/replay.py --check` 检查同步，另可用 `node scripts/test-replay.cjs` 检查离线章节、进度条、翻帧和原图切换逻辑。脚本使用 Node 事件测试，浏览器实窗未验证。

`.cast` 为 asciinema v2 格式，只保存输出和尺寸变化，无键盘输入事件。命令通过 Windows ConPTY 直接发给解包后的 `taba.exe`。标准场景在 80 × 24 运行。宿主窗口的鼠标转发和默认快捷键需要另在 Windows Terminal 实测。录屏可用兼容 asciinema v2 的本地播放器观看。不要把口令、个人文件或原始键盘事件写入录屏。

| 记录 | 核查内容 |
| --- | --- |
| [路线统计](conpty/routes.json)、[鼠标](conpty/tui-mouse.cast)、[键盘](conpty/tui-keys.cast)、[仅基础键](conpty/tui-basic.cast) | 先操作菜单、过滤、地址和列宽，再选择驱动、建包、搜索、修改、加密、分卷、暂停、取消和退出。基础键路线另做第一次选择提取，使用第二个目的地 |
| [追加鼠标](conpty/extra-mouse.cast)、[追加键盘](conpty/extra-keys.cast)、[结果](accept/extra-routes.log) | 日期异常时的警告、F8 记录、RAR 与 RAR5、7z 递归删除清单及取消、提交、同名冲突时外部等长改写和跳过后取消、ZIP 加密、同名建包重试、输入不一致与错密重试 |
| [混合输入和冲突](conpty/mixed.cast)、[目录选择](conpty/open-picker.cast)、[调整大小](conpty/resize.cast)、[预览](conpty/preview.cast)、[暂停退出](conpty/cancel-exit.cast) | 对应 [边界测试](accept/terminal-edges.log)，包括主屏恢复、F1 会话计数、右键和后备入口、控制字符、宽字符、拖动、缩放与 Ctrl+C |
| [任务鼠标](conpty/task-mouse.cast)、[任务键盘](conpty/task-keys.cast)、[进程计数](accept/task-routes.log) | 长时间完整性测试和解压，核对暂停、继续、取消与目标哈希 |
| [中断鼠标](conpty/partial-mouse.cast)、[中断键盘](conpty/partial-keys.cast)、[清单核对](accept/partial.log) | 88 × 30，2400 个小文件的解压在交付中途暂停，再选择退出。核对退出提示中的全部路径和实际落盘内容。CLI 单独触发 Ctrl+C 并核对 JSON 与退出码 |
| [独立终端版](accept/independent.json)、[终端基准](tui-benchmark.json) | 分离桌面程序后重跑标准场景。基准独立测量排序、滚动、查找和切换位置 |
| [早期鼠标](initial-tui-mouse.cast)、[早期键盘](initial-tui-keys.cast) | 首次跑通驱动包时的 ConPTY 记录，不参与最终版本哈希检查 |

## 脚本与数据

- 三份 PowerShell 结果分别来自[完整版](accept/cli-full.json)、[仅终端](accept/cli-terminal.json)、[精简 CLI](accept/cli-cli-only.json)。保留调用参数、解析后的文档、退出码和诊断长度。三份固定首版接口样例在 [tests/samples](../tests/samples/)。
- [交叉结果](cross.json) 记录六份驱动输出、十个新包和实际读回的相对路径、空目录及哈希。脚本在核对落盘文件之后才生成结果。
- [读写保护](accept/security.log)、[加密与分卷](accept/crypto.log)、[暂停和竞态](build/12-transactions.log)、[控制台异常恢复与取消](accept/console-probes.log) 分别列出独立检查。密码仅在测试进程内存中临时生成。
- [宿主断开与强制结束](accept/disconnect.log) 先关闭专用测试宿主，核对暂停中的 TUI 及两项运行中的 CLI 任务。再强制结束一个专用测试子进程，核对重开后的提示、说明和防止误收录。
- [解压范围计时及结果](accept/range-times.json)记录 110 × 30 终端的三种十万项范围和快速切换后的唯一目标。[手动验收核对器自测](accept/manual-check.log)使用独立的 CLI 样本检查文件判定规则。
- [十万条 CLI 列举](accept/list-large.log) 保留本轮文本和 JSON 的时间、输出大小与峰值工作集。[流式输出改动前的记录](cli-before-streaming.jsonl) 仅供版本间比较。

