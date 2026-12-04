#!/bin/bash
# Kiosk child of the compositor under test (see vt-inner.sh). Publishes the
# Wayland socket name and the compositor's pid, and keeps the compositor
# alive until vt-test.sh asks for a clean stop by creating the `stop` file.
echo "$PPID" > "$VT_BOX/pid"
echo "$WAYLAND_DISPLAY" > "$VT_BOX/socket"
while [ ! -e "$VT_BOX/stop" ]; do sleep 0.3; done
exit 0
