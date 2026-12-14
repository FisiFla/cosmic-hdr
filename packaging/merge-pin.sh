#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
# Sourced by try-rebase.sh and rebase.sh. Merge only the conflict between
# this fork's local path and an upstream change to the smithay git revision.
# Keep both sides' non-conflicting edits, including other lockfile updates.
merge_pin() (
    file=$1
    git -C "$ROOT/cosmic-comp" show "$2$file" > "$WORK/base" || exit 1
    git -C "$ROOT/cosmic-comp" show "$3$file" > "$WORK/ours" || exit 1
    git -C "$ROOT/cosmic-comp" show "$4$file" > "$WORK/theirs" || exit 1
    hunks=0
    git -c merge.conflictStyle=merge merge-file -p "$WORK/ours" "$WORK/base" "$WORK/theirs" \
        > "$WORK/pin.marked" || hunks=$?
    [ "$hunks" -eq 1 ] || exit 1
    awk -v file="$file" '
        /^<<<<<<< / { side = 1; next }
        /^=======$/ { side = 2; next }
        /^>>>>>>> / { side = 0; next }
        side == 1 { ours = $0; ++left }
        side == 2 { theirs = $0; ++right }
        END {
            if (right != 1) exit 1
            if (file == "Cargo.toml")
                exit !(left == 1 && ours ~ /^smithay *= *\{ *path *= *"\.\.\/smithay" *\}$/ &&
                    theirs ~ /^smithay *= *\{ *git *= *"https:\/\/github\.com\/[Ss]mithay\/smithay(\.git)?", *rev *= *"[0-9a-f]+" *\}$/)
            exit !(file == "Cargo.lock" && left == 0 &&
                theirs ~ /^source = "git\+https:\/\/github\.com\/[Ss]mithay\/smithay(\.git)?\?rev=[0-9a-f]+#[0-9a-f]+"$/)
        }' "$WORK/pin.marked" || exit 1
    git merge-file -p --ours "$WORK/ours" "$WORK/base" "$WORK/theirs"
)
