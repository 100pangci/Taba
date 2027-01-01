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
log workspace cargo build --locked --release --workspace --features taba-console/gui
log tree-full cargo tree --locked -p taba-console --features gui -e normal
if ! grep -qE 'gpui' "$work/tree-full.log"; then printf '完整包缺少桌面依赖\n' >&2; exit 1; fi
python3 -I scripts/feature_gate.py target/release/taba --variant full
# 完整包还要核对分派、脱敏与终端恢复。
log launch-full python3 -I scripts/launch_linux.py target/release/taba
mkdir "$work/notices"
cp third-party/TAFFY.txt third-party/FLUENT-ICONS.txt "$work/notices/"
log notices env TABA_LINUX_NOTICES="$work/notices" python3 -I scripts/notices.py
package() {
    local kind=$1 src=$2 dist=$3 name dir
    mkdir -p "$dist"
    name=$(python3 -I scripts/distribution.py --stem "$kind")
    dir=$work/$name; mkdir -p "$dir/engine"
    install -m755 "$src/taba" "$dir/"
    cp "$src/engine/7z.so" engine/{7z2606-src.tar.xz,linux-time.inc,COPYING.txt,License.txt,unRarLicense.txt} "$dir/engine/"
    cp -r "$work/notices" "$dir/third-party"
    cp docs/linux.md "$dir/README.md"
    if [[ $kind == full ]]; then
        mkdir "$dir/docs"
        cp docs/{integration,appearance,manual,container-formats,recovery,preview,linux,parity}.md "$dir/docs/"
        cp -r docs/assets "$dir/docs/"
    fi
    (cd "$dir"; file taba engine/7z.so; ldd taba; ldd engine/7z.so; sha256sum taba engine/7z.so) >"$work/$name.elf"
    if grep 'not found' "$work/$name.elf"; then exit 1; fi
    tar -C "$work" -czf "$work/$name.tar.gz" "$name"
    mv -n "$work/$name.tar.gz" "$dist/"
    if [[ -e $work/$name.tar.gz ]]; then printf '同名包已存在，新包保留在 %s\n' "$work" >&2; exit 1; fi
    (cd "$dist"; sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")
}
package full target/release "$dist"
variants=$(python3 -I scripts/distribution.py --headless)
for kind in $variants; do
    flags=()
    forbidden='gpui|wayland-client|x11rb'
    if [[ $kind == cli ]]; then
        flags+=(--no-default-features)
        forbidden+='|taba-classic|ratatui|crossterm'
    fi
    src=target/headless-$kind
    log "$kind" cargo build --locked --release --target-dir "$src" -p taba-console "${flags[@]}"
    log "tree-$kind" cargo tree --locked -p taba-console -e normal "${flags[@]}"
    if grep -E "$forbidden" "$work/tree-$kind.log"; then exit 1; fi
    python3 -I scripts/feature_gate.py "$src/release/taba" --variant "$kind"
    package "$kind" "$src/release" "$dist/headless"
    name=$(python3 -I scripts/distribution.py --stem "$kind")
    if grep -Ei 'lib(xcb|xkbcommon|X11|wayland)' "$work/$name.elf"; then exit 1; fi
    log "appearance-$kind" python3 -I scripts/verify_appearance.py --cli-only "$work/$name/taba" "$work/appearance-$kind"
    log "compound-$kind" python3 -I scripts/verify_compound.py "$work/$name/taba"
done
