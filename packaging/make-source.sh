#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Writes one source archive with this tree and the three forks inside it,
# laid out as every build expects them:
#   cosmic-hdr-VERSION/{cosmic-comp,smithay,cosmic-settings}/
# The RPM and Debian packages build from it.
#
#   make-source.sh VERSION [OUTDIR]                    from the release tags
#   make-source.sh VERSION OUTDIR TOP COMP SMITHAY SETTINGS
#                                                      from four commits
#
# Files marked export-ignore in .gitattributes (the development notes) are
# left out. The archive holds no git data: the commit each tree was taken
# from is written to cosmic-hdr-VERSION/SOURCES.
set -eu
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)

fail() {
    echo "make-source.sh: $*" >&2
    exit 1
}

case $# in
    1 | 2) VERSION=$1; OUT=${2:-.}
           set -- "v$VERSION" "comp/v$VERSION" "smithay/v$VERSION" "settings/v$VERSION" ;;
    6) VERSION=$1; OUT=$2; shift 2 ;;
    *) sed -n '3,15p' "$0" >&2; exit 1 ;;
esac
case $VERSION in
    *[!A-Za-z0-9.+~]* | "") fail "not a version: $VERSION" ;;
esac
mkdir -p "$OUT" || fail "cannot create $OUT"
OUT=$(cd "$OUT" && pwd)

name=cosmic-hdr-$VERSION
# Keep the final rename on the output filesystem. A failed build leaves
# both a previous archive and its readers alone.
tmp=$(mktemp -d "$OUT/.$name.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/$name"
: > "$tmp/SOURCES"

add() {
    # add DIR COMMIT-ISH: the tree of that commit into DIR of the archive
    commit=$(git -C "$ROOT" rev-parse -q --verify "$2^{commit}") ||
        fail "$2 is not in this repository; fetch its tags and branches first"
    mkdir -p "$tmp/$name/$1"
    git -C "$ROOT" archive --format=tar "$commit" > "$tmp/component.tar"
    tar -xf "$tmp/component.tar" -C "$tmp/$name/$1"
    echo "${1:-.} $commit" >> "$tmp/SOURCES"
}
add "" "$1"
add cosmic-comp "$2"
add smithay "$3"
add cosmic-settings "$4"
cp "$tmp/SOURCES" "$tmp/$name/SOURCES"

# The same archive from the same commits, whoever makes it and when.
stamp=$(git -C "$ROOT" log -1 --format=%cI "$1^{commit}")
tar -C "$tmp" --sort=name --owner=0 --group=0 --numeric-owner --mtime="$stamp" \
    -cf "$tmp/source.tar" "$name"
archive=$tmp/$name.tar.gz
gzip -n -9 < "$tmp/source.tar" > "$archive"
tar -xOzf "$archive" "$name/SOURCES" > "$tmp/record"
cmp "$tmp/SOURCES" "$tmp/record"
tar -tzf "$archive" > "$tmp/files"
for file in packaging/upstream cosmic-comp/Cargo.toml smithay/Cargo.toml cosmic-settings/Cargo.toml; do
    grep -Fxq "$name/$file" "$tmp/files" || fail "archive is missing $file"
done
mv "$archive" "$OUT/$name.tar.gz"
echo "$OUT/$name.tar.gz"
