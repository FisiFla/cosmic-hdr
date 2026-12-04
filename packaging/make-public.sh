#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Writes a copy of the four trees that can be made public: a new git
# repository with none of the development history.
#
#   make-public.sh OUTDIR URL 'Name <email>'
#
#   OUTDIR   must not exist yet
#   URL      where the public repository will live (https://host/owner/name);
#            it replaces the development repository's address in the packaging
#   Name <email>   the author of the commits and tags; never taken from your
#            git configuration, because it becomes public
#
# In OUTDIR afterwards:
#   main           this tree at HEAD, one commit, without the files marked
#                  export-ignore (the ledger and the plans)
#   comp/hdr, smithay/hdr, settings/hdr
#                  each fork as ONE commit on top of its upstream commit
#                  (packaging/upstream), so upstream's history is there and
#                  the development history is not
#   v<ver>, comp/v<ver>, smithay/v<ver>, settings/v<ver>
#                  the release tags, <ver> from the PKGBUILD
#
# The forks are taken at the HEAD of cosmic-comp/, smithay/ and
# cosmic-settings/ here; all four trees must be clean.
#
# Before anything is written, every file that is new or changed against
# upstream is searched for this machine's traces: the home directory, the
# login name, the host name, the name and address in the git configuration
# and the serial numbers of the connected displays; and for an EDID (test
# data) that still has a serial number in it. A hit stops the script. The
# hits are named by file and kind, never by value.
#
# Nothing is pushed. Publishing is: create the empty repository at URL, then
#   git -C OUTDIR push URL --all && git -C OUTDIR push URL --tags
# Later changes go into OUTDIR with update-public.sh, which wants to know
# what was written last: refs/written/<branch>, here and never pushed.
set -eu
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)

fail() {
    echo "make-public.sh: $*" >&2
    exit 1
}

[ $# -eq 3 ] || { sed -n '3,36p' "$0" >&2; exit 1; }
OUT=$1
URL=${2%/}
URL=${URL%.git}
WHO=$3

case $URL in
    https://*/*/*) ;;
    *) fail "URL must look like https://host/owner/name: $URL" ;;
esac
case $URL in
    *[!A-Za-z0-9:/._~-]*) fail "URL has a character that cannot go into the packaging files: $URL" ;;
esac
NAME=$(printf '%s\n' "$WHO" | sed -n 's/^\(.*[^ ]\) *<[^<>@ ]*@[^<>@ ]*>$/\1/p')
MAIL=$(printf '%s\n' "$WHO" | sed -n 's/^.*<\([^<>@ ]*@[^<>@ ]*\)>$/\1/p')
[ -n "$NAME" ] && [ -n "$MAIL" ] || fail "the author must look like 'Name <email>'"
[ ! -e "$OUT" ] || fail "$OUT exists already"

git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1 || fail "$ROOT is not a git checkout"
OLD_URL=$(sed -n "s/^url='\(.*\)'$/\1/p" "$ROOT/packaging/arch/PKGBUILD")
[ -n "$OLD_URL" ] || fail "no url= line in the PKGBUILD"
VERSION=$(sed -n 's/^pkgver=//p' "$ROOT/packaging/arch/PKGBUILD")
[ -n "$VERSION" ] || fail "no pkgver= line in the PKGBUILD"

clean() {
    [ -z "$(git -C "$1" status --porcelain)" ] || fail "$1 has uncommitted or untracked files"
}
clean "$ROOT"

# directory branch url commit name, one fork per line
FORKS=$(grep -v -e '^#' -e '^ *$' "$ROOT/packaging/upstream")
[ "$(printf '%s\n' "$FORKS" | wc -l)" -eq 3 ] || fail "packaging/upstream does not have three forks"
printf '%s\n' "$FORKS" | while read -r dir _ _ base _; do
    [ -d "$ROOT/$dir" ] || fail "$ROOT/$dir is missing (packaging/fetch-sources.sh)"
    clean "$ROOT/$dir"
    git -C "$ROOT/$dir" merge-base --is-ancestor "$base" HEAD 2>/dev/null ||
        fail "$dir is not built on $base (packaging/upstream is out of date?)"
done

# --- the search --------------------------------------------------------

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
: > "$WORK/patterns"

