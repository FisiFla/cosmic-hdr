#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Checks out the three forks inside this tree, where every build expects
# them: cosmic-comp/, smithay/ and cosmic-settings/ (cosmic-comp finds smithay
# as ../smithay).
#
#   fetch-sources.sh VERSION                  the release tags comp/vVERSION,
#                                             smithay/vVERSION, settings/vVERSION
#   fetch-sources.sh COMP SMITHAY SETTINGS    three commits (or anything else
#                                             git can resolve)
#
# For now the forks are branches and tags of the repository this tree is a
# clone of, so they are checked out from it. A directory that exists already
# is left alone when it is at the wanted commit, and is an error otherwise.
set -eu
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)

fail() {
    echo "fetch-sources.sh: $*" >&2
    exit 1
}

case $# in
    1) set -- "comp/v$1" "smithay/v$1" "settings/v$1" ;;
    3) ;;
    *) sed -n '3,16p' "$0" >&2; exit 1 ;;
esac

git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1 || fail "$ROOT is not a git checkout"
git -C "$ROOT" worktree prune

fetch() {
    dir=$ROOT/$1
    want=$(git -C "$ROOT" rev-parse -q --verify "$2^{commit}") ||
        fail "$2 (for $1) is not in this repository; fetch its tags and branches first"
    if [ -e "$dir" ]; then
        have=$(git -C "$dir" rev-parse -q --verify 'HEAD^{commit}') || fail "$dir exists and is not a git checkout"
        [ "$have" = "$want" ] || fail "$dir is at $have, wanted $2 ($want)"
        [ -z "$(git -C "$dir" status --porcelain --untracked-files=no)" ] || fail "$dir has uncommitted changes"
        echo "$1: already at $2"
        return
    fi
    git -C "$ROOT" worktree add --quiet --detach "$dir" "$want"
    echo "$1: $2 ($want)"
}

fetch cosmic-comp "$1"
fetch smithay "$2"
fetch cosmic-settings "$3"
