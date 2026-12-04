#!/bin/bash
# usage: vt-inner.sh <sandbox dir> <vt> <compositor binary> [compositor args...]
#
# Runs inside the transient unit that vt-test.sh starts: a login session of
# its own on the spare VT. Switches to that VT and starts the compositor with
# a private D-Bus, private config/state/cache and a no-op `systemctl`, so the
# live session is not touched. The compositor runs vt-child.sh as its kiosk
# child and stops cleanly when that exits.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
BOX="$1"; VT="$2"; shift 2
exec > "$BOX/comp.log" 2>&1
export PATH="$BOX/bin:/usr/local/bin:/usr/bin"
export XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" XDG_CACHE_HOME="$BOX/cache"
export RUST_LOG="${VT_RUST_LOG:-info,cosmic_comp::backend::kms=debug}"
export VT_BOX="$BOX"
unset WAYLAND_DISPLAY DISPLAY COSMIC_BACKEND
echo "session: ${XDG_SESSION_ID:-none} on $(tty)"
sudo -n chvt "$VT" || { echo "cannot switch to VT $VT"; exit 1; }
sleep 1
exec dbus-run-session -- "$@" "$ROOT/tools/vt-child.sh"
