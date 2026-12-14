#!/bin/bash
# Lends the host's NVIDIA card to a test VM and takes it back.
#
#   gpu.sh check       check the device, IOMMU group and card users
#   gpu.sh release     lend the card to vfio-pci until restore or timeout
#   gpu.sh restore     return the card after a manual release
#   gpu.sh run <cmd>   release, run <cmd> in its own scope, restore on exit
#
# Save your work and log out first. Stopping GPU_DM may end desktop sessions.
# Remaining card users block release. Run from SSH or a separate service.
#
#   sudo systemd-run --unit=gpu-vm --collect tools/distro/gpu.sh run <cmd>
#
# A timer restores after GPU_MAX seconds (default 3600), even if this script
# is killed. For manual release, stop the VM yourself before restoration.
set -u
GPU=${GPU:-${VM_GPU:-0000:01:00.0}}
DM=${GPU_DM:-plasmalogin.service}
STATE=/run/cosmic-hdr-gpu
GPU_LOG=${GPU_LOG:-/var/log/cosmic-hdr-gpu.log}
GPU_MAX=${GPU_MAX:-3600}
SELF=$(readlink -f "$0")

say() { echo "$(date +%T) $*" | tee -a "$GPU_LOG" >&2; }
drv() {
    local driver
    if [ -L "$1/driver" ]; then
        driver=$(readlink "$1/driver") || return 1
        echo "${driver##*/}"
    fi
}

# Check the actual nodes of this card. Never signal a holder, even when a
# desktop program or compute job takes a long time to close.
users() {
    local p fd node logind
    logind=$(systemctl show --property=MainPID --value systemd-logind.service) || return 1
    for p in /proc/[0-9]*; do
        case ${p#/proc/} in 1|"$logind") continue ;; esac
        for fd in "$p"/fd/*; do
            for node in "$@"; do
                if [[ $fd -ef $node ]]; then
                    echo "${p#/proc/} ($node)"
                    continue 3
                fi
            done
        done
    done
}

check() {
    local dev peer node minor tool
    [[ $GPU =~ ^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]$ && ${VM_GPU:-$GPU} = "$GPU" ]] ||
        { echo "gpu.sh: invalid GPU or conflicting VM_GPU"; return 1; }
    [[ $DM =~ ^[[:alnum:]][[:alnum:]_.@-]*\.service$ ]] ||
        { echo "gpu.sh: GPU_DM must name one service"; return 1; }
    dev=/sys/bus/pci/devices/$GPU
    [[ $(drv "$dev") = nvidia && $(cat "$dev/class") = 0x03* ]] ||
        { echo "gpu.sh: $GPU is not an NVIDIA display with its driver"; return 1; }
    functions=(/sys/bus/pci/devices/"${GPU%.*}".[0-7])
    for dev in "${functions[@]}"; do
        [ -d "$dev/iommu_group/devices/${dev##*/}" ] ||
            { echo "gpu.sh: missing IOMMU group for $dev"; return 1; }
        for peer in "$dev"/iommu_group/devices/*; do
            [[ ${peer##*/} = "${GPU%.*}".[0-7] ]] ||
                { echo "gpu.sh: $dev shares an IOMMU group with ${peer##*/}"; return 1; }
        done
        [[ $(drv "$dev") != vfio-pci && -e "$dev/driver_override" &&
            $(cat "$dev/driver_override") = '(null)' ]] ||
            { echo "gpu.sh: $dev has a driver override or is already assigned"; return 1; }
    done
    minor=$(awk '/^Device Minor:/ {print $NF}' "/proc/driver/nvidia/gpus/$GPU/information") || return 1
    [[ $minor =~ ^[0-9]+$ && -c /dev/nvidia$minor ]] ||
        { echo "gpu.sh: cannot identify the device node of $GPU"; return 1; }
    nodes=("/dev/nvidia$minor")
    for node in /sys/bus/pci/devices/"$GPU"/drm/*; do
        [ ! -c "/dev/dri/${node##*/}" ] || nodes+=("/dev/dri/${node##*/}")
    done
    modinfo vfio-pci >/dev/null || return 1
    for tool in flock systemd-run systemctl; do
        command -v "$tool" >/dev/null || { echo "gpu.sh: missing $tool"; return 1; }
    done
    [ ! -e "$STATE" ] || { echo "gpu.sh: release already in progress, see gpu.sh restore"; return 1; }
    echo "ok   $GPU can be isolated. Current users:"
    users "${nodes[@]}"
}

stop_service() {
    if systemctl is-active --quiet "$1"; then
        echo "$1" >> "$STATE/services" && systemctl stop "$1" || return 1
    fi
}

release() {
    local dev old busy i cards
    modprobe vfio-pci || return 1
    stop_service "$DM" || return 1
    # The persistence daemon is global. Leave it alone on multi-GPU hosts.
    cards=(/proc/driver/nvidia/gpus/*)
    if [ "${#cards[@]}" -eq 1 ]; then
        stop_service nvidia-persistenced.service || return 1
    fi
    for ((i=0; i<30; ++i)); do
        busy=$(users "${nodes[@]}") || return 1
        [ -z "$busy" ] && break
        sleep 1
    done
    [ -z "$busy" ] || { say "release: $GPU is still in use by $busy"; return 1; }
    # Bind this slot's functions individually. Other cards keep their modules.
    for dev in "${functions[@]}"; do
        old=$(drv "$dev") || return 1
        [[ $old != vfio-pci && $(cat "$dev/driver_override") = '(null)' ]] || return 1
        echo "$dev $old" >> "$STATE/drivers" || return 1
        echo vfio-pci > "$dev/driver_override" || return 1
        if [ -n "$old" ]; then echo "${dev##*/}" > "$dev/driver/unbind" || return 1; fi
        echo "${dev##*/}" > /sys/bus/pci/drivers_probe || return 1
        [ "$(drv "$dev")" = vfio-pci ] || { say "release: $dev did not go to vfio-pci"; return 1; }
    done
    say "release: $GPU is with vfio-pci"
}

