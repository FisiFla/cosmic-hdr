#!/bin/bash
# usage: e2e-vk.sh [compositor binary]
#
# End-to-end check of the path games use, nested and without a display: a
# Vulkan client (tools/vkhdr) presents flat colours through swapchains in the
# sRGB, HDR10 (PQ / BT.2020) and scRGB colour spaces. The Vulkan driver tells
# the compositor what the surface holds; the captures have to show the same
# colour (see tools/vkcases.py for what is compared).
#
# A compositor window opens on the desktop for about three minutes.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
BIN="${1:-$ROOT/cosmic-comp/target/debug/cosmic-comp}"
D="$ROOT/work/nested/vk"
rm -rf "$D"; mkdir -p "$D"
python3 "$ROOT/tools/vkcases.py" make "$D/cases" || exit 1
NESTED_TIMEOUT="${NESTED_TIMEOUT:-240}" "$ROOT/tools/nested-run.sh" "$BIN" \
    "$ROOT/tools/vk-inner.sh" "$D" "$D/cases" || { echo "FAIL: a client run failed"; exit 1; }

echo "== what the driver told the compositor"
for mode in srgb scrgb pq203 pq; do
    echo "-- $mode"
    grep -a -h -o -E '(wp_color_manag|wp_image_description)[a-z_0-9]*#[0-9]+\.[a-z_0-9]+\([^)]*\)' \
        "$D/$mode-128-128-128.trace" | sed -E 's/#[0-9]+//; s/new id [^,)]*//' | grep -v 'supported_' | sort | uniq -c
done
echo "== captures"
python3 "$ROOT/tools/vkcases.py" check "$D" || exit 1
echo "PASS"
