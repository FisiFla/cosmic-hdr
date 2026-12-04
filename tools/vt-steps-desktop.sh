# Steps for vt-test.sh: a real desktop scene on the HDR output.
#
# Starts the stock wallpaper, panel and a terminal against the compositor
# under test (own D-Bus, sandbox config) and captures $OUTPUT with HDR on and
# again with HDR off. The capture is the image before the output encode, so
# both must show the same SDR picture. Results in work/vt/desktop/.
DESK="$BOX/desktop"
SHOT="$ROOT/tools/shot/target/debug/shot"
rm -rf "$DESK"; mkdir -p "$DESK"
CLIENTS=""
client() {
    setsid env WAYLAND_DISPLAY="$SOCK" \
        XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" \
        XDG_CACHE_HOME="$BOX/cache" \
        dbus-run-session -- "$@" > "$DESK/$1.log" 2>&1 &
    CLIENTS="$CLIENTS $!"
}
capture() {
    SHOT_OUTPUT="$OUTPUT" WAYLAND_DISPLAY="$SOCK" timeout 10 "$SHOT" "$DESK/$1.ppm" \
        >> "$BOX/result.txt" 2>&1
}

sleep 5
client cosmic-bg
client cosmic-panel
sleep 5
client cosmic-term
sleep 8
snap "desktop scene, HDR on"
capture hdr

hdr off "$OUTPUT"
sleep 6
snap "desktop scene, HDR off"
capture sdr

for pid in $CLIENTS; do kill -TERM -- "-$pid" 2>/dev/null; done
sleep 1
