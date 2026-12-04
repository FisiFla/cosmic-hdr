#!/bin/bash
# usage: nested-run.sh <compositor binary> <client command...>
#
# Starts a nested (winit) compositor and runs the client against it, without
# touching the live session: private D-Bus, private config/state/cache, and a
# no-op `systemctl` (cosmic-comp runs `systemctl --user import-environment
# WAYLAND_DISPLAY` on startup, which would point the session's services at
# the test compositor).
#
# The compositor log goes to work/nested/comp.log, at RUST_LOG level `info`
# unless set. NESTED_TIMEOUT (seconds,
# default 60) bounds the whole run; NESTED_SETTLE (default 2) is the wait
# between the socket appearing and the client starting.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
S="$ROOT/work/nested"
mkdir -p "$S/bin" "$S/config" "$S/state" "$S/cache"
printf '#!/bin/sh\nexit 0\n' > "$S/bin/systemctl"
chmod +x "$S/bin/systemctl"
BIN="$1"; shift
: > "$S/comp.log"
env PATH="$S/bin:$PATH" XDG_CONFIG_HOME="$S/config" XDG_STATE_HOME="$S/state" \
    XDG_CACHE_HOME="$S/cache" COSMIC_BACKEND=winit RUST_LOG="${RUST_LOG:-info}" \
    dbus-run-session -- timeout "${NESTED_TIMEOUT:-60}" "$BIN" > "$S/comp.log" 2>&1 &
pid=$!
sock=""
for i in $(seq 1 100); do
    # the socket the compositor process listens on (release builds do not log it)
    cpid=$(pgrep -P "$(pgrep -P $pid -x timeout | head -1)" 2>/dev/null | head -1)
    [ -n "$cpid" ] && sock=$(ss -xlHp 2>/dev/null | grep "pid=$cpid," | grep -o 'wayland-[0-9]*' | head -1)
    [ -n "$sock" ] && break
    kill -0 $pid 2>/dev/null || break
    sleep 0.2
done
if [ -z "$sock" ]; then echo "NO SOCKET"; kill $pid 2>/dev/null; exit 1; fi
echo "nested socket: $sock"
sleep "${NESTED_SETTLE:-2}"
WAYLAND_DISPLAY="$sock" DISPLAY= "$@"
rc=$?
pkill -TERM -P $pid 2>/dev/null; kill $pid 2>/dev/null
wait $pid 2>/dev/null
echo "client exit: $rc"
echo "compositor panics: $(grep -a -c 'panicked' "$S/comp.log")"
exit $rc
