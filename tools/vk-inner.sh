#!/bin/bash
# usage: vk-inner.sh <dir> <cases file>
#
# Runs inside nested-run.sh (or with WAYLAND_DISPLAY set by hand): for every
# line `<name> <mode> <R> <G> <B> [MAX_NITS]` of the cases file, shows that
# colour with vkhdr (MAX_NITS: content peak announced with vkSetHdrMetadataEXT), captures the output to <dir>/<name>.ppm after VK_SETTLE seconds
# (default 3; windows fade in) and stops vkhdr. vkhdr's Wayland protocol
# trace, which includes what the Vulkan driver says to the compositor, goes to
# <dir>/<name>.trace and its output to <dir>/<name>.out.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
dir="$1"; cases="$2"
rc=0
while read -r name mode r g b nits; do
    [ -n "$name" ] || continue
    env WAYLAND_DEBUG=1 ${nits:+VKHDR_MAX_NITS=$nits} "$ROOT/tools/vkhdr/target/debug/vkhdr" "$mode" "$r" "$g" "$b" 30 \
        > "$dir/$name.out" 2> "$dir/$name.trace" &
    pid=$!
    sleep "${VK_SETTLE:-3}"
    if kill -0 $pid 2>/dev/null; then
        "$ROOT/tools/shot/target/debug/shot" "$dir/$name.ppm" > /dev/null || rc=1
    else
        wait $pid
        echo "$name: vkhdr exited early with $?"
        rc=1
    fi
    kill $pid 2>/dev/null
    wait $pid 2>/dev/null
done < "$cases"
exit $rc
