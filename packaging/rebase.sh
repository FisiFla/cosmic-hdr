#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Carries the three forks onto a newer upstream.
#
#   rebase.sh          onto the newest upstream release (tag epoch-*)
#   rebase.sh REF      onto that tag or branch of cosmic-comp and
#                      cosmic-settings (for example: master)
#
# Upstream is merged into the branch each fork has checked out; no history
# is rewritten, so the result is pushed like any other commit. The order is
# smithay (onto the commit that upstream cosmic-comp pins at REF), then
# cosmic-comp, then cosmic-settings. packaging/try-rebase.sh says beforehand
# how it will go, without changing anything.
#
# What it does by itself:
#   - the merges that git can make;
#   - in cosmic-comp, what comes up whenever upstream moves its smithay pin
#     in Cargo.toml or Cargo.lock: keep the fork's path to ../smithay, and
#     check the merged lockfile with cargo
#     (`cargo update --workspace`, which asks the crates.io index);
#   - packaging/upstream, once all three forks are on the new base.
#
# What it leaves to you: every other conflict. It stops in the fork that has
# one and names the files. Resolve them, commit the merge, and run the same
# command again; forks that are done are skipped. Afterwards: the version
# (docs/DEVELOPMENT.md, "Releases"), a build, the tests.
#
# Nothing is pushed, and this tree gets no commit: packaging/upstream is left
# changed, to be committed together with the new version.
#
# Exit status: 0 the three forks are on REF; 1 stopped at a conflict; 2 it
# could not start, and nothing was changed.
set -eu
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)

fail() {
    echo "rebase.sh: $*" >&2
    exit 2
}

