# Steps for tools/vt-test.sh: an X11 client on the HDR output.
#
# Most games reach the compositor through Xwayland. Their windows are SDR
# surfaces like any other, but a fullscreen one is what a compositor likes to
# put on the screen directly, past the shader that encodes for the HDR
# display. So with glxgears (GLX, X11 only) windowed and fullscreen: the
# output has to stay 10-bit with HDR signalling on, and captures have to show
# the three gears (red, green, blue) on black.
X="$BOX/x11"; rm -rf "$X"; mkdir -p "$X"
# glxgears -fullscreen makes a window as large as the whole X screen, which
# spans all outputs. With the other output off, that is exactly $OUTPUT, and
# the windowed gears open there too.
OTHER="${VT_OTHER_OUTPUT:-DP-3}"
WAYLAND_DISPLAY="$SOCK" timeout 20 cosmic-randr disable "$OTHER" >> "$BOX/result.txt" 2>&1
sleep 3
snap "$OTHER disabled, before the X11 clients"
cap() {
    WAYLAND_DISPLAY="$SOCK" SHOT_OUTPUT="$OUTPUT" timeout 15 \
        "$ROOT/tools/shot/target/debug/shot" "$X/$1.ppm" > /dev/null 2>&1 \
        || echo "capture $1 FAILED"
}
sleep 4
# Xwayland is a child of the compositor, started as `Xwayland :N ...`.
display=""
for _ in 1 2 3 4 5 6 7 8 9 10; do
    xw="$(pgrep -P "$COMP_PID" -x Xwayland | head -1)"
    display="$([ -z "$xw" ] || ps -o args= -p "$xw" | grep -o -E '^Xwayland :[0-9]+' | grep -o -E ':[0-9]+')"
    [ -z "$display" ] || break
    sleep 1
done
echo "X display of the compositor under test: '${display:-none found}' (Xwayland pid '${xw:-none}')"
if [ -z "$display" ]; then
    echo "children of the compositor: $(ps -o pid=,args= --ppid "$COMP_PID" | cut -c1-150 | tr '\n' ';')"
    return 0
fi
cap 0-empty

DISPLAY="$display" WAYLAND_DISPLAY= glxgears -geometry 800x600 > "$X/windowed.out" 2>&1 &
gears=$!
sleep 6
kill -0 $gears 2>/dev/null || echo "glxgears (windowed) exited early: $(tail -2 "$X/windowed.out" | tr '\n' ' ')"
snap "glxgears windowed, HDR ${VT_TEST_HDR:-on}"
cap 1-windowed
kill $gears 2>/dev/null; wait $gears 2>/dev/null
echo "glxgears windowed: $(grep -c 'frames in' "$X/windowed.out") fps lines, last: $(grep 'frames in' "$X/windowed.out" | tail -1)"

DISPLAY="$display" WAYLAND_DISPLAY= glxgears -fullscreen > "$X/fullscreen.out" 2>&1 &
gears=$!
sleep 6
kill -0 $gears 2>/dev/null || echo "glxgears (fullscreen) exited early: $(tail -2 "$X/fullscreen.out" | tr '\n' ' ')"
snap "glxgears fullscreen, HDR ${VT_TEST_HDR:-on}"
cap 2-fullscreen
if [ "${VT_TEST_HDR:-on}" = on ]; then
    hdr off "$OUTPUT"; sleep 4
    snap "glxgears fullscreen, HDR switched off"
    cap 3-fullscreen-hdr-off
    hdr on "$OUTPUT"; sleep 4
    snap "glxgears fullscreen, HDR switched on again"
    cap 4-fullscreen-hdr-on
fi
kill $gears 2>/dev/null; wait $gears 2>/dev/null
echo "glxgears fullscreen: $(grep -c 'frames in' "$X/fullscreen.out") fps lines, last: $(grep 'frames in' "$X/fullscreen.out" | tail -1)"
python3 - "$X" <<'PY'
import glob, sys
from PIL import Image
for path in sorted(glob.glob(sys.argv[1] + "/*.ppm")):
    im = Image.open(path).convert("RGB").resize((480, 270))
    raw = im.tobytes()
    px = [tuple(raw[i:i + 3]) for i in range(0, len(raw), 3)]
    def share(test):
        return 100 * sum(1 for p in px if test(*p)) / len(px)
    print(f"capture {path.rsplit('/', 1)[1]}: "
          f"red {share(lambda r, g, b: r > 60 and r > 3 * max(g, b, 1)):.1f}% "
          f"green {share(lambda r, g, b: g > 60 and g > 3 * max(r, b, 1)):.1f}% "
          f"blue {share(lambda r, g, b: b > 60 and b > 3 * max(r, g, 1)):.1f}% "
          f"black {share(lambda r, g, b: max(r, g, b) < 8):.1f}%")
PY
