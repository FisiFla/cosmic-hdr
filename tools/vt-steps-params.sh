# Steps for vt-test.sh: HDR parameter changes on an idle screen.
#
# Nothing reads the device between a change and the wait after it (reading
# connectors makes nvidia send a change event, which wakes the compositor),
# so the log shows how long each change takes on its own.
sleep 6
hdr off "$OUTPUT"
sleep 4
hdr on "$OUTPUT"
hdr brightness 300 "$OUTPUT"
hdr peak 1000 "$OUTPUT"
sleep 8
snap "on, 300, 1000 in quick succession, 8 s later"
sleep 2
hdr brightness 250 "$OUTPUT"
sleep 6
hdr peak 900 "$OUTPUT"
sleep 6
snap "then 250, then peak 900, 6 s apart"
