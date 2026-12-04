#!/bin/bash
# usage: gamescope-inner.sh <dir> <cases file>
#
# proton-inner.sh with gamescope in between: every case of the cases file is
# shown by tools/winhdr under Proton inside a nested gamescope
# (`--backend wayland --hdr-enabled`), the way a game runs with HDR in a
# gamescope window. Runs inside nested-run.sh, as a step of vt-test.sh, or in
# a running session (WAYLAND_DISPLAY set; SHOT_OUTPUT names the output the
# window opens on).
#
# Inside gamescope a game is an X11 client: Wine's X11 driver, and the
# swapchain's colour spaces come from gamescope's Vulkan layer
# (ENABLE_GAMESCOPE_WSI=1), not from the compositor. A Wayland client inside
# gamescope (--expose-wayland) is offered no HDR colour space at all, so
# tools/vkhdr cannot stand in here. What reaches the compositor is
# gamescope's own surface: <name>.trace is gamescope's protocol trace (what it
# binds, what it says the surface holds), <name>.gamescope its messages,
# <name>.out winhdr's output.
#
# GAMESCOPE_ARGS: further arguments for gamescope (-f for fullscreen).
# The capture is taken PROTON_SETTLE seconds (default 4) after winhdr said
# which swapchain format it chose.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
EXE="$ROOT/tools/winhdr/target/x86_64-pc-windows-gnu/debug/winhdr.exe"
dir="$1"; cases="$2"
command -v gamescope > /dev/null || { echo "no gamescope"; exit 1; }
winpath() { printf 'Z:%s' "$1" | tr / '\\'; }
rc=0
while read -r name mode r g b nits; do
    [ -n "$name" ] || continue
    : > "$dir/$name.out"
    # the trace is gamescope's only: the game's side is X11
    # shellcheck disable=SC2086
    WAYLAND_DEBUG=1 timeout "${GAMESCOPE_TIMEOUT:-120}" gamescope --backend wayland --hdr-enabled \
        -W 1280 -H 720 $GAMESCOPE_ARGS -- \
        env -u WAYLAND_DEBUG PROTON_ENABLE_WAYLAND=0 ENABLE_GAMESCOPE_WSI=1 \
        ${nits:+VKHDR_MAX_NITS=$nits} WINHDR_LOG="$(winpath "$dir/$name.out")" \
        "$ROOT/tools/proton-run.sh" "$EXE" "$mode" "$r" "$g" "$b" "${PROTON_SECONDS:-9}" \
        > /dev/null 2> "$dir/$name.raw" < /dev/null &
    pid=$!
    for _ in $(seq 1 300); do
        grep -a -q '^chosen' "$dir/$name.out" && break
        kill -0 $pid 2>/dev/null || break
        sleep 0.2
    done
    if grep -a -q '^chosen' "$dir/$name.out"; then
        sleep "${PROTON_SETTLE:-4}"
        "$ROOT/tools/shot/target/debug/shot" "$dir/$name.ppm" > /dev/null || rc=1
    else
        echo "$name: no swapchain: $(tr -d '\r' < "$dir/$name.out" | grep -a -v '^offered' | head -2 | cut -c1-200 | tr '\n' ' ')"
        rc=1
    fi
    wait $pid
    sed 's/\x1b\[[0-9;]*m//g' "$dir/$name.raw" | grep -a '^\[[0-9:.]*\] ' > "$dir/$name.trace"
    sed 's/\x1b\[[0-9;]*m//g' "$dir/$name.raw" | grep -a -v '^\[[0-9:.]*\] ' > "$dir/$name.gamescope"
    rm -f "$dir/$name.raw"
done < "$cases"
exit $rc
