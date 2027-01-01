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
if [[ -f /usr/lib64/libxkbcommon-x11.so.0 && ! -e /usr/lib64/libxkbcommon-x11.so ]]; then
    ln -s /usr/lib64/libxkbcommon-x11.so.0 "$log/libxkbcommon-x11.so"
    export LIBRARY_PATH="$log${LIBRARY_PATH:+:$LIBRARY_PATH}"
fi
if [[ $# == 0 ]]; then
    python3 -I scripts/backend.py
    check fmt cargo fmt --all -- --check
    check check cargo check --locked --workspace --all-targets
    check clippy cargo clippy --locked --workspace --all-targets -- -D warnings
    check tests cargo test --locked --workspace
    check cli-tests cargo test --locked -p taba-console --no-default-features
    full=$(python3 -I scripts/distribution.py --stem full)
    set -- "${TABA_DIST_DIR:-dist}/$full.tar.gz"
fi
for archive in "$@"; do
    if [[ $archive == *.tar.gz ]]; then
        (cd "$(dirname "$archive")"; sha256sum -c "$(basename "$archive").sha256")
        dest=$(mktemp -d "$log/中文 部署.XXXXXXXX")
        tar --no-same-owner -xzf "$archive" -C "$dest"
        exe=$dest/$(basename "$archive" .tar.gz)/taba
    else exe=$archive; fi
    python3 -I scripts/feature_gate.py "$exe" --variant full
    env -u DISPLAY -u WAYLAND_DISPLAY python3 -I scripts/verify_linux.py "$exe" | tee "$log/$(basename "$archive").json"
done
