#!/bin/bash
# usage: e2e-yuv.sh [compositor binary]
#
# End-to-end check of wp_color_representation_v1, nested and without a
# display: mpv plays the patch pattern as H.264 in four encodings (BT.601,
# BT.709 and BT.2020 in limited range, BT.709 in full range), decoded by
# VA-API and handed to the compositor as YCbCr buffers
# (`--vo=dmabuf-wayland`). Each run must name its matrix and range through
# the protocol, and its capture must show the pattern's colours.
#
# The matrix and range are what is looked at. mpv is told to call every clip
# sRGB with BT.709 primaries: left alone it tags a limited-range clip as
# BT.1886 and a BT.2020 one with BT.2020 primaries, which the compositor
# then converts, rightly, and the capture no longer shows the pattern.
#
# The nested compositor has to render on the GPU that decodes. Where the
# session runs on another one (NVIDIA with an Intel iGPU beside it):
#
#   __EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json \
#       DRI_PRIME=1 tools/e2e-yuv.sh
#
# Needs ffmpeg with libx264, mpv and a VA-API driver. A compositor window
# opens on the desktop for a few seconds per run.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
BIN="${1:-$ROOT/cosmic-comp/target/debug/cosmic-comp}"
N="$ROOT/work/nested"
Y="$N/yuv"
mkdir -p "$Y"
python3 "$ROOT/tools/patches.py" make "$N/patches.png" || exit 1

# name, the scale filter's matrix, the stream's colorspace tag, range,
# and what the client has to send: coefficients and range of the protocol
CLIPS="
bt601-tv  bt601  smpte170m tv 4 2
bt709-tv  bt709  bt709     tv 2 2
bt709-pc  bt709  bt709     pc 2 1
bt2020-tv bt2020 bt2020nc  tv 6 2
"

fail=0
while read -r name matrix tag range coefficients wire_range; do
    [ -n "$name" ] || continue
    echo "== $name"
    ffmpeg -v error -y -loop 1 -framerate 25 -i "$N/patches.png" -t 4 \
        -vf "scale=out_color_matrix=${matrix}:out_range=${range}:flags=accurate_rnd+full_chroma_int,format=yuv420p" \
        -c:v libx264 -qp 1 -colorspace "$tag" -color_primaries bt709 -color_trc bt709 \
        -color_range "$range" "$Y/$name.mp4" < /dev/null || exit 1
    "$ROOT/tools/nested-run.sh" "$BIN" "$ROOT/tools/mpv-shot.sh" \
        "$Y/$name.ppm" "$Y/$name.trace" --vo=dmabuf-wayland --hwdec=vaapi \
        --vf=format=gamma=srgb:primaries=bt.709 \
        --loop-file=inf "$Y/$name.mp4" < /dev/null || { fail=1; continue; }
    if ! grep -a -q 'zwp_linux_buffer_params_v1#[0-9]*\.add(' "$Y/$name.trace"; then
        echo "FAIL: mpv attached no dmabuf (no hardware decoding?)"; fail=1; continue
    fi
    if ! grep -a -q "set_coefficients_and_range($coefficients, $wire_range)" "$Y/$name.trace"; then
        echo "FAIL: mpv did not send coefficients $coefficients, range $wire_range:"
        grep -a 'wp_color_representation' "$Y/$name.trace" | head -5
        fail=1; continue
    fi
    if grep -a -q 'wl_display#1.error' "$Y/$name.trace"; then
        echo "FAIL: protocol error:"; grep -a 'wl_display#1.error' "$Y/$name.trace"; fail=1; continue
    fi
    python3 "$ROOT/tools/patches.py" compare "$N/patches.png" "$Y/$name.ppm" || fail=1
done <<< "$CLIPS"

# The other way round: the BT.709 clip called BT.601 must come out wrong.
# Otherwise the comparison above could not see a matrix that is ignored.
echo "== bt709-tv, called BT.601"
"$ROOT/tools/nested-run.sh" "$BIN" "$ROOT/tools/mpv-shot.sh" \
    "$Y/lie.ppm" "$Y/lie.trace" --vo=dmabuf-wayland --hwdec=vaapi \
    --vf=format=gamma=srgb:primaries=bt.709:colormatrix=bt.601 \
    --loop-file=inf "$Y/bt709-tv.mp4" < /dev/null || fail=1
if ! grep -a -q "set_coefficients_and_range(4, 2)" "$Y/lie.trace"; then
    echo "FAIL: mpv did not send BT.601"; fail=1
elif python3 "$ROOT/tools/patches.py" compare "$N/patches.png" "$Y/lie.ppm" > "$Y/lie.compare"; then
    echo "FAIL: the capture matches the pattern although the matrix was wrong"; fail=1
else
    tail -1 "$Y/lie.compare"
    echo "differs, as it has to"
fi

[ "$fail" = 0 ] && echo "PASS" || { echo "FAIL"; exit 1; }
