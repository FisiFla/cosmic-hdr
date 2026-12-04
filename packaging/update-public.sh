#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Carries the four trees as they are now into a copy of the public
# repository: one new commit on each branch that changed.
#
#   update-public.sh [--release] PUBLICDIR MESSAGE
#
#   PUBLICDIR  a checkout of the public repository (what make-public.sh
#              wrote, or a clone of it) with nothing uncommitted
#   MESSAGE    the commit message; it becomes public
#   --release  also make the four release tags (v<ver>, comp/v<ver>,
#              smithay/v<ver>, settings/v<ver>), <ver> from the PKGBUILD
#
# What is written comes from make-public.sh, with its search for this
# machine's traces: a hit stops this script too. The public address and the
# author are the ones PUBLICDIR's main has already.
#
# A branch gets one commit with the new content on top of the commit it
# has: nothing public is rewritten, and the push is a fast-forward. A fork
# that was moved onto a newer upstream commit gets that commit as a second
# parent.
#
# Refuses when a branch of PUBLICDIR is not what this script or
# make-public.sh wrote last (a merged pull request, say: bring it into the
# development trees first, or this would undo it), and when the public
# repository has commits that PUBLICDIR does not.
#
# Nothing is pushed; the commands are printed.
set -eu
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)

fail() {
    echo "update-public.sh: $*" >&2
    exit 1
}

RELEASE=0
[ "${1:-}" != --release ] || { RELEASE=1; shift; }
[ $# -eq 2 ] || { sed -n '3,29p' "$0" >&2; exit 1; }
PUBLIC=$1
MESSAGE=$2
[ -n "$(printf '%s' "$MESSAGE" | tr -d '[:space:]')" ] || fail "the message is empty"
[ -d "$PUBLIC" ] || fail "$PUBLIC is not a directory"
PUBLIC=$(cd "$PUBLIC" && pwd)
[ "$(git -C "$PUBLIC" rev-parse --show-toplevel 2>/dev/null)" = "$PUBLIC" ] || fail "$PUBLIC is not a git checkout"
[ -z "$(git -C "$PUBLIC" status --porcelain)" ] || fail "$PUBLIC has uncommitted or untracked files"

BRANCHES="main $(grep -v -e '^#' -e '^ *$' "$ROOT/packaging/upstream" | awk '{ print $2 }' | tr '\n' ' ')"
for branch in $BRANCHES; do
    git -C "$PUBLIC" rev-parse -q --verify "refs/heads/$branch" >/dev/null || fail "$PUBLIC has no branch $branch"
done

URL=$(git -C "$PUBLIC" show main:packaging/arch/PKGBUILD | sed -n "s/^url='\(.*\)'$/\1/p")
[ -n "$URL" ] || fail "no url= line in the PKGBUILD of $PUBLIC"
[ "$URL" != "$(sed -n "s/^url='\(.*\)'$/\1/p" "$ROOT/packaging/arch/PKGBUILD")" ] ||
    fail "$PUBLIC has the development repository's address: it is not the public copy"
NAME=$(git -C "$PUBLIC" log -1 --format=%an main)
MAIL=$(git -C "$PUBLIC" log -1 --format=%ae main)

VERSION=$(sed -n 's/^pkgver=//p' "$ROOT/packaging/arch/PKGBUILD")
[ -n "$VERSION" ] || fail "no pkgver= line in the PKGBUILD"
# The tag of a branch: v<ver> for main, comp/v<ver> for comp/hdr.
tag_of() {
    case $1 in
        main) echo "v$VERSION" ;;
        *) echo "${1%/hdr}/v$VERSION" ;;
    esac
}

for branch in $BRANCHES; do
    tip=$(git -C "$PUBLIC" rev-parse "refs/heads/$branch")
    written=$(git -C "$PUBLIC" rev-parse -q --verify "refs/written/$branch" || true)
    [ -n "$written" ] || fail "$PUBLIC has no record of what was written to $branch last.
If its $branch has nothing that the development trees lack, say so with
  git -C $PUBLIC update-ref refs/written/$branch refs/heads/$branch"
    [ "$written" = "$tip" ] || fail "$branch in $PUBLIC has commits that were not written from here.
Bring them into the development trees first (or this would undo them), then
  git -C $PUBLIC update-ref refs/written/$branch refs/heads/$branch"
done

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

git ls-remote "$URL" > "$WORK/remote" || fail "cannot read $URL"
for branch in $BRANCHES; do
    there=$(awk -v ref="refs/heads/$branch" '$2 == ref { print $1 }' "$WORK/remote")
    [ -n "$there" ] || fail "$URL has no branch $branch"
    { git -C "$PUBLIC" cat-file -e "$there^{commit}" 2>/dev/null &&
        git -C "$PUBLIC" merge-base --is-ancestor "$there" "refs/heads/$branch"; } ||
        fail "$branch at $URL has commits that $PUBLIC does not: fetch them first"
done

