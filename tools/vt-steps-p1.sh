# Steps for vt-test.sh: what the compositor reports about its outputs
# (the hdr_state key) and the automatic peak.
#
# OUTPUT is the HDR display; OUTPUT2 a display that does not announce HDR.
# Every `snap` and `state` line ends up in work/vt/result.txt.
OUTPUT2="${OUTPUT2:-DP-3}"
sleep 6
snap "HDR on at start, peak as it was saved"
state "at start"

hdr peak 700 "$OUTPUT"
sleep 6
state "peak 700"

hdr peak auto "$OUTPUT"
sleep 6
snap "peak automatic"
state "peak automatic"

# Switched on for a display that does not announce HDR: nothing may happen,
# and the state has to say why.
hdr on "$OUTPUT2"
sleep 4
snap "$OUTPUT2 switched on without the display announcing HDR"
state "$OUTPUT2 on, not forced"

# The explicit override.
hdr force on "$OUTPUT2"
sleep 6
snap "$OUTPUT2 forced"
state "$OUTPUT2 forced"
hdr force off "$OUTPUT2"
hdr off "$OUTPUT2"
sleep 6
snap "$OUTPUT2 off again"

# The report, taken from the running test compositor.
XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" \
    "$CLI" report "$BOX/report.txt" >> "$BOX/result.txt" 2>&1

hdr off "$OUTPUT"
sleep 4
snap "HDR off"
state "HDR off"
