#!/bin/bash
# Lends the host's graphics card to a test VM and takes it back, so a guest
# distro drives the real HDR display.
#
#   gpu.sh check       what is in the way (changes nothing)
#   gpu.sh release     end the desktop session, detach the card from its driver,
#                      give it to vfio-pci
#   gpu.sh restore     give the card back to its driver, start the login screen
#   gpu.sh run <cmd>   release, run <cmd>, restore -- whatever <cmd> does
#
# `release` ends every graphical session on the machine, and with it every
# program started from one. Start it from ssh or from a unit of its own:
#
#   sudo systemd-run --unit=gpu-vm --collect tools/distro/gpu.sh run <cmd>
#
# `run` restores on any exit, and a timer restores after GPU_MAX seconds
# (default 3600) even if this script is killed. Log: $GPU_LOG.
set -u
GPU=${GPU:-0000:01:00.0}
DM=${GPU_DM:-plasmalogin.service}
STATE=/run/cosmic-hdr-gpu
GPU_LOG=${GPU_LOG:-/var/log/cosmic-hdr-gpu.log}
GPU_MAX=${GPU_MAX:-3600}
SELF=$(readlink -f "$0")

say() { echo "$(date +%T) $*" | tee -a "$GPU_LOG" >&2; }
funcs() { ls -d /sys/bus/pci/devices/"${GPU%.*}".* | xargs -n 1 basename; }
drv() { basename "$(readlink "/sys/bus/pci/devices/$1/driver" 2>/dev/null)" 2>/dev/null; }
group() { basename "$(readlink "/sys/bus/pci/devices/$1/iommu_group" 2>/dev/null)" 2>/dev/null; }
# processes that hold the card's device nodes. Not the system manager and
# the login manager: they keep the nodes of every card for the sessions, and
# are never to be stopped or killed here.
users() {
    nodes=$(ls "/sys/bus/pci/devices/$GPU/drm" 2>/dev/null | grep -E '^(card|renderD)' | tr '\n' '|')
    for p in /proc/[0-9]*; do
        case "${p#/proc/} $(cat "$p/comm" 2>/dev/null)" in "1 "*|*" systemd-logind") continue ;; esac
        ls -l "$p/fd" 2>/dev/null | grep -q -E "/dev/(nvidia|dri/(${nodes}none)\$)" && echo "${p#/proc/} $(cat "$p/comm" 2>/dev/null)"
    done
}

check() {
    rc=0
    if [ -z "$(ls /sys/kernel/iommu_groups 2>/dev/null)" ]; then
        echo "no   the IOMMU is off: boot with intel_iommu=on (amd_iommu=on) on the kernel command line"; rc=1
    else
        echo "ok   the IOMMU is on"
        g=$(group "$GPU")
        others=$(ls "/sys/kernel/iommu_groups/$g/devices" | grep -v "^${GPU%.*}\." | tr '\n' ' ')
        if [ -z "$others" ]; then echo "ok   the card is alone in its IOMMU group ($g)"
        else echo "no   IOMMU group $g also holds: $others"; rc=1; fi
    fi
    modinfo vfio-pci > /dev/null 2>&1 && echo "ok   vfio-pci is there" || { echo "no   no vfio-pci module"; rc=1; }
    for f in $(funcs); do echo "     $f: driver $(drv "$f")"; done
    echo "     using the card now: $(users | awk '{print $2}' | sort | uniq -c | awk '{printf "%s x%s  ", $2, $1}')"
    s=$(loginctl show-session "$(loginctl show-user "${SUDO_USER:-$USER}" -p Display --value 2>/dev/null)" -p Type --value 2>/dev/null)
    [ -n "${SSH_CONNECTION:-}" ] || [ "$s" = tty ] && echo "ok   this shell is not part of the graphical session" ||
        echo "     this shell is inside the graphical session: release would end it"
    return $rc
}