if [ "$RELEASE" -eq 1 ]; then
    grep -q "^Version:  *$VERSION\$" "$ROOT/packaging/rpm/cosmic-hdr.spec" ||
        fail "packaging/rpm/cosmic-hdr.spec is not at $VERSION"
    head -n 1 "$ROOT/debian/changelog" | grep -qF "cosmic-hdr ($VERSION) " ||
        fail "debian/changelog does not start with $VERSION"
    grep -qx "version = \"$VERSION\"" "$ROOT/cosmic-comp/cosmic-hdr/Cargo.toml" ||
        fail "cosmic-comp/cosmic-hdr/Cargo.toml is not at $VERSION"
    for branch in $BRANCHES; do
        tag=$(tag_of "$branch")
        ! git -C "$PUBLIC" rev-parse -q --verify "refs/tags/$tag" >/dev/null || fail "$PUBLIC already has the tag $tag"
        ! grep -q "	refs/tags/$tag\$" "$WORK/remote" || fail "$URL already has the tag $tag"
    done
fi

# No git here tidies up in the background: in the temporary repository it
# would still be writing when that is removed.
n=${GIT_CONFIG_COUNT:-0}
export GIT_CONFIG_COUNT=$((n + 1)) "GIT_CONFIG_KEY_$n=gc.auto" "GIT_CONFIG_VALUE_$n=0"

# The trees as they would be published, searched, as a repository of its own.
sh "$ROOT/packaging/make-public.sh" "$WORK/out" "$URL" "$NAME <$MAIL>" > "$WORK/log" ||
    fail "make-public.sh stopped; nothing was written"

export GIT_AUTHOR_NAME="$NAME" GIT_AUTHOR_EMAIL="$MAIL"
export GIT_COMMITTER_NAME="$NAME" GIT_COMMITTER_EMAIL="$MAIL"
# Neither the configuration of whoever runs this nor its hooks.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null

git -C "$PUBLIC" fetch -q --no-tags "$WORK/out" '+refs/heads/*:refs/incoming/*'

echo "$PUBLIC:"
CHANGED=
for branch in $BRANCHES; do
    tip=$(git -C "$PUBLIC" rev-parse "refs/heads/$branch")
    new=refs/incoming/$branch
    if [ "$(git -C "$PUBLIC" rev-parse "$new^{tree}")" = "$(git -C "$PUBLIC" rev-parse "$tip^{tree}")" ]; then
        echo "  $branch unchanged"
        continue
    fi
    text=$MESSAGE
    set -- -p "$tip"
    if [ "$branch" != main ]; then
        # make-public.sh's commit of a fork has one parent: upstream's commit.
        base=$(git -C "$PUBLIC" rev-parse "$new^")
        git -C "$PUBLIC" merge-base --is-ancestor "$base" "$tip" || {
            set -- "$@" -p "$base"
            text="$MESSAGE

Now on top of upstream's $base."
        }
    fi
    commit=$(git -C "$PUBLIC" commit-tree "$new^{tree}" "$@" -m "$text")
    if [ "$(git -C "$PUBLIC" symbolic-ref -q HEAD || true)" = "refs/heads/$branch" ]; then
        # Checked out: the files move along.
        git -C "$PUBLIC" merge -q --ff-only "$commit"
    else
        git -C "$PUBLIC" update-ref "refs/heads/$branch" "$commit" "$tip"
    fi
    git -C "$PUBLIC" update-ref "refs/written/$branch" "$commit"
    CHANGED="$CHANGED $branch"
    echo "  $branch $(git -C "$PUBLIC" rev-parse --short "$commit")"
done
for branch in $BRANCHES; do
    git -C "$PUBLIC" update-ref -d "refs/incoming/$branch"
done

if [ "$RELEASE" -eq 1 ]; then
    for branch in $BRANCHES; do
        git -C "$PUBLIC" tag -a -m "COSMIC HDR $VERSION" "$(tag_of "$branch")" "refs/heads/$branch"
        echo "  $(tag_of "$branch") -> $branch"
    done
elif ! git -C "$PUBLIC" rev-parse -q --verify "refs/tags/v$VERSION" >/dev/null; then
    echo "note: the trees are at $VERSION, which has no tag in $PUBLIC. Until it is" >&2
    echo "released (--release), the Arch package of this main has nothing to build from." >&2
fi

[ -n "$CHANGED" ] || [ "$RELEASE" -eq 1 ] || { echo "nothing to publish"; exit 0; }
echo "to publish:"
[ -z "$CHANGED" ] || echo "  git -C $PUBLIC push $URL$CHANGED"
if [ "$RELEASE" -eq 1 ]; then
    # The forks' tags first: v<ver> is what starts the package builds.
    FORK_TAGS=
    for branch in $BRANCHES; do
        [ "$branch" = main ] || FORK_TAGS="$FORK_TAGS $(tag_of "$branch")"
    done
    echo "  git -C $PUBLIC push $URL$FORK_TAGS"
    echo "  git -C $PUBLIC push $URL v$VERSION"
fi
