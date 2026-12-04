#!/bin/sh
# Removes everything tools/install.sh added. A package's files are left to
# the package manager.
set -e
DIR=/opt/cosmic-hdr/bin
ENTRY=/usr/share/wayland-sessions/cosmic-hdr.desktop
if [ -e "$ENTRY" ] && grep -q "^Exec=$DIR/" "$ENTRY"; then
    sudo rm -f "$ENTRY"
fi
if [ "$(readlink /usr/local/bin/cosmic-hdr 2>/dev/null)" = "$DIR/cosmic-hdr" ]; then
    sudo rm -f /usr/local/bin/cosmic-hdr
fi
sudo rm -rf /opt/cosmic-hdr
# the man pages, the shell completions and the applet's panel entry
sudo rm -f /usr/local/share/man/man1/cosmic-hdr.1 \
    /usr/local/share/applications/cosmic-hdr-applet.desktop \
    /usr/local/share/icons/hicolor/scalable/apps/cosmic-hdr-applet-symbolic.svg \
    /usr/local/share/man/man1/start-cosmic-hdr.1 \
    /usr/local/share/bash-completion/completions/cosmic-hdr \
    /usr/local/share/zsh/site-functions/_cosmic-hdr \
    /usr/local/share/fish/vendor_completions.d/cosmic-hdr.fish
