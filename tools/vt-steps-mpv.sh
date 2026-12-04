# Steps for vt-test.sh: HDR surfaces on the real HDR output.
#
# mpv shows the patch pattern fullscreen on $OUTPUT three times: as a plain SDR
# surface, converted to PQ / BT.2020, and with its defaults (on an HDR output
# mpv follows the compositor's preferred description, so that is HDR too).
# All three captures must show the same colours (see e2e-mpv.sh for the nested
# version of this, which also checks the capture against the pattern). The
# same, that is, once the SDR capture went through what a capture with HDR
# content on the display goes through: mpv says its HDR surface goes as bright
# as the display does, and the compositor rolls such a frame off as a whole
# (patches.py --rolled; vt-steps-capture.sh is the check of that roll-off).
N="$BOX/mpv"
SDR=200
PEAK=700
rm -rf "$N"; mkdir -p "$N"
hdr brightness "$SDR" "$OUTPUT"
hdr peak "$PEAK" "$OUTPUT"
python3 "$ROOT/tools/patches.py" make "$N/patches.png" >> "$BOX/result.txt" 2>&1
sleep 5
snap "HDR on, before mpv"
show() {
    name="$1"; shift
    echo "-- mpv $name: $*" >> "$BOX/result.txt"
    WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" "$ROOT/tools/mpv-shot.sh" \
        "$N/$name.ppm" "$N/$name.trace" --fs-screen-name="$OUTPUT" "$@" "$N/patches.png" \
        >> "$BOX/result.txt" 2>&1
}
show sdr --vo=gpu-next --target-colorspace-hint=no
show pq --vo=gpu-next --target-colorspace-hint=yes --target-trc=pq --target-prim=bt.2020
show default --vo=gpu-next
{
    echo "-- descriptions mpv attached (tf / primaries requests)"
    for name in sdr pq default; do
        echo "$name: $(grep -a -c 'wp_color_management_surface_v1#[0-9]*.set_image_description' "$N/$name.trace") set_image_description, $(grep -a -o 'set_tf_named([0-9]*)\|set_primaries_named([0-9]*)\|set_luminances([^)]*)\|set_max_cll([^)]*)' "$N/$name.trace" | sort -u | tr '\n' ' ')"
    done
    for pair in "sdr.ppm pq.ppm" "sdr.ppm default.ppm"; do
        set -- $pair
        echo "-- compare $1 with $2"
        python3 "$ROOT/tools/patches.py" compare "$N/$1" "$N/$2" --rolled "$SDR" "$PEAK" "$N/${2%.ppm}.trace" 2>&1 | tail -n 6
    done
} >> "$BOX/result.txt" 2>&1
snap "after mpv"
