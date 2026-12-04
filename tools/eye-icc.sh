#!/bin/bash
# usage: eye-icc.sh [OUTPUT]     (default DP-3)
#
# For an eye, in the running session: shows the patch pattern fullscreen on
# OUTPUT (an output in SDR mode) and switches the wide test profile on and off
# twice, three seconds each: off, ON, off, ON, off. The profile says the
# display is wider than it is, so with it on the picture must get visibly
# paler: the pure green patch turns yellowish (about 151,255,52 instead of
# 0,255,0), red gets darker, the greys a little warm. If nothing changes at
# the switches, the profile does not reach the screen.
#
# Refuses when OUTPUT already has a profile (it would be replaced and then
# removed).
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
OUT="${1:-DP-3}"
CLI="$(command -v /usr/bin/cosmic-hdr || command -v cosmic-hdr)" || { echo "no cosmic-hdr"; exit 1; }
KEY="${XDG_CONFIG_HOME:-$HOME/.config}/cosmic/com.system76.CosmicComp/v1/icc_outputs"
if [ -f "$KEY" ] && grep -q "\"$OUT\"" "$KEY"; then
    echo "$OUT has a profile set; remove it first (cosmic-hdr profile none $OUT)"; exit 1
fi
T="$(mktemp -d)"
trap '"$CLI" profile none "$OUT" > /dev/null 2>&1; kill $mpv 2>/dev/null; rm -rf "$T"' EXIT
python3 "$ROOT/tools/patches.py" make "$T/patches.png" || exit 1
mpv --no-config --no-audio --no-osc --osd-level=0 --image-display-duration=inf \
    --fullscreen --fs-screen-name="$OUT" --vo=gpu-next --target-colorspace-hint=no \
    "$T/patches.png" > /dev/null 2>&1 &
mpv=$!
sleep 3
for round in 1 2; do
    "$CLI" profile "$ROOT/cosmic-comp/cosmic-comp-color/tests/data/icc/wide-v2-table-vcgt.icc" "$OUT" > /dev/null
    echo "profile ON"
    sleep 3
    "$CLI" profile none "$OUT" > /dev/null
    echo "profile off"
    sleep 3
done
