# Steps for tools/vt-test.sh: a Windows Vulkan program under Proton inside a
# nested gamescope, on the real HDR output.
#
#   VT_TEST_MAX=420 tools/vt-test.sh <compositor> tools/vt-steps-gamescope.sh
#
# vt-steps-proton.sh with gamescope in between (tools/gamescope-inner.sh):
# `gamescope --backend wayland --hdr-enabled`, tools/winhdr through Proton
# with Wine's X11 driver, the colour cases of tools/vkcases.py. gamescope has
# to find the output HDR (it reads the preferred description of its surface),
# offer the game HDR10 and scRGB, and hand the game's picture on with a
# description this compositor takes: an sRGB, an scRGB and two HDR10
# swapchains showing the same colour have to come out the same in a capture
# of the output. The `pq203` cases give HDR metadata (vkSetHdrMetadataEXT),
# which gamescope 3.17 forwards with overflowed mastering primaries.
#
# The nested version (tools/nested-run.sh <compositor>
# tools/gamescope-inner.sh) does not work: gamescope stalls inside a winit
# compositor and sees no HDR output there.
G="$BOX/gamescope"; rm -rf "$G"; mkdir -p "$G"
OTHER="${VT_OTHER_OUTPUT:-DP-3}"
WAYLAND_DISPLAY="$SOCK" timeout 20 cosmic-randr disable "$OTHER" >> "$BOX/result.txt" 2>&1
sleep 3
snap "$OTHER disabled, before gamescope"
VKCASES_ONLY="${VKCASES_ONLY:-128-128-128,200-150-100}" python3 "$ROOT/tools/vkcases.py" make "$G/cases"
{
    echo "== gamescope $(gamescope --version 2>&1 | grep -o 'version [0-9.]*' | head -n 1)"
    WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" "$ROOT/tools/gamescope-inner.sh" "$G" "$G/cases" 2>&1 | grep -v ' Aborted ' | cut -c1-250
} >> "$BOX/result.txt" 2>&1
snap "after the gamescope cases"
{
    echo "== captures"
    # The 1280x720 window opens in the upper middle of the 4K output.
    VKCASES_AT="${VKCASES_AT:-0.5,0.3}" VKCASES_ONLY="${VKCASES_ONLY:-128-128-128,200-150-100}" python3 "$ROOT/tools/vkcases.py" check "$G" 2>&1 | tail -n 8
    echo "== per case: what the game got, what gamescope found and said"
    for f in "$G"/*.trace; do
        n="$(basename "$f" .trace)"
        echo "$n: $(tr -d '\r' < "$G/$n.out" | grep -a '^chosen\|vkSetHdr\|^presented' | tr '\n' ' ')"
        echo "    host: $(grep -a -o 'uMaxLum: [0-9]*, uRefLum: [0-9]*\|bExposeHDRSupport: [a-z]*' "$G/$n.gamescope" | tr '\n' ' ')"
        echo "    said: $(grep -a -o -E '(creator_params_v1|color_manager_v1)#[0-9]+\.(set_[a-z_]+|create_windows_scrgb)\([^)]*\)' "$f" | sed -E 's/^[a-z_0-9]*#[0-9]+\.//; s/new id [^)]*//' | sort | uniq -c | tr -s ' ' | tr '\n' ';')"
        echo "    set_image_description x$(grep -a -c 'set_image_description(' "$f"), unset x$(grep -a -c 'unset_image_description(' "$f"), ready x$(grep -a -c 'wp_image_description_v1#[0-9]*\.ready' "$f"), failed x$(grep -a -c 'wp_image_description_v1#[0-9]*\.failed' "$f")"
        grep -a 'wl_display#1.error' "$f" | head -n 2 | cut -c1-200 | sed 's/^/    PROTOCOL ERROR /'
        grep -a -i 'assert\|dumped core\|protocol error' "$G/$n.gamescope" | head -n 3 | cut -c1-200 | sed 's/^/    gamescope: /'
    done
    echo "== compositor log, warnings and errors"
    grep -a ' WARN \| ERROR ' "$BOX/comp.log" | grep -v 'Page flip commit failed' | cut -c1-300 | sort | uniq -c | sort -rn | head -n 20
} >> "$BOX/result.txt" 2>&1
