# TUI 维护说明

TUI 通过 `tui::run(&Path) -> io::Result<()>` 接入，继续使用 Classic 的 `Ui`、`Scene` 和 `Editor`。窄布局与菜单滚动由共享的 Classic 场景处理。

## 空闲与输入

- 空闲时输入线程每次最多等待 125 ms，与界面轮询间隔一致。加载与任务执行仍分别使用 12 ms 和 65 ms 的界面轮询。
- 只有控制器报告变化或终端尺寸变化时才绘制，空闲超时不会主动重绘。
- 编辑器接管终端前暂停读取并清空旧输入，满载的 64 项队列也可以交接。读取器释放后会请求线程停止，并在轮询返回后再次检查停止状态。

## 终端恢复

恢复器保存进入会话之前的 raw mode 状态。进入和退出可以重复调用，初始化过程中写入失败时仍会尝试恢复。会话退出或发生 panic 时，在 Classic 控制器等待后台清理之前恢复终端。Windows 同时保留原有控制台模式。

Unix 输入读取使用独立线程，以免终端挂断导致 Crossterm 内部读取无法返回时阻塞界面恢复。停止请求无法中断已经卡住的底层读取，因此不通过无限等待线程退出阻塞恢复流程。

## 字符渲染

裁剪、居中、编辑框滚动和光标定位按字素簇与显示单元计算。覆盖层边界碰到宽字符的一部分时，清除原字符占用的完整单元，避免原字符隐藏新文字。保留宽字符续格标记，保证后续窄字符和空白能够清除残影。具体显示宽度仍取决于终端与 `unicode-width` 使用相同的宽度约定。

## 回归

在独立且权限为 0700 的 `XDG_RUNTIME_DIR` 下执行，配置、缓存、数据和状态目录也应指向本轮私有测试目录。

```sh
export PATH="$HOME/.cargo/bin:$PATH" CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=2
cargo test --locked --offline -p taba-console --bin taba tui:: -- --nocapture
rustfmt --edition 2024 --config skip_children=true crates/taba-console/src/tui/mod.rs crates/taba-console/src/tui/input.rs crates/taba-console/src/tui/view.rs
```

Linux 终端恢复测试默认忽略，必须使用独立 PTY，不能在用户终端中直接运行。将测试可执行文件的过滤条件设为 `tui::console_scope_`，加上 `--ignored --nocapture --test-threads=1`，并检查测试前后 PTY 的 `termios` 完全一致。覆盖错误、panic、原有 raw mode 以及控制器清理顺序。Windows 的控制台恢复仍需通过独立 ConPTY 验证。

测试只创建临时合成数据，输入回归不再创建仓库中的 `qa` 目录。
