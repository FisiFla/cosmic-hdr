#!/bin/bash
# usage: vm.sh <arch|fedora|pop> base            make the VM: the distribution with stock COSMIC
#        vm.sh <arch|fedora|pop> test <package>  install the package in a fresh copy and check it
#        vm.sh <arch|fedora|pop> start           boot a fresh copy to look around in
#        vm.sh <arch|fedora|pop> ssh [command]   a shell in the running VM
#        vm.sh <arch|fedora|pop> stop
#        vm.sh <arch|fedora|pop> nvidia <package>   make the VM for the real card: base + NVIDIA's
#                                                   driver + the package (the card is not needed)
#        sudo gpu.sh run vm.sh <arch|fedora|pop> gpu   boot that VM with the host's graphics card
#                                                   and check HDR on the real display
#        vm.sh <arch|fedora|pop> gpu-check       compare the captures of that run again
#
# A distribution in a QEMU/KVM machine, from its official cloud image, to see
# what this machine cannot show: that the package installs there, that the
# login entry starts a desktop with the HDR compositor, that stock COSMIC
# still starts beside it, and that removing the package leaves nothing behind.
# Needs qemu-system-x86_64 with KVM, ssh, mkfs.vfat and mcopy. Nothing else is
# installed on the host; everything is under work/distro/vm.
#
# What it cannot show is HDR: the virtual display has none, so the compositor
# must say so and run the desktop in SDR. That is the check.
#
# `test` leaves the VM running (KEEP=0 stops it): `vm.sh <name> ssh`.
# Pictures of the virtual display (what a monitor would show) are taken at
# each stage: work/distro/vm/<name>/*.png. The result is
# work/distro/vm/<name>/result.txt, one line per check: "ok ..." or "FAIL ...".
#
# With the card (`gpu`), the VM has no virtual display and takes no pictures:
# the guest drives the host's monitors, and what it programs is read back
# inside it (tools/kms-state.py). gpu.sh takes the card from the host and
# gives it back; the result is work/distro/vm/<name>/gpu-result.txt.
#
#   VM_MEM (6G), VM_CPUS (8), VM_RES (1920x1080)
#   VM_UEFI=1   boot with UEFI firmware (always with the card)
#   VM_GPU      the card selected by gpu.sh (default 0000:01:00.0)
set -u
HERE="$(dirname "$(readlink -f "$0")")"
ROOT="$(dirname "$(dirname "$HERE")")"
W="$ROOT/work/distro/vm"
name="${1:-}"; what="${2:-}"
case $name in
    arch) port=2231
        url=https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2
        sum=$url.SHA256 ;;
    fedora) port=2232
        rel="${FEDORA_RELEASE:-45}"
        dir=https://dl.fedoraproject.org/pub/fedora/linux/releases/$rel/Cloud/x86_64/images
        url=; sum= ;;
    pop) port=2233
        url=https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img
        sum=https://cloud-images.ubuntu.com/noble/current/SHA256SUMS ;;
    *) sed -n '2,25p' "$0"; exit 1 ;;
esac
D="$W/$name"
mkdir -p "$W/img" "$D"
QMP="$D/qmp.sock"
SSHOPT=(-i "$W/key" -p "$port" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null
    -o LogLevel=ERROR -o ConnectTimeout=5 -o ServerAliveInterval=15)

say() { echo "== $*" >&2; }
guest() { ssh "${SSHOPT[@]}" tester@127.0.0.1 "$@"; }
# a script on stdin, as root in the guest
groot() { ssh "${SSHOPT[@]}" tester@127.0.0.1 'sudo sh -s'; }
qmp() { python3 -B "$HERE/qmp.py" "$QMP" "$@"; }
shot() { sleep "${2:-0}"; qmp screendump "$D/$1.png" && say "picture $D/$1.png"; }
running() { [ -f "$D/pid" ] && kill -0 "$(cat "$D/pid")" 2>/dev/null; }

stop_vm() {
    running || return 0
    guest sudo systemctl poweroff > /dev/null 2>&1
    for _ in $(seq 1 60); do running || break; sleep 1; done
    running && { qmp quit > /dev/null 2>&1; sleep 1; }
    if running; then say "the $name VM did not stop"; return 1; fi
    rm -f "$D/pid"
}

