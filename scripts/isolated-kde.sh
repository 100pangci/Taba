#!/usr/bin/env bash
# Launch a disposable KDE compositor, bus, home and clipboard for UI acceptance.
set -euo pipefail
if [[ ${1:-} != --private-child ]]; then
    session=$(mktemp -d /tmp/taba-kde.XXXXXXXX)
    chmod 700 "$session"
    cleanup() {
        for ((i=0; i<50; ++i)); do
            mountpoint -q "$session/run/doc" || break
            sleep .1
        done
        if mountpoint -q "$session/run/doc"; then
            printf 'Private portal is still mounted. Kept %s\n' "$session" >&2
            return 1
        fi
        rm -rf --one-file-system -- "$session"
    }
    trap cleanup EXIT
    umask 077
    unset WAYLAND_DISPLAY WAYLAND_SOCKET DISPLAY XAUTHORITY DBUS_SESSION_BUS_ADDRESS
    unset SESSION_MANAGER KDE_FULL_SESSION KDE_SESSION_VERSION XDG_ACTIVATION_TOKEN
    export HOME="$session" XDG_CONFIG_HOME="$session/config" XDG_DATA_HOME="$session/data"
    export XDG_RUNTIME_DIR="$session/run" XDG_CACHE_HOME="$session/cache" XDG_STATE_HOME="$session/state"
    export XDG_CURRENT_DESKTOP=KDE XDG_SESSION_DESKTOP=KDE XDG_SESSION_TYPE=wayland
    export GTK_USE_PORTAL=0 QT_NO_GLIB=0
    mkdir "$XDG_CONFIG_HOME" "$XDG_RUNTIME_DIR" "$XDG_CACHE_HOME" "$XDG_STATE_HOME" "$XDG_DATA_HOME"
    dbus-run-session -- bash "$0" --private-child "$@"
    exit
fi
shift
[[ ${HOME:-} == /tmp/taba-kde.???????? && $XDG_RUNTIME_DIR == "$HOME/run" ]] || exit 1
setsid kwin_wayland --virtual --width 1600 --height 1000 --no-lockscreen --socket taba-virtual >"$HOME/kwin.log" 2>&1 &
compositor=$!
shutdown_compositor() {
    kill -TERM -- "-$compositor" 2>/dev/null || true
    wait "$compositor" 2>/dev/null || true
}
trap shutdown_compositor EXIT
export WAYLAND_DISPLAY="$XDG_RUNTIME_DIR/taba-virtual" TABA_VIRTUAL_KWIN=1
for ((i=0;i<100;i++)); do
    [[ ! -S $WAYLAND_DISPLAY ]] || break
    kill -0 "$compositor" || break
    sleep .1
done
[[ -S $WAYLAND_DISPLAY ]] || { echo 'Private display did not start' >&2; exit 1; }
dbus-update-activation-environment WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE
"$@"
