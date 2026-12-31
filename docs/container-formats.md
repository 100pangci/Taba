# 特殊格式复验

Linux x86_64，内置 7-Zip SDK。GUI、TUI 和 CLI 均以核心的 Format 表及试读结果决定容器类型。扩展名只是提示。EXE 只交给解码器，不调用安装程序，也不执行提取物。下表均按只读容器验收。APK、JAR、带签名或自解压前缀的 ZIP/7z 不能按普通压缩包修改。解码器不能识别的容器或压缩方法将报告错误。

[准备脚本](../scripts/prepare_format_samples.py) 固定了所有下载 URL、版本及 SHA-256。生成的五个样本只含合成数据。安装 xorriso、cpio、wimlib-imagex 1.14、pycdlib 1.14、curl 和 7z，在仓库外新建私有样本目录。已有原始样本可用 `--local` 指定其所在目录，校验摘要后重建本地生成的样本。

```sh
umask 077
lab=$(mktemp -d)
python3 scripts/prepare_format_samples.py "$lab/samples"
python3 -I scripts/verify_formats.py target/release/taba "$lab/samples" > "$lab/results.jsonl"
```

每个样本对列举、整包测试、选提、全提分别记录结果。选提优先取 CAT 和 INF，其余取单文件。校验实际写出路径、长度、目录和选提与全提内容摘要，同时确认输入未变。表内「通过」限本样本和该层容器，不能推断其他压缩方法、安装逻辑或签名有效性。测试时两项全提失败，脚本因此返回非零。拒绝时另检查目标目录不存在。

|来源及容器|方法或内容|条目|列举|测试|选提|全提|
|---|---|---:|---|---|---|---|
|Microsoft Update HP LaserJet 1020 CAB|LZX:21|185|通过|通过|通过|通过|
|Microsoft Update HP 36.1 CAB|LZX:21|45|通过|通过|通过|通过|
|libarchive CAB 2|MSZip|4|通过|通过|通过|通过|
|Python 3.13.2 core.msi|Compound 流|23|通过|通过|通过|通过|
|xorriso ISO|Joliet|3|通过|通过|通过|通过|
|pycdlib UDF|2.60|3|通过|通过|通过|通过|
|wimlib WIM|LZX:15|3|通过|通过|通过|通过|
|wimlib ESD|固实 LZMS:26|3|通过|通过|通过|通过|
|Notepad++ 8.7.5 NSIS|LZMA:23|248|通过|通过|通过|拒绝重名|
|7-Zip 9.20 NSIS|固实 LZMA:22|95|通过|通过|通过|通过|
|SharpCompress SFX EXE|7z BCJ、LZMA2:17|5|通过|通过|通过|通过|
|7-Zip 26.06 SFX EXE|7z BCJ2、LZMA|107|通过|通过|通过|通过|
|Debian hello 2.10-3 DEB|AR，有压缩 TAR 流|2|通过|通过|通过|通过|
|libarchive RPM|gzip CPIO 流|1|通过|通过|通过|通过|
|Androguard 签名 APK|ZIP Deflate、Store|10|通过|通过|通过|通过|
|JUnit 4.13.2 JAR|ZIP Deflate、Store|389|通过|通过|通过|通过|
|SharpCompress ARJ|method 1|5|通过|通过|通过|通过|
|SharpCompress ARJ|Store|3|通过|通过|通过|通过|
|Lhasa LZH|LH5|1|通过|通过|通过|通过|
|libarchive LZH|LH7、目录与链接|6|通过|通过|通过|拒绝链接|
|cpio CPIO|newc|3|通过|通过|通过|通过|
|7-Zip 26.06 帮助 CHM|LZX:17|103|通过|通过|通过|通过|

固实 NSIS 的部分长度是 SDK 估计值。按未知大小设置写出上限，随后按实际大小计费。9.20 的 95 项还逐个与系统 7z 的独立输出比较 SHA-256。整包含歧义路径或不安全类型时不自动跳过，不自动改名。只允许用户明确选择安全且唯一的成员，选择目录仍需检查全部后代。

## 未重新封装的打印机驱动

