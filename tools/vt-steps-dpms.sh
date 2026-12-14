# Steps for vt-test.sh: the HDR output is powered off and on again (what the
# idle timeout does), first alone, then together with the other output.
# Needs tools/shot built (`cargo build` there gives the `power` client).
POWER="$ROOT/tools/shot/target/debug/power"
power() { WAYLAND_DISPLAY="$SOCK" timeout 20 "$POWER" "$@" >> "$BOX/result.txt" 2>&1; }

# Require a positive reading before and after the test. A failed probe
# must never be treated as evidence that the output stayed asleep.
check_power() {
    local active
    active=$(sudo "$ROOT/tools/kms-state.py" --power "$OUTPUT" "${VT_TEST_DRIVER:-nvidia-drm}") || active=unknown
    printf '== %s\n%s active=%s\n' "$2" "$OUTPUT" "$active" >> "$BOX/result.txt"
    if [ "$active" != "$1" ]; then
        echo "FAIL $OUTPUT expected active=$1 after $2" >> "$BOX/result.txt"
        rc=1
    fi
}

change_colours() {
    local target=$1
    hdr brightness 230 "$target" || rc=1
    sleep 2
    check_power 0 "brightness change on $target"
    XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" XDG_DATA_HOME="$BOX/data" \
        "$CLI" profile "$ROOT/cosmic-comp/cosmic-comp-color/tests/data/icc/srgb-v4-para.icc" "$target" \
        >> "$BOX/result.txt" 2>&1 || rc=1
    sleep 2
    check_power 0 "ICC change on $target"
}

sleep 6
check_power 1 "HDR on at start"
power off "$OUTPUT" || rc=1
sleep 4
snap "$OUTPUT powered off"
if [ -n "${VT_OTHER_OUTPUT:-}" ]; then
    check_power 0 "power off"
    change_colours "$VT_OTHER_OUTPUT"
fi
power on "$OUTPUT" || rc=1
sleep 5
check_power 1 "power on"
power off || rc=1
sleep 4
check_power 0 "all outputs powered off"
change_colours "$OUTPUT"
hdr peak 700 "$OUTPUT" || rc=1
sleep 2
check_power 0 "peak change on $OUTPUT"
power on || rc=1
sleep 5
check_power 1 "all outputs powered on again"
if ! XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" "$CLI" |
    awk -v name="$OUTPUT:" '
        $1 == name { getline; found = /compositor: HDR is active.*peak 700 nits/ && !/refused/ }
        END { exit !found }
    '; then
    echo "FAIL the compositor did not apply the new peak on wake" >> "$BOX/result.txt"
    rc=1
fi
# A screenshot makes the compositor draw the output once more after waking up.
WAYLAND_DISPLAY="$SOCK" SHOT_OUTPUT="$OUTPUT" timeout 10 "$ROOT/tools/shot/target/debug/shot" \
    "$BOX/dpms-after.ppm" >> "$BOX/result.txt" 2>&1 || rc=1
snap "after a capture"
return "$rc"
