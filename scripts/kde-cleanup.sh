# Sourced by the two Linux acceptance launchers. Only the private bus and
# desktop are started with setsid. Never signal the caller's process group.
taba_close_display() {
    local leader=$1 session=$2 portal=$3 i
    [[ $session == /tmp/taba-kwin.???????? || $session == /tmp/taba-kde.???????? ]] || return 1
    if [[ -n $leader ]] && kill -0 "$leader" 2>/dev/null; then
        kill -TERM -- "-$leader" 2>/dev/null || kill -TERM "$leader" 2>/dev/null || true
        wait "$leader" 2>/dev/null || true
    fi
    # dbus-run-session can exit before KWin saves its output configuration
    # or dconf closes its database. Removing the home too soon recreates it.
    for ((i=0; i<100; ++i)); do
        if [[ -n $leader ]] && kill -0 -- "-$leader" 2>/dev/null; then
            sleep .1
        elif mountpoint -q "$portal"; then
            sleep .1
        else
            rm -rf --one-file-system -- "$session"
            return
        fi
    done
    printf 'Private display still in use. Kept the test directory.\n' >&2
    return 1
}
