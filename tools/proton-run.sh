#!/bin/bash
# usage: proton-run.sh <windows program> [arguments...]
#
# Runs a Windows program the way a game would run with HDR on this desktop:
# Proton (the system's proton-cachyos, through umu-run) with its Wayland
# driver and HDR switched on. The prefix is private (work/proton/prefix);
# nothing of Steam and nothing in ~/.wine is touched. The Steam runtime umu
# needs is already in ~/.local/share/umu and is not updated; Proton itself
# fetches its FSR upscaler DLL into a new prefix.
ROOT="$(dirname "$(dirname "$(readlink -f "$0")")")"
mkdir -p "$ROOT/work/proton"
export WINEPREFIX="$ROOT/work/proton/prefix"
export PROTONPATH="${PROTONPATH:-/usr/share/steam/compatibilitytools.d/proton-cachyos-slr}"
export GAMEID="${GAMEID:-0}" STORE=none UMU_RUNTIME_UPDATE=0
# PROTON_ENABLE_WAYLAND=0 from outside: Wine's X11 driver, which is what a
# game inside gamescope uses (see gamescope-inner.sh).
export PROTON_ENABLE_WAYLAND="${PROTON_ENABLE_WAYLAND-1}" PROTON_ENABLE_HDR=1
exec umu-run "$@"