release() {
    [ "$(id -u)" = 0 ] || { echo "gpu.sh: needs root"; exit 1; }
    check > /dev/null || { check; exit 1; }
    mkdir -p "$STATE"
    for f in $(funcs); do echo "$f $(drv "$f")"; done > "$STATE/drivers"
    # what to start again afterwards: user services that use the card
    : > "$STATE/units"
    users | while read -r pid _; do
        u=$(sed -n 's#.*/\(user@[0-9]*\)\.service/app\.slice/\([^/]*\.service\)$#\1 \2#p' "/proc/$pid/cgroup" 2>/dev/null)
        [ -n "$u" ] && echo "$u" >> "$STATE/units"
    done
    sort -u -o "$STATE/units" "$STATE/units"
    # the safety net first
    systemd-run --quiet --unit=cosmic-hdr-gpu-restore --on-active="$GPU_MAX" "$SELF" restore
    say "release: stopping $DM and the card's users"
    systemctl stop "$DM"
    while read -r um unit; do
        uid=${um#user@}
        say "release: stopping $unit of user $uid"
        systemctl --machine="$uid@.host" --user stop "$unit" 2>> "$GPU_LOG"
    done < "$STATE/units"
    for s in $(loginctl list-sessions --no-legend | awk '$4 ~ /^seat/ {print $1}'); do loginctl terminate-session "$s"; done
    # NVIDIA's persistence daemon holds the card too. Started again afterwards
    # only if it ran: it is not enabled everywhere.
    if systemctl is-active --quiet nvidia-persistenced.service; then
        touch "$STATE/persistenced"
        systemctl stop nvidia-persistenced.service
    fi
    for _ in $(seq 1 30); do [ -z "$(users)" ] && break; sleep 1; done
    if [ -n "$(users)" ]; then
        say "release: still on the card, ending them: $(users | tr '\n' ' ')"
        users | awk '{print $1}' | xargs -r kill 2>/dev/null; sleep 3
        users | awk '{print $1}' | xargs -r kill -9 2>/dev/null; sleep 1
    fi
    for c in /sys/class/vtconsole/vtcon*; do grep -q 'frame buffer' "$c/name" && echo 0 > "$c/bind"; done
    for m in nvidia_drm nvidia_modeset nvidia_uvm nvidia; do
        if lsmod | grep -q "^$m "; then modprobe -r "$m" 2>> "$GPU_LOG" || { say "release: cannot unload $m"; restore; exit 1; }; fi
    done
    modprobe vfio-pci || { say "release: cannot load vfio-pci"; restore; exit 1; }
    for f in $(funcs); do
        [ -e "/sys/bus/pci/devices/$f/driver" ] && echo "$f" > "/sys/bus/pci/devices/$f/driver/unbind"
        echo vfio-pci > "/sys/bus/pci/devices/$f/driver_override"
        echo "$f" > /sys/bus/pci/drivers_probe
        [ "$(drv "$f")" = vfio-pci ] || { say "release: $f did not go to vfio-pci"; restore; exit 1; }
    done
    say "release: the card is with vfio-pci"
}

restore() {
    [ "$(id -u)" = 0 ] || { echo "gpu.sh: needs root"; exit 1; }
    say "restore: start"
    systemctl stop cosmic-hdr-gpu-restore.timer 2>/dev/null
    pkill -f 'qemu-system-x86_64.*vfio-pci' && sleep 3
    pkill -9 -f 'qemu-system-x86_64.*vfio-pci' 2>/dev/null
    for f in $(funcs); do
        echo > "/sys/bus/pci/devices/$f/driver_override"
        [ "$(drv "$f")" = vfio-pci ] && echo "$f" > /sys/bus/pci/drivers/vfio-pci/unbind
    done
    for m in nvidia nvidia_modeset nvidia_uvm nvidia_drm; do modprobe "$m" 2>> "$GPU_LOG"; done
    for f in $(funcs); do [ -e "/sys/bus/pci/devices/$f/driver" ] || echo "$f" > /sys/bus/pci/drivers_probe; done
    sleep 2
    ok=1
    while read -r f want; do
        [ "$(drv "$f")" = "$want" ] || { say "restore: $f has driver '$(drv "$f")', wanted '$want'"; ok=0; }
    done < "$STATE/drivers"
    for c in /sys/class/vtconsole/vtcon*; do grep -q 'frame buffer' "$c/name" && echo 1 > "$c/bind" 2>/dev/null; done
    [ ! -e "$STATE/persistenced" ] || systemctl start nvidia-persistenced.service 2>> "$GPU_LOG"
    systemctl start "$DM" && say "restore: $DM started" || { say "restore: $DM did not start"; ok=0; }
    while read -r um unit; do
        uid=${um#user@}
        systemctl --machine="$uid@.host" --user start "$unit" 2>> "$GPU_LOG" && say "restore: started $unit of user $uid"
    done < "$STATE/units" 2>/dev/null
    if [ $ok = 1 ]; then say "restore: done, the card is back"; rm -rf "$STATE"
    else say "restore: NOT complete. A reboot brings the card back for certain."; return 1; fi
}

case ${1:-} in
    check) check ;;
    release) release ;;
    restore) restore ;;
    run)
        shift
        trap 'restore' EXIT
        trap 'exit 1' INT TERM HUP
        release
        say "run: $*"
        "$@" >> "$GPU_LOG" 2>&1
        say "run: exit $?"
        ;;
    *) sed -n '2,17p' "$0"; exit 1 ;;
esac
