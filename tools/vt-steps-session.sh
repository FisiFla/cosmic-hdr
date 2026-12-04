# Steps for tools/vt-test.sh with VT_TEST_INNER=tools/vt-inner-session.sh:
# the whole COSMIC session on the compositor under test, HDR on.
#
# What it shows: which session processes came up and stayed up, captures of
# the HDR output with the panel and dock (work/vt/session/*.ppm, plus small
# PNGs to look at), a 1000-nit Vulkan window and a terminal on top, and HDR
# switched off and on again with all of that on screen.
# SESSION_VK="srgb 0.5 0.5 0.5" gives the Vulkan window a compositor without
# colour management can show (stock cosmic-comp, for comparison).
S="$BOX/session"; rm -rf "$S"; mkdir -p "$S"
procs() {
    # cosmic-session of this run is the newest one; its children and theirs
    # (applets are children of the panel).
    local session kids
    session="$(pgrep -n -x cosmic-session)"
    kids="$(pgrep -P "$session" | tr '\n' ',')"
    echo "session processes ($1): $(ps -o comm= --ppid "$session" --ppid "${kids%,}" 2>/dev/null \
        | sort | uniq -c | tr -s ' \n' ' ')"
}
cap() {
    WAYLAND_DISPLAY="$SOCK" SHOT_OUTPUT="$OUTPUT" timeout 15 \
        "$ROOT/tools/shot/target/debug/shot" "$S/$1.ppm" > /dev/null 2>&1 \
        || echo "capture $1 FAILED"
}
sleep "${SESSION_SETTLE:-15}"
procs "after start"
snap "session up, HDR ${VT_TEST_HDR:-on}"
cap 1-desktop
WAYLAND_DISPLAY="$SOCK" DISPLAY= "$ROOT/tools/vkhdr/target/debug/vkhdr" ${SESSION_VK:-pq 0.751827 0.751827 0.751827} 45 \
    > "$S/vkhdr.out" 2>&1 &
vk=$!
sleep 2
WAYLAND_DISPLAY="$SOCK" DISPLAY= XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" \
    XDG_CACHE_HOME="$BOX/cache" timeout 40 cosmic-term > "$S/term.out" 2>&1 &
term=$!
sleep 6
kill -0 $vk 2>/dev/null || echo "vkhdr exited early: $(tail -2 "$S/vkhdr.out" | tr '\n' ' ')"
kill -0 $term 2>/dev/null || echo "cosmic-term exited early: $(tail -2 "$S/term.out" | cut -c1-200 | tr '\n' ' ')"
cap 2-windows
# The windows open on the output that has the focus, which may be the other one.
for other in $(WAYLAND_DISPLAY="$SOCK" cosmic-randr list 2>/dev/null | sed -E 's/\x1b\[[0-9;]*m//g' \
        | grep -o -E '^(HDMI|DP|eDP|DVI)[A-Z-]*-[0-9]+' | grep -v -x "$OUTPUT"); do
    WAYLAND_DISPLAY="$SOCK" SHOT_OUTPUT="$other" timeout 15 \
        "$ROOT/tools/shot/target/debug/shot" "$S/2-windows-$other.ppm" > /dev/null 2>&1 \
        || echo "capture of $other FAILED"
done
if [ "${VT_TEST_HDR:-on}" = on ]; then
    hdr off "$OUTPUT"; sleep 4
    snap "session up, HDR switched off"
    cap 3-hdr-off
    hdr on "$OUTPUT"; sleep 4
    snap "session up, HDR switched on again"
    cap 4-hdr-on
fi
procs "before stop"
kill $vk $term 2>/dev/null
python3 - "$S" <<'PY'
import glob, sys
from PIL import Image
for path in sorted(glob.glob(sys.argv[1] + "/*.ppm")):
    im = Image.open(path).convert("RGB")
    colours = im.resize((384, 216)).getcolors(1 << 20)
    print(f"capture {path.rsplit('/', 1)[1]}: {im.size[0]}x{im.size[1]}, "
          f"{len(colours)} colours in a 384x216 reduction")
    im.resize((1920, 1080), Image.LANCZOS).save(path[:-4] + ".png")
PY
