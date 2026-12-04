# Steps for vt-test.sh: HDR settings follow the display, not the connector.
#
# vt-test.sh switched HDR on before the compositor ran, so the setting was
# stored under the connector name, the way older versions and tools that do
# not know the display's id store it. The compositor has to apply it, move
# it to the display's id, and not do so more than once.
CONF="$BOX/config/cosmic/com.system76.CosmicComp/v1/hdr_outputs"
conf() {
    { echo "== $* (hdr_outputs)"; cat "$CONF"; echo; } >> "$BOX/result.txt" 2>&1
}

sleep 6
snap "HDR on at start, from an entry under the connector name"
state "at start"
conf "at start"

# The CLI knows the id from the state now and writes under it.
hdr peak 700 "$OUTPUT"
sleep 3
state "peak 700 through the CLI"
conf "peak 700 through the CLI"

# A tool that only knows the connector name adds an entry beside the id's:
# it wins, and replaces the display's entry.
python3 -B - "$CONF" "$OUTPUT" <<'EOF'
import os, sys
path, output = sys.argv[1:]
text = open(path).read().rstrip().rstrip("}")
text += f'    "{output}": (enabled: true, sdr_brightness_nits: 150, peak_nits: 600,),\n}}\n'
open(path + ".new", "w").write(text)
os.replace(path + ".new", path)
EOF
conf "connector entry written by hand"
sleep 3
snap "peak 600 from the connector entry"
state "connector entry written by hand, 3 s later"
conf "3 s later"

{
    echo "== times the compositor moved an entry (2 expected)"
    journalctl -b _PID="$COMP_PID" -o cat TARGET=cosmic_comp::hdr |
        grep -c 'moving HDR settings'
} >> "$BOX/result.txt" 2>&1
