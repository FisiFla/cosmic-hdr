#!/bin/bash
# usage: vt-inner-session.sh <sandbox dir> <vt> <compositor binary>
#
# Like vt-inner.sh, but starts the whole COSMIC session around the compositor
# (cosmic-session: panel, dock, applets, background, settings daemon, ...),
# the way start-cosmic-hdr does at login. Used through
#   VT_TEST_INNER=tools/vt-inner-session.sh VT_TEST_CONFIG_FROM=~/.config/cosmic \
#       tools/vt-test.sh <compositor> tools/vt-steps-session.sh
#
# Same sandbox as vt-inner.sh (private D-Bus, config, state, cache, no-op
# `systemctl`) plus a private XDG_DATA_HOME. The no-op systemctl also means
# nothing from /etc/xdg/autostart is started.
#
# There is no kiosk child here: this script finds the compositor's pid and
# socket itself, and on the `stop` file it ends the session the way a logout
# does (SIGTERM to cosmic-session), then the compositor if it is still there.
BOX="$1"; VT="$2"; COMP="$3"
exec > "$BOX/comp.log" 2>&1
rm -rf "$BOX/data"; mkdir -p "$BOX/data"
export PATH="$BOX/bin:/opt/cosmic-hdr/bin:/usr/local/bin:/usr/bin"
export XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" XDG_CACHE_HOME="$BOX/cache"
export XDG_DATA_HOME="$BOX/data"
export XDG_CURRENT_DESKTOP=COSMIC XDG_SESSION_DESKTOP=COSMIC
export DCONF_PROFILE=/usr/share/dconf/profile/cosmic
export RUST_LOG="${VT_RUST_LOG:-warn,cosmic_comp=info,cosmic_comp::backend::kms=debug}"
unset WAYLAND_DISPLAY DISPLAY COSMIC_BACKEND
echo "session: ${XDG_SESSION_ID:-none} on $(tty)"
sudo -n chvt "$VT" || { echo "cannot switch to VT $VT"; exit 1; }
sleep 1
dbus-run-session -- /usr/bin/cosmic-session "$COMP" &
run=$!
for i in $(seq 1 100); do
    # Exactly the compositor: its guard process has the same path plus an argument.
    pid="$(pgrep -n -f "^$COMP\$")"
    # The socket the compositor listens on; a name that is new in the
    # runtime directory would miss a reused stale name.
    sock="$([ -z "$pid" ] || ss -xlHp 2>/dev/null | grep "pid=$pid," | grep -o -E 'wayland-[0-9]+' | head -1)"
    [ -n "$pid" ] && [ -n "$sock" ] && break
    kill -0 $run 2>/dev/null || break
    sleep 0.2
done
echo "inner: compositor pid ${pid:-none}, socket ${sock:-none}"
echo "$pid" > "$BOX/pid"
echo "$sock" > "$BOX/socket"
while [ ! -e "$BOX/stop" ] && kill -0 $run 2>/dev/null; do sleep 0.3; done
session="$(pgrep -P $run -x cosmic-session)"
echo "inner: stopping, cosmic-session pid ${session:-none}"
[ -n "$session" ] && kill -TERM "$session"
for i in $(seq 1 25); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.2
done
if kill -0 "$pid" 2>/dev/null; then
    echo "inner: compositor outlived cosmic-session by 5 s, sending it SIGTERM"
    kill -TERM "$pid"
    for i in $(seq 1 25); do kill -0 "$pid" 2>/dev/null || break; sleep 0.2; done
else
    echo "inner: compositor went with cosmic-session"
fi
exit 0
