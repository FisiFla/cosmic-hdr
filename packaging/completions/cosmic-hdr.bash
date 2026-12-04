# SPDX-License-Identifier: GPL-3.0-only
#
# bash completion for cosmic-hdr. Works without the bash-completion package.

# Sets _cosmic_hdr_names to the connector names of connected outputs, read
# from sysfs with shell builtins only.
_cosmic_hdr_scan_outputs() {
    local dir name state
    _cosmic_hdr_names=()
    for dir in /sys/class/drm/card*-*; do
        [[ -d $dir && -r $dir/status ]] || continue
        read -r state < "$dir/status" || continue
        [[ $state == connected ]] || continue
        name=${dir##*/}
        _cosmic_hdr_names+=("${name#card*-}")
    done
}

# Adds the connected outputs that start with $1 to COMPREPLY.
_cosmic_hdr_add_outputs() {
    local cur=$1 name
    _cosmic_hdr_scan_outputs
    for name in "${_cosmic_hdr_names[@]}"; do
        [[ $name == "$cur"* ]] && COMPREPLY+=("$name")
    done
}

# Adds file names starting with $1 to COMPREPLY.
_cosmic_hdr_add_files() {
    mapfile -t -O "${#COMPREPLY[@]}" COMPREPLY < <(compgen -f -- "$1")
    compopt -o filenames 2>/dev/null
}

# Adds ICC profiles (*.icc, *.icm) and directories starting with $1 to
# COMPREPLY. When there are none, adds all files instead.
_cosmic_hdr_add_profiles() {
    local cur=$1 item before=${#COMPREPLY[@]}
    local -a all
    mapfile -t all < <(compgen -f -- "$cur")
    for item in "${all[@]}"; do
        if [[ -d $item || $item == *.[iI][cC][cC] || $item == *.[iI][cC][mM] ]]; then
            COMPREPLY+=("$item")
        fi
    done
    if (( ${#COMPREPLY[@]} == before )); then
        COMPREPLY+=("${all[@]}")
    fi
    compopt -o filenames 2>/dev/null
}

_cosmic_hdr() {
    local cur cmd npos
    local -a args
    COMPREPLY=()
    cur=${COMP_WORDS[COMP_CWORD]}

    if (( COMP_CWORD == 1 )); then
        mapfile -t COMPREPLY < <(compgen -W 'status on off brightness peak gamut calibrate force profile report run help --help --version' -- "$cur")
        return 0
    fi

    cmd=${COMP_WORDS[1]}
    # Words typed after the subcommand, before the cursor word.
    args=("${COMP_WORDS[@]:2:COMP_CWORD-2}")
    npos=${#args[@]}

    case $cmd in
        on|off|calibrate)
            (( npos == 0 )) && _cosmic_hdr_add_outputs "$cur"
            ;;
        brightness|gamut)
            # The number is not completed; the output comes after it.
            (( npos == 1 )) && _cosmic_hdr_add_outputs "$cur"
            ;;
        peak)
            if (( npos == 0 )); then
                mapfile -t COMPREPLY < <(compgen -W 'auto' -- "$cur")
            elif (( npos == 1 )); then
                _cosmic_hdr_add_outputs "$cur"
            fi
            ;;
        force)
            if (( npos == 0 )); then
                mapfile -t COMPREPLY < <(compgen -W 'on off' -- "$cur")
            elif (( npos == 1 )); then
                _cosmic_hdr_add_outputs "$cur"
            fi
            ;;
        profile)
            if (( npos == 0 )); then
                mapfile -t COMPREPLY < <(compgen -W 'none' -- "$cur")
                _cosmic_hdr_add_profiles "$cur"
            elif (( npos == 1 )); then
                _cosmic_hdr_add_outputs "$cur"
            fi
            ;;
        report)
            (( npos == 0 )) && _cosmic_hdr_add_files "$cur"
            ;;
        run)
            # The program to start, then file names for its own arguments.
            if (( npos == 0 )) && [[ $cur == -* ]]; then
                mapfile -t COMPREPLY < <(compgen -W '--print' -- "$cur")
            elif (( npos == 0 )) || { (( npos == 1 )) && [[ ${args[0]} == --print ]]; }; then
                mapfile -t COMPREPLY < <(compgen -c -- "$cur")
            else
                _cosmic_hdr_add_files "$cur"
            fi
            ;;
    esac
    return 0
}

complete -F _cosmic_hdr cosmic-hdr
