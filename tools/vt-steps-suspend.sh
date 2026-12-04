# Steps for tools/vt-test.sh: suspend/resume cycles with the test compositor
# in HDR on the active VT. PM_TEST_LEVELS chooses them (default: the two that
# do not put the machine to sleep).
#
# /sys/power/pm_test makes "echo mem > /sys/power/state" run the kernel's
# suspend sequence up to a chosen point, wait five seconds and resume:
# "freezer" stops after freezing the processes, "devices" also suspends and
# resumes every device, the GPU included. The firmware sleep state itself is
# not entered, so the machine cannot fail to wake up from it; what that last
# step does to the display link is not covered.
#
# "real" is a real suspend: the RTC alarm is set REAL_SUSPEND_SECONDS (45)
# ahead, then `systemctl suspend`, as from the desktop. If the alarm does not
# wake the machine it stays asleep until someone presses a key.
LEVELS="${PM_TEST_LEVELS:-freezer devices}"
cap() {
    WAYLAND_DISPLAY="$SOCK" SHOT_OUTPUT="$OUTPUT" timeout 15 \
        "$ROOT/tools/shot/target/debug/shot" "$BOX/suspend-$1.ppm" > /dev/null 2>&1 \
        && echo "capture $1: ok" || echo "capture $1 FAILED"
}
sleep 4
cap 0-start
for level in $LEVELS; do
    kill -0 "$COMP_PID" 2>/dev/null || { echo "compositor gone, not going on to $level"; break; }
    since="$(date '+%Y-%m-%d %H:%M:%S')"
    t0=$(date +%s)
    if [ "$level" = real ]; then
        sync
        sudo -n rtcwake -m no -s "${REAL_SUSPEND_SECONDS:-45}" > /dev/null; rc=$?
        [ $rc = 0 ] || { echo "real: could not set the RTC alarm, not suspending"; break; }
        sudo -n /usr/bin/systemctl suspend; rc=$?
        # sleep does not count the time spent suspended
        for i in $(seq 1 60); do
            sudo -n journalctl -k --since "$since" --no-pager -o cat 2>/dev/null | grep -q 'PM: suspend exit' && break
            sleep 1
        done
        echo "real suspend: systemctl rc=$rc, $(( $(date +%s) - t0 )) s on the clock, kernel: $(sudo -n journalctl -k --since "$since" --no-pager -o cat 2>/dev/null | grep -E 'PM: suspend (entry|exit)' | tr '\n' ';'), compositor $(kill -0 "$COMP_PID" 2>/dev/null && echo alive || echo GONE)"
    else
        echo "$level" | sudo -n tee /sys/power/pm_test > /dev/null
        echo mem | sudo -n tee /sys/power/state > /dev/null; rc=$?
        echo none | sudo -n tee /sys/power/pm_test > /dev/null
        echo "pm_test $level: write rc=$rc, took $(( $(date +%s) - t0 )) s, compositor $(kill -0 "$COMP_PID" 2>/dev/null && echo alive || echo GONE)"
    fi
    # Leave the display alone for a while (kms-state.py probes the connectors,
    # which sends the compositor a hot-plug event), then say from the
    # compositor's own log when it had HDR up again.
    sleep "${SUSPEND_SETTLE:-15}"
    out_at="$(sudo -n journalctl -k --since "$since" --no-pager -o short-iso-precise 2>/dev/null | grep 'PM: suspend exit' | tail -n 1 | cut -d' ' -f1)"
    hdr_at="$(sed 's/\x1b\[[0-9;]*m//g' "$BOX/comp.log" | grep 'cosmic_comp::hdr.*HDR is active' | tail -n 1 | cut -d' ' -f1)"
    if [ -n "$out_at" ] && [ -n "$hdr_at" ]; then
        echo "$level: kernel done $(date -d "$out_at" +%T.%N | cut -c1-12), last 'HDR is active' $(date -d "$hdr_at" +%T.%N | cut -c1-12) ($(python3 -c "import sys,datetime as d; f=lambda t: d.datetime.fromisoformat(t.replace('Z','+00:00')); print(f'{(f(sys.argv[2])-f(sys.argv[1])).total_seconds():+.1f}')" "$out_at" "$hdr_at") s), tty $(cat /sys/class/tty/tty0/active)"
    else
        echo "$level: no times (kernel '$out_at', compositor '$hdr_at')"
    fi
    snap "after the $level cycle"
    cap "$level"
    echo "kernel, $level cycle: $(sudo -n journalctl -k --since "$since" --no-pager -o cat 2>/dev/null \
        | grep -E 'PM: |nvidia|NVRM|Flip event' | cut -c1-110 | sort | uniq -c | sort -rn | head -8 | tr '\n' ';')"
done
echo none | sudo -n tee /sys/power/pm_test > /dev/null
