#!/bin/sh
# Runs as root inside the VM; vm.sh copies it there and calls it with
# NAME (arch|fedora|pop), INSTALL (the package manager's install command) and
# PKG set. Every check prints one line: "ok   ..." or "FAIL ...".
#
#   install          install $PKG, look at what it put where
#   waitsession hdr|stock   wait for the session vm.sh logged into at the login screen
#   session hdr|stock       instead: have greetd start that entry for `tester`
#   logout           end the session
#   look hdr|stock   what runs in that session
#   settings         open Settings > Displays in the running session
#   remove           remove the package, look at what is left
#   gpu              with the host's graphics card in the VM and the HDR session
#                    running: switch HDR on for the real display, read back what
#                    the card is told, show and capture test pictures (/tmp/gt/out)
U=tester
UID_=$(id -u $U)
RUN=/run/user/$UID_
LIB=/usr/lib/cosmic-hdr
SUMS=/var/tmp/cosmic-hdr-stock.sums

ok() { echo "ok   $*"; }
bad() { echo "FAIL $*"; }
# The panics in the journal since the last logout, or since the machine started.
panics() { journalctl -b ${since:+--since "@$since"} --no-pager 2>/dev/null | grep -a 'panicked at'; }
since=$(cat /tmp/since 2>/dev/null)
# Pop!_OS updates COSMIC between releases, and the session says so once: what
# the README describes, not a fault of the package. Anywhere else it is one.
moved_on() { if [ "$NAME" = pop ]; then echo "--   $*"; else bad "$*"; fi; }
flat() { tr '\n' ' ' | cut -c1-300; }
wl() {
    for socket in "$RUN"/wayland-[0-9]*; do
        [ -S "$socket" ] || continue
        case ${socket#"$RUN"/wayland-} in *[!0-9]*) continue ;; esac
        echo "${socket##*/}"
        return
    done
}
comp() { pgrep -u $U -x cosmic-comp | head -n 1; }
# as the user, with the session's own environment (the compositor's)
asuser() {
    p=$(comp)
    path=$(tr '\0' '\n' < "/proc/$p/environ" 2>/dev/null | sed -n 's/^PATH=//p')
    sudo -u $U env XDG_RUNTIME_DIR=$RUN WAYLAND_DISPLAY="$(wl)" PATH="${path:-$PATH}" "$@"
}
cfg() {
    c=$(systemctl cat cosmic-greeter.service 2>/dev/null | grep -o -- '--config [^ ]*' | head -n 1 | cut -d' ' -f2)
    [ -n "$c" ] && [ -f "$c" ] || c=/etc/greetd/config.toml
    echo "$c"
}
verify() {
    case $NAME in
        arch) pacman -Qkk cosmic-hdr 2>&1 | grep -q ' 0 altered files' ;;
        fedora) [ -z "$(rpm -V cosmic-hdr 2>&1)" ] ;;
        pop) [ -z "$(dpkg -V cosmic-hdr 2>&1)" ] ;;
    esac
}
end_session() {
    for s in $(loginctl list-sessions --no-legend 2>/dev/null | awk '{print $1}'); do
        if [ "$(loginctl show-session "$s" -p Name --value 2>/dev/null)" = $U ] &&
            [ "$(loginctl show-session "$s" -p Seat --value 2>/dev/null)" = seat0 ]; then
            loginctl terminate-session "$s"
        fi
    done
    for _ in $(seq 1 20); do [ -z "$(comp)" ] && break; sleep 1; done
}

