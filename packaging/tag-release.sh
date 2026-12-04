#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Tags a release in the four trees and pushes the tags:
#   v<version>            this tree
#   comp/v<version>       cosmic-comp
#   smithay/v<version>    smithay
#   settings/v<version>   cosmic-settings
# The packages build from these tags. <version> is the COSMIC release the
# forks are based on plus +hdr<N>, e.g. 1.12.0+hdr1.
#
#   tag-release.sh VERSION
#
# This tree pushes to its "origin"; each fork to its remote of the same
# address (the forks are branches of one repository).
#
# Refuses when a tree has uncommitted changes, when a tag of that name exists,
# or when the packaging files do not carry VERSION.
set -eu
[ $# -eq 1 ] || { sed -n '3,18p' "$0" >&2; exit 1; }
VERSION=$1
ROOT=$(dirname "$(readlink -f "$0")")/..

fail() {
    echo "tag-release.sh: $*" >&2
    exit 1
}

case $VERSION in
    [0-9]*.[0-9]*.[0-9]*+hdr[0-9]*) ;;
    *) fail "not a version like 1.12.0+hdr1: $VERSION" ;;
esac
grep -qx "pkgver=$VERSION" "$ROOT/packaging/arch/PKGBUILD" ||
    fail "packaging/arch/PKGBUILD is not at $VERSION"
grep -q "^Version:  *$VERSION\$" "$ROOT/packaging/rpm/cosmic-hdr.spec" ||
    fail "packaging/rpm/cosmic-hdr.spec is not at $VERSION"
head -n 1 "$ROOT/debian/changelog" | grep -qF "cosmic-hdr ($VERSION) " ||
    fail "debian/changelog does not start with $VERSION"
grep -qx "version = \"$VERSION\"" "$ROOT/cosmic-comp/cosmic-hdr/Cargo.toml" ||
    fail "cosmic-comp/cosmic-hdr/Cargo.toml is not at $VERSION"

ADDRESS=$(git -C "$ROOT" remote get-url origin) || fail "this tree has no remote called origin"
# The name a tree has for the remote at ADDRESS.
remote_of() {
    git -C "$1" remote | while read -r name; do
        [ "$(git -C "$1" remote get-url "$name")" != "$ADDRESS" ] || { echo "$name"; break; }
    done
}

# tree:tag prefix. This tree last: its tag is what starts a package build
# (.github/workflows/packages.yml), and the other three must be there by then.
TREES="cosmic-comp:comp/ smithay:smithay/ cosmic-settings:settings/ .:"
for entry in $TREES; do
    tree=${entry%%:*}
    tag=${entry#*:}v$VERSION
    dir=$ROOT/$tree
    [ -n "$(remote_of "$dir")" ] || fail "$tree has no remote at $ADDRESS"
    [ -z "$(git -C "$dir" status --porcelain)" ] || fail "$tree has uncommitted changes"
    ! git -C "$dir" rev-parse -q --verify "refs/tags/$tag" >/dev/null || fail "$tree already has the tag $tag"
done
for entry in $TREES; do
    tree=${entry%%:*}
    tag=${entry#*:}v$VERSION
    dir=$ROOT/$tree
    remote=$(remote_of "$dir")
    git -C "$dir" tag -a "$tag" -m "COSMIC HDR $VERSION"
    git -C "$dir" push "$remote" "refs/tags/$tag"
    echo "$tag -> $(git -C "$dir" rev-parse --short "$tag^{commit}")"
done
