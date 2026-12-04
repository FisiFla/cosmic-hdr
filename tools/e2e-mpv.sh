#!/bin/bash
# usage: e2e-mpv.sh [compositor binary]
#
# End-to-end check of HDR surface decoding, nested and without a display:
# mpv shows a patch pattern once as plain SDR and once converted to
# PQ / BT.2020 with an image description attached. Both runs are captured
# from the compositor and must show the same colours.
#
# A compositor window opens on the desktop for a few seconds per run.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
BIN="${1:-$ROOT/cosmic-comp/target/debug/cosmic-comp}"
N="$ROOT/work/nested"
mkdir -p "$N"
python3 "$ROOT/tools/patches.py" make "$N/patches.png" || exit 1

run() {
    name="$1"; shift
    "$ROOT/tools/nested-run.sh" "$BIN" "$ROOT/tools/mpv-shot.sh" \
        "$N/$name.ppm" "$N/$name.trace" "$@" "$N/patches.png" || exit 1
}

echo "== SDR"
run sdr --vo=gpu-next
echo "== PQ / BT.2020"
run hdr --vo=gpu-next --target-colorspace-hint=yes --target-trc=pq --target-prim=bt.2020
if ! grep -a -q 'set_tf_named(11)' "$N/hdr.trace"; then
    echo "FAIL: mpv did not attach a PQ image description"; exit 1
fi
echo "== pattern vs SDR capture"
python3 "$ROOT/tools/patches.py" compare "$N/patches.png" "$N/sdr.ppm" || exit 1
echo "== SDR capture vs PQ capture"
python3 "$ROOT/tools/patches.py" compare "$N/sdr.ppm" "$N/hdr.ppm" || exit 1
echo "PASS"
