#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Prints the four commits a build should use, as NAME=value lines for the
# package scripts (COSMIC_HDR_TOP, _COMP, _SMITHAY, _SETTINGS) plus
# COSMIC_HDR_VERSION and COSMIC_HDR_REPO (this checkout).
#
#   commits.sh [REF]     REF defaults to $GITHUB_REF, then to HEAD
#
# For a release tag (refs/tags/v<version>) these are the four tags of that
# release. For anything else: HEAD of this tree and the heads of the three
# fork branches as the remote "origin" has them.
set -eu
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/../.." && pwd)
REF=${1:-${GITHUB_REF:-HEAD}}

fail() {
    echo "commits.sh: $*" >&2
    exit 1
}
commit() {
    git -C "$ROOT" rev-parse -q --verify "$1^{commit}" || fail "$1 is not in this checkout (fetch the branches and tags)"
}

VERSION=$(sed -n 's/^pkgver=//p' "$ROOT/packaging/arch/PKGBUILD")
[ -n "$VERSION" ] || fail "no pkgver= line in the PKGBUILD"
case $REF in
    refs/tags/v*)
        [ "$REF" = "refs/tags/v$VERSION" ] || fail "the tag is ${REF#refs/tags/}, the PKGBUILD says $VERSION"
        top=$(commit "v$VERSION")
        comp=$(commit "comp/v$VERSION")
        smithay=$(commit "smithay/v$VERSION")
        settings=$(commit "settings/v$VERSION")
        ;;
    *)
        top=$(commit HEAD)
        # A manual package build must use the revisions just tested, even
        # if a component branch has moved while the tests were running.
        if [ -n "${COSMIC_HDR_COMPONENTS:-}" ]; then
            set -f
            # shellcheck disable=SC2086
            set -- $COSMIC_HDR_COMPONENTS
            [ "$#" -eq 3 ] || fail "expected three tested commits"
            comp=$(commit "$1")
            smithay=$(commit "$2")
            settings=$(commit "$3")
        else
            comp=$(commit origin/comp/hdr)
            smithay=$(commit origin/smithay/hdr)
            settings=$(commit origin/settings/hdr)
        fi
        ;;
esac
if [ -n "${COSMIC_HDR_COMPONENTS:-}" ]; then
    [ "$comp $smithay $settings" = "$COSMIC_HDR_COMPONENTS" ] || fail "tested commits do not match"
fi
echo "COSMIC_HDR_VERSION=$VERSION"
echo "COSMIC_HDR_REPO=file://$ROOT"
echo "COSMIC_HDR_TOP=$top"
echo "COSMIC_HDR_COMP=$comp"
echo "COSMIC_HDR_SMITHAY=$smithay"
echo "COSMIC_HDR_SETTINGS=$settings"
