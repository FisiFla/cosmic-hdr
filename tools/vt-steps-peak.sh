# Steps for vt-test.sh: peak changes while HDR stays on.
#
# A change of the peak is new HDR metadata and nothing else. It should reach
# the display without a modeset (no black screen) where the driver allows
# that, and the compositor must not report SDR in between.
#
# Afterwards, for how each change was carried out and how long it took:
#   journalctl -b -o json _COMM=cosmic-comp   (MESSAGE "New HDR metadata ...",
#   "Changing HDR state", "HDR is active") and the kernel's "Flip event
#   timeout" lines.
sleep 6
snap "HDR on at start"
state "at start"

for peak in 700 600 1000 auto; do
    hdr peak "$peak" "$OUTPUT"
    # the state is read while the change is at most a frame old ...
    sleep 0.3
    state "peak $peak, 0.3 s after"
    sleep 3
    # ... and once it has settled
    snap "peak $peak"
done

# For comparison: SDR brightness does not touch the connector at all.
hdr brightness 250 "$OUTPUT"
sleep 2
state "brightness 250"

XDG_CONFIG_HOME="$BOX/config" XDG_STATE_HOME="$BOX/state" \
    "$CLI" report "$BOX/report.txt" >> "$BOX/result.txt" 2>&1
