# Taba 使用的 7-Zip 引擎

Taba 动态加载 `engine/7z.dll`，Windows x64，版本 26.06。7-Zip © 1999–2026 Igor Pavlov。发行包保留从官方发布包原样提取的完整 DLL 和对应源码。用户可以在退出程序后替换为自行构建的兼容 DLL。请先在隔离目录验证版本和数据，再用于真实文件。

Linux x86_64 构建 `engine/7z.so`。Taba 在解包到构建目录后，用 [linux-time.inc](linux-time.inc) 替换 `CPP/Common/MyWindows.cpp` 的整个 `TIME_GetBias()` 函数。并发打开 ZIP 时，`localtime_r` 和 `gmtime_r` 各用自己的缓冲区。应用于 Format7zF 动态库和本地 SDK 桥接层，原始源码包、Windows DLL 及其固定摘要不变。重建步骤见 [Linux 手册](../docs/linux.md)。Linux 发行包包含这份修改源码和原包。

- [官方发布与源码](https://github.com/ip7z/7zip/releases/tag/26.06) · [官方下载入口](https://www.7-zip.org/download.html) · [许可说明](https://www.7-zip.org/license.txt)
- `7z.dll` 与 `License.txt` 来自 `7z2606-x64.exe`。开发脚本用系统 tar 解包，未运行安装程序。
- `7z2606-src.tar.xz` 是同一版本的完整原始源码，包含构建说明、接口头文件与源文件的具体许可。`COPYING.txt` 与 `unRarLicense.txt` 来自源码包的 DOC 目录。
- 大部分代码适用 GNU LGPL 2.1 或更高版本，部分适用附带 unRAR 限制的 LGPL，另有 BSD 2-Clause 与 BSD 3-Clause 代码。请保留本目录的原始声明和源码。受 unRAR 限制的解码代码不可用于开发兼容 RAR 的压缩器。Taba 只读取 RAR 和 RAR5。
- Taba 源码的 `scripts/backend.ps1` 可重新获取同版组件。`scripts/common.ps1` 在编译、打包、验收时核对全部五个上游文件。修改引擎时，维护者需同步测试并更新这些固定摘要。

| 文件 | SHA-256 |
| --- | --- |
| `7z2606-x64.exe`（仅用于提取） | `9b697f65ecc2d9b0152f5ee96d72dde522a7827690349d9307935dacf40f42ec` |
| `7z.dll` | `500db9eb17f3c21b729ba41dd02ecfe1823da05028c7e4ba129084cc74cc364e` |
| `7z2606-src.tar.xz` | `a4e374c8f864f51df48c2cfd0e1413ec3b2ea030deae852d6a655402ebb61ac4` |

Taba 通过 SDK 的内存回调传递口令，直接传递路径和条目序号。运行时没有 7z.exe、RAR 写入程序或后台服务。
