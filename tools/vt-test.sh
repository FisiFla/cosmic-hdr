#!/bin/bash
# usage: vt-test.sh <compositor binary> [steps script]
#
# Runs a compositor on real hardware without touching the live session: a
# login session of its own on a spare VT (VT_TEST_VT, default 8), private
# D-Bus/config/state/cache under work/vt/. Takes over the displays for the
# length of the run and switches back to the VT it was started from. Needs
# passwordless sudo (systemd-run, chvt, debugfs).
#
# The sandbox config starts with HDR enabled (VT_TEST_HDR=off: disabled) on
# VT_TEST_OUTPUT (default HDMI-A-1) and a copy of the live outputs.ron. The steps script (default
# tools/vt-steps-hdr.sh) is sourced once the compositor is up; it can use
#   snap <label>     append the KMS state of all connectors to result.txt
#   hdr <args...>    the cosmic-hdr command against the sandbox config
#   $BOX, $SOCK, $HOME_VT, $VT, $OUTPUT, $COMP_PID (the compositor process),
#   $CLI (the cosmic-hdr binary: COSMIC_HDR_CLI, default the release build)
#
# VT_TEST_INNER=tools/vt-inner-session.sh starts the whole COSMIC session
# instead of the bare compositor; VT_TEST_CONFIG_FROM=<dir> starts the sandbox
# from a copy of that cosmic config directory (for example ~/.config/cosmic).
#
# Refuses to run while the display on VT_TEST_OUTPUT is in standby
# (tools/sink-awake.py), unless VT_TEST_ASLEEP_OK=1.
#
# COSMIC_HDR_SIGNAL (hlg or pq) is handed to the compositor: the signal of
# every HDR output, whatever the display announces.
#
# A watchdog unit stops everything and switches back after VT_TEST_MAX
# seconds (default 180), whatever happens to this script.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
COMP="$(readlink -f "$1")"
STEPS="${2:-$ROOT/tools/vt-steps-hdr.sh}"
VT="${VT_TEST_VT:-8}"
OUTPUT="${VT_TEST_OUTPUT:-HDMI-A-1}"
BOX="$ROOT/work/vt"
HOME_VT="$(sudo fgconsole)"
# The cosmic-hdr command that goes with the compositor under test.
CLI="${COSMIC_HDR_CLI:-$ROOT/cosmic-comp/target/release/cosmic-hdr}"
[ -x "$COMP" ] || { echo "no compositor binary: $1"; exit 2; }
[ -x "$CLI" ] || { echo "no cosmic-hdr: $CLI (cd cosmic-comp && cargo build --release -p cosmic-hdr)"; exit 2; }
[ "$HOME_VT" != "$VT" ] || { echo "already on VT $VT"; exit 2; }
# A TV in standby still counts as connected, but nothing sent to it is shown,
# its link does not train and every modeset runs into the driver's timeouts:
# a run then says little, and detecting displays in that state has cost this
# machine its 120 Hz modes before. VT_TEST_ASLEEP_OK=1 runs anyway.
if [ -z "$VT_TEST_ASLEEP_OK" ]; then
    sudo "$ROOT/tools/sink-awake.py" "$OUTPUT"
    [ $? -ne 1 ] || { echo "not running: the display on $OUTPUT is switched off"; exit 3; }
fi

rm -rf "${BOX:?}/config" "${BOX:?}/state" "${BOX:?}/cache" "${BOX:?}/bin"
mkdir -p "$BOX/bin" "$BOX/config" "$BOX/state/cosmic-comp" "$BOX/cache"
rm -f "$BOX/socket" "$BOX/pid" "$BOX/stop" "$BOX/result.txt" "$BOX/comp.log"
printf '#!/bin/sh\nexit 0\n' > "$BOX/bin/systemctl"
chmod +x "$BOX/bin/systemctl"
cp ~/.local/state/cosmic-comp/outputs.ron "$BOX/state/cosmic-comp/" 2>/dev/null
[ -z "$VT_TEST_CONFIG_FROM" ] || cp -a "$VT_TEST_CONFIG_FROM" "$BOX/config/cosmic"

