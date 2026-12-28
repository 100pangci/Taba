# 读取测试样本

从 [libarchive v3.8.4 的测试树](https://github.com/libarchive/libarchive/tree/v3.8.4/libarchive/test) 获取下列各文件同名的 `.rar.uu`，依次用 Python `binascii.a2b_uu` 解码数据行得到原始 RAR。没有重打包、改名伪装或运行内容。只用于隔离读取、测试和选择提取，不分发进产品 ZIP。

本目录保留上游 COPYING 以及 [RAR 测试](https://github.com/libarchive/libarchive/blob/v3.8.4/libarchive/test/test_read_format_rar.c) 和 [RAR5 测试](https://github.com/libarchive/libarchive/blob/v3.8.4/libarchive/test/test_read_format_rar5.c) 的原始声明。复现见 `tests/driver.rs` 和 `scripts/check_files.py`。

| 样本 | 校验条目 | 原始二进制 SHA-256 |
| --- | --- | --- |
| [test_read_format_rar_subblock.rar](https://github.com/libarchive/libarchive/blob/v3.8.4/libarchive/test/test_read_format_rar_subblock.rar.uu) | test.txt | `e871277670529329cc2c06f178ced453c560d03fd26c76614f42ef9c06b50af0` |
| [test_read_format_rar_windows.rar](https://github.com/libarchive/libarchive/blob/v3.8.4/libarchive/test/test_read_format_rar_windows.rar.uu) | testdir/test.txt | `8d689455e9ecd92c19426604e2360b5ef8eb023890fe46aabbe2864260b70fc9` |
| [test_read_format_rar5_stored.rar](https://github.com/libarchive/libarchive/blob/v3.8.4/libarchive/test/test_read_format_rar5_stored.rar.uu) | helloworld.txt | `35d75e315d164d2e329afc28f7d844f013271b4fcffd4ddd78efcdd114a383a7` |
| [test_read_format_rar5_compressed.rar](https://github.com/libarchive/libarchive/blob/v3.8.4/libarchive/test/test_read_format_rar5_compressed.rar.uu) | test.bin | `68f9d7e2662cd5bc5607ba9c6bf1edbf121cf3b08011a7d8643091791750a7c8` |

