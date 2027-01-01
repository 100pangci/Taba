# 外观、语言与图标

完整包可从“选项 → 系统集成”进入当前用户的桌面登记面板。这里的语言和主题跟随当前窗口。外部菜单由系统显示，Dolphin 按桌面语言选取标签，Nautilus 根据固定脚本名列出动作。Windows 经典菜单在登记时写入本地化名称，可在系统语言变化后修复登记。[安装与移除方法](integration.md)。

## 使用与兼容性

| 入口 | 可选值 | 保存范围 |
| --- | --- | --- |
| 桌面 F11 | 跟随系统、浅色、深色 | `theme` |
| 终端 F11 | 终端默认、浅色、深色 | `terminal_theme` |
| F12 | 跟随系统、简体中文、English、繁體中文、日本語 | `language`，桌面、终端与 CLI 共用 |

Linux 便携设置可用 `TABA_PORTABLE=1 ./taba`。此时只读写程序旁的 `taba.settings.json`，移动时带上此文件。未启用时依次使用绝对路径的 `XDG_CONFIG_HOME`、`$HOME/.config` 下的 `taba/settings.json`。两者都不可用时使用程序旁的文件。Windows 保留程序旁的配置。此开关只决定偏好文件位置，队列、编辑副本与桌面登记仍归原用户管理。

从“选项”菜单可直接切换主题或语言。在设置页选择或按 F11、F12 可即时预览。保存提交本次修改，Esc 放弃预览。在其他窗口使用快捷键时会直接保存。只读配置下仍可切换，若保存失败，界面会提示本次会话有效。缺字段和无法识别的偏好回退到默认值。设置页的业务字段和外观共用一份草稿。提交失败会保留草稿，Esc 可恢复预览前的状态。写入线程通过配置旁的 .lock 文件协调并发，重读最新配置后只合并修改项，并在一次条件替换前核对原件。另一个设置页已将同一个字段改为不同值时拒绝本次提交，重新打开设置可基于最新值编辑。设置页外的快捷切换只写当前字段，以最后一次切换为准。不要用界面文案代替协议值或把翻译后的任务写回历史。

桌面用 GPUI 的窗口外观通知跟踪系统明暗，未收到深色信号时使用浅色。终端默认保留正文的前景和背景，按 `TERM`、`COLORTERM` 适配 ANSI、256 色和真彩。`NO_COLOR` 或 `TERM=dumb` 下通过反显、下划线和文字区分状态。终端最低工作尺寸为 80 × 24，缩小后的提示可通过放大窗口解除。终端占用功能键时可用 `m` 打开菜单，再进设置。

明确选择的语言优先。跟随系统时依次读取 `LC_ALL`、`LC_MESSAGES`、`LANG`，在 Windows 无这些变量时读取用户区域。兼容语言区域、编码和修饰符，例如 `zh_CN.UTF-8`、`zh-Hans`、`en_US` 和 `en-GB`。未知语言或缺少译文时回退到简体中文。

## 标签中的显示状态

同一窗口的主题和语言对全部标签生效。每页分别记住列宽、显隐、排序和横向滚动。切到另一页再回来时，原有勾选和光标保留。Alt+D 可单独开关当前页的目录树。桌面悬停标签可核对完整位置。窗口较窄时，标签行的左右按钮用于切换。

## 压缩与解压表单

在高级压缩设置中用 Tab 和 Shift+Tab 依次选择可用字段。窗口较小时字段跟随焦点滚动，确认和取消按钮留在底部。点击上下箭头或用滚轮滚动说明和字段。切换格式时如有不适用的旧参数，清除相应值再确认。无法启用的选项显示原因，RAR 自解压还会说明许可、模块或探测状态。

智能解压预览列出目标目录、可用空间和成员映射。修改目录后先刷新。后台获取容量和成员信息，过期结果会被丢弃。

## 新增一条命令的图标

命令注册位于 `crates/taba-classic/src/command.rs`。为稳定的命令 ID 配置各语言的 `cmd.ID`，让 `crates/taba-desktop/src/icons.rs` 中的 `menu` 按枚举匹配。例如解压使用已有映射。

```rust
Cmd::Extract => include_str!("../resources/fluent/ic_fluent_arrow_download_16_regular.svg"),
```

工具栏命令还需在 `TOOL_IMAGES` 按同一 ID 配置 Color 或合适的 24 像素 Regular。导航使用单色图标。不要按按钮在屏幕上的位置或翻译后的名称索引。图标只在桌面编入。静态资源随程序离线加载，缩放时按窗口倍率栅格化，带渐变的彩图保留原始颜色。

