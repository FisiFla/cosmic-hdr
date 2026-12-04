#!/bin/bash
# usage: vt-test.sh tools/vt-kwin.sh [steps script]
#
# Stands in for the compositor binary in vt-test.sh and runs KWin with a copy
# of the user's saved output settings (HDR and all), to read back what the
# reference implementation programs on the same display. KWin writes only to
# the sandbox config.
cp ~/.config/kwinoutputconfig.json "$XDG_CONFIG_HOME/" 2>/dev/null
# VT_KWIN_PEAK=<nits>: as if the user had set a peak brightness for HDR outputs
if [ -n "$VT_KWIN_PEAK" ]; then
    python3 - "$XDG_CONFIG_HOME/kwinoutputconfig.json" "$VT_KWIN_PEAK" <<'PY'
import json, sys
path, peak = sys.argv[1], int(sys.argv[2])
data = json.load(open(path))
for section in data:
    if section.get("name") == "outputs":
        for output in section["data"]:
            if output.get("highDynamicRange"):
                output["maxPeakBrightnessOverride"] = peak
json.dump(data, open(path, "w"), indent=4)
PY
fi
exec kwin_wayland --drm --no-lockscreen --no-global-shortcuts --exit-with-session "$1"
