# Steps for vt-test.sh: mode and adaptive-sync changes on the HDR output while
# HDR is on. Every one is a modeset of that output; HDR has to be signalled
# again after each. The sandbox has its own outputs.ron, so the live session's
# modes are not touched.
randr() { WAYLAND_DISPLAY="$SOCK" timeout 20 cosmic-randr "$@" >> "$BOX/result.txt" 2>&1; }

sleep 6
snap "HDR on at start"
randr mode "$OUTPUT" 3840 2160 --refresh 60; sleep 5
snap "3840x2160@60"
randr mode "$OUTPUT" 1920 1080 --refresh 60; sleep 5
snap "1920x1080@60"
randr mode "$OUTPUT" 3840 2160 --refresh 119.88 --adaptive-sync false; sleep 5
snap "3840x2160@119.88, adaptive sync off"
randr mode "$OUTPUT" 3840 2160 --refresh 119.88 --adaptive-sync true; sleep 5
snap "3840x2160@119.88, adaptive sync on"
