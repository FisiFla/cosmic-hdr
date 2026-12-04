# Steps for vt-test.sh: the cursor of an HDR output goes on the cursor plane.
#
# Run as
#   VT_TEST_HDR=off tools/vt-test.sh <compositor> tools/vt-steps-cursor.sh
#
# With HDR off the cursor is on the cursor plane the stock way: that is the
# baseline (the pointer is where the test thinks it is, and this driver takes
# a cursor plane at all). With HDR on the same plane has to stay in use, with
# pixels the compositor encoded for the display, and follow the pointer.
# What the pixels were encoded to is only logged by a debug build of the
# compositor (target/debug/cosmic-comp).
#
# The pointer is moved by a mouse made for the test (tools/uinput-mouse.py);
# nobody may touch the real one meanwhile.
MOUSE="$ROOT/tools/uinput-mouse.py"
planes() {
    { echo "== $* (planes in use)"; sudo "$ROOT/tools/kms-state.py" --planes; } >> "$BOX/result.txt" 2>&1
}
shot() {
    WAYLAND_DISPLAY="$SOCK" SHOT_OUTPUT="$OUTPUT" timeout 10 \
        "$ROOT/tools/shot/target/debug/shot" "$BOX/$1.ppm" >> "$BOX/result.txt" 2>&1
}
# where two captures differ: the cursor, when one has it and the other not
differ() {
    python3 -B - "$BOX/$1.ppm" "$BOX/$2.ppm" >> "$BOX/result.txt" 2>&1 <<'EOF'
import sys

def ppm(path):
    data = open(path, "rb").read()
    magic, size, depth, pixels = data.split(b"\n", 3)
    w, h = (int(n) for n in size.split())
    return w, h, pixels

(w, h, a), (w2, h2, b) = ppm(sys.argv[1]), ppm(sys.argv[2])
if (w, h) != (w2, h2):
    sys.exit(f"sizes differ: {w}x{h} and {w2}x{h2}")
rows = [y for y in range(h) if a[y * w * 3:(y + 1) * w * 3] != b[y * w * 3:(y + 1) * w * 3]]
if not rows:
    sys.exit("captures are the same")
cols = [
    x
    for x in range(w)
    if any(a[(y * w + x) * 3:(y * w + x) * 3 + 3] != b[(y * w + x) * 3:(y * w + x) * 3 + 3] for y in rows)
]
box = [a[(y * w + x) * 3:(y * w + x) * 3 + 3] for y in rows for x in cols]
print(
    f"captures differ in {cols[-1] - cols[0] + 1}x{rows[-1] - rows[0] + 1} "
    f"at {cols[0]},{rows[0]}; brightest there (with cursor): {list(max(box, key=sum))}"
)
EOF
}

sleep 5
planes "HDR off, before the pointer moved"

# down from wherever the pointer starts until it is on the TV, then up a bit
sudo "$MOUSE" 0,6000 0,-300 wiggle=5 &
sleep 4
planes "HDR off, pointer on $OUTPUT"
wait

hdr on "$OUTPUT"
sleep 7
snap "HDR on"
state "HDR on"

sudo "$MOUSE" wiggle=7 &
sleep 2.5
planes "HDR on, pointer in the same place"
SHOT_CURSOR=1 shot cursor-with
shot cursor-without
echo "== HDR on: capture with the cursor against one without" >> "$BOX/result.txt"
differ cursor-with cursor-without
wait

sudo "$MOUSE" 150,-100 wiggle=4 &
sleep 3.5
planes "HDR on, pointer moved right and up"
wait

# brightness changes what the cursor's pixels have to be: a new encoding
hdr brightness 100 "$OUTPUT"
sudo "$MOUSE" wiggle=4 &
sleep 3
planes "HDR on, brightness 100"
wait

hdr off "$OUTPUT"
sleep 6
sudo "$MOUSE" wiggle=4 &
sleep 3
planes "HDR off again"
wait

{
    echo "== cursor encodings (brightest: what the cursor's white became)"
    journalctl -b _PID="$COMP_PID" -o json | python3 -B -c '
import json, sys
for line in sys.stdin:
    entry = json.loads(line)
    if "the cursor" in str(entry.get("MESSAGE", "")):
        fields = {k[2:].lower(): v for k, v in entry.items() if k.startswith("F_")}
        print(entry["MESSAGE"], fields)
'
} >> "$BOX/result.txt" 2>&1
