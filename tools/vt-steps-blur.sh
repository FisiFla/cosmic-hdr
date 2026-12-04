# Steps for vt-test.sh: background blur on the real output (HDR on or off,
# VT_TEST_HDR). The other output is disabled first so the test windows open
# on $OUTPUT; the sandbox has its own outputs.ron. See tools/blur-inner.sh.
OTHER="${VT_OTHER_OUTPUT:-DP-3}"
N="$BOX/blur"
rm -rf "$N"; mkdir -p "$N"
sleep 5
WAYLAND_DISPLAY="$SOCK" timeout 20 cosmic-randr disable "$OTHER" >> "$BOX/result.txt" 2>&1
sleep 4
snap "$OTHER disabled, before the blur test"
# The highlight case with HDR on, at the test session's 200-nit SDR white and
# 800-nit peak: 1000 nits is shown at 800, four times SDR white, which is
# 4^(1/2.2) = 1.878 in the frame. The half-transparent black window leaves
# 127/255 of it: 0.935, captured as 238. (With an 8-bit blur input it was
# 127, half of a highlight clipped to white.)
HIGHLIGHT="238 238 238"
[ "$VT_TEST_HDR" = off ] && HIGHLIGHT=""
BLUR_HIGHLIGHT="$HIGHLIGHT" WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" timeout 170 "$ROOT/tools/blur-inner.sh" "$N" \
    >> "$BOX/result.txt" 2>&1
echo "blur-inner rc=$?" >> "$BOX/result.txt"
snap "after the blur test"

# Switching HDR off and on with a blurred window on screen: the blur textures
# have to follow the frame's format. Same highlight case, values as above.
if [ "$VT_TEST_HDR" != off ]; then
    T="$BOX/blur-toggle"
    rm -rf "$T"; mkdir -p "$T"
    (
        export WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT"
        "$ROOT/tools/vkhdr/target/debug/vkhdr" pq 0.751827 0.751827 0.751827 40 > "$T/vk.out" 2>&1 &
        vk=$!
        sleep 3
        "$ROOT/tools/shot/target/debug/blurwin" 600 400 0 0 0 128 > "$T/blurwin.out" 2>&1 &
        bw=$!
        sleep 3
        "$ROOT/tools/shot/target/debug/shot" "$T/1-on.ppm" > /dev/null
        hdr off "$OUTPUT"; sleep 4
        "$ROOT/tools/shot/target/debug/shot" "$T/2-off.ppm" > /dev/null
        hdr on "$OUTPUT"; sleep 4
        "$ROOT/tools/shot/target/debug/shot" "$T/3-on.ppm" > /dev/null
        kill $bw $vk 2>/dev/null
        wait
    )
    python3 - "$T" >> "$BOX/result.txt" 2>&1 <<'PY'
import sys
from PIL import Image

bad = 0
for name, want in (("1-on", 238), ("2-off", 127), ("3-on", 238)):
    grey = Image.open(f"{sys.argv[1]}/{name}.ppm").convert("L").histogram()
    n = sum(grey[want - 3:want + 4])
    ok = n >= 50000
    bad += not ok
    print(f"blur toggle {name}: {want} under the blur window on {n} px" + ("" if ok else "   <-- FAIL"))
print(f"blur-toggle rc={1 if bad else 0}")
PY
    snap "after the blur toggle"
fi
