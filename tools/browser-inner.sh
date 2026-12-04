#!/bin/bash
# usage: browser-inner.sh <dir> [URL]
#
# HDR video in a browser. Runs inside nested-run.sh or from vt-test.sh steps
# (WAYLAND_DISPLAY set; SHOT_OUTPUT for the output to capture).
#
# Makes an HDR10 clip (VP9 profile 2, PQ, BT.2020): the left half 100 cd/m2
# grey, the right half 203 cd/m2, which is what PQ video uses for white. It is
# shown first by mpv (the reference: mpv's HDR path is tested by e2e-mpv.sh),
# then by Chrome with a new, empty profile under <dir>, started fullscreen on
# a page that holds nothing but the video. With a URL, Chrome opens that
# instead of the local page (BROWSER_SETTLE seconds, default 12, before the
# capture). Chrome's Wayland protocol trace goes to <dir>/chrome.trace.
# CHROME_FLAGS replaces the one feature flag given by default.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
CHROME="${CHROME:-/opt/google/chrome/google-chrome}"
dir="$1"; url="$2"
mkdir -p "$dir"
clip="$dir/hdr.webm"
if [ ! -s "$clip" ]; then
    # 10-bit limited range: code = 64 + 876 * PQ(nits). 100 -> 509, 203 -> 573.
    ffmpeg -hide_banner -loglevel error -y -f lavfi -i nullsrc=s=1280x720:r=30 -t 20 \
        -vf "format=yuv420p10le,geq=lum='if(lt(X,W/2),509,573)':cb=512:cr=512,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc:range=tv" \
        -c:v libvpx-vp9 -profile:v 2 -pix_fmt yuv420p10le -b:v 1M \
        -color_primaries bt2020 -color_trc smpte2084 -colorspace bt2020nc -color_range tv \
        "$clip" || exit 1
fi
cat > "$dir/page.html" <<'HTML'
<!doctype html>
<html><head><meta charset="utf-8"><title>hdr</title>
<style>html,body{margin:0;height:100%;background:#000;overflow:hidden}
video{width:100vw;height:100vh;object-fit:fill;display:block}</style></head>
<body><video src="hdr.webm" autoplay loop muted playsinline></video>
<script>
// The title ends up in the Wayland trace: what the page sees of the display
// and whether the video plays.
const v = document.querySelector("video");
setInterval(() => {
    document.title = "hdr: " + matchMedia("(dynamic-range: high)").matches
        + " video-hdr: " + matchMedia("(video-dynamic-range: high)").matches
        + " gamut: " + ["rec2020", "p3", "srgb"].find(g => matchMedia(`(color-gamut: ${g})`).matches)
        + " video: " + v.videoWidth + "x" + v.videoHeight + " state " + v.readyState
        + " t " + v.currentTime.toFixed(1) + " err " + (v.error ? v.error.code + " " + v.error.message : "none");
}, 1000);
</script></body></html>
HTML
MPV_SETTLE="${MPV_SETTLE:-5}" "$ROOT/tools/mpv-shot.sh" "$dir/mpv.ppm" "$dir/mpv.trace" \
    --vo=gpu-next --loop=inf ${SHOT_OUTPUT:+--fs-screen-name="$SHOT_OUTPUT"} "$clip" > /dev/null 2>&1 \
    || echo "mpv capture FAILED"
sleep 1
rm -rf "$dir/profile"
WAYLAND_DEBUG=1 "$CHROME" --user-data-dir="$dir/profile" --no-first-run --no-default-browser-check \
    --password-store=basic --disable-sync --disable-background-networking --disable-component-update \
    --ozone-platform=wayland --autoplay-policy=no-user-gesture-required \
    ${CHROME_FLAGS---enable-features=WaylandWpColorManagerV1} \
    --start-fullscreen --kiosk "${url:-file://$dir/page.html}" \
    > "$dir/chrome.stdout" 2> "$dir/chrome.trace" < /dev/null &
chrome=$!
sleep "${BROWSER_SETTLE:-12}"
"$ROOT/tools/shot/target/debug/shot" "$dir/chrome.ppm" > /dev/null || echo "chrome capture FAILED"
kill $chrome 2>/dev/null
for _ in $(seq 1 50); do kill -0 $chrome 2>/dev/null || break; sleep 0.2; done
pkill -KILL -f -- "--user-data-dir=$dir/profile" 2>/dev/null
wait $chrome 2>/dev/null
python3 - "$dir" <<'PY'
import sys
from PIL import Image
for name in ("mpv", "chrome"):
    try:
        im = Image.open(f"{sys.argv[1]}/{name}.ppm").convert("RGB")
    except OSError as e:
        print(f"{name}: no capture ({e})")
        continue
    w, h = im.size
    print(f"{name}: {w}x{h}  left (100 cd/m2) {im.getpixel((w // 4, h // 2))}  "
          f"right (203 cd/m2) {im.getpixel((3 * w // 4, h // 2))}")
PY
t="$dir/chrome.trace"
echo "chrome: binds wp_color_manager_v1: $(grep -a -c 'wl_registry#[0-9]*\.bind([^)]*wp_color_manager_v1' "$t")"
echo "chrome: set_image_description: $(grep -a -c 'wp_color_management_surface_v1#[0-9]*\.set_image_description' "$t")"
echo "chrome: descriptions made: $(grep -a -o -E '(set_tf_named|set_primaries_named|set_luminances|set_max_cll|set_max_fall|set_mastering_luminance|set_tf_power|create_windows_scrgb)\([^)]*\)' "$t" | sort | uniq -c | tr -s ' ' | tr '\n' ';')"
echo "chrome: buffer formats: $(grep -a -o -E 'zwp_linux_buffer_params_v1#[0-9]+\.create(_immed)?\([^)]*\)' "$t" | sed -E 's/.*\(//; s/\)//' | awk -F', ' '{print $(NF-1)}' | sort | uniq -c | tr -s ' ' | tr '\n' ';')"
echo "chrome: page title: $(grep -a -o 'set_title("[^"]*")' "$t" | tail -1)"
