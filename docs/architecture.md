# Taba 架构与维护入口

```text
taba-desktop.exe    → taba-desktop (GPUI, gpui-component) → taba-classic ┐
taba.exe tui        → taba-console::tui (Ratatui, Crossterm) ────────────┤
taba.exe <command>  → taba-console::cli (Clap) ──────────────────────────┴→ taba-core → 7z.dll
```

四个 Cargo 包，三个入口。`taba-classic` 是两个前端共享的 Rust 交互控制器。每个窗口自己持有一个 `Ui`。控制器不依赖窗口、终端和命令行框架。`taba-core` 不接收键盘事件，不弹窗、不打印。独立 CLI 关闭默认特性后同时去掉 Classic、Ratatui 和 Crossterm。两个可执行文件各自加载同目录下的 `engine/7z.dll`，不互相启动。没有进程间服务。

## 从两次勾选到文件提交

1. 桌面将 GPUI 事件转换为 `Pointer` 或逻辑键，终端将 Crossterm 事件及 Windows 控制台记录交给相同控制器。`scene.rs` 只构造可见行、菜单与顶层弹窗的布局和命中区。GPUI 使用逻辑像素，Ratatui 使用显示单元。按下和释放必须命中同一控件。重排、换页或切换弹窗会使旧捕获失效。
2. 核心 `nav.rs` 将磁盘 `PathBuf`、包内目录起点和筛选状态分开。`Catalog` 补出隐式目录，`View` 按当前目录、过滤、排序建立行顺序和 ID 到位置的映射。光标、标记集合、锚点、滚动位置按目录保存。标记保存完整相对标识，SDK 输出还带原始条目序号。切目录时复用包索引。搜寻和加载使用独立专属接收端，新请求放弃旧接收端。
3. `command.rs` 是命令名称、按键及可用性入口。`form.rs` 管理输入和模态栈。`actions.rs`、`interaction.rs` 与 `request.rs` 共用校验及默认值。`Browser::selection` 把两个标记转换成 `base = Drivers/x64` 与 `entries = [打印机.cat, 打印机.inf]`。CLI 从参数直接构造同一请求。`Ui::review` 对外只保留可核对的非口令字段。
4. `nav.rs` 快照显式勾选的完整 ID。全选未过滤的包根或只含文件的列表可直接从已验证的索引计算预览。其他范围通过 `extract.rs` 的路径映射生成示例，大包在工作线程核对。表单持有自己的接收端，切换范围或关闭时取消旧计算，预览未完成时禁止提交。执行时按原快照重新生成提交清单。校验起点、全名、唯一性、父子去重、目标边界及已存在对象。路径和策略在核心解释。两个前端只收集输入。`paths.rs` 封装 Windows 重解析点、设备名、路径等价、文件身份、目录句柄和空间检查。
5. `engine.rs` 用绝对路径加载后端。`seven.cpp` 是 SDK 接口适配层，提供带长度的输入输出流、密码回调、进度回调、分卷串联及按序号提取。SDK 只能向本任务暂存区的数字文件输出，包内名称不传给系统创建文件。校验成功后按批准的相对映射落盘。新文件拒绝替换，授权覆盖使用同卷 `ReplaceFileW` 和恢复副本，再核对替换前文件身份。临时数据校验完成后，重新检查全批目标，再按文件核对和提交。发生中途失败时按实际提交情况返回 `Report`。`created_parents` 单列已新建的隐式目录，不改变 `completed` 的条目语义。跳过决策在后续冲突中取消或暂存失败时仍保留。
6. `jobs.rs` 将阶段、冲突、密码和终态送回窗口。`task.rs` 中的任务 ID 由进程 ID 与递增序号组成，在进程存活期间区分并发任务。工作线程或 SDK 到达检查点后才确认暂停，条件变量负责唤醒，暂停和等用户输入的时间不计入工作时间。用已知计数估算速度和剩余时间，不能可靠计算的阶段不报百分比。

## 几项操作决定

