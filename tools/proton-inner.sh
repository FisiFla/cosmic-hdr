#!/bin/bash
# usage: proton-inner.sh <dir> <cases file>
#
# vk-inner.sh for a Windows client: every case of the cases file is shown by
# tools/winhdr (the Windows build of vkhdr) under Proton, see proton-run.sh.
# The capture is taken PROTON_SETTLE seconds (default 4) after winhdr said
# which swapchain format it chose; winhdr then runs out its time by itself,
# since killing umu-run does not reliably end the Windows process.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
EXE="$ROOT/tools/winhdr/target/x86_64-pc-windows-gnu/debug/winhdr.exe"
dir="$1"; cases="$2"
# Proton does not hand a program's output on; winhdr writes it to a file.
winpath() { printf 'Z:%s' "$1" | tr / '\\'; }
# First start creates the prefix; that takes a while and is not a test.
WINHDR_LOG="$(winpath "$dir/warmup.out")" "$ROOT/tools/proton-run.sh" "$EXE" srgb 0 0 0 1 > "$dir/warmup.proton" 2>&1
echo "warm-up: exit $?, $(tr -d '\r' < "$dir/warmup.out" 2>/dev/null | grep -a '^chosen\|^device' | tr '\n' ' ')"
rc=0
while read -r name mode r g b nits; do
    [ -n "$name" ] || continue
    : > "$dir/$name.out"
    env WAYLAND_DEBUG=1 ${nits:+VKHDR_MAX_NITS=$nits} WINHDR_LOG="$(winpath "$dir/$name.out")" \
        "$ROOT/tools/proton-run.sh" "$EXE" "$mode" "$r" "$g" "$b" "${PROTON_SECONDS:-9}" \
        > /dev/null 2> "$dir/$name.trace" < /dev/null &
    pid=$!
    for _ in $(seq 1 150); do
        grep -a -q '^chosen' "$dir/$name.out" && break
        kill -0 $pid 2>/dev/null || break
        sleep 0.2
    done
    if grep -a -q '^chosen' "$dir/$name.out"; then
        sleep "${PROTON_SETTLE:-4}"
        "$ROOT/tools/shot/target/debug/shot" "$dir/$name.ppm" > /dev/null || rc=1
    else
        echo "$name: no swapchain: $(grep -a -i 'winhdr\|error' "$dir/$name.out" "$dir/$name.trace" | head -2 | cut -c1-200 | tr -d '\r' | tr '\n' ' ')"
        rc=1
    fi
    wait $pid
done < "$cases"
exit $rc
