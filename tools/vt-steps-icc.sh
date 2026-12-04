# Steps for vt-test.sh: an ICC profile on a real output in SDR mode.
#
# Run as
#   VT_TEST_HDR=off VT_TEST_MAX=300 tools/vt-test.sh <compositor> tools/vt-steps-icc.sh
#
# This is the only run of the compositor's side of ICC profiles (the thread
# of an output: its second shader program, the half-float intermediate in SDR
# mode, giving a profile up after frames fail); the nested backends do not go
# through it. What it can read back:
#   - hdr_state: the profile is "active", or the reason it is not
#   - a capture with the profile is the capture without it (captures are
#     taken before the output conversion)
#   - HDR on drops the profile, HDR off brings it back
#   - a file the compositor has to refuse (named in the config by hand, the
#     command would not store it) is reported and nothing else changes
#   - the planes in use: with a profile the pointer is drawn in the frame
# What the display shows with the profile is for an eye: with the wide test
# profile the picture gets visibly less saturated (the profile says the panel
# is wider than it is) and a little different in tone, and stays readable.
#
# Needs a cosmic-hdr that has the `profile` command
# (cd cosmic-comp && cargo build --release -p cosmic-hdr).
# The row of the Settings page is in tools/vt-steps-icc-page.sh.
N="$BOX/icc"
FIXTURES="$ROOT/cosmic-comp/cosmic-comp-color/tests/data/icc"
KEY="$BOX/config/cosmic/com.system76.CosmicComp/v1/icc_outputs"
MOUSE="$ROOT/tools/uinput-mouse.py"
rm -rf "$N" "$BOX/data"; mkdir -p "$N"
python3 "$ROOT/tools/patches.py" make "$N/patches.png" >> "$BOX/result.txt" 2>&1

# cosmic-hdr with a place of its own for the copies of the profiles
profile() {
    {
        echo "== cosmic-hdr profile $*"
        XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" XDG_DATA_HOME="$BOX/data" \
            "$CLI" profile "$@" 2>&1
        echo "[exit $?]"
    } >> "$BOX/result.txt"
}
show() {
    WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" "$ROOT/tools/mpv-shot.sh" \
        "$N/$1.ppm" "$N/$1.trace" --fs-screen-name="$OUTPUT" --vo=gpu-next \
        --target-colorspace-hint=no "$N/patches.png" >> "$BOX/result.txt" 2>&1
}
same() {
    {
        echo "-- capture $2 against $1 (must be the same)"
        python3 "$ROOT/tools/patches.py" compare "$N/$1.ppm" "$N/$2.ppm" 2>&1 | tail -n 4
    } >> "$BOX/result.txt" 2>&1
}
planes() {
    { echo "== $* (planes in use)"; sudo "$ROOT/tools/kms-state.py" --planes; } >> "$BOX/result.txt" 2>&1
}

sleep 5
state "no profile"
show none

profile "$FIXTURES/wide-v2-table-vcgt.icc" "$OUTPUT"
sleep 3
state "wide profile set: expect active"
snap "wide profile"
show wide
same none wide

# the pointer: on the cursor plane without a profile, in the frame with one
sudo "$MOUSE" 0,6000 0,-300 wiggle=5 &
sleep 4
planes "wide profile, pointer on $OUTPUT: expect no cursor plane"
wait

hdr on "$OUTPUT"
sleep 6
state "HDR on: expect HDR active, profile not in use"
snap "HDR on, profile configured"
hdr off "$OUTPUT"
sleep 6
state "HDR off again: expect the profile active again"

# another profile takes the first one's place
profile "$FIXTURES/srgb-v4-para.icc" "$OUTPUT"
sleep 3
state "sRGB profile set: expect active, picture as without a profile"
show srgb
same none srgb

# a file the compositor has to refuse; the first profile's copy stays named
# nowhere, so the output goes back to no profile
printf '{\n    "%s": "%s",\n}\n' "$OUTPUT" "$FIXTURES/invalid-lut-only.icc" > "$KEY"
sleep 3
state "LUT profile named by hand: expect not used, with the reason"
show refused
same none refused

profile none "$OUTPUT"
sleep 3
state "profile none"
sudo "$MOUSE" 1,0 wiggle=5 &
sleep 4
planes "no profile, pointer on $OUTPUT: expect the cursor plane"
wait
show after
same none after

{
    echo "== compositor log, ICC lines"
    grep -i 'icc' "$BOX/comp.log" | tail -n 40
} >> "$BOX/result.txt" 2>&1
