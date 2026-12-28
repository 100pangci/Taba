#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
python3 -I scripts/backend.py
arch=$(uname -m)
[[ $arch == x86_64 ]] || { printf '当前许可清单仅核验了 x86_64\n' >&2; exit 1; }
mkdir -p target/p2 dist
# 仅供本地多轮验收分开保存同名候选。
dist=${TABA_DIST_DIR:-dist}
mkdir -p "$dist"
work=$(mktemp -d "$PWD/target/p2/build.XXXXXXXX")
log() {
    local file=$work/$1.log; shift
    printf '%s\n' "$file"
    "$@" >"$file" 2>&1 || { tail -60 "$file" >&2; return 1; }
}
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build"
export CXXFLAGS="${CXXFLAGS:-} -ffile-prefix-map=$HOME=/build"
# Fedora 可能只安装了带 SONAME 的 XKB 运行库，链接名仅在本次构建生效。
if [[ -f /usr/lib64/libxkbcommon-x11.so.0 && ! -e /usr/lib64/libxkbcommon-x11.so ]]; then
    ln -s /usr/lib64/libxkbcommon-x11.so.0 "$work/libxkbcommon-x11.so"
    export LIBRARY_PATH="$work${LIBRARY_PATH:+:$LIBRARY_PATH}"
fi
log workspace cargo build --locked --release --workspace
log terminal env CARGO_TARGET_DIR=target/p26-terminal cargo build --locked --release -p taba-console
log cli env CARGO_TARGET_DIR=target/p26-cli cargo build --locked --release -p taba-console --no-default-features
log tree cargo tree --locked -p taba-console -e normal
log tree-cli cargo tree --locked -p taba-console --no-default-features -e normal
if grep -E 'gpui|wayland-client|x11rb' "$work/tree.log" || grep -E 'gpui|taba-classic|ratatui|crossterm' "$work/tree-cli.log"; then exit 1; fi
mkdir "$work/notices"
cp third-party/TAFFY.txt "$work/notices/"
log notices env TABA_LINUX_NOTICES="$work/notices" python3 -I scripts/notices.py
for kind in full terminal; do
    name=$(python3 -I scripts/distribution.py --stem "$kind")
    dir=$work/$name; mkdir -p "$dir/engine"
    src=target/release
    if [[ $kind == full ]]; then install -m755 "$src/taba-desktop" "$dir/"; else src=target/p26-terminal/release; fi
    install -m755 "$src/taba" "$dir/"
    cp "$src/engine/7z.so" engine/{7z2606-src.tar.xz,COPYING.txt,License.txt,unRarLicense.txt} "$dir/engine/"
    cp -r "$work/notices" "$dir/third-party"
    cp docs/linux.md "$dir/README.md"
    (cd "$dir"; file taba* engine/7z.so; ldd taba; ldd engine/7z.so; if [[ -x taba-desktop ]]; then ldd taba-desktop; fi; sha256sum taba* engine/7z.so) >"$work/$name.elf"
    if grep 'not found' "$work/$name.elf"; then exit 1; fi
    tar -C "$work" -czf "$work/$name.tar.gz" "$name"
    mv -n "$work/$name.tar.gz" "$dist/"
    if [[ -e $work/$name.tar.gz ]]; then printf '同名包已存在，新包保留在 %s\n' "$work" >&2; exit 1; fi
    (cd "$dist"; sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")
done
