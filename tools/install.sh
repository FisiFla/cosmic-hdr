#!/bin/sh
# Installs what was built in this checkout next to stock COSMIC, into
# /opt/cosmic-hdr: the HDR build of cosmic-comp, the cosmic-hdr command, and
# the settings app with the HDR controls and the panel applet when they have
# been built. The man pages, the shell completions and the applet's panel entry
# go to /usr/local/share.
# Stock COSMIC and other desktops are not touched; pick "COSMIC (HDR)" at
# login. tools/uninstall.sh removes it again. The distribution packages
# (packaging/) install the same files under /usr instead.
set -e
ROOT=$(dirname "$(readlink -f "$0")")/..
COMP="$ROOT/cosmic-comp/target/release/cosmic-comp"
CLI="$ROOT/cosmic-comp/target/release/cosmic-hdr"
SETTINGS="$ROOT/cosmic-settings/target/release/cosmic-settings"
APPLET="$ROOT/cosmic-settings/target/release/cosmic-hdr-applet"
DIR=/opt/cosmic-hdr/bin
ENTRY=/usr/share/wayland-sessions/cosmic-hdr.desktop

if [ ! -x "$COMP" ] || [ ! -x "$CLI" ]; then
    echo "build first: (cd cosmic-comp && cargo build --release -p cosmic-comp -p cosmic-hdr)" >&2
    exit 1
fi
# There is one login entry. A package's entry is the package's.
if [ -e "$ENTRY" ] && ! grep -q "^Exec=$DIR/" "$ENTRY"; then
    echo "$ENTRY belongs to another install of COSMIC HDR (a package?); remove that first" >&2
    exit 1
fi
if [ ! -x "$SETTINGS" ]; then
    SETTINGS=
    echo "no settings build (cd cosmic-settings && cargo build --release -p cosmic-settings); HDR is set with cosmic-hdr only"
fi
if [ ! -x "$APPLET" ]; then
    APPLET=
    echo "no applet build (cd cosmic-settings && cargo build --release -p cosmic-hdr-applet); no HDR applet for the panel"
fi

sudo env COMP="$COMP" CLI="$CLI" SETTINGS="$SETTINGS" APPLET="$APPLET" BINDIR="$DIR" LIBDIR="$DIR" \
    DATADIR=/usr/local/share \
    sh "$ROOT/packaging/install-files.sh"
sudo ln -sfn "$DIR/cosmic-hdr" /usr/local/bin/cosmic-hdr

echo "installed: $("$DIR/cosmic-comp" --version 2>/dev/null || echo cosmic-comp)"
[ -z "$SETTINGS" ] || echo "installed: cosmic-settings with HDR controls"
[ -z "$APPLET" ] || echo "installed: the HDR panel applet (add it in Settings, Desktop, Panel, Applets)"
# what the login entry will do with the start-cosmic that is installed now
"$DIR/start-cosmic-hdr" --check || echo "the COSMIC (HDR) entry starts stock COSMIC until that is fixed" >&2