start_vm() {
    # start_vm DISK [more qemu arguments]
    disk="$1"; shift
    running && { echo "vm.sh: the $name VM is running (vm.sh $name stop)"; exit 1; }
    res="${VM_RES:-1920x1080}"
    : > "$D/serial.log"
    hw=()
    if [ -n "${VM_UEFI:-}${GPU_IN:-}" ]; then
        code=/usr/share/edk2/x64/OVMF_CODE.4m.fd
        [ -f "$code" ] || { echo "vm.sh: no UEFI firmware ($code, package edk2-ovmf)"; exit 1; }
        [ -f "$D/vars.fd" ] || cp /usr/share/edk2/x64/OVMF_VARS.4m.fd "$D/vars.fd"
        hw+=(-drive "if=pflash,format=raw,readonly=on,file=$code" -drive "if=pflash,format=raw,file=$D/vars.fd")
    fi
    if [ -n "${GPU_IN:-}" ]; then
        # the card's functions (picture, sound) behind one port, as on the host
        hw+=(-vga none -device "pcie-root-port,id=gpuport,chassis=9,bus=pcie.0")
        for f in /sys/bus/pci/devices/"${GPU_IN%.*}".*; do
            f=$(basename "$f"); n=${f##*.}
            hw+=(-device "vfio-pci,host=$f,bus=gpuport,addr=00.$n$([ "$n" = 0 ] && echo ,multifunction=on)")
        done
    else
        hw+=(-device "VGA,vgamem_mb=64,xres=${res%x*},yres=${res#*x}")
    fi
    qemu-system-x86_64 -enable-kvm -machine q35 -cpu host \
        -smp "${VM_CPUS:-8}" -m "${VM_MEM:-6G}" \
        -drive "file=$disk,if=virtio,format=qcow2,discard=unmap" \
        -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$port-:22" \
        "${hw[@]}" \
        -device virtio-rng-pci -usb -device usb-tablet \
        -display none -qmp "unix:$QMP,server=on,wait=off" \
        -serial "file:$D/serial.log" -pidfile "$D/pid" -daemonize "$@" || exit 1
}

wait_ssh() {
    for _ in $(seq 1 "${1:-150}"); do
        running || { echo "vm.sh: the VM is gone (see $D/serial.log)"; return 1; }
        guest true 2>/dev/null && return 0
        sleep 2
    done
    echo "vm.sh: no ssh after $(( ${1:-150} * 2 )) s (see $D/serial.log)"; return 1
}

fetch_image() {
    if [ "$name" = fedora ]; then
        list="$(curl -sfL "$dir/")" || { echo "vm.sh: cannot list $dir"; exit 1; }
        file="$(grep -o 'Fedora-Cloud-Base-Generic-[^"]*\.qcow2' <<< "$list" | head -n 1)"
        url="$dir/$file"; sum="$dir/$(grep -o 'Fedora-Cloud-[^"]*-CHECKSUM' <<< "$list" | head -n 1)"
    fi
    img="$W/img/$name-$(basename "$url")"
    if [ ! -f "$img" ]; then
        say "downloading $url"
        curl -fL --no-progress-meter -o "$img.part" "$url" || exit 1
        want="$(curl -sfL "$sum" | grep -a -F "$(basename "$url")" | grep -a -o -E '\b[0-9a-f]{64}\b' | head -n 1)"
        have="$(sha256sum "$img.part" | cut -d' ' -f1)"
        [ -n "$want" ] && [ "$want" = "$have" ] || {
            echo "vm.sh: checksum of $(basename "$url") is $have, $sum says ${want:-nothing}"; exit 1; }
        mv "$img.part" "$img"
    fi
}

make_seed() {
    [ -f "$W/key" ] || ssh-keygen -q -t ed25519 -N '' -C cosmic-hdr-vm -f "$W/key"
    t="$(mktemp -d)"
    cat > "$t/user-data" <<EOF
#cloud-config
users:
  - name: tester
    gecos: Tester
    shell: /bin/bash
    sudo: ALL=(ALL) NOPASSWD:ALL
    lock_passwd: false
    plain_text_passwd: tester
    ssh_authorized_keys:
      - $(cat "$W/key.pub")
ssh_pwauth: false
EOF
    printf 'instance-id: cosmic-hdr-%s\nlocal-hostname: %s-vm\n' "$name" "$name" > "$t/meta-data"
    rm -f "$D/seed.img"; truncate -s 2M "$D/seed.img"
    mkfs.vfat -n CIDATA "$D/seed.img" > /dev/null && mcopy -i "$D/seed.img" "$t/user-data" "$t/meta-data" :: || exit 1
    rm -rf "$t"
}

