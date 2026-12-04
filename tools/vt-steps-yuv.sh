# Steps for vt-test.sh: hardware-decoded video (YCbCr buffers) on a real
# output.
#
# Run as
#   VT_TEST_MAX=300 tools/vt-test.sh <compositor> tools/vt-steps-yuv.sh
#
# mpv plays the patch pattern as video with `--vo=dmabuf-wayland
# --hwdec=vaapi`: the decoder's buffers go to the compositor as they are, and
# what they mean is said through wp_color_representation_v1 (matrix, range)
# and wp_color_management_v1 (transfer function, primaries). Two clips:
#   sdr.mp4  H.264, 8 bit (NV12), BT.709 matrix, limited range
#   hdr.mp4  HEVC, 10 bit (P010), BT.2020 matrix, limited range, PQ, the
#            pattern's white at 203 cd/m²
# Every capture must show the pattern as the capture of the pattern shown as
# a plain SDR picture does (for the PQ clip: as that capture rolled off, which
# is what the compositor does to a capture with HDR content on the display;
# patches.py --rolled). tools/e2e-yuv.sh is the nested version (8 bit only,
# and on the GPU that decodes).
#
# Which driver decodes is libva's choice: for a Wayland client it takes the
# compositor's main device. Where that is NVIDIA (libva-nvidia-driver 0.0.18,
# mpv 0.42) mpv gets no decoder: the driver loads, mpv's probing of its
# surface formats finds none, "[vo/dmabuf-wayland] Loading failed". The runs
# then say "0 dmabuf planes" and their captures show the desktop; the two
# `-own` runs (mpv converting the same clips itself) still count. The last
# run asks for Intel's driver by name, which cannot work on a device that is
# not Intel's and is there to say so in the result.
#
# Needs ffmpeg with libx264 and libx265, mpv and a VA-API driver.
N="$BOX/yuv"
SDR=200
PEAK=700
rm -rf "$N"; mkdir -p "$N"
hdr brightness "$SDR" "$OUTPUT"
hdr peak "$PEAK" "$OUTPUT"
{
    python3 "$ROOT/tools/patches.py" make "$N/patches.png"
    python3 "$ROOT/tools/patches.py" make-pq "$N/pq.yuv"
    ffmpeg -v error -y -loop 1 -framerate 25 -i "$N/patches.png" -t 4 \
        -vf "scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int,format=yuv420p" \
        -c:v libx264 -qp 1 -colorspace bt709 -color_primaries bt709 -color_trc bt709 \
        -color_range tv "$N/sdr.mp4" < /dev/null
    ffmpeg -v error -y -f rawvideo -pix_fmt yuv420p10le -s 1600x1000 -framerate 25 \
        -stream_loop 99 -i "$N/pq.yuv" -t 4 -c:v libx265 \
        -x265-params "log-level=error:qp=4:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:range=limited" \
        -tag:v hvc1 "$N/hdr.mp4" < /dev/null
    ls -l "$N"/*.mp4
} >> "$BOX/result.txt" 2>&1

show() {
    name="$1"; shift
    echo "-- mpv $name: $*" >> "$BOX/result.txt"
    WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" "$ROOT/tools/mpv-shot.sh" \
        "$N/$name.ppm" "$N/$name.trace" --fs-screen-name="$OUTPUT" --loop-file=inf \
        --msg-level=vd=v,vo=v,vaapi=v "$@" >> "$BOX/result.txt" 2>&1
}
# what mpv handed over and said about it
said() {
    {
        echo "$1: $(grep -a -c 'zwp_linux_buffer_params_v1#[0-9]*\.add(' "$N/$1.trace") dmabuf planes, formats $(grep -a -o 'create_immed([^)]*)' "$N/$1.trace" | cut -d, -f4 | sort -u | tr '\n' ' ')"
        echo "    $(grep -a -o 'set_coefficients_and_range([^)]*)\|set_tf_named([0-9]*)\|set_primaries_named([0-9]*)\|set_luminances([^)]*)\|set_max_cll([^)]*)\|set_mastering[a-z_]*([^)]*)' "$N/$1.trace" | sort -u | tr '\n' ' ')"
        grep -a -h -i 'using hardware decoding\|hardware decoding failed\|falling back\|could not\|failed' "$N/$1.trace" "$N/$1.trace.stdout" | sort -u | head -n 6 | sed 's/^/    /'
        grep -a 'wl_display#1.error' "$N/$1.trace" | head -n 2 | sed 's/^/    PROTOCOL ERROR /'
    } >> "$BOX/result.txt" 2>&1
}
same() {
    {
        echo "-- capture $2 against $1"
        python3 "$ROOT/tools/patches.py" compare "$N/$1.ppm" "$N/$2.ppm" --rolled "$SDR" "$PEAK" "$N/$2.trace" 2>&1 | tail -n 6
    } >> "$BOX/result.txt" 2>&1
}

sleep 5
snap "before the videos"
state "before the videos"

# the pattern as a plain SDR picture: what every other capture is held against
show pattern --vo=gpu-next --target-colorspace-hint=no "$N/patches.png"

# 8 bit. mpv calls a limited-range BT.709 clip BT.1886, which the compositor
# converts (rightly) and the capture then is not the pattern: once named
# sRGB, to compare with the pattern, and once as mpv names it, to compare
# with mpv converting the same clip itself.
show sdr-yuv --vo=dmabuf-wayland --hwdec=vaapi \
    --vf=format=gamma=srgb:primaries=bt.709 "$N/sdr.mp4"
said sdr-yuv
same pattern sdr-yuv
show sdr-yuv-own --vo=dmabuf-wayland --hwdec=vaapi "$N/sdr.mp4"
said sdr-yuv-own
show sdr-own --vo=gpu-next --hwdec=no "$N/sdr.mp4"
same sdr-own sdr-yuv-own

# 10 bit, PQ
show hdr-yuv --vo=dmabuf-wayland --hwdec=vaapi "$N/hdr.mp4"
said hdr-yuv
same pattern hdr-yuv
show hdr-own --vo=gpu-next --hwdec=no "$N/hdr.mp4"
same pattern hdr-own
snap "after the videos"

# Intel's driver asked for by name
echo "-- with LIBVA_DRIVER_NAME=iHD" >> "$BOX/result.txt"
export LIBVA_DRIVER_NAME=iHD
show hdr-yuv-ihd --vo=dmabuf-wayland --hwdec=vaapi "$N/hdr.mp4"
unset LIBVA_DRIVER_NAME
said hdr-yuv-ihd
same pattern hdr-yuv-ihd

{
    echo "== compositor log, warnings and errors"
    grep -a ' WARN \| ERROR ' "$BOX/comp.log" | grep -v 'Page flip commit failed' | cut -c1-300 | sort | uniq -c | sort -rn | head -n 20
} >> "$BOX/result.txt" 2>&1
