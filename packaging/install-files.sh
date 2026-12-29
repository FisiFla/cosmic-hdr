#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Puts a built COSMIC HDR into place. The one list of installed files: the
# distribution packages call this with DESTDIR set, tools/install.sh calls it
# for a source install.
#
#   COMP        built cosmic-comp (the HDR build)                   required
#   CLI         built cosmic-hdr                                    required
#   SETTINGS    built cosmic-settings with the HDR controls         optional
#   APPLET      built cosmic-hdr-applet, the panel applet           optional
#   DESTDIR     staging directory; empty installs into the system
#   BINDIR      cosmic-hdr, start-cosmic-hdr and the applet   default /usr/bin
#   LIBDIR      cosmic-comp and cosmic-settings     default /usr/lib/cosmic-hdr
#   SESSIONDIR  the login entry                     default /usr/share/wayland-sessions
#   DATADIR     man pages, shell completions, and the applet's
#               panel entry and icon                default /usr/share
#
# Stock COSMIC is never touched: LIBDIR must not be a directory that holds the
# distribution's own cosmic-comp.
set -eu

HERE=$(dirname "$(readlink -f "$0")")
DESTDIR=${DESTDIR:-}
BINDIR=${BINDIR:-/usr/bin}
LIBDIR=${LIBDIR:-/usr/lib/cosmic-hdr}
SESSIONDIR=${SESSIONDIR:-/usr/share/wayland-sessions}
DATADIR=${DATADIR:-/usr/share}
SETTINGS=${SETTINGS:-}
APPLET=${APPLET:-}
# The applet's icons are in its crate: the panel's list of applets shows one.
APPLET_ICON=$HERE/../cosmic-settings/cosmic-hdr-applet/data/icons/cosmic-hdr-on-symbolic.svg

fail() {
    echo "install-files.sh: $*" >&2
    exit 1
}

[ -n "${COMP:-}" ] && [ -x "$COMP" ] || fail "COMP is not a built cosmic-comp: ${COMP:-not set}"
[ -n "${CLI:-}" ] && [ -x "$CLI" ] || fail "CLI is not a built cosmic-hdr: ${CLI:-not set}"
[ -z "$SETTINGS" ] || [ -x "$SETTINGS" ] || fail "SETTINGS is not a built cosmic-settings: $SETTINGS"
[ -z "$APPLET" ] || [ -x "$APPLET" ] || fail "APPLET is not a built cosmic-hdr-applet: $APPLET"
[ -z "$APPLET" ] || [ -f "$APPLET_ICON" ] || fail "the applet's icon is missing: $APPLET_ICON"