# Stock COSMIC with its login screen, as the distribution packages it.
provision() {
    case $name in
        arch) groot <<'EOF'
set -e
# a mirror that stalls fails the whole transaction; what was fetched stays cached
for try in 1 2 3 4; do
    pacman -Syu --noconfirm --needed --disable-download-timeout cosmic-session cosmic-comp \
        cosmic-settings cosmic-greeter cosmic-panel cosmic-applets cosmic-bg cosmic-launcher \
        cosmic-app-library cosmic-notifications cosmic-osd cosmic-workspaces cosmic-settings-daemon \
        cosmic-icon-theme cosmic-terminal xdg-desktop-portal-cosmic mesa wayland-utils noto-fonts && break
    [ $try = 4 ] && exit 1
    sleep 10
done
systemctl enable cosmic-greeter.service
systemctl set-default graphical.target
EOF
            ;;
        fedora) groot <<'EOF'
set -e
dnf install -y cosmic-session cosmic-comp cosmic-settings cosmic-greeter cosmic-panel \
    cosmic-applets cosmic-bg cosmic-launcher cosmic-app-library cosmic-notifications cosmic-osd \
    cosmic-workspaces cosmic-settings-daemon cosmic-icon-theme cosmic-term \
    xdg-desktop-portal-cosmic mesa-dri-drivers kernel-modules wayland-utils google-noto-sans-fonts
systemctl enable cosmic-greeter.service
systemctl set-default graphical.target
EOF
            ;;
        pop) { cat "$HERE/pop-repo.sh"; cat <<'EOF'; } | groot
# Pop!_OS's own kernel: the cloud image's kernel has no driver for the virtual
# display (that is in linux-modules-extra, which the image leaves out).
apt-get install -y cosmic-session cosmic-greeter wayland-utils linux-system76
systemctl enable cosmic-greeter.service
systemctl set-default graphical.target
EOF
            ;;
    esac
}

# The captures of a `gpu` run against the pattern, and the result file. Here
# and not in the VM: the guest has no picture library. 200 and 700 are the
# SDR brightness and the peak vm-guest.sh sets.
gpu_check() {
    local file ok failed rc
    G="$D/gpu"
    T="$ROOT/work/vt/capture"
    {
        cat "$G/guest.txt" || return 1
        echo
        grep -aq '^ok ' "$G/guest.txt" || echo "FAIL no successful guest checks"
        for file in sdr.ppm pq.ppm default.ppm bars.ppm after.ppm pq.trace default.trace bars.trace after.trace; do
            [ -s "$G/$file" ] || echo "FAIL missing $file"
        done
        if [ -s "$G/sdr.ppm" ]; then
            out=$(python3 "$ROOT/tools/patches.py" compare "$T/patches.png" "$G/sdr.ppm" 2>&1)
            rc=$?
            out=$(echo "$out" | tail -n 1)
            case $rc:$out in 0:"40/40 patches match"*) echo "ok   the SDR capture is the pattern: $out" ;;
                *) echo "FAIL the SDR capture is not the pattern: $out" ;; esac
            # a capture with HDR content on the display is rolled off as a
            # whole: the SDR capture is put through the same before comparing
            for other in pq default after; do
                if [ "$other" != after ] && ! grep -a -q 'set_tf_named(11)' "$G/$other.trace"; then
                    if [ "$other" = pq ]; then
                        echo "FAIL the forced PQ test did not present a PQ surface"
                    else
                        echo "--   default: mpv chose SDR, skipping the optional HDR comparison"
                    fi
                    continue
                fi
                out=$(python3 "$ROOT/tools/patches.py" compare "$G/sdr.ppm" "$G/$other.ppm" --rolled 200 700 "$G/$other.trace" 2>&1)
                rc=$?
                how=$(echo "$out" | head -n 1)
                out=$(echo "$out" | tail -n 1)
                case $rc:$out in 0:"40/40 patches match"*) echo "ok   $other shows the colours of sdr ($how): $out" ;;
                    *) echo "FAIL $other does not show the colours of sdr ($how): $out" ;; esac
            done
            if grep -a -q 'set_tf_named(11)' "$G/bars.trace"; then
                cll=$(grep -a -o 'set_max_cll([0-9]*)' "$G/bars.trace" | head -n 1 | tr -dc 0-9)
                out=$(python3 "$ROOT/tools/capture-bars.py" check "$G/bars.ppm" 200 700 ${cll:+$cll} 2>&1)
                rc=$?
                echo "$out" | sed 's/^/   /'
                case $rc:$out in 0:*"12/12 as expected"*) echo "ok   HDR bars: the capture is rolled off as computed" ;;
                    *) echo "FAIL HDR bars" ;; esac
            else
                echo "FAIL the HDR bars test did not present a PQ surface"
            fi
        fi
    } > "$D/gpu-result.txt" 2>&1 || return 1
    ok=$(grep -ac '^ok ' "$D/gpu-result.txt")
    failed=$(grep -ac '^FAIL ' "$D/gpu-result.txt")
    echo "== $ok ok, $failed failed" >> "$D/gpu-result.txt" || return 1
    grep -aE '^(==|FAIL)' "$D/gpu-result.txt" || return 1
    [ "$ok" -gt 0 ] && [ "$failed" -eq 0 ]
}

