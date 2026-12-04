# Steps for vt-test.sh: what a capture of an HDR output holds.
#
# A capture ends at SDR white. Without HDR content on the output the frame is
# copied as it is; with HDR content the whole frame is rolled off into that
# range, so that highlights keep their steps and do not end as flat white.
#
# mpv shows, fullscreen on $OUTPUT: the patch pattern as a plain SDR surface,
# grey bars of 10 ... 1000 cd/m² as HDR10 (capture-bars.py), and the pattern
# again. The first and the last capture must be the pattern, to the code; the
# one in between must hold the bars as capture-bars.py expects them.
#
# Needs ffmpeg with libx265 and mpv.
N="$BOX/capture"
SDR=200
PEAK=700
rm -rf "$N"; mkdir -p "$N"
hdr brightness "$SDR" "$OUTPUT"
hdr peak "$PEAK" "$OUTPUT"
{
    # the size of the output's mode, so that mpv does not scale it
    mode="$(sudo "$ROOT/tools/kms-state.py" 2>/dev/null | grep -a -m1 -o "$OUTPUT.*" | grep -o '[0-9]\{3,5\}x[0-9]\{3,5\}' | head -n1)"
    w="${mode%x*}"; h="${mode#*x}"
    echo "-- pattern for a ${w:-3840}x${h:-2160} mode"
    python3 "$ROOT/tools/patches.py" make "$N/patches.png" "${w:-3840}" "${h:-2160}"
    python3 "$ROOT/tools/capture-bars.py" make "$N/bars.yuv"
    ffmpeg -v error -y -f rawvideo -pix_fmt yuv420p10le -s 1280x720 -framerate 25 \
        -stream_loop 99 -i "$N/bars.yuv" -t 4 -c:v libx265 \
        -x265-params "log-level=error:qp=4:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:range=limited:max-cll=1000,400:master-display=G(8500,39850)B(6550,2300)R(35400,14600)WP(15635,16450)L(10000000,50)" \
        -tag:v hvc1 "$N/bars.mp4" < /dev/null
    ls -l "$N"/*.mp4
} >> "$BOX/result.txt" 2>&1

show() {
    name="$1"; shift
    echo "-- mpv $name: $*" >> "$BOX/result.txt"
    WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" "$ROOT/tools/mpv-shot.sh" \
        "$N/$name.ppm" "$N/$name.trace" --fs-screen-name="$OUTPUT" --loop-file=inf "$@" \
        >> "$BOX/result.txt" 2>&1
}

sleep 5
snap "HDR on, SDR white $SDR, peak $PEAK"
state "before the captures"

show before --vo=gpu-next --target-colorspace-hint=no "$N/patches.png"
# mpv is told not to tone-map by itself: what the compositor gets is the clip
show bars --vo=gpu-next --target-colorspace-hint=yes --target-trc=pq --target-prim=bt.2020 \
    --target-peak=1000 --hdr-compute-peak=no --tone-mapping=clip "$N/bars.mp4"
show after --vo=gpu-next --target-colorspace-hint=no "$N/patches.png"
{
    echo "-- what mpv said about the bars"
    grep -a -o 'set_tf_named([0-9]*)\|set_primaries_named([0-9]*)\|set_luminances([^)]*)\|set_max_cll([^)]*)\|set_max_fall([^)]*)\|set_mastering[a-z_]*([^)]*)' "$N/bars.trace" | sort -u | tr '\n' ' '
    echo
    grep -a 'wl_display#1.error' "$N/bars.trace" | head -n 2 | sed 's/^/PROTOCOL ERROR /'
    for name in before after; do
        echo "-- the pattern against the capture $name the bars"
        python3 "$ROOT/tools/patches.py" compare "$N/patches.png" "$N/$name.ppm" 2>&1 | tail -n 6
    done
    echo "-- the bars"
    python3 "$ROOT/tools/capture-bars.py" check "$N/bars.ppm" "$SDR" "$PEAK" 2>&1
} >> "$BOX/result.txt" 2>&1
snap "after the captures"
