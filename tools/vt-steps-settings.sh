# Steps for vt-test.sh: the Displays page of the forked cosmic-settings.
#
# Opens the page against the compositor under test (own D-Bus, sandbox config,
# so the single-instance check cannot reach the live session) and captures
# every output. Nothing can click here, so the page is captured as it opens:
# the first display tab. A build with a test hook can pick another tab through
# M6_TEST_DISPLAY (see PROGRESS.md). Results in work/vt/settings/.
SET="$BOX/settings"
SHOT="$ROOT/tools/shot/target/debug/shot"
SETTINGS="${VT_SETTINGS:-$ROOT/cosmic-settings/target/debug/cosmic-settings}"
rm -rf "$SET"; mkdir -p "$SET"
page() {   # page <label> [VAR=value...]
    local label="$1"; shift
    setsid env WAYLAND_DISPLAY="$SOCK" \
        XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" \
        XDG_CACHE_HOME="$BOX/cache" "$@" \
        dbus-run-session -- "$SETTINGS" displays > "$SET/$label.log" 2>&1 &
    local pid=$!
    sleep 10
    for out in HDMI-A-1 DP-3; do
        SHOT_OUTPUT="$out" WAYLAND_DISPLAY="$SOCK" timeout 10 "$SHOT" \
            "$SET/$label-$out.ppm" >> "$BOX/result.txt" 2>&1
    done
    kill -TERM -- "-$pid" 2>/dev/null
    sleep 2
}

# Tiled, the window fills the output and the whole page is in view.
echo true > "$BOX/config/cosmic/com.system76.CosmicComp/v1/autotile"
sleep 4
page first
page tv M6_TEST_DISPLAY="$OUTPUT"
snap "after the settings page"
