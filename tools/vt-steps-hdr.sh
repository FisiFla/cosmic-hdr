# Steps for vt-test.sh: HDR signalling on real hardware.
#
# Sourced by vt-test.sh once the compositor is up with HDR enabled for
# $OUTPUT. Every `snap` line ends up in work/vt/result.txt.
sleep 6
snap "HDR on at start"
WAYLAND_DISPLAY="$SOCK" "$ROOT/tools/shot/target/debug/shot" "$BOX/hdr-on.ppm" \
    >> "$BOX/result.txt" 2>&1

hdr off "$OUTPUT"
sleep 3
snap "HDR switched off while running"

hdr on "$OUTPUT"
hdr brightness 300 "$OUTPUT"
hdr peak 1000 "$OUTPUT"
sleep 3
snap "HDR on again, SDR white 300, peak 1000"

# A switch the compositor does not start itself: logind takes DRM master away
# before the compositor hears of it, so this shows what the next master gets.
sudo chvt "$HOME_VT"
sleep 4
snap "switched away from outside, live session on VT $(sudo fgconsole)"
sudo chvt "$VT"
sleep 6
snap "switched back, compositor resumed"