restore_driver() {
    local dev=$1 want=$2 current override group busy node vfio
    current=$(drv "$dev") || return 1
    override=$(cat "$dev/driver_override") || return 1
    # A previous attempt may already have returned this function to the host.
    [[ $current != "$want" || $override != '(null)' ]] || return 0
    [[ -z $current || $current = "$want" || $current = vfio-pci ]] || return 1
    [[ $override = vfio-pci || $override = '(null)' ]] || return 1
    if [ "$current" = vfio-pci ]; then
        [ "$override" = vfio-pci ] || return 1
        group=$(readlink "$dev/iommu_group") || return 1
        vfio=("/dev/vfio/${group##*/}")
        for node in "$dev"/vfio-dev/vfio*; do
            [ ! -e "$node" ] || vfio+=("/dev/vfio/devices/${node##*/}")
        done
        busy=$(users "${vfio[@]}") || return 1
        [ -z "$busy" ] || { say "restore: $dev still in use by $busy"; return 1; }
        echo "${dev##*/}" > "$dev/driver/unbind" || return 1
    fi
    if [ "$override" = vfio-pci ]; then echo > "$dev/driver_override" || return 1; fi
    if [ -n "$want" ] && [ ! -e "$dev/driver" ]; then
        echo "${dev##*/}" > /sys/bus/pci/drivers_probe || return 1
    fi
    [ "$(drv "$dev")" = "$want" ]
}

discard_state() {
    rm -f "$STATE/owner" "$STATE/services" "$STATE/drivers" && rmdir "$STATE"
}

restore() {
    local owner dev want unit rc=0
    flock 9 || return 1
    [ -d "$STATE" ] || return 0
    read -r owner < "$STATE/owner" || return 1
    [[ $owner = cosmic-hdr-gpu-* && -f $STATE/drivers && -f $STATE/services ]] || return 1
    # A delayed timer or EXIT trap may belong to a previous run.
    [ -z "${1:-}" ] || [ "$owner" = "$1" ] || return 0
    rm -f "$STATE/$owner" || return 1
    if systemctl is-active --quiet "$owner.scope"; then
        systemctl stop "$owner.scope" || return 1
    fi
    while read -r dev want; do
        restore_driver "$dev" "$want" || { say "restore: could not return $dev to $want"; rc=1; }
    done < "$STATE/drivers"
    [ "$rc" = 0 ] || return 1
    while read -r unit; do
        systemctl is-active --quiet "$unit" || systemctl start "$unit" || rc=1
    done < "$STATE/services"
    [ "$rc" = 0 ] || return 1
    systemctl stop "$owner.timer" 2>/dev/null || true
    discard_state || return 1
    say "restore: done"
}

finish() {
    local rc=$?
    trap - EXIT INT TERM HUP
    if ! restore "$run"; then
        say "restore failed, check $STATE and retry gpu.sh restore"
        [ "$rc" != 0 ] || rc=1
    fi
    exit "$rc"
}

begin() {
    flock -n 9 || { echo "gpu.sh: another operation is in progress"; return 1; }
    check || return 1
    run=cosmic-hdr-gpu-$(cat /proc/sys/kernel/random/uuid) || return 1
    mkdir -m 700 "$STATE" || return 1
    if ! { echo "$run" > "$STATE/owner" && : > "$STATE/drivers" && : > "$STATE/services" &&
           systemd-run --quiet --expand-environment=no --unit="$run" --on-active="$GPU_MAX" "$SELF" restore "$run" &&
           systemctl is-active --quiet "$run.timer"; }; then
        say "release: could not arm recovery timer"
        systemctl stop "$run.timer" 2>/dev/null || true
        discard_state
        return 1
    fi
    trap finish EXIT
    trap 'exit 1' INT TERM HUP
    release || return 1
    : > "$STATE/$run" || return 1
    flock -u 9
}

case ${1:-} in
    check) check; exit $? ;;
    run) [ "$#" -ge 2 ] || { echo "gpu.sh: missing command"; exit 1; } ;;
    restore | release) ;;
    *) sed -n '2,14p' "$0"; exit 1 ;;
esac
[ "$(id -u)" = 0 ] || { echo "gpu.sh: needs root"; exit 1; }
exec 9>"$STATE.lock" || exit 1
case $1 in
    restore) restore "${2:-}" ;;
    release) begin || exit 1; trap - EXIT ;;
    run)
        shift
        begin || exit 1
        say "run: $*"
        # If recovery started before the scope existed, the marker is gone.
        # Otherwise the timer can now stop the scope including daemonized QEMU.
        VM_GPU="$GPU" systemd-run --quiet --scope --expand-environment=no --unit="$run.scope" -- \
            /bin/bash -c '[ -f "$0" ] && exec "$@"' "$STATE/$run" "$@" 9>&- >> "$GPU_LOG" 2>&1
        status=$?
        say "run: exit $status"
        exit "$status"
        ;;
esac
