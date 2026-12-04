# Steps for vt-test.sh: the "Color profile" row of Settings -> Displays.
#
# Run as
#   VT_TEST_HDR=off tools/vt-test.sh <compositor> tools/vt-steps-icc-page.sh
#
# Captures the Displays page three times: with a profile in use on $OUTPUT,
# with a file the compositor refuses (named in the config by hand), and
# without a profile. Nothing can click here, so the page is captured as it
# opens. It opens on the first display's tab; a settings build with the test
# hook of tools/settings-test-tab.patch opens the tab of $OUTPUT, and only
# then do the captures show the row of the display the profile is for.
# The captures (work/vt/icc-page/<label>-<output>.ppm) are for an eye: the
# row is there, what is set and what the compositor does with it are under
# its title, the buttons are at the right.
#
# Needs a cosmic-hdr that has the `profile` command and a debug build of the
# settings app (cd cosmic-settings && cargo build -p cosmic-settings).
N="$BOX/icc-page"
FIXTURES="$ROOT/cosmic-comp/cosmic-comp-color/tests/data/icc"
KEY="$BOX/config/cosmic/com.system76.CosmicComp/v1/icc_outputs"
SHOT="$ROOT/tools/shot/target/debug/shot"
SETTINGS="${VT_SETTINGS:-$ROOT/cosmic-settings/target/debug/cosmic-settings}"
rm -rf "$N" "$BOX/data"; mkdir -p "$N"

profile() {
    {
        echo "== cosmic-hdr profile $*"
        XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" XDG_DATA_HOME="$BOX/data" \
            "$CLI" profile "$@" 2>&1
        echo "[exit $?]"
    } >> "$BOX/result.txt"
}
page() {   # page <label>
    setsid env WAYLAND_DISPLAY="$SOCK" \
        XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" \
        XDG_CACHE_HOME="$BOX/cache" M6_TEST_DISPLAY="$OUTPUT" \
        dbus-run-session -- "$SETTINGS" displays > "$N/$1.log" 2>&1 &
    local pid=$!
    sleep 10
    for conn in /sys/class/drm/card*-*/status; do
        grep -q '^connected' "$conn" || continue
        out=$(basename "$(dirname "$conn")"); out=${out#card*-}
        SHOT_OUTPUT="$out" WAYLAND_DISPLAY="$SOCK" timeout 10 "$SHOT" \
            "$N/$1-$out.ppm" >> "$BOX/result.txt" 2>&1
    done
    kill -TERM -- "-$pid" 2>/dev/null
    sleep 2
}

# Tiled, the window fills the output and the whole page is in view.
echo true > "$BOX/config/cosmic/com.system76.CosmicComp/v1/autotile"
sleep 5

profile "$FIXTURES/srgb-v4-para.icc" "$OUTPUT"
sleep 3
state "sRGB profile set: expect in use"
page inuse

printf '{\n    "%s": "%s",\n}\n' "$OUTPUT" "$FIXTURES/invalid-lut-only.icc" > "$KEY"
sleep 3
state "LUT profile named by hand: expect not used, with the reason"
page refused

profile none "$OUTPUT"
sleep 3
state "profile none"
page none