- 一次只进行一个前台文件任务。用户可以收起进度继续浏览，查询与导航有自己的取消信号。程序退出时唤醒并等待仍在运行的任务。终端退出由作用域清理原始模式、备用屏幕、鼠标、括号粘贴、光标与 Windows 输入输出模式。
- 选择优先于光标。解压未勾选时先显示当前范围。过滤中的全选只取当前结果。显式勾选目录代表递归包含后代。删除只能用两次确认过的非空标记，拒绝清空包。当前目录、整包和当前项不互相隐式替代。
- 创建目标和分卷名在工作线程预检与提交时分别核对。未交付的重名请求返回同一份来源与表单，保留已输入的压缩选项。删除的递归清单也在工作线程生成，确认、提交或取消沿用预检的任务 ID。取消与回调相遇时，不重新打开已经取消的确认窗口。
- `stage.rs` 使用平坦的专用暂存目录。Rust 和 SDK 在独占创建时登记卷号和文件 ID，交付前复核身份、长度与时间。清理通过同一个句柄核对并标记文件删除，只移除已空的目录。保留陌生项和待恢复副本，返回位置及已完成清单。识别暂存标记只用于提示和防止误打包，不能作为删除授权。参阅 [GetFileInformationByHandle](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfileinformationbyhandle)、[SetFileInformationByHandle](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle) 与 [ReplaceFileW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew)。
- Windows 的 `taba-console/src/close.rs` 用[控制台回调](https://learn.microsoft.com/en-us/windows/console/handlerroutine)通知宿主即将消失。回调只设原子标志并限时等待。TUI 退出事件循环后唤醒并回收工作线程，CLI 在任务检查点读取标志。进程被强杀或系统提前超时仍可能无法清理。
- 地址历史保存本次访问的最近 32 个不同位置，排除当前位置和搜索条件。仅使用成功进入过的完整地址，显示时按字素簇缩短长路径。选择记录先填入地址栏，确认后导航。离开程序后只保留桌面启动所需的普通目录。刷新或沿历史返回时，如果包内目录已不存在，按新索引回到仍存在的最近上级，同时去掉无效记录。手动输入的无效地址不会触发此回退。
- 两个前端各自把可见表面尺寸与指针事件交给 Classic。帮助页统计本次按下、松开、双击、拖动、滚轮和尺寸变化。计数没有输入文字、按键或指针轨迹，不写入文件。布局变化会释放旧捕获。滚轮只处理当前下拉层或弹窗内容矩形。
- F8 历史只存内存，可核对最近 20 条任务。部分交付后请求退出会先展示实际清单，待选择返回列表或确认退出。便携偏好每次只写入当前操作的组别，重读其他组别，复用同卷暂存、文件身份核对与安全替换。配置损坏时保留原文件。
- `create.rs` 保留所有顶层来源及空目录，拒绝递归收入自身、链接和重名。缺失的输出目录在最后提交才创建，暂存使用最近的现有父目录。磁盘容量错误面向用户指定的输出位置，需保留的恢复目录另行说明。字典设置传给 LZMA2，读取实际方法。7z 先完成整包，再按字节切卷，串联重新列举、测试，首卷最后交付。逐个输入在建索引和实际读取时核对卷号、文件 ID、长度与修改时间。对同一卷组名持有发布锁。多文件写入可能部分完成，结果与失败清单可同时存在。
- `paths.rs` 在同一打开句柄上获取身份和元数据。Windows 可以提供独立的元数据变更时间。文件系统支持时，使用 [GetFileInformationByHandleEx](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getfileinformationbyhandleex) 读取 [FILE_BASIC_INFO 的 ChangeTime](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_basic_info)，补充文件身份、长度和普通修改时间检查。它能识别本机 NTFS 上等长改写后恢复修改时间的情况。元数据不提供内容完整性保证。
- `modify.rs` 在同卷副本按保留序号更新。最后一次读取原件 SHA-256 的句柄禁止原地写入，保留到安全替换之后。对比保留路径、内容哈希、校验码与可用元数据，验证新包及原件未变后替换。不能确定无损保留时失败。该方案需要额外空间，尤其是删除大型固实包时。
- `preview.rs` 只读受限文本，替换控制字符，不使用外部查看器。口令通过内存传递，交互表单与工作请求按生命周期销毁，配置只保存非口令偏好。用户主动暂显时应避开录屏。
- CLI 直接序列化已校验的索引和写入清单，使用固定大小的输出缓冲区。脚本明确选择覆盖即授权。交互端不允许把覆盖保存为默认策略，针对本次操作选择批量覆盖后仍要再确认一次。
- Windows 配置放在可执行文件旁。程序走绝对引擎路径并限制加载搜索范围。构建使用项目固定的 Rust MSVC 版本，SDK 头文件从随包原始源码提取，C++ 仅负责引擎接口。

## 扩展位置

| 任务 | 改动入口 | 回归重点 |
| --- | --- | --- |
| 增加格式或替换引擎 | 核心 model 的能力表、engine、seven.cpp 与 build.rs | 条目 ID、原始名称、空目录、危险条目、真实测试、等待与取消 |
| 增加命令或字段 | classic 的 command、actions、form、request、interaction、jobs 和 scene | 两种布局、两种输入、禁用原因、脱敏请求、实际输出，更新 scripts/parity.py |
| 增加界面 | 复用 Browser、Ui 及命令请求，适配绘制、输入与目录选择 | 顶层焦点、捕获、宽字符、快捷键、目录记忆和任务退出 |
| 移植系统 | paths 的文件身份与安全替换、引擎加载、desktop/dialog、console/tui/windows、构建资源 | 先验证目标文件系统与真实终端，保留同一份哈希和异常清单 |
| 改 CLI | console/src/cli.rs 和 main.rs | 三份 JSON 样例、无默认特性构建、stdout 与退出码、迁移记录 |

现有移植范围为 Windows x64。Linux、SSH、macOS 尚无同等的后端和文件提交验证。工程没有为这些系统伪造可用的引擎。

