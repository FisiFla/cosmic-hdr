#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Says whether the three forks still apply to a newer upstream, without
# changing a branch or a working tree.
#
#   try-rebase.sh          against the newest upstream release (tag epoch-*)
#   try-rebase.sh REF      against that tag or branch of cosmic-comp and
#                          cosmic-settings (for example: master)
#
# The smithay fork is tried against the commit that upstream cosmic-comp
# pins at REF ([patch.crates-io] in its Cargo.toml).
#
# For each fork, everything it changes against its upstream commit
# (packaging/upstream) is merged onto the new upstream commit in git's
# object store only (git merge-tree). The report names the files that
# conflict. Only a verified move of cosmic-comp's smithay pin is
# resolved automatically, using the same check as rebase.sh.
#
# What it does write: the fetched upstream commits (and the tag, when REF is
# one) into the three clones.
#
# Exit status: 0 nothing newer, or everything applies; 1 a real conflict;
# 2 it could not find out.
set -eu
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)

fail() {
    echo "try-rebase.sh: $*" >&2
    exit 2
}

[ $# -le 1 ] || { sed -n '3,24p' "$0" >&2; exit 2; }
REF=${1:-}

# directory branch url commit name, one fork per line
FORKS=$(grep -v -e '^#' -e '^ *$' "$ROOT/packaging/upstream")
field() { # field DIRECTORY NUMBER
    printf '%s\n' "$FORKS" | awk -v dir="$1" -v n="$2" '$1 == dir { print $n }'
}
for dir in cosmic-comp smithay cosmic-settings; do
    [ -n "$(field "$dir" 4)" ] || fail "packaging/upstream has no line for $dir"
    git -C "$ROOT/$dir" rev-parse --git-dir >/dev/null 2>&1 ||
        fail "$ROOT/$dir is missing (packaging/fetch-sources.sh)"
done

if [ -z "$REF" ]; then
    REF=$(git ls-remote --tags --refs "$(field cosmic-comp 3)" 'epoch-*' |
        sed 's|.*refs/tags/||' | sort -V | tail -n 1)
    [ -n "$REF" ] || fail "upstream cosmic-comp has no epoch-* tag"
fi
case $REF in
    *[!A-Za-z0-9._/-]* | -*) fail "not a tag or branch name: $REF" ;;
esac

# fetch DIRECTORY REF: prints the commit REF names upstream
fetch() {
    url=$(field "$1" 3)
    git -C "$ROOT/$1" fetch -q --no-tags "$url" "$2" 2>/dev/null ||
        fail "$url has no $2 (or the network is down)"
    git -C "$ROOT/$1" rev-parse 'FETCH_HEAD^{commit}'
}

. "$ROOT/packaging/merge-pin.sh"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
STATUS=0

only_pin_conflicts() {
    [ -s "$WORK/files" ] || return 1
    while IFS= read -r file; do
        case $file in
            Cargo.toml | Cargo.lock) merge_pin "$file" "$base:" HEAD: "$new:" >/dev/null || return 1 ;;
            *) return 1 ;;
        esac
    done < "$WORK/files"
}

# try DIRECTORY NEW-COMMIT ITS-NAME
try() {
    dir=$1 new=$2 name=$3
    base=$(field "$dir" 4)
    was=$(field "$dir" 5)
    git -C "$ROOT/$dir" merge-base --is-ancestor "$base" HEAD 2>/dev/null ||
        fail "$dir is not built on $base (packaging/upstream is out of date?)"
    if [ "$(git -C "$ROOT/$dir" rev-parse "$base^{commit}")" = "$new" ]; then
        echo "$dir: is on $name already"
        return 0
    fi
    # A development base may already contain the latest release. Forcing
    # that newer base on merge-tree would try to undo the upstream changes.
    if git -C "$ROOT/$dir" merge-base --is-ancestor "$new" "$base"; then
        echo "$dir: $was already includes $name"
        return 0
    fi
    count=$(git -C "$ROOT/$dir" rev-list --count "$base..$new")
    code=0
    git -C "$ROOT/$dir" merge-tree --write-tree --name-only --no-messages \
        --merge-base="$base" "$new" HEAD > "$WORK/out" || code=$?
    case $code in
        0)
            echo "$dir: applies to $name ($count upstream commits after $was)"
            return 0
            ;;
        1) ;;
        *) fail "git merge-tree failed in $dir" ;;
    esac
    # First line: the tree. Then the files with a conflict.
    sed -e 1d -e '/^$/d' "$WORK/out" > "$WORK/files"
    if [ "$dir" = cosmic-comp ] && only_pin_conflicts; then
        echo "$dir: applies to $name except for the smithay pin ($count upstream commits after $was):"
        sed 's/^/    /' "$WORK/files"
        return 0
    fi
    STATUS=1
    echo "$dir: CONFLICTS with $name ($count upstream commits after $was):"
    sed 's/^/    /' "$WORK/files"
}

comp=$(fetch cosmic-comp "$REF")
try cosmic-comp "$comp" "$REF"

pin=$(git -C "$ROOT/cosmic-comp" show "$comp:Cargo.toml" |
    sed -n 's|^smithay *=.*github.com/[Ss]mithay/smithay.*rev *= *"\([0-9a-f]*\)".*|\1|p')
[ -n "$pin" ] || fail "cannot read the smithay pin from upstream cosmic-comp's Cargo.toml at $REF"
# A short commit id cannot be fetched by name: take the branch it is on.
git -C "$ROOT/smithay" fetch -q --no-tags "$(field smithay 3)" master 2>/dev/null ||
    fail "cannot fetch upstream smithay"
smithay=$(git -C "$ROOT/smithay" rev-parse --verify -q "$pin^{commit}") ||
    fail "upstream smithay's master does not have the pinned commit $pin"
try smithay "$smithay" "$pin (the pin of cosmic-comp $REF)"

settings=$(fetch cosmic-settings "$REF")
try cosmic-settings "$settings" "$REF"

exit "$STATUS"
