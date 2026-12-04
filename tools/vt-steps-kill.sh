# Steps for vt-test.sh: SIGKILL while HDR is on.
#
# What cosmic-session does to the compositor when a session ends (logout).
# The compositor cannot clean up; its guard process (`cosmic-comp --hdr-guard`)
# has to take HDR signalling off the connector.
sleep 6
snap "HDR on, before SIGKILL"
echo "guard processes: $(pgrep -f -c -- "^$COMP --hdr-guard")" >> "$BOX/result.txt"
if [ "$(sudo readlink "/proc/$COMP_PID/exe")" = "$COMP" ]; then
    echo "SIGKILL to $COMP_PID" >> "$BOX/result.txt"
    kill -KILL "$COMP_PID" >> "$BOX/result.txt" 2>&1
else
    echo "NOT SIGNALLED: pid '$COMP_PID' is $(sudo readlink "/proc/$COMP_PID/exe")" >> "$BOX/result.txt"
fi
sleep 3
snap "after SIGKILL, still on VT $(sudo fgconsole)"
echo "guard processes left: $(pgrep -f -c -- "^$COMP --hdr-guard")" >> "$BOX/result.txt"
