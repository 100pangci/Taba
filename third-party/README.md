# Taba 第三方组件

本目录说明依赖的出处和条款。Taba 自有代码与原创图标的许可尚未指定。保留上游各自的声明与许可。

- `cargo-licenses.tsv` 列出具体包名、锁定版本、上游声明的 SPDX、使用入口或仅测试标识、仓库、版本下载地址、原始 crate 的 SHA-256、声明正文编号。用编号在 `cargo-notices.txt` 查找原文。`scripts/notices.py` 根据 `Cargo.lock`、当前目标的 `cargo metadata` 和两个应用的 `cargo tree -e normal,build` 生成，构建时用到的工具也列入。清单中的间接依赖并非都链接在成品中。
- [GPUI](https://gpui.rs/) 与 [GPUI Kit](https://github.com/longbridge/gpui-kit) 用于桌面。[Ratatui](https://ratatui.rs/) 和 [Crossterm](https://github.com/crossterm-rs/crossterm) 用于全屏终端。[Clap](https://github.com/clap-rs/clap) 处理命令行。组件资源中的 Lucide 声明见清单。
- Taba 程序图标由项目自行绘制。桌面操作图标来自 [Microsoft Fluent UI System Icons](https://github.com/microsoft/fluentui-system-icons/tree/acc9fdaa5aa29883ff9acf9b5c944c18d2eb7331)，遵循 [MIT 许可](FLUENT-ICONS.txt)。源码仓库的 `crates/taba-desktop/resources/fluent/manifest.json` 记录上游路径、提交和每个文件的 SHA-256。
- `option-ext-0.2.0.crate` 是 [option-ext 0.2.0](https://crates.io/crates/option-ext/0.2.0) 的未修改源码包，适用 MPL-2.0。`TAFFY.txt` 来自 [对应上游修订](https://github.com/DioxusLabs/taffy/blob/d0ab9cf7344d702d2d24774d31e5237bde989c14/LICENSE)。rust-i18n 子包共用同版本项目许可。seahash 的发布清单声明 MIT，未附独立正文，清单保留作者信息并补入 MIT 通用许可文本。未附 Apache 通用正文的相关包补入 Apache-2.0 文本。
- `rust/` 保留 Rust 1.101.0 Windows MSVC 工具链所附的`rust/COPYRIGHT-library.html`及许可文本，见 [Rust 项目](https://github.com/rust-lang/rust)。应用使用静态 MSVC 运行库。系统 DLL 和显卡驱动由 Windows 环境提供。
- 7-Zip 原始许可、解码限制与对应源码在 [engine 目录](../engine/README.md)。
- 仓库里的 RAR 格式样本来自 libarchive v3.8.4 的测试套件，来源与声明放在样本旁。样本和测试脚本不装入便携 ZIP。

测试环境另用 PowerShell 7、Python 3.11 及 [pywinpty 3.1.2](https://pypi.org/project/pywinpty/3.1.2/)（MIT）、[pyte 0.8.2](https://pypi.org/project/pyte/0.8.2/)（LGPLv3）、[wcwidth 0.9.6](https://pypi.org/project/wcwidth/0.9.6/)（MIT）。这些 Python 包只在开发机上驱动本项目的隔离伪终端与解析输出。便携用户不需要安装。
