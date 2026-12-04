# Steps for vt-test.sh: outputs going away and coming back while HDR is on.
#
# Disables and re-enables the other output (the HDR output gets a frame from
# the main thread during that modeset) and then the HDR output itself (its
# surface is dropped and made again). The sandbox has its own outputs.ron, so
# the live session's layout is not touched.
OTHER="${VT_OTHER_OUTPUT:-DP-3}"
randr() { WAYLAND_DISPLAY="$SOCK" timeout 20 cosmic-randr "$@" >> "$BOX/result.txt" 2>&1; }

sleep 6
snap "HDR on at start"
randr disable "$OTHER"; sleep 3
snap "$OTHER disabled"
randr enable "$OTHER"; sleep 4
snap "$OTHER enabled again"
randr disable "$OUTPUT"; sleep 3
snap "$OUTPUT (HDR) disabled"
randr enable "$OUTPUT"; sleep 6
snap "$OUTPUT (HDR) enabled again"
