# Steps for tools/vt-test.sh: the HDR display is unplugged and plugged in
# again, without anybody touching the cable.
#
# The kernel lets root force a connector's state through sysfs
# (/sys/class/drm/cardN-NAME/status: "off" = report it as disconnected,
# "detect" = ask the hardware again). The compositor only looks at a
# connector after a udev "change" event on the card, so that is sent too.
# What a real cable does on top of this (the link going down, a new EDID
# read) is not covered.
#
# ONLY RUN THIS WITH THE DISPLAY SWITCHED ON. "detect" makes the driver look
# at the display again; an LG TV in standby serves its EDID but not SCDC, and
# the NVIDIA driver then drops every HDMI 2.1 mode (4K above 60 Hz) until the
# TV is detected again while on (found the hard way, 2026-12-01).
STATUS="$(ls /sys/class/drm/card*-"$OUTPUT"/status 2>/dev/null | head -1)"
if [ -z "$STATUS" ]; then echo "no sysfs connector for $OUTPUT"; return 0; fi
CARD="/sys/class/drm/$(basename "$(dirname "$STATUS")" | sed -E 's/-.*//')"
hotplug() {
    echo "$1" | sudo -n tee "$STATUS" > /dev/null
    sudo -n udevadm trigger --action=change "$CARD"
}
outputs() {
    echo "outputs the compositor has ($1): $(WAYLAND_DISPLAY="$SOCK" timeout 10 cosmic-randr list 2>/dev/null \
        | sed -E 's/\x1b\[[0-9;]*m//g' | grep -o -E '^(HDMI|DP|eDP|DVI)[A-Z-]*-[0-9]+( \(disabled\))?' | tr '\n' ' ')"
}
cap() {
    WAYLAND_DISPLAY="$SOCK" SHOT_OUTPUT="$OUTPUT" timeout 15 \
        "$ROOT/tools/shot/target/debug/shot" "$BOX/hotplug-$1.ppm" > /dev/null 2>&1 \
        && echo "capture $1: ok" || echo "capture $1 FAILED"
}
sleep 4
outputs "start"
cap 0-start
for round in 1 2; do
    hotplug off; sleep 5
    echo "sysfs status: $(cat "$STATUS")"
    snap "round $round: $OUTPUT forced off"
    outputs "round $round, off"
    hotplug detect; sleep 8
    echo "sysfs status: $(cat "$STATUS")"
    snap "round $round: $OUTPUT detected again"
    outputs "round $round, back"
    cap "$round-back"
done
# Whatever happened above: leave the connector on automatic detection.
echo detect | sudo -n tee "$STATUS" > /dev/null
