#!/bin/bash
# usage: mpv-shot.sh <out.ppm> <protocol trace file> <mpv arguments...>
#
# Runs inside nested-run.sh: shows something with mpv, captures the output
# with `shot` after MPV_SETTLE seconds (default 4) and stops mpv. The Wayland
# protocol trace of mpv goes to the trace file.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
out="$1"; trace="$2"; shift 2
WAYLAND_DEBUG=1 mpv --no-config --no-audio --no-osc --osd-level=0 \
    --no-input-default-bindings --image-display-duration=inf --fullscreen \
    "$@" > "$trace.stdout" 2> "$trace" &
mpv=$!
sleep "${MPV_SETTLE:-4}"
"$ROOT/tools/shot/target/debug/shot" "$out"
rc=$?
kill $mpv 2>/dev/null
wait $mpv 2>/dev/null
exit $rc