# kind<TAB>text; a text shorter than four characters would match everywhere
pattern() {
    [ "${#2}" -ge 4 ] || return 0
    printf '%s\t%s\n' "$1" "$2" >> "$WORK/patterns"
}
pattern 'home directory' "$HOME"
pattern 'login name' "$(id -un)"
pattern 'host name' "$(uname -n)"
pattern 'git user.name' "$(git -C "$ROOT" config user.name || true)"
pattern 'git user.email' "$(git -C "$ROOT" config user.email || true)"
# Serial numbers of the connected displays, from each EDID: the number in
# bytes 12-15 as a decimal number and as hexadecimal digits in either byte
# order (looked for with "0x", commas and blanks taken out, so that a dump or
# an array of bytes is found), and the text descriptor (tag 0xff). A number
# of four equal bytes is a placeholder, not a serial number.
# The decimal number is looked for as a whole number: inside a longer run of
# digits it is another number (a short serial number is otherwise found in
# the digits of any table of test values). Shorter than four digits it is
# not looked for, like every other text that short.
# (sysfs gives every such file the size 0, so a copy is what gets looked at.
# MAKE_PUBLIC_DRM is another directory to take the EDIDs from, for testing.)
: > "$WORK/hex-patterns"
: > "$WORK/number-patterns"
for edid in "${MAKE_PUBLIC_DRM:-/sys/class/drm}"/card*-*/edid; do
    cat "$edid" > "$WORK/edid" 2>/dev/null || continue
    [ -s "$WORK/edid" ] || continue
    number=$(dd if="$WORK/edid" bs=1 skip=12 count=4 2>/dev/null | od -An -v -tx1 | tr -d ' \n')
    if [ -n "$(printf '%s' "$number" | sed 's/^\(..\)\1\1\1$//')" ]; then
        printf '%s\n' "$number" >> "$WORK/hex-patterns"
        printf '%s\n' "$number" | sed 's/^\(..\)\(..\)\(..\)\(..\)$/\4\3\2\1/' >> "$WORK/hex-patterns"
        decimal=$(printf '%d' "0x$(tail -n 1 "$WORK/hex-patterns")")
        [ "${#decimal}" -lt 4 ] || printf '%s\n' "$decimal" >> "$WORK/number-patterns"
    fi
    for offset in 54 72 90 108; do
        head=$(dd if="$WORK/edid" bs=1 skip="$offset" count=5 2>/dev/null | od -An -tx1 | tr -d ' \n')
        [ "$head" = 000000ff00 ] || continue
        serial=$(dd if="$WORK/edid" bs=1 skip=$((offset + 5)) count=13 2>/dev/null | tr -d '\n' | sed 's/ *$//')
        pattern 'display serial number' "$serial"
    done
done

HITS=0
# scan FILE NAME: FILE's content, reported as NAME. The public address is
# not a trace, whatever it has in it.
scan() {
    sed "s|$URL||g" "$1" > "$WORK/text"
    while IFS='	' read -r kind text; do
        grep -q -a -i -F -e "$text" "$WORK/text" || continue
        HITS=1
        echo "  $2: $kind" >&2
    done < "$WORK/patterns"
    while read -r number; do
        grep -q -a -E -e "(^|[^0-9])$number([^0-9]|\$)" "$WORK/text" || continue
        HITS=1
        echo "  $2: display serial number (as a decimal number)" >&2
    done < "$WORK/number-patterns"
    if [ -s "$WORK/hex-patterns" ]; then
        tr 'A-Z' 'a-z' < "$WORK/text" | sed 's/0x//g' | tr -d ' ,\t\n' > "$WORK/digits"
        ! grep -q -a -F -f "$WORK/hex-patterns" "$WORK/digits" || {
            HITS=1
            echo "  $2: display serial number (as hexadecimal digits)" >&2
        }
    fi
    # A display's EDID (test data) must have neither of its two serial
    # numbers: the number in bytes 12-15, the text descriptor.
    hex=$(head -c 126 "$1" | od -An -v -tx1 | tr -d ' \n')
    case $hex in
        00ffffffffffff00*) ;;
        *) return 0 ;;
    esac
    [ "$(printf '%s' "$hex" | cut -c25-32)" = 00000000 ] || {
        HITS=1
        echo "  $2: EDID with a serial number (bytes 12-15)" >&2
    }
    for at in 109 145 181 217; do
        [ "$(printf '%s' "$hex" | cut -c"$at"-$((at + 9)))" != 000000ff00 ] || {
            HITS=1
            echo "  $2: EDID with a serial number descriptor" >&2
        }
    done
}