[ $# -le 1 ] || { sed -n '3,33p' "$0" >&2; exit 2; }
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
    [ -n "$(git -C "$ROOT/$dir" branch --show-current)" ] ||
        fail "$dir is not on a branch"
    if git -C "$ROOT/$dir" rev-parse -q --verify MERGE_HEAD >/dev/null; then
        fail "$dir has a merge that is not committed yet: resolve it, commit, and run this again"
    fi
    [ -z "$(git -C "$ROOT/$dir" status --porcelain --untracked-files=no)" ] ||
        fail "$dir has uncommitted changes"
    git -C "$ROOT/$dir" merge-base --is-ancestor "$(field "$dir" 4)" HEAD 2>/dev/null ||
        fail "$dir is not built on $(field "$dir" 4) (packaging/upstream is out of date?)"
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

# Everything is fetched and checked before the first merge.
comp=$(fetch cosmic-comp "$REF")
pin=$(git -C "$ROOT/cosmic-comp" show "$comp:Cargo.toml" |
    sed -n 's|^smithay *=.*github.com/[Ss]mithay/smithay.*rev *= *"\([0-9a-f]*\)".*|\1|p')
[ -n "$pin" ] || fail "cannot read the smithay pin from upstream cosmic-comp's Cargo.toml at $REF"
# A short commit id cannot be fetched by name: take the branch it is on.
git -C "$ROOT/smithay" fetch -q --no-tags "$(field smithay 3)" master 2>/dev/null ||
    fail "cannot fetch upstream smithay"
smithay=$(git -C "$ROOT/smithay" rev-parse --verify -q "$pin^{commit}") ||
    fail "upstream smithay's master does not have the pinned commit $pin"
settings=$(fetch cosmic-settings "$REF")

# The name a commit gets in packaging/upstream: a tag as it is, a branch with
# the commit it was at.
named() { # named DIRECTORY REF COMMIT
    if git ls-remote --tags --refs "$(field "$1" 3)" "$2" 2>/dev/null | grep -q "refs/tags/$2\$"; then
        echo "$2"
    else
        echo "$2@$(printf '%s' "$3" | cut -c1-7)"
    fi
}
comp_name=$(named cosmic-comp "$REF" "$comp")
settings_name=$(named cosmic-settings "$REF" "$settings")
smithay_name="master@$(printf '%s' "$smithay" | cut -c1-7)"

for entry in "cosmic-comp $comp" "smithay $smithay" "cosmic-settings $settings"; do
    dir=${entry% *}
    new=${entry#* }
    git -C "$ROOT/$dir" merge-base --is-ancestor "$(field "$dir" 4)" "$new" ||
        fail "$dir: $REF is not after the commit the fork is built on ($(field "$dir" 5))"
done

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# Stops at a conflict that is left to a person.
stop() { # stop DIRECTORY
    echo "$1: CONFLICTS, left as they are in $ROOT/$1:"
    git -C "$ROOT/$1" diff --name-only --diff-filter=U | sed 's/^/    /'
    echo "Resolve them there, commit the merge (git commit), and run this again:"
    echo "    packaging/rebase.sh $REF"
    exit 1
}

. "$ROOT/packaging/merge-pin.sh"

# Resolve the same single-hunk pin conflicts as the upstream monitor.
resolve_pin() {
    merge_pin "$1" :1: :2: :3: > "$WORK/merged" || return 1
    cp "$WORK/merged" "$ROOT/cosmic-comp/$1"
}

# merge DIRECTORY NEW-COMMIT ITS-NAME
merge() {
    dir=$1 new=$2 name=$3
    if git -C "$ROOT/$dir" merge-base --is-ancestor "$new" HEAD; then
        echo "$dir: has $name already"
        return 0
    fi
    count=$(git -C "$ROOT/$dir" rev-list --count "HEAD..$new")
    if git -C "$ROOT/$dir" merge -q --no-ff --no-edit -m "Merge upstream $name" "$new" \
        > "$WORK/merge.out" 2>&1; then
        echo "$dir: merged $name ($count upstream commits)"
        return 0
    fi
    git -C "$ROOT/$dir" rev-parse -q --verify MERGE_HEAD >/dev/null || {
        cat "$WORK/merge.out" >&2
        echo "rebase.sh: git merge failed in $dir" >&2
        exit 1
    }
    cargo_note=
    if [ "$dir" = cosmic-comp ]; then
        git -C "$ROOT/$dir" diff --name-only --diff-filter=U > "$WORK/files"
        for file in Cargo.toml Cargo.lock; do
            if grep -qx "$file" "$WORK/files"; then
                resolve_pin "$file" || stop "$dir"
                cargo_note='; the smithay pin was redone'
            fi
        done
        if [ -n "$cargo_note" ]; then
            (cd "$ROOT/$dir" && cargo update -q --workspace) || {
                echo "$dir: cargo did not accept the merged Cargo.lock" >&2
                stop "$dir"
            }
            git -C "$ROOT/$dir" add Cargo.toml Cargo.lock
        fi
    fi
    if [ -n "$(git -C "$ROOT/$dir" diff --name-only --diff-filter=U)" ]; then
        [ -z "$cargo_note" ] || echo "$dir: Cargo.toml and Cargo.lock are done"
        stop "$dir"
    fi
    git -C "$ROOT/$dir" commit -q --no-edit --cleanup=strip
    echo "$dir: merged $name ($count upstream commits)$cargo_note"
}

merge smithay "$smithay" "$pin (the pin of cosmic-comp $REF)"
merge cosmic-comp "$comp" "$REF"
merge cosmic-settings "$settings" "$REF"

# The new bases. Columns as they were.
awk -v c="$comp" -v cn="$comp_name" -v s="$smithay" -v sn="$smithay_name" \
    -v t="$settings" -v tn="$settings_name" '
    $1 == "cosmic-comp"     { $4 = c; $5 = cn }
    $1 == "smithay"         { $4 = s; $5 = sn }
    $1 == "cosmic-settings" { $4 = t; $5 = tn }
    /^#/ || NF == 0 { print; next }
    { printf "%-15s  %-12s  %-45s  %s  %s\n", $1, $2, $3, $4, $5 }
' "$ROOT/packaging/upstream" > "$WORK/upstream"
if cmp -s "$WORK/upstream" "$ROOT/packaging/upstream"; then
    echo "packaging/upstream: unchanged"
else
    cat "$WORK/upstream" > "$ROOT/packaging/upstream"
    echo "packaging/upstream: now names $comp_name (not committed)"
    echo "Next: the version in its four places (docs/DEVELOPMENT.md, \"Releases\"), a build, the tests."
fi
