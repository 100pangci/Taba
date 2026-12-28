#!/usr/bin/env bash
# 只运行隔离的回环测试实例，不使用个人 SSH 配置、凭据或现有服务。
set -euo pipefail
cd "$(dirname "$0")/.."
exec python3 -I scripts/ssh_linux.py "${1:-target/release/taba}"