从 [Brady BMP41](https://www.bradyid.com/downloads?id=5373fbe6-8a62-48eb-8317-d617cc88e7d5) 和 [Brady i3300](https://www.bradyid.com/downloads?id=5c891cbd-0794-499c-93cb-d642bf79ae83) 下载厂商 ZIP。前者内层为带 186880 字节前缀的固实 7z 自解压包，LZMA2:24、BCJ，148 项。后者自带 16 项的驱动 ZIP，另一个 PE 安装程序未被识别为可浏览的归档。全程只使用解码器。

`python3 -I scripts/driver_samples.py 新建目录 --download --exe 程序` 会校验外包、内包和两对 CAT、INF 的固定 SHA-256，并与系统 7z 的选提结果交叉核对。复用已有目录时去掉 `--download`。用 `bash scripts/isolated-kde.sh python3 -I scripts/verify_dolphin.py 程序 证据目录 wayland bmp41 样本目录` 实测桌面，可将后端换为 `x11`，或把型号换为 `i3300`。每条路线都从原始 ZIP 进入内包、搜索和勾选，再核对右键、F6、拖出、文件粘贴的完整目标清单和摘要，逐层退出时复核光标位置。原有 `driver` 测试仍使用测试 ZIP 中的真实 HP CAB。

## ZIP 旧文件名

普通单卷 ZIP 中，部分旧文件名会被引擎显示为控制字符。例如字节 `82` 在 CP437 中表示 `é`，在部分 Linux 环境会被直接转成 U+0082。Taba 核对中央目录、本地头、成员索引、尺寸和记录边界后，仅对只有一个非 ASCII 字节、且该字节处于 80–9F 的候选使用 CP437 回退。带 UTF-8 标志或 Unicode 路径字段的条目不走此回退。自动识别不正确时，可在“信息”中[选择文件名编码并预览](#zip-文件名编码)。

选择、预览和安全检查使用恢复后的路径。若两个路径变为同名，写回会被拒绝。普通 ZIP 写回保留原文件名字节。可运行 `cargo test --locked -p taba-core --test transactions legacy_zip` 检查原始名称、提取内容、写回和同名拒绝。

## 明确处理特殊容器中的重名和链接

上表保留默认严格策略。选中安装包按 F6，在“范围”中选择全包处理方式。仅在前台支持这些选择。确认前会列出映射示例。Esc 取消。解压到已有目录时，磁盘文件的覆盖策略仍然单独生效。

- NSIS 只允许处理完全同名的普通文件。保留两份时按成员顺序增加 ` (2)` 等后缀，并避开包内已存在的名字。只取首份会列出跳过的编号和路径。目录与文件冲突、大小写冲突、保留名及路径穿越仍会拒绝。
- LZH 可以跳过链接，按成员编号仅提取普通文件与目录。不会访问链接目标。跳过项会列入报告，退出码为 4。

```sh
taba extract installer-nsis.exe --dest out --duplicates rename --plan --json
taba extract installer-nsis.exe --dest out --duplicates rename --json
taba extract installer-nsis.exe --dest first --duplicates skip --json
taba extract lha_lh7.lzh --dest regular --skip-links --plan --json
taba extract lha_lh7.lzh --dest regular --skip-links --json
```

`--plan` 仅预览包内成员处理，不授权替换磁盘文件。指定 `--entry`、子目录或后台队列时不接受这些全包策略。仅准备这两份校验摘要的样本可执行 `python3 -I scripts/prepare_format_samples.py "$lab/samples" --member-policies`，需要 curl 和一个尚未创建的目标目录。只读取其中的归档数据。用 `python3 -I scripts/verify_member_policies.py "$exe" "$lab/samples"` 复验默认拒绝和两种布局下的显式策略，核对预览、落盘及跳过清单。Notepad++ 8.7.5 NSIS 保留两份时写出 248 项，跳过重复项时写出 247 项。LH7 LZH 提取 4 项，另有 2 条链接被跳过。

## ZIP 文件名编码

打开 ZIP 后按 Alt+Enter，从“信息”选择文件名编码。确认下拉选项或用方向键切换后，后台核验名称并显示预览。可以继续切换编码。默认焦点在取消按钮，按 Esc 保持原视图。核对示例后再应用。返回该层根目录时会清除搜索和选择。选 `auto` 恢复自动。选择只影响当前归档层。同一标签内刷新和历史导航会复用已核验的编码选择。替换外包后旧选择失效。只有显式保存会话才会记住编码，恢复后仍需重新读取归档。

同一份 GBK 样本在隔离 X11 桌面选择 gbk 后的实拍。旧版来自 45e5396 的 Linux 完整包，新版使用本地 GUI 构建。截图裁去地址栏。

| 环境 | 之前，需要手动预览 | 现在，选择后显示转换结果 |
| --- | --- | --- |
| 中文浅色 100% | ![中文原界面](assets/phase3d/baseline-light-zh-100.png) | ![中文预览](assets/phase3d/after-light-zh-100.png) |
| 英文深色 150% | ![英文原界面](assets/phase3d/baseline-dark-en-150.png) | ![英文预览](assets/phase3d/after-dark-en-150.png) |


```sh
taba list old.zip --encoding cp932 --json
taba extract old.zip --encoding gbk --entry 说明.txt --dest output
```

前台 list、test、extract 和 edit checkout 支持 auto、utf-8、gbk（cp936）、gb18030、cp932、cp437。自动模式沿用引擎结果，未标记名称中的单个 C1 字节可按 CP437 恢复。手动解码限普通单卷 ZIP，要求本地头和中央目录相符。UTF-8 标志或 Unicode 路径字段存在时沿用引擎解析，不强制覆盖。手动选项不能无损往返或存在危险路径、重名冲突时拒绝应用。可逆且唯一的名称可在原有可写条件下写回。编辑记录只保存该副本逐层使用的编码。重开、暂存和替换后按相同编码校验，保留原始名。同一外包的独立文档可使用不同编码连续写回。每个副本按自己的编码重开，逐层核对 ZIP 原始记录序号。即使两个显示名不同，指向同一条记录的旧副本也必须先另存。手动改变名字后仍禁用删除。选 auto 后重新评估。


## 归档内的重命名和移除

对整条链均可安全更新的普通单卷 ZIP 和非固实 7z，可以重命名文件、目录及其后代，或删除已选内容。不能把目录移入后代，不能重命名为另一个已有条目或删空包。ZIP 重命名保留原压缩数据、描述符、时间和注释。如果本地头或中央目录中有 Unicode 路径字段，先核对原始名称 CRC，再重写对应名称和 CRC。不能用手动选中的旧编码表示新名称时会拒绝。未修改条目的原始名称、元数据和解压内容在正式替换前逐一验证。

复验用 `cargo test --locked -p taba-core --test manage_archive`。覆盖同名冲突、旧快照、GBK、Unicode 路径、描述符、显式与隐式目录、嵌套层和取消。

## 创建和更新能力

运行 `taba engines --matrix --json`。新增的 `formats` 列表逐行给出读取、新建、更新、修复、写入器及参数支持。未加 `--matrix` 时仍可使用原 `rar` 和 `seven_zip` 对象。矩阵是当前已安装引擎的能力上限。对具体归档写入前，还会检查每层快照及可逆性。

| 格式 | 读取和测试 | 创建及参数 | 更新 | 修复 |
| --- | --- | --- | --- | --- |
| ZIP | 随包 SDK | 存储、Deflate、Deflate64、BZip2、LZMA、PPMd。可加密内容 | 普通单卷 | 无 |
| 7z | 随包 SDK，数字分卷从首卷打开 | 存储、LZMA2、LZMA、BZip2、PPMd。支持分卷、固实、内容和文件名加密 | 非固实普通单卷 | 无 |
| RAR、RAR5 | 随包 SDK | 通过探测的独立 RAR。版本由引擎决定，按能力启用分卷、固实、恢复记录及 REV | 无 | 依赖实际恢复材料与独立引擎 |
| TAR | 随包 SDK | 直接存储，不接受线程、密码或分卷 | 无 | 无 |
| TAR.GZ、TAR.BZ2、TAR.XZ | 先验证压缩流再读取内部 TAR | 在同卷暂存 TAR，再用对应压缩流写入。GZip 单线程，XZ 可设置字典 | 无 | 无 |
| TAR.ZST | SDK 解码与复合流检查 | 随包 SDK 没有启用 Zstandard 编码器 | 无 | 无 |

选用 `--format tar.gz` 等参数时，使用完整的组合扩展名或不写扩展名。不把目录伪装成单文件压缩流。压缩 TAR 还需要容纳未压缩 TAR 的暂存空间。加密、签名、自解压前缀、只读、分卷或元数据无法原样保留的归档不能原位更新。

压缩线程可选 1 至 32，存储模式不接受线程参数，GZip 只接受 1。线程数是上限，过小的输入不一定启用所有线程。自选字典仅限 7z 的 LZMA/LZMA2、TAR.XZ 和探测支持的 RAR。存储模式不可选。7z、XZ 从 4 KiB 开始，RAR 从 128 KiB 开始，均限 128 MiB 内的 2 次幂。小文件实际字典可缩小。压缩等级支持快速、标准、最大。RAR 额外提供最快和较好。具体文件的实际方法以重开后的信息为准。

Linux 可将具有 ELF 前缀且前 4 MiB 内有 RAR 签名的 `.sfx` 交给 SDK 试读。Windows 自解压包用 `.exe`。仅按归档解析，不执行程序。[创建自解压包的授权和部署条件](recovery.md#创建恢复材料和自解压文件)。
