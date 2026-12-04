# Steps for tools/vt-test.sh: a Windows Vulkan program under Proton on the
# real HDR output.
#
# tools/winhdr through tools/proton-run.sh (Proton's Wayland driver, HDR
# enabled), the colour cases of tools/vkcases.py: an sRGB, an scRGB and two
# HDR10 swapchains showing the same colour have to come out the same in a
# capture of the output, with the output staying in HDR throughout.
# Nested version: tools/nested-run.sh <compositor> tools/proton-inner.sh.
P="$BOX/proton"; rm -rf "$P"; mkdir -p "$P"
OTHER="${VT_OTHER_OUTPUT:-DP-3}"
WAYLAND_DISPLAY="$SOCK" timeout 20 cosmic-randr disable "$OTHER" >> "$BOX/result.txt" 2>&1
sleep 3
snap "$OTHER disabled, before Proton"
VKCASES_ONLY="${VKCASES_ONLY:-128-128-128,200-150-100}" python3 "$ROOT/tools/vkcases.py" make "$P/cases"
WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" "$ROOT/tools/proton-inner.sh" "$P" "$P/cases" 2>&1 | cut -c1-250
snap "after the Proton cases"
# The 1280x720 window opens in the upper middle of the 4K output.
VKCASES_AT="${VKCASES_AT:-0.5,0.3}" VKCASES_ONLY="${VKCASES_ONLY:-128-128-128,200-150-100}" python3 "$ROOT/tools/vkcases.py" check "$P"
for m in srgb scrgb pq203 pq; do
    f="$(ls "$P"/$m-*.out 2>/dev/null | head -1)"
    echo "$m: $(tr -d '\r' < "$f" | grep -a '^chosen\|^swapchain\|vkSetHdr' | tr '\n' ' ')"
done