如需新 SVG，按 `crates/taba-desktop/resources/fluent/manifest.json` 固定的 [Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons/tree/acc9fdaa5aa29883ff9acf9b5c944c18d2eb7331) 提交取原始文件。在清单的 `files` 中用仓库相对路径作键，分别填写上游大小写准确的 `path` 和文件原始字节的 `sha256`。核对 `third-party/FLUENT-ICONS.txt`。只提交被引用的 SVG，不提交生成的位图、图集或整套图标库。

文件类型图标在独立线程按目录标记或受限扩展名查询。Linux 读取系统 MIME 映射与系统图标目录中的主题，Windows 使用虚拟文件属性。Linux 图标线程约每 240 毫秒检查一次私有 XDG 或 KDE 配置目录下的 `kdeglobals` 文件身份和修改时间，连续两次观察稳定后只重读发生变化的文件。系统图标主题、应用明暗和缩放分别参与缓存失效。系统主题变化时无需重启，旧图片和未命中记录一并释放。缓存以代次、类型、主题和物理尺寸为键，最多保留 128 项，包括未命中项。绘制时从当前行重新取键，未命中或待加载时直接使用内置图标。不得为图标查找传递包内路径、运行文件或解压内容。

## 新增主题

将 `crates/taba-classic/resources/themes/dark.json` 复制为 `slate.json`，调整各语义色并保持相同字段。一般值用六位 RGB，遮罩 `shade` 用八位 RGBA。给所有语言增加 `theme.slate` 名称，在 `crates/taba-classic/src/appearance.rs` 的 `themes!` 列表加入一行。最后的布尔值表示是否使用深色基础控件。

```rust
    Slate => ("slate", "theme.slate", true),
```

设置、快捷键轮转、反序列化和调色板加载从这份登记生成。检查正文、选中态、错误、禁用项及图标的对比度。不要在绘制分支判断新主题的名字。

## 新增语言

复制 `crates/taba-core/resources/i18n/en.json` 为 `fr.json`，保留所有消息 ID，翻译值并保留命名参数与成对的 `.one`、`.other` 数量形式。在 `crates/taba-core/src/locale.rs` 的 `languages!` 列表注册语言标识和本名。

```rust
    French => ("fr", "Français"),
```

新消息用 `lang.text("cmd.Extract")`、`lang.count("entries", n)` 或 `lang.format(id, &[("name", name)])`。参数只代入一次，文件名中的花括号保持原样。控件和命令绑定消息 ID，Clap 在构建命令树时使用本地化参数定义。错误用 `Error::msg` 或 `Error::localized` 传递 ID 与参数，序列化保留原协议。F8 前台历史保留消息和参数，语言切换后重新格式化标题、对象和明细。兼容入口只用于 v1 worker 的阶段、状态和旧错误字段，调用点为 `queue_ui.rs::child_summary` 和 `form.rs` 的 `Argument::WorkerStage`、`Argument::WorkerError`。用户输入、路径、原始引擎输出和 JSON 不经此转换。终端按字素簇和显示列宽裁剪，切换语言时从原逻辑行重新排版。

## 复验

在仓库根目录执行以下命令。令 `EXE` 指向解包后的程序，`OUT` 指向仓库外的新目录。完整 PTY 路线使用装有 pyte 的 Python，桌面路线还需要 python-xlib、Xwayland、OCR 工具和隔离的合成器。精简 CLI 用 `--cli-only`。

```sh
python3 -I scripts/check_resources.py
cargo test --locked -p taba-classic
python3 -I scripts/verify_appearance.py "$EXE" "$OUT/terminal"
python3 -I scripts/gui_engine25.py "$EXE" "$OUT/desktop" mixed appearance
```

对真实 RAR5 恢复卷使用 `keyboard recovery` 和 `mouse recovery` 两个场景。B 阶段建议只覆盖单一中间缺口。C 阶段的[卷组检查与交付](recovery.md)支持从数据卷或恢复卷进入，始终在私有副本上验证。

### 查看与副本管理

F4 的文字行号跟随原文。查找结果从命中处显示，横向滚动按字素边界前移。图片缩放相对于适合窗口的尺寸，小图打开时不放大。窗口缩放只重算显示区域。旋转在工作线程完成，F2、校验和确认框关闭后返回原图。切换图片或退出后释放旧图纹理。

Ctrl+E 显示来源、标识、大小、修改状态和可写性。空格或左侧复选区用于多选，数字键 1 至 5 与点对应列头的效果相同。检查后的 `[-]` 表示副本无法安全清理。确认框中使用完整来源和稳定的副本编号，重新核对后才允许丢弃。
