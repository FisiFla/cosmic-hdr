# Steps for vt-test.sh: the wide-gamut setting on the real HDR output.
#
# A capture is in the compositor's own (stretched) primaries. So with the
# setting at N %, the pattern shown as plain SDR must keep its values, and the
# same pattern shown as PQ / BT.2020 content must come out as BT.709 colours
# expressed in the stretched primaries (patches.py gamut predicts that). That
# checks the setting reaches the surface shader; the output conversion after
# it is only covered by the shader read-back tests.
#
# mpv says its PQ surface goes as bright as the display does, and a capture
# with such a surface on the display is rolled off as a whole: the prediction
# goes through the same roll-off (patches.py --rolled).
N="$BOX/gamut"
SDR=200
PEAK=700
rm -rf "$N"; mkdir -p "$N"
hdr brightness "$SDR" "$OUTPUT"
hdr peak "$PEAK" "$OUTPUT"
python3 "$ROOT/tools/patches.py" make "$N/patches.png" >> "$BOX/result.txt" 2>&1
show() {
    name="$1"; shift
    WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" "$ROOT/tools/mpv-shot.sh" \
        "$N/$name.ppm" "$N/$name.trace" --fs-screen-name="$OUTPUT" --vo=gpu-next "$@" \
        "$N/patches.png" >> "$BOX/result.txt" 2>&1
}
sdr="--target-colorspace-hint=no"
pq="--target-colorspace-hint=yes --target-trc=pq --target-prim=bt.2020"
sleep 5
show sdr-0 $sdr
for percent in 100 50 0; do
    hdr gamut "$percent" "$OUTPUT"
    sleep 3
    snap "gamut $percent"
    show "sdr-$percent" $sdr
    show "pq-$percent" $pq
    {
        echo "-- gamut $percent: SDR pattern against the SDR pattern at 0"
        python3 "$ROOT/tools/patches.py" compare "$N/sdr-0.ppm" "$N/sdr-$percent.ppm" 2>&1 | tail -n 4
        echo "-- gamut $percent: tagged pattern against the prediction"
        python3 "$ROOT/tools/patches.py" gamut "$N/sdr-0.ppm" "$N/pq-$percent.ppm" "$percent" --rolled "$SDR" "$PEAK" "$N/pq-$percent.trace" 2>&1 | tail -n 5
    } >> "$BOX/result.txt" 2>&1
done
{
    echo "-- control: tagged pattern at 100 against the prediction for 0 (must differ)"
    python3 "$ROOT/tools/patches.py" gamut "$N/sdr-0.ppm" "$N/pq-100.ppm" 0 --rolled "$SDR" "$PEAK" "$N/pq-100.trace" 2>&1 | tail -n 1
} >> "$BOX/result.txt" 2>&1
