#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Prints the text of a release: how to install each package, and that
# version's part of CHANGELOG.md.
#
#   release-notes.sh VERSION
set -eu
[ $# -eq 1 ] || { sed -n '3,7p' "$0" >&2; exit 1; }
VERSION=$1
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)

# From the version's heading to the next heading of the same level.
changes=$(awk -v v="$VERSION" '
    /^## / { on = ($2 == v) ; next }
    on { print }
' "$ROOT/CHANGELOG.md")
[ -n "$(printf '%s' "$changes" | tr -d '[:space:]')" ] || {
    echo "release-notes.sh: CHANGELOG.md has no section for $VERSION" >&2
    exit 1
}

cat <<END
COSMIC with native HDR, as a second login entry beside stock COSMIC. It is
made from COSMIC ${VERSION%%+*} and wants that release of COSMIC installed.

| Distribution | Install |
|---|---|
| Arch, CachyOS | \`sudo pacman -U cosmic-hdr-*.pkg.tar.zst\` |
| Fedora | \`sudo dnf install ./cosmic-hdr-*.rpm\` |
| Pop!_OS 24.04 | \`sudo apt install ./cosmic-hdr_*.deb\` |

Then log out and pick **COSMIC (HDR)** at the login screen. \`SHA256SUMS\`
has the checksums of the three files. The README says what works, what does
not, and how to send a report.
END
printf '%s\n' "$changes"
