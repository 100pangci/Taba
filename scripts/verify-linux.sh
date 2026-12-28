#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/p2
log=$(mktemp -d "$PWD/target/p2/verify.XXXXXXXX")
printf '完整日志：%s\n' "$log"
check() {
    local file=$log/$1.log; shift
    "$@" >"$file" 2>&1 || { tail -40 "$file" >&2; return 1; }
}
if [[ $# == 0 ]]; then
    check fmt cargo fmt --all -- --check
    check check cargo check --locked --workspace --all-targets
    check clippy cargo clippy --locked --workspace --all-targets -- -D warnings
    check tests cargo test --locked --workspace
    check cli-tests cargo test --locked -p taba-console --no-default-features
    set -- dist/Taba-Phase2-linux-*.tar.gz
fi
for archive in "$@"; do
    if [[ $archive == *.tar.gz ]]; then
        (cd "$(dirname "$archive")"; sha256sum -c "$(basename "$archive").sha256")
        dest=$(mktemp -d "$log/中文 部署.XXXXXXXX")
        tar --no-same-owner -xzf "$archive" -C "$dest"
        exe=$dest/$(basename "$archive" .tar.gz)/taba
    else exe=$archive; fi
    env -u DISPLAY -u WAYLAND_DISPLAY python3 -I scripts/verify_linux.py "$exe" | tee "$log/$(basename "$archive").json"
done
