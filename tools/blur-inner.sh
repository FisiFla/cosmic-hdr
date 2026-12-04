#!/bin/bash
# usage: blur-inner.sh <dir>
#
# Background blur (ext_background_effect_v1, what frosted panels and windows
# use) over SDR and HDR content. Needs WAYLAND_DISPLAY; SHOT_OUTPUT selects
# the output to capture. Run on real hardware through tools/vt-steps-blur.sh:
# a nested (winit) compositor does not show a blurred window above a Vulkan
# window at all, and stock COSMIC 1.12 does not either, so nested says nothing.
#
# For each case: a Vulkan window with one flat colour (vkhdr) is captured
# alone (<dir>/<name>-base.ppm), then eight times with a translucent window
# that asks for background blur on top of it (blurwin;
# <dir>/<name>-blur-N.ppm). Behind the blur a flat colour stays flat, so where
# the two overlap the capture has to hold the plain blend of the two colours.
# A capture passes when a large area (AREA pixels) has that colour; the last
# three captures decide.
#
# The last case is a 1000-nit highlight. A capture shows it as white, and on
# an SDR output white is all there is behind the window. On an HDR output the
# frame holds the brighter value, so the blend is brighter than "white under
# the window": BLUR_HIGHLIGHT="R G B" is the capture value expected then.
#
# Case columns: name, vkhdr mode and colour, the 8-bit colour that colour is
# captured as, the blur window's colour (straight alpha).
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
dir="$1"
SHOT="$ROOT/tools/shot/target/debug/shot"
CASES="red srgb 1 0 0  255 0 0  255 255 255 64
grey srgb 0.5 0.5 0.5  127 127 127  255 255 255 64
dark srgb 0.1 0.2 0.3  25 51 76  255 255 255 64
highlight pq 0.751827 0.751827 0.751827  255 255 255  0 0 0 128"
rc=0
while read -r name mode r g b _ _ _ wr wg wb wa; do
    "$ROOT/tools/vkhdr/target/debug/vkhdr" "$mode" "$r" "$g" "$b" 60 > "$dir/$name-vk.out" 2>&1 &
    vk=$!
    sleep "${BLUR_SETTLE:-3}"
    "$SHOT" "$dir/$name-base.ppm" > /dev/null || rc=1
    "$ROOT/tools/shot/target/debug/blurwin" 600 400 "$wr" "$wg" "$wb" "$wa" > "$dir/$name-blurwin.out" 2>&1 &
    bw=$!
    sleep 2
    kill -0 $vk 2>/dev/null || { echo "$name: vkhdr exited early"; rc=1; }
    kill -0 $bw 2>/dev/null || { echo "$name: blurwin exited early: $(cat "$dir/$name-blurwin.out")"; rc=1; }
    for i in 1 2 3 4 5 6 7 8; do
        "$SHOT" "$dir/$name-blur-$i.ppm" > /dev/null || rc=1
        sleep 1
    done
    kill $bw $vk 2>/dev/null
    wait $bw $vk 2>/dev/null
done <<< "$CASES"
python3 - "$dir" "${AREA:-50000}" "${BLUR_HIGHLIGHT:-}" <<PY || rc=1
import sys
from PIL import Image, ImageChops

def area(path, colour, slack=3):
    """Number of pixels within slack codes of colour."""
    im = Image.open(path).convert("RGB")
    masks = [band.point([255 if abs(v - c) <= slack else 0 for v in range(256)])
             for band, c in zip(im.split(), colour)]
    both = ImageChops.darker(ImageChops.darker(masks[0], masks[1]), masks[2])
    return both.histogram()[255]

def gained(path, base_path):
    """The colour that covers the most pixels more than in the base capture."""
    now = {c: n for n, c in Image.open(path).convert("RGB").getcolors(1 << 24)}
    was = {c: n for n, c in Image.open(base_path).convert("RGB").getcolors(1 << 24)}
    return max(((n - was.get(c, 0), c) for c, n in now.items()), default=(0, None))

d, need = sys.argv[1], int(sys.argv[2])
highlight = tuple(map(int, sys.argv[3].split()))
bad = 0
for line in """$CASES""".splitlines():
    f = line.split()
    name, base, (wr, wg, wb, wa) = f[0], tuple(map(int, f[5:8])), map(int, f[8:12])
    want = tuple(round((w * wa + c * (255 - wa)) / 255) for w, c in zip((wr, wg, wb), base))
    if name == "highlight" and highlight:
        want = highlight
    alone = area(f"{d}/{name}-base.ppm", base)
    before = area(f"{d}/{name}-base.ppm", want)
    seen = [area(f"{d}/{name}-blur-{i}.ppm", want) - before for i in range(1, 9)]
    ok = alone >= need and all(n >= need for n in seen[-3:])
    bad += not ok
    print(f"{name}: {base} alone on {alone} px; under the blur window {want} on "
          f"{' '.join(str(n) for n in seen)} px" + ("" if ok else "   <-- FAIL"))
    if not ok:
        n, colour = gained(f"{d}/{name}-blur-8.ppm", f"{d}/{name}-base.ppm")
        print(f"   the last capture gained {colour} on {n} px")
sys.exit(1 if bad else 0)
PY
exit $rc