echo "searching what would be published for traces of this machine" >&2

# This tree as it will be published: without what git archive leaves out,
# and with the one address changed (the PKGBUILD's two lines, the spec,
# debian/control and debian/copyright).
TOP=$(git -C "$ROOT" rev-parse HEAD)
mkdir "$WORK/top"
git -C "$ROOT" archive --format=tar "$TOP" | tar -xf - -C "$WORK/top"
grep -rlF -e "$OLD_URL" "$WORK/top" > "$WORK/files" || true
while read -r file; do
    sed -i "s|$OLD_URL|$URL|g" "$file"
done < "$WORK/files"
! grep -rqF -e "$OLD_URL" "$WORK/top" || fail "the old address is still there after replacing it"
find "$WORK/top" -type f > "$WORK/files"
while read -r file; do
    scan "$file" "${file#"$WORK/top/"}"
done < "$WORK/files"

# Of a fork, the files that are new or changed against upstream.
printf '%s\n' "$FORKS" > "$WORK/forks"
while read -r dir _ _ base _; do
    head=$(git -C "$ROOT/$dir" rev-parse HEAD)
    git -C "$ROOT/$dir" diff --name-only --diff-filter=d "$base" "$head" > "$WORK/files"
    while read -r file; do
        git -C "$ROOT/$dir" show "$head:$file" > "$WORK/one"
        scan "$WORK/one" "$dir/$file"
    done < "$WORK/files"
done < "$WORK/forks"

[ "$HITS" -eq 0 ] || fail "found the above; nothing was written"

# --- the repository ----------------------------------------------------

export GIT_AUTHOR_NAME="$NAME" GIT_AUTHOR_EMAIL="$MAIL"
export GIT_COMMITTER_NAME="$NAME" GIT_COMMITTER_EMAIL="$MAIL"
# Neither the configuration of whoever runs this nor its hooks.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null

mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
git -C "$OUT" init -q -b main

cp -a "$WORK/top/." "$OUT"

DATE=$(git -C "$ROOT" log -1 --format=%cI "$TOP")
export GIT_AUTHOR_DATE="$DATE" GIT_COMMITTER_DATE="$DATE"
git -C "$OUT" add -A
git -C "$OUT" commit -q -m "COSMIC HDR $VERSION

Packaging, tools and documentation. The compositor, its DRM library and
the settings application are the branches comp/hdr, smithay/hdr and
settings/hdr."
git -C "$OUT" tag -a -m "COSMIC HDR $VERSION" "v$VERSION"
git -C "$OUT" update-ref refs/written/main refs/heads/main

while read -r dir branch upstream base name; do
    head=$(git -C "$ROOT/$dir" rev-parse HEAD)
    DATE=$(git -C "$ROOT/$dir" log -1 --format=%cI "$head")
    export GIT_AUTHOR_DATE="$DATE" GIT_COMMITTER_DATE="$DATE"
    commit=$(git -C "$ROOT/$dir" commit-tree "$head^{tree}" -p "$base" -m "HDR support (COSMIC HDR $VERSION)

Everything this fork changes, as one commit on top of
$upstream at $name
($base).")
    # Takes upstream's history along, and nothing else: the commit's only
    # parent is upstream's.
    git -C "$ROOT/$dir" push -q "$OUT" "$commit:refs/heads/$branch"
    git -C "$OUT" tag -a -m "COSMIC HDR $VERSION" "${branch%/hdr}/v$VERSION" "$branch"
    git -C "$OUT" update-ref "refs/written/$branch" "refs/heads/$branch"
    [ "$(git -C "$OUT" rev-parse "$branch^{tree}")" = "$(git -C "$ROOT/$dir" rev-parse "$head^{tree}")" ] ||
        fail "$branch in $OUT is not $dir at $head"
done < "$WORK/forks"

echo "wrote $OUT:"
git -C "$OUT" for-each-ref --format='  %(refname:short) %(objectname:short)' refs/heads refs/tags
echo "to publish: create the empty repository at $URL, then"
echo "  git -C $OUT push $URL --all && git -C $OUT push $URL --tags"