snap() {
    { echo "== $*"; sudo "$ROOT/tools/kms-state.py"; } >> "$BOX/result.txt" 2>&1
}
hdr() {
    XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" "$CLI" "$@" > /dev/null
}
# what the test compositor reports about its outputs, raw and as the CLI reads it
state() {
    {
        echo "== $* (hdr_state)"
        cat "$BOX/state/cosmic/com.system76.CosmicComp/v1/hdr_state" 2>&1
        echo
        XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" "$CLI" 2>&1
    } >> "$BOX/result.txt"
}

hdr "${VT_TEST_HDR:-on}" "$OUTPUT"
snap "before, live session on VT $HOME_VT"

sudo systemctl reset-failed 'hdr-vt-*' 2>/dev/null
sudo systemd-run --quiet --collect --unit=hdr-vt-watchdog \
    --on-active="${VT_TEST_MAX:-180}" \
    /bin/sh -c "systemctl stop hdr-vt-test.service; chvt $HOME_VT"
sudo systemd-run --quiet --collect --unit=hdr-vt-test \
    -p PAMName=login -p User="$USER" -p TTYPath="/dev/tty$VT" \
    -p StandardInput=tty-fail -p StandardOutput=journal -p StandardError=journal \
    -p TTYReset=yes -p TTYVHangup=yes -p UtmpIdentifier="tty$VT" -p UtmpMode=user \
    -E XDG_SESSION_TYPE=wayland -E XDG_SESSION_CLASS=user \
    -E VT_RUST_LOG="${VT_RUST_LOG:-}" \
    -E VT_KWIN_PEAK="${VT_KWIN_PEAK:-}" \
    ${COSMIC_HDR_SIGNAL:+-E COSMIC_HDR_SIGNAL="$COSMIC_HDR_SIGNAL"} \
    "$(readlink -f "${VT_TEST_INNER:-$ROOT/tools/vt-inner.sh}")" "$BOX" "$VT" "$COMP"

for _ in $(seq 1 150); do
    [ -s "$BOX/socket" ] && break
    systemctl is-active --quiet hdr-vt-test.service || break
    sleep 0.2
done
SOCK="$(cat "$BOX/socket" 2>/dev/null)"
COMP_PID="$(cat "$BOX/pid" 2>/dev/null)"
rc=0
if [ -n "$SOCK" ]; then
    echo "compositor up on VT $VT, socket $SOCK, pid ${COMP_PID:-unknown}"
    # ShellCheck uses the default steps. The other scripts are checked individually.
    # shellcheck source=tools/vt-steps-hdr.sh
    . "$STEPS"
else
    echo "COMPOSITOR DID NOT COME UP"
    rc=1
fi

# clean stop: the kiosk child exits, the compositor follows
touch "$BOX/stop"
for _ in $(seq 1 15); do
    sleep 1
    systemctl is-active --quiet hdr-vt-test.service || break
    # The compositor looks at its child only when its event loop turns, and
    # without clients nothing turns it. Any client connecting does.
    [ -n "$SOCK" ] && WAYLAND_DISPLAY="$SOCK" timeout 5 \
        "$ROOT/tools/shot/target/debug/shot" "$BOX/poke.ppm" > /dev/null 2>&1
done
if systemctl is-active --quiet hdr-vt-test.service; then
    echo "compositor did not stop, stopping the unit"
    sudo systemctl stop hdr-vt-test.service
    rc=1
fi
snap "after exit, still on VT $(sudo fgconsole)"
sudo chvt "$HOME_VT"
sleep 4
snap "live session again on VT $(sudo fgconsole)"
sudo systemctl stop hdr-vt-watchdog.timer 2>/dev/null

cat "$BOX/result.txt"
echo "compositor panics: $(grep -a -c 'panicked' "$BOX/comp.log" 2>/dev/null)"
exit $rc