for dir in "$BINDIR" "$LIBDIR" "$SESSIONDIR" "$DATADIR"; do
    case $dir in
        /*) ;;
        *) fail "not an absolute path: $dir" ;;
    esac
    # start-cosmic-hdr refuses any other characters in its install path
    case $dir in
        *[!A-Za-z0-9/._+-]*) fail "unusable characters in $dir" ;;
    esac
done
# The start script puts LIBDIR in front of PATH, and the files below would
# replace the stock ones of the same name.
case ${LIBDIR%/} in
    /usr/bin | /bin | /usr/sbin | /sbin | /usr/local/bin)
        fail "LIBDIR=$LIBDIR holds the system's own programs" ;;
esac
# cosmic-hdr asks the compositor it finds for the hardware part of a report;
# it only looks beside itself and in ../lib/cosmic-hdr.
case ${LIBDIR%/} in
    "${BINDIR%/}" | "$(dirname "${BINDIR%/}")/lib/cosmic-hdr") ;;
    *) fail "LIBDIR must be BINDIR or $(dirname "${BINDIR%/}")/lib/cosmic-hdr, or cosmic-hdr will not find the compositor" ;;
esac
# This build must be the HDR one: the stock compositor under the HDR login
# entry would be a session that looks right and never does HDR.
grep -q -a 'cosmic-comp HDR report' "$COMP" || fail "$COMP is not an HDR build of cosmic-comp"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# The COSMIC release this build is for, and the upstream commit the forks are
# built on: start-cosmic-hdr compares the distribution's COSMIC with both at
# every login.
release=$(awk '!/^#/ && NF { print $1 }' "$HERE/stock-release")
release_commit=$(awk '!/^#/ && NF { print $2 }' "$HERE/stock-release")
case $release_commit in
    *[!0-9a-f]* | '') fail "packaging/stock-release names no commit" ;;
esac
[ ${#release_commit} -eq 40 ] || fail "packaging/stock-release: not a full commit id: $release_commit"
case $release in
    *[!0-9.]* | '') fail "packaging/stock-release: unusable release: $release" ;;
esac
base_commit=$(awk '$1 == "cosmic-comp" { print $4 }' "$HERE/upstream")
case $base_commit in
    *[!0-9a-f]* | '') fail "packaging/upstream names no commit for cosmic-comp" ;;
esac
[ ${#base_commit} -eq 40 ] || fail "packaging/upstream: not a full commit id: $base_commit"
sed -e "s#@LIBDIR@#${LIBDIR%/}#" -e "s#@RELEASE@#$release#" \
    -e "s#@RELEASE_COMMIT@#$release_commit#" -e "s#@BASE_COMMIT@#$base_commit#" \
    "$HERE/start-cosmic-hdr" > "$tmp/start-cosmic-hdr"
sed "s#@BINDIR@#${BINDIR%/}#" "$HERE/cosmic-hdr.desktop" > "$tmp/cosmic-hdr.desktop"
sed "s#@BINDIR@#${BINDIR%/}#" "$HERE/cosmic-hdr-applet.desktop" > "$tmp/cosmic-hdr-applet.desktop"
if grep -q '@[A-Z_]*@' "$tmp/start-cosmic-hdr" "$tmp/cosmic-hdr.desktop" \
    "$tmp/cosmic-hdr-applet.desktop"; then
    fail "placeholder left in the start script, the login entry or the applet's entry"
fi
sh -n "$tmp/start-cosmic-hdr"

install -Dm0755 "$COMP" "$DESTDIR$LIBDIR/cosmic-comp"
if [ -n "$SETTINGS" ]; then
    install -Dm0755 "$SETTINGS" "$DESTDIR$LIBDIR/cosmic-settings"
fi
install -Dm0755 "$CLI" "$DESTDIR$BINDIR/cosmic-hdr"
if [ -n "$APPLET" ]; then
    # The panel finds applets by their entry in applications/, and calls an
    # applet by that file's name: the applet's own id is the same name.
    install -Dm0755 "$APPLET" "$DESTDIR$BINDIR/cosmic-hdr-applet"
    install -Dm0644 "$tmp/cosmic-hdr-applet.desktop" \
        "$DESTDIR$DATADIR/applications/cosmic-hdr-applet.desktop"
    install -Dm0644 "$APPLET_ICON" \
        "$DESTDIR$DATADIR/icons/hicolor/scalable/apps/cosmic-hdr-applet-symbolic.svg"
fi
install -Dm0755 "$tmp/start-cosmic-hdr" "$DESTDIR$BINDIR/start-cosmic-hdr"
install -Dm0644 "$tmp/cosmic-hdr.desktop" "$DESTDIR$SESSIONDIR/cosmic-hdr.desktop"

# Where each shell and man look by themselves.
install -Dm0644 "$HERE/man/cosmic-hdr.1" "$DESTDIR$DATADIR/man/man1/cosmic-hdr.1"
install -Dm0644 "$HERE/man/start-cosmic-hdr.1" "$DESTDIR$DATADIR/man/man1/start-cosmic-hdr.1"
install -Dm0644 "$HERE/completions/cosmic-hdr.bash" \
    "$DESTDIR$DATADIR/bash-completion/completions/cosmic-hdr"
install -Dm0644 "$HERE/completions/_cosmic-hdr" "$DESTDIR$DATADIR/zsh/site-functions/_cosmic-hdr"
install -Dm0644 "$HERE/completions/cosmic-hdr.fish" \
    "$DESTDIR$DATADIR/fish/vendor_completions.d/cosmic-hdr.fish"
