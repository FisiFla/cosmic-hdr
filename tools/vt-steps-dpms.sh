# Steps for vt-test.sh: the HDR output is powered off and on again (what the
# idle timeout does), first alone, then together with the other output.
# Needs tools/shot built (`cargo build` there gives the `power` client).
POWER="$ROOT/tools/shot/target/debug/power"
power() { WAYLAND_DISPLAY="$SOCK" timeout 20 "$POWER" "$@" >> "$BOX/result.txt" 2>&1; }

sleep 6
snap "HDR on at start"
power off "$OUTPUT"; sleep 4
snap "$OUTPUT powered off"
power on "$OUTPUT"; sleep 5
snap "$OUTPUT powered on again"
power off; sleep 4
snap "all outputs powered off"
power on; sleep 5
snap "all outputs powered on again"
# A screenshot makes the compositor draw the output once more after waking up.
WAYLAND_DISPLAY="$SOCK" SHOT_OUTPUT="$OUTPUT" timeout 10 "$ROOT/tools/shot/target/debug/shot" \
    "$BOX/dpms-after.ppm" >> "$BOX/result.txt" 2>&1
snap "after a capture"