case $1 in
    install)
        echo "-- install"
        sha256sum /usr/bin/cosmic-comp /usr/bin/cosmic-session /usr/bin/cosmic-settings \
            /usr/bin/start-cosmic /usr/share/wayland-sessions/cosmic.desktop > $SUMS
        echo "   stock: $(cosmic-comp --version 2>&1 | head -n 1)"
        if $INSTALL "$PKG" > /tmp/install.log 2>&1; then ok "the package installs"
        else bad "the package installs: $(tail -n 6 /tmp/install.log | flat)"; fi
        verify && ok "files are as packaged" || bad "files are as packaged"
        out=$(start-cosmic-hdr --check 2>&1)
        case $out in
            "COSMIC would start with $LIB/cosmic-comp"*) ok "start-cosmic-hdr --check: $out" ;;
            *) bad "start-cosmic-hdr --check: $out" ;;
        esac
        case $out in
            *"is in step with the HDR build"*) ok "stock COSMIC and the HDR build are in step" ;;
            *"is not the release"*) moved_on "stock COSMIC is another release than the HDR build is for" ;;
            *) bad "stock COSMIC and the HDR build are in step" ;;
        esac
        for b in /usr/bin/cosmic-hdr $LIB/cosmic-comp $LIB/cosmic-settings; do
            # not through a pipe: that would hide the program's exit status
            if v=$($b --version 2>&1); then ok "$b runs: $(echo "$v" | tail -n 1)"
            else bad "$b runs: $(echo "$v" | flat)"; fi
        done
        miss=$(ldd /usr/bin/cosmic-hdr $LIB/cosmic-comp $LIB/cosmic-settings 2>&1 | grep 'not found' | sort -u | flat)
        [ -z "$miss" ] && ok "every library is there" || bad "libraries missing: $miss"
        e=$(sed -n 's/^Exec=//p' /usr/share/wayland-sessions/cosmic-hdr.desktop 2>/dev/null)
        [ -x "${e%% *}" ] && ok "login entry: $(sed -n 's/^Name=//p' /usr/share/wayland-sessions/cosmic-hdr.desktop | head -n 1) -> $e" ||
            bad "login entry starts '$e'"
        sha256sum -c --quiet $SUMS > /dev/null 2>&1 && ok "stock COSMIC's files are untouched" ||
            bad "stock COSMIC's files changed: $(sha256sum -c $SUMS 2>&1 | grep -v ': OK' | flat)"
        ;;
    waitsession)
        echo "-- session $2"
        for _ in $(seq 1 45); do
            [ -n "$(comp)" ] && [ -n "$(wl)" ] && break
            sleep 1
        done
        [ -n "$(comp)" ] && [ -n "$(wl)" ] || exit 3
        case $2 in hdr) n=cosmic-hdr ;; stock) n=cosmic ;; esac
        ok "picking \"$(sed -n 's/^Name=//p' /usr/share/wayland-sessions/$n.desktop | head -n 1)\" at the login screen and typing the password starts a session"
        ;;
    logout)
        # Ending a session takes the compositor away from programs that are
        # still drawing, and one of COSMIC's own can panic over that. It is
        # listed, but it does not fail the test. A panic of this package's
        # programs, or one that cannot be told apart from theirs, does.
        echo "-- logout"
        since=$(date +%s)
        end_session
        sleep 5
        panics > /tmp/panics
        other=' cosmic-(initial-setup|panel|bg|osd|launcher|app-library|workspaces|notifications|files|files-applet|settings-daemon|idle|applet-[a-z-]*|applets)\[[0-9]*\]: '
        grep -a -v -E "$other" /tmp/panics > /tmp/ours
        [ -s /tmp/ours ] && bad "a program of the package panics at logout: $(head -n 2 /tmp/ours | flat)" ||
            ok "no program of the package panics at logout"
        grep -a -E "$other" /tmp/panics | cut -c1-200 | sed 's/^/--   at logout: /'
        date +%s > /tmp/since
        ;;
    session)
        c=$(cfg)
        [ -f "$c.orig" ] || cp "$c" "$c.orig"
        case $2 in
            hdr) e=$(sed -n 's/^Exec=//p' /usr/share/wayland-sessions/cosmic-hdr.desktop) ;;
            stock) e=$(sed -n 's/^Exec=//p' /usr/share/wayland-sessions/cosmic.desktop) ;;
        esac
        [ -n "$e" ] || { bad "no login entry for $2"; exit 0; }
        { cat "$c.orig"; printf '\n[initial_session]\ncommand = "%s"\nuser = "%s"\n' "$e" $U; } > "$c"
        end_session
        systemctl stop cosmic-greeter.service
        rm -f /run/greetd.run
        systemctl start cosmic-greeter.service
        for _ in $(seq 1 90); do
            [ -n "$(comp)" ] && [ -n "$(wl)" ] && break
            sleep 1
        done
        if [ -n "$(comp)" ] && [ -n "$(wl)" ]; then ok "the $2 entry ($e) starts a session"
        else
            bad "the $2 entry ($e) starts a session: no compositor of $U after 90 s"
            journalctl -b --no-pager -n 25 -u cosmic-greeter.service 2>&1 | sed 's/^/   /' | cut -c1-220
        fi
        ;;
    look)
        echo "-- in the $2 session"
        p=$(comp)
        [ -n "$p" ] || { bad "no compositor runs"; exit 0; }
        exe=$(readlink "/proc/$p/exe")
        case $2 in hdr) want=$LIB/cosmic-comp ;; stock) want=/usr/bin/cosmic-comp ;; esac
        [ "$exe" = "$want" ] && ok "the compositor is $exe" || bad "the compositor is $exe, not $want"
        sleep 8
        [ "$(comp)" = "$p" ] && ok "the compositor stays up" || bad "the compositor was restarted or is gone"
        for part in cosmic-session cosmic-panel cosmic-bg; do
            pgrep -u $U -x $part > /dev/null && ok "$part runs" || bad "$part does not run"
        done
        echo "   display: $(for f in /sys/class/drm/card*-*/status; do echo "$(basename "$(dirname "$f")") $(cat "$f")"; done | flat)"
        echo "   driver: $(basename "$(readlink /sys/class/drm/card*/device/driver 2>/dev/null | head -n 1)")"
        n=$(asuser wayland-info 2>/dev/null | grep -c 'wp_color_manager_v1')
        if [ "$2" = hdr ]; then
            path=$(tr '\0' '\n' < "/proc/$p/environ" | sed -n 's/^PATH=//p')
            case $path in $LIB:*) ok "the session's PATH starts with $LIB" ;; *) bad "the session's PATH is $path" ;; esac
            [ "$n" -ge 1 ] && ok "the colour management protocol is offered" || bad "no wp_color_manager_v1"
            out=$(asuser cosmic-hdr 2>&1); rc=$?
            echo "$out" | sed 's/^/   | /' | cut -c1-200
            if [ $rc -eq 0 ] && echo "$out" | grep -q 'compositor:'; then ok "cosmic-hdr talks to the compositor"
            else bad "cosmic-hdr (exit $rc)"; fi
            echo "$out" | grep -q -i 'HDR on\|HDR is active' && bad "HDR claimed on a display that has none" ||
                ok "no HDR is claimed for the virtual display"
            asuser cosmic-hdr report > /tmp/report.txt 2>&1 && ok "cosmic-hdr report: $(wc -l < /tmp/report.txt) lines" ||
                bad "cosmic-hdr report: $(tail -n 3 /tmp/report.txt | flat)"
            note=$(journalctl -b --no-pager -t start-cosmic-hdr 2>/dev/null | grep -v '^-- ' | tail -n 3 | flat)
            case $note in
                '') ok "the start script had nothing to complain about" ;;
                *"is not the release"*) moved_on "start-cosmic-hdr said: $note" ;;
                *) bad "start-cosmic-hdr said: $note" ;;
            esac
        else
            echo "   colour management protocol in stock: $n"
        fi
        # since the last logout: what ended with the session before is not
        # this session's (see logout)
        panics > /tmp/panics
        [ -s /tmp/panics ] && bad "$(wc -l < /tmp/panics) panics: $(head -n 2 /tmp/panics | flat)" ||
            ok "no panic in the journal"
        ;;
    settings)
        echo "-- Settings > Displays"
        asuser sh -c 'cosmic-settings displays > /tmp/settings.log 2>&1 &'
        sleep 8
        # by program file: the settings daemon's name starts the same way
        exe=$(for s in $(pgrep -u $U -f 'cosmic-settings displays'); do readlink "/proc/$s/exe"; done | grep -m 1 'cosmic-settings$')
        if [ -n "$exe" ]; then
            [ "$exe" = "$LIB/cosmic-settings" ] && ok "Settings is $exe and stays open" || bad "Settings is $exe"
        else
            bad "Settings does not stay open: $(tail -n 4 /tmp/settings.log | flat)"
        fi
        ;;
    gpu)
        T=/tmp/gt
        O=$T/out
        echo "-- the card"
        d=$(for c in /sys/class/drm/card[0-9]; do basename "$(readlink "$c/device/driver")"; done | flat)
        echo "   drivers: $d"
        case $d in *nvidia*) ok "NVIDIA's driver has the card: $(sed -n 's/.*Module *\([^ ]* [^ ]* [^ ]*\) *\([0-9.]*\).*/\2/p' /proc/driver/nvidia/version | head -n 1), kernel $(uname -r)" ;;
            *) bad "no nvidia driver on a card"; exit 0 ;; esac
        echo "   displays: $(for f in /sys/class/drm/card*-*/status; do [ "$(cat "$f")" = connected ] && basename "$(dirname "$f")"; done | flat)"
        [ -n "$(comp)" ] || { bad "no compositor runs"; exit 0; }
        exe=$(readlink "/proc/$(comp)/exe")
        [ "$exe" = $LIB/cosmic-comp ] && ok "the compositor is $exe" || bad "the compositor is $exe"
        sleep 6
        echo "-- before"
        asuser cosmic-hdr 2>&1 | sed 's/^/   | /' | cut -c1-200
        # the first display the compositor can drive as HDR
        OUT=$(asuser cosmic-hdr 2>&1 | awk '/^[A-Za-z0-9-]+: /{name=$1; sub(":","",name)} /compositor:/ && !/not possible/ && name {print name; exit}')
        [ -n "$OUT" ] && ok "the compositor can drive $OUT as HDR" || { bad "no display that can do HDR"; python3 $T/tools/kms-state.py 2>&1 | sed 's/^/   /'; exit 0; }
        python3 $T/tools/kms-state.py 2>&1 | sed 's/^/   /' | cut -c1-300
        echo "-- HDR on"
        # KMS reports the local connector name of the guest's NVIDIA card.
        port=$(printf '%s\n' "$OUT" | sed 's/^card[0-9][0-9]*-//')
        asuser cosmic-hdr on "$OUT" > /dev/null 2>&1 || bad "could not enable HDR"
        asuser cosmic-hdr brightness 200 "$OUT" > /dev/null 2>&1 || bad "could not set brightness"
        asuser cosmic-hdr peak 700 "$OUT" > /dev/null 2>&1 || bad "could not set peak"
        sleep 8
        out=$(asuser cosmic-hdr 2>&1)
        echo "$out" | sed 's/^/   | /' | cut -c1-200
        echo "$out" | grep -A1 "^$OUT:" | grep -q 'HDR is active, peak 700' && ok "the compositor says HDR is active on $OUT, peak 700" ||
            bad "HDR is not active on $OUT"
        k=$(python3 $T/tools/kms-state.py 2>&1)
        echo "$k" | sed 's/^/   /' | cut -c1-300
        echo "$k" | grep "^$port:" | grep -q 'colorspace=BT2020_RGB hdr=eotf2 max=700' && ok "the card is told: BT.2020, PQ, peak 700" ||
            bad "the card is not told HDR for $OUT"
        mkdir -p "$O" && chown "$U" "$O" && rm -f "${O:?}"/* || { bad "cannot prepare capture directory"; exit 1; }
        show() {
            name=$1; shift
            echo "   mpv $name: $*"
            asuser env SHOT_OUTPUT="$OUT" DISPLAY= sh $T/tools/mpv-shot.sh $O/$name.ppm $O/$name.trace \
                --fs-screen-name="$OUT" "$@" 2>&1 | sed 's/^/   /'
            [ -s $O/$name.ppm ] && ok "captured $name" || bad "no capture of $name"
        }
        echo "-- pictures ($(mpv --version 2>&1 | head -n 1 | cut -d' ' -f1-2))"
        show sdr --vo=gpu-next --target-colorspace-hint=no $T/patches.png
        show pq --vo=gpu-next --target-colorspace-hint=yes --target-trc=pq --target-prim=bt.2020 $T/patches.png
        show default --vo=gpu-next $T/patches.png
        show bars --vo=gpu-next --target-colorspace-hint=yes --target-trc=pq --target-prim=bt.2020 \
            --target-peak=1000 --hdr-compute-peak=no --tone-mapping=clip $T/bars.mp4
        show after --vo=gpu-next --target-colorspace-hint=no $T/patches.png
        for name in sdr pq default bars; do
            echo "   $name asked for: $(grep -a -o 'set_tf_named([0-9]*)\|set_primaries_named([0-9]*)\|set_luminances([^)]*)\|set_max_cll([^)]*)' $O/$name.trace | sort -u | flat)"
        done
        # an mpv from before 0.40 does not know the colour protocol: what it
        # shows is no HDR surface, and its captures say nothing about HDR
        grep -a -q 'set_image_description' $O/pq.trace ||
            bad "this mpv does not use wp_color_management_v1, no HDR surface was shown"
        k=$(python3 $T/tools/kms-state.py 2>&1)
        echo "$k" | grep "^$port:" | grep -q 'hdr=eotf2' && ok "still HDR after the pictures" || bad "HDR was lost: $(echo "$k" | grep "^$port:")"
        echo "-- HDR off"
        asuser cosmic-hdr off "$OUT" > /dev/null 2>&1 || bad "could not disable HDR"
        sleep 6
        k=$(python3 $T/tools/kms-state.py 2>&1)
        echo "$k" | sed 's/^/   /' | cut -c1-300
        echo "$k" | grep "^$port:" | grep -q 'colorspace=Default hdr=none' && ok "HDR off: the card is told SDR again" ||
            bad "HDR off did not reach the card"
        asuser cosmic-hdr report "$O/report.txt" >/dev/null 2>&1 && [ -s "$O/report.txt" ] &&
            ok "cosmic-hdr report: $(wc -l < "$O/report.txt") lines" || bad "cosmic-hdr report"
        panics=$(journalctl -b --no-pager 2>/dev/null | grep -a -c 'panicked at')
        [ "$panics" -eq 0 ] && ok "no panic in the journal" ||
            bad "$panics panics: $(journalctl -b --no-pager | grep -a -m 2 'panicked at' | flat)"
        journalctl -b --no-pager -k 2>/dev/null | grep -a -i 'NVRM.*\(Xid\|error\)' | tail -n 5 | sed 's/^/   kernel: /' | cut -c1-220
        ;;
    remove)
        echo "-- remove"
        case $NAME in
            arch) pacman -R --noconfirm cosmic-hdr ;;
            fedora) dnf remove -y cosmic-hdr ;;
            pop) DEBIAN_FRONTEND=noninteractive apt-get purge -y cosmic-hdr ;;
        esac > /tmp/remove.log 2>&1 && ok "the package is removed" || bad "removing: $(tail -n 4 /tmp/remove.log | flat)"
        left=$(ls -d $LIB /usr/bin/cosmic-hdr /usr/bin/start-cosmic-hdr /usr/share/wayland-sessions/cosmic-hdr.desktop 2>/dev/null | flat)
        [ -z "$left" ] && ok "nothing of it is left" || bad "left behind: $left"
        sha256sum -c --quiet $SUMS > /dev/null 2>&1 && ok "stock COSMIC's files are untouched" ||
            bad "stock COSMIC's files changed: $(sha256sum -c $SUMS 2>&1 | grep -v ': OK' | flat)"
        [ "$(readlink "/proc/$(comp)/exe" 2>/dev/null)" = /usr/bin/cosmic-comp ] && ok "the stock session kept running" ||
            bad "the stock session did not survive the removal"
        c=$(cfg); [ -f "$c.orig" ] && mv "$c.orig" "$c"
        end_session
        ;;
esac
exit 0
