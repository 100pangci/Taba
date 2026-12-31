# RAR 修复与恢复卷

在磁盘列表中选中一个数据卷或 REV，打开工具菜单的「修复 RAR」。扫描在后台进行。可以修改目标或按 Esc 取消。检查完成后核对缺失、损坏、可用和不可用的卷、所需空间和目标。扫描期间手工填写的目标不会被覆盖。

```sh
taba repair damaged.rar --output checked.rar
taba repair set.part01.rev --plan --json
taba repair set.part01.rev --output set.part02.rar
taba repair set.part03.rar --group --output recovered
```

单卷修复生成新的 RAR 文件。仅缺一卷时可按原名另存。损坏卷或多缺卷默认输出所有数据卷到全新目录。使用 `--group` 可要求单缺卷也生成完整新目录。没有合并已有目录、覆盖输入或替换多个目标的选项。交付前失败或取消不会发布部分卷组。命令行的 `--plan` 只读，不执行恢复。计划反映扫描时的情况，执行命令会重新检查。

## 整组验证

- 需要独立安装的 RARLAB rar 或 Rar.exe。探测使用真实的小卷组，分别重建一卷与两卷，再对照原始字节并用内置引擎测试。探测成功不保证任意样本能恢复。
- RAR5 支持 `partN.rar` 与 `partN.rev`。核对 REV v1 卷头、顺序、恢复数据 CRC 及整张数据卷长度和 CRC 表。只将核对通过的成员复制到暂存区，修复后逐卷再比对。大小写无关的同名别名、重复卷号、混组和不一致的编号会被拒绝。
- RAR3 支持 `.rar/.r00/.r01` 与 `partN.rar` 的实测样本。需要可验证的主头、带卷号和数据 CRC 的结束块，以及带校验尾的 REV。交付前在另一份私有副本上重建恢复材料，与每个有效 REV 逐字节比对。更早的卷尾、加密卷和无法确认成员的集合不在支持范围内。
- 检查引擎输出集合，独立打开、校验清单和测试全组，重新核对来源与引擎，再发布。临时空间包括副本和重建结果，旧式 REV 还要预留第二份卷组。Linux 在目标文件系统内执行禁止覆盖的目录改名，Windows 使用禁止覆盖的 MoveFileExW。掉电或强制终止可能留下带提示文件的私有暂存目录，勿将其当成恢复结果。

## 可复验样本

运行 `python3 -I scripts/verify_repair.py /path/to/taba` 和 `python3 -I scripts/verify_recovery.py /path/to/taba`。后者以安装的 rar 生成 12 个数据卷和 3 个恢复卷，逐卷比较 SHA-256，再实际提取、比对内容。传入第三个命令参数作为[固定版本的 rarfile 测试文件目录](https://github.com/markokr/rarfile/tree/d2f7df6fc843dae356fd6b0a85971dc36fd6e757/test/files)，还会核对脚本中固定的六个摘要，并为 `rar3-old` 和 `rar3-vols` 两组生成真实恢复卷。未传入该目录时输出没有 `rar3` 字段。

## 抢救可读文件

在磁盘上选中 RAR 数据卷或单卷 RAR，使用工具菜单或右键的「抢救可读文件」，也可以按 Alt+S。修复失败后可在原表单主动转入抢救。脚本使用 `taba repair damaged.rar --salvage --output readable --json`。加密包可用 `--password-stdin` 向内置解码器供密，不向外部 RAR 传参。

这个命令只读首卷起的连续部分。缺首卷或连清单也无法解析时会报错。只放行普通文件，逐个检查安全相对路径、名称冲突、准确大小、解码结果及整份文件的 CRC，再计算 SHA-256。目录按已通过的文件建立。跨卷残片、缺少有效 CRC 的文件、链接和重名项不会交付。加密 RAR5 可能不给出可独立验证的 CRC。

抢救返回部分成功（退出码 4），不会把原包标为已修复。JSON 的 `data.salvage` 给出已识别的条目索引、路径、状态、原因 ID 和成功项摘要。状态包括 `verified`、`failed`、`skipped` 和 `unverified`。没有成功项就不创建结果目录。已有目标、取消、口令错误或源变化会中止操作。用 `scripts/verify_salvage.py` 以及两套界面脚本的 `salvage`、`recovery-multiple` 场景复验。

## 创建恢复材料和自解压文件

独立安装官方 RAR 后使用 `taba engines --matrix --json` 查看探测结果。程序读取版本、参数和功能试验结果，不能据此证明发行签名。Taba 不分发 RAR 可执行文件、注册凭据或 SFX 模块。Linux 的口令通过独立通道提供，Windows 外部引擎的口令通道保持禁用。需加密时可改用内置 7z。

```sh
taba create 备份.rar 素材 --volume-size 128MiB --recovery-percent 5 --recovery-volumes 2 --test-after --json
taba repair 备份.part1.rev --plan --json
```

恢复记录百分比为 1 至 100，选用时随数据卷写入。REV 需启用分卷，数量 1 至 4095，实际还受编码器、数据卷数量和材料限制。请按创建报告中的实际文件名定位第一卷。小输入不一定产生多个数据卷。核对交付清单和各卷，不能以单一文件存在判定交付成功。失败时保留源文件，并按报告处理已交付部分。Linux 可用 `python3 -I scripts/verify_rar_volumes.py 程序` 对带分卷和 REV 功能的 RAR 试用安装做合成验收，包含缺卷、损坏、材料不足和拒绝生成试用版 SFX。脚本用已安装的 rar 独立解出并比对正文。

创建自解压文件需要遵守 [WinRAR 许可协议](https://www.win-rar.com/winrarlicense.html?L=62)。仅在本机引擎明确报告注册、具备自解压参数和兼容的 `default.sfx`，且合成文件生成与读回均通过时提供。试用版或注册状态不明时返回原因，可改建普通 RAR。使用 `--sfx` 逐次选择，不与分卷组合，不存入预设。Linux 输出 `.sfx`，Windows 输出 `.exe`，只在对应平台使用。程序仅测试其中的归档，不运行自解压代码。