install_cmd() {
    case $name in
        arch) echo "pacman -U --noconfirm" ;;
        fedora) echo "dnf install -y" ;;
        pop) echo "env DEBIAN_FRONTEND=noninteractive apt-get install -y" ;;
    esac
}

case $what in
    base)
        stop_vm
        fetch_image; make_seed
        rm -f "$D/base.qcow2" "$D/run.qcow2"
        cp --reflink=auto "$img" "$D/base.qcow2" && qemu-img resize -q "$D/base.qcow2" 24G || exit 1
        start_vm "$D/base.qcow2" -drive "file=$D/seed.img,if=virtio,format=raw,readonly=on"
        wait_ssh 200 || exit 1
        guest cloud-init status --wait > /dev/null 2>&1
        say "installing stock COSMIC in the $name VM"
        provision > "$D/base.log" 2>&1 || { echo "vm.sh: installing COSMIC failed (see $D/base.log)"; tail -n 5 "$D/base.log"; stop_vm; exit 1; }
        {
            echo "== base: $(guest 'grep PRETTY_NAME= /etc/os-release'), kernel $(guest uname -r)"
            guest 'df -h / | tail -n 1'
            guest 'cosmic-comp --version 2>&1 | head -n 1; ls /usr/share/wayland-sessions'
        } | tee "$D/base.txt"
        stop_vm
        say "$D/base.qcow2 is ready"
        ;;
    test)
        pkg="${3:-}"
        [ -f "$pkg" ] || { echo "vm.sh: no package: $pkg"; exit 1; }
        [ -f "$D/base.qcow2" ] || { echo "vm.sh: run vm.sh $name base first"; exit 1; }
        stop_vm
        rm -f "$D/run.qcow2" "$D"/*.png
        qemu-img create -q -f qcow2 -b "$D/base.qcow2" -F qcow2 "$D/run.qcow2" || exit 1
        start_vm "$D/run.qcow2"
        wait_ssh || exit 1
        R="$D/result.txt"
        {
            echo "== $name: $(guest 'grep PRETTY_NAME= /etc/os-release | cut -d= -f2'), kernel $(guest uname -r)"
            echo "== package $(basename "$pkg") $(sha256sum "$pkg" | cut -c1-16)"
        } > "$R"
        scp -q -P "$port" "${SSHOPT[@]:0:2}" "${SSHOPT[@]:4}" "$pkg" "$HERE/vm-guest.sh" tester@127.0.0.1:/tmp/ || exit 1
        g() { guest "sudo NAME=$name INSTALL='$(install_cmd)' PKG=/tmp/$(basename "$pkg") sh /tmp/vm-guest.sh $*" >> "$R" 2>&1; }
        # Log in the way a person does: the session menu of the login screen
        # (the gear), the entry, the password. The places are those of
        # cosmic-greeter 1.12 at 1920x1080. If that starts nothing, greetd is
        # told to start the entry itself, and the result says so.
        login() {
            local y=545; [ "$1" = stock ] && y=509
            sleep 12
            qmp click 754 469 1920 1080; sleep 3
            [ "$1" = hdr ] && shot greeter-menu
            qmp click 722 "$y" 1920 1080; sleep 2
            qmp click 1168 361 1920 1080; sleep 1
            qmp type tester; qmp key ret
            g waitsession "$1" && return
            shot "greeter-$1-nologin"
            echo "   the login screen did not start the $1 session; asking greetd to start it" >> "$R"
            g session "$1"
        }
        say "the login screen before the package"
        shot greeter-before 20
        say "installing the package"
        g install
        say "the login screen with the package"
        guest sudo systemctl restart cosmic-greeter.service
        shot greeter 25
        say "the HDR session"
        login hdr
        shot hdr-session 20
        g look hdr
        g settings
        shot hdr-settings 12
        say "the stock session"
        g logout
        login stock
        shot stock-session 20
        g look stock
        say "removing the package"
        g remove
        guest sudo systemctl restart cosmic-greeter.service
        shot greeter-after 25
        guest 'sudo journalctl -b --no-pager' > "$D/journal.txt" 2>&1
        echo "== $(grep -c '^ok ' "$R") ok, $(grep -c '^FAIL ' "$R") failed" >> "$R"
        [ "${KEEP:-1}" = 0 ] && stop_vm
        grep -E '^(==|FAIL)' "$R"
        ! grep -q '^FAIL ' "$R"
        ;;
    start)
        # the base image as it is, to look around in: changes go to a throwaway copy
        [ -f "$D/base.qcow2" ] || { echo "vm.sh: run vm.sh $name base first"; exit 1; }
        stop_vm
        rm -f "$D/run.qcow2"
        qemu-img create -q -f qcow2 -b "$D/base.qcow2" -F qcow2 "$D/run.qcow2" || exit 1
        start_vm "$D/run.qcow2"
        wait_ssh || exit 1
        ;;
    nvidia)
        # base + the distribution's NVIDIA driver + the package + what the
        # checks need, on the virtual display: the card stays with the host
        pkg="${3:-}"
        [ -f "$pkg" ] || { echo "vm.sh: no package: $pkg"; exit 1; }
        [ -f "$D/base.qcow2" ] || { echo "vm.sh: run VM_UEFI=1 vm.sh $name base first"; exit 1; }
        stop_vm
        rm -f "$D/nvidia.qcow2" "$D/run.qcow2"
        qemu-img create -q -f qcow2 -b "$D/base.qcow2" -F qcow2 "$D/nvidia.qcow2" || exit 1
        VM_UEFI=1 start_vm "$D/nvidia.qcow2"
        wait_ssh || exit 1
        say "installing NVIDIA's driver in the $name VM"
        case $name in
            arch) groot <<'EOF'
set -e
for try in 1 2 3 4; do
    pacman -Syu --noconfirm --needed --disable-download-timeout nvidia-open nvidia-utils libdrm mpv && break
    [ $try = 4 ] && exit 1
    sleep 10
done
EOF
                ;;
            pop) groot <<'EOF'
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update
# the newest driver Pop!_OS has; its modules are built here for the kernel
# that runs (Pop's), so that kernel's headers come along
drv=$(apt-cache search --names-only '^nvidia-driver-[0-9]+(-open)?$' | cut -d' ' -f1 | sort -t- -k3,3n -k4 | tail -n 1)
echo "driver package: $drv"
apt-get install -y "$drv" "linux-headers-$(uname -r)" libdrm-tests mpv
EOF
                ;;
            *) echo "vm.sh: no NVIDIA driver recipe for $name yet"; false ;;
        esac > "$D/nvidia.log" 2>&1 || { echo "vm.sh: installing the driver failed (see $D/nvidia.log)"; tail -n 8 "$D/nvidia.log"; stop_vm; exit 1; }
        scp -q -P "$port" "${SSHOPT[@]:0:2}" "${SSHOPT[@]:4}" "$pkg" tester@127.0.0.1:/tmp/ || exit 1
        guest "sudo $(install_cmd) /tmp/$(basename "$pkg")" >> "$D/nvidia.log" 2>&1 || { echo "vm.sh: the package did not install (see $D/nvidia.log)"; stop_vm; exit 1; }
        # the welcome program would sit in front of the test pictures
        guest 'mkdir -p ~/.config && touch ~/.config/cosmic-initial-setup-done'
        {
            echo "== nvidia: $(guest 'grep PRETTY_NAME= /etc/os-release | cut -d= -f2'), kernels: $(guest 'ls /usr/lib/modules | tr "\n" " "')"
            guest 'echo "driver $(modinfo -F version nvidia 2>&1 | head -n 1)"; start-cosmic-hdr --check 2>&1 | head -n 2; mpv --version | head -n 1'
        } | tee "$D/nvidia.txt"
        stop_vm
        say "$D/nvidia.qcow2 is ready"
        ;;
    gpu)
        # as root, inside `gpu.sh run`: the card is with vfio-pci
        [ "$(id -u)" = 0 ] && [ -n "${VM_GPU:-}" ] ||
            { echo "vm.sh: sudo tools/distro/gpu.sh run $(readlink -f "$0") $name gpu"; exit 1; }
        [ -f "$D/nvidia.qcow2" ] || { echo "vm.sh: run vm.sh $name nvidia <package> first"; exit 1; }
        owner=$(stat -c %U:%G "$ROOT") || exit 1
        G="$D/gpu"
        R="$G/guest.txt"
        T="$ROOT/work/vt/capture"
        [ -f "$T/patches.png" ] && [ -f "$T/bars.mp4" ] || { echo "vm.sh: no test pictures in $T (tools/vt-steps-capture.sh makes them)"; exit 1; }
        running && { echo "vm.sh: the $name VM is already running"; exit 1; }
        rm -rf "$D/run.qcow2" "$G" || exit 1
        mkdir -p "$G" || exit 1
        qemu-img create -q -f qcow2 -b "$D/nvidia.qcow2" -F qcow2 "$D/run.qcow2" || exit 1
        echo "== $name with the host's graphics card, $(date '+%F %T')" > "$R"
        GPU_IN="$VM_GPU" start_vm "$D/run.qcow2"
        if wait_ssh 120; then
            echo "== $(guest 'grep PRETTY_NAME= /etc/os-release | cut -d= -f2'), kernel $(guest uname -r)" >> "$R"
            guest 'mkdir -p /tmp/gt/tools/shot/target/debug'
            s=(scp -q -P "$port" "${SSHOPT[@]:0:2}" "${SSHOPT[@]:4}")
            "${s[@]}" "$HERE/vm-guest.sh" "$T/patches.png" "$T/bars.mp4" tester@127.0.0.1:/tmp/gt/ &&
                "${s[@]}" "$ROOT/tools/kms-state.py" "$ROOT/tools/mpv-shot.sh" tester@127.0.0.1:/tmp/gt/tools/ &&
                "${s[@]}" "$ROOT/tools/shot/target/debug/shot" tester@127.0.0.1:/tmp/gt/tools/shot/target/debug/ ||
                echo "FAIL copying the tools into the VM" >> "$R"
            g() { guest "sudo NAME=$name sh /tmp/gt/vm-guest.sh $*" >> "$R" 2>&1; }
            g session hdr || echo "FAIL starting the guest session" >> "$R"
            g gpu || echo "FAIL running guest GPU checks" >> "$R"
            "${s[@]}" 'tester@127.0.0.1:/tmp/gt/out/*' "$G/" 2>> "$R" ||
                echo "FAIL fetching the captures" >> "$R"
            guest 'sudo journalctl -b --no-pager' > "$G/journal.txt" 2>&1
        else
            echo "FAIL the VM did not come up with the card (see $D/serial.log)" >> "$R"
        fi
        stop_vm || echo "FAIL stopping the VM" >> "$R"
        result=0
        gpu_check || result=$?
        chown -R "$owner" "$D" || exit 1
        exit "$result"
        ;;
    gpu-check)
        [ -f "$D/gpu/guest.txt" ] || { echo "vm.sh: no captures of a gpu run in $D/gpu"; exit 1; }
        gpu_check
        ;;
    ssh) shift 2; guest "$@" ;;
    stop) stop_vm ;;
    *) sed -n '2,25p' "$0"; exit 1 ;;
esac
