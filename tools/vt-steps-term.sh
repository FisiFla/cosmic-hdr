# Steps for vt-test.sh: SIGTERM while HDR is on.
#
# The compositor has to take HDR signalling off the connector on its way out.
# /proc of the session's processes is not readable for other sessions of the
# same user (login sessions get CAP_WAKE_ALARM), hence sudo.
sleep 6
snap "HDR on, before SIGTERM"
if [ "$(sudo readlink "/proc/$COMP_PID/exe")" = "$COMP" ]; then
    echo "SIGTERM to $COMP_PID" >> "$BOX/result.txt"
    kill -TERM "$COMP_PID" >> "$BOX/result.txt" 2>&1
else
    echo "NOT SIGNALLED: pid '$COMP_PID' is $(sudo readlink "/proc/$COMP_PID/exe")" >> "$BOX/result.txt"
fi
sleep 3
snap "after SIGTERM, still on VT $(sudo fgconsole)"
