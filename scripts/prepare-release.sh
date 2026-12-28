#!/usr/bin/env bash
set -euo pipefail
[[ "$TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z]+([.-][0-9A-Za-z]+)*)?$ ]] || exit 1
gh run download "$RUN_ID" -n "Taba-windows-x64-$TARGET" -D packages
gh run download "$RUN_ID" -n "Taba-linux-x86_64-$TARGET" -D packages
mkdir out
stage() {
  local src=$1 dst="Taba-$TAG-$2" expected
  expected=$(awk 'NR==1 {print $1}' "packages/$src.sha256")
  [[ "$expected" =~ ^[A-Fa-f0-9]{64}$ ]]
  printf '%s  %s\n' "$expected" "packages/$src" | sha256sum -c -
  case "$src" in
    *.zip) unzip -tq "packages/$src" ;;
    *.tar.gz) tar -tzf "packages/$src" >/dev/null ;;
  esac
  mv "packages/$src" "out/$dst"
  (cd out && sha256sum "$dst" > "$dst.sha256")
}
stage Taba-Phase1-windows-x64.zip windows-x64.zip
stage Taba-Phase2.6-linux-x86_64.tar.gz linux-x86_64.tar.gz
stage Taba-Phase2.6-linux-x86_64-terminal.tar.gz linux-x86_64-terminal.tar.gz
stage Taba-cli-linux-x86_64.tar.gz linux-x86_64-cli.tar.gz
(cd out && sha256sum -c -- *.sha256)
cat > notes.md <<'EOF'
下载适合你系统的压缩包，完整解压并保留 `engine` 和 `third-party` 目录。

| 系统与版本 | 文件名后缀 | 启动方式 |
| --- | --- | --- |
| Windows x64 便携版 | `windows-x64.zip` | 双击 `taba-desktop.exe`，或在终端运行 `.\taba.exe` |
| Linux x86_64 完整版 | `linux-x86_64.tar.gz` | `./taba-desktop .` 或 `./taba` |
| Linux x86_64 终端版 | `linux-x86_64-terminal.tar.gz` | `./taba`，适合 SSH，含 TUI 与 CLI |
| Linux x86_64 精简命令行版 | `linux-x86_64-cli.tar.gz` | `./taba --help`，仅 CLI |

F2 建包、F6 解压、F7 测试、F8 查看任务。Windows 版 RAR 只读，Linux 创建 RAR 需另装兼容的官方 rar。

每份压缩包均附同名 `.sha256` 校验文件。欢迎反馈操作步骤、预期和实际结果。
EOF
