#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/p2
if [[ ${1:-} == --phase26 ]]; then
    shift
    if [[ ${1:-} == --virtual-kwin ]]; then
        shift
        # 不切换宿主桌面。隔离显示启动失败时禁止回退到宿主显示。
        source scripts/kde-cleanup.sh
        session=$(mktemp -d /tmp/taba-kwin.XXXXXXXX)
        supervisor=
        trap 'taba_close_display "$supervisor" "$session" "$session/doc"' EXIT
        trap 'exit 143' TERM
        trap 'exit 130' INT
        trap 'exit 129' HUP
        log=$(mktemp "$PWD/target/p2/kwin.XXXXXXXX")
        setsid env -u DISPLAY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u DBUS_SESSION_BUS_ADDRESS \
            HOME="$session" XDG_RUNTIME_DIR="$session" XDG_CONFIG_HOME="$session/config" \
            XDG_STATE_HOME="$session/state" XDG_CACHE_HOME="$session/cache" \
            dbus-run-session -- kwin_wayland --virtual --width 1400 --height 900 \
            --no-lockscreen --socket taba-virtual >"$log" 2>&1 &
        supervisor=$!
        unset DISPLAY WAYLAND_SOCKET
        export WAYLAND_DISPLAY="$session/taba-virtual" TABA_VIRTUAL_KWIN=1
        for ((i=0;i<100;i++)); do
            [[ -S $WAYLAND_DISPLAY ]] && break
            kill -0 "$supervisor" 2>/dev/null || break
            sleep .1
        done
        [[ -S $WAYLAND_DISPLAY ]] || { printf '隔离显示启动失败，日志 %s\n' "$log" >&2; exit 1; }
        "${TABA_TEST_PYTHON:-python3}" -I scripts/release25.py --phase26 "$@"
        exit 0
    fi
    exec "${TABA_TEST_PYTHON:-python3}" -I scripts/release25.py --phase26 "$@"
fi
if [[ ${1:-} == --phase25 ]]; then
    shift
    python=${TABA_TEST_PYTHON:-python3}
    exec "$python" -I scripts/release25.py "$@"
fi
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
