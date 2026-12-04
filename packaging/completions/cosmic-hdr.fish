# SPDX-License-Identifier: GPL-3.0-only
#
# fish completion for cosmic-hdr.

# Connector names of connected outputs, read from sysfs.
function __cosmic_hdr_outputs
    for dir in /sys/class/drm/card*-*
        test -r $dir/status; or continue
        read -l state < $dir/status; or continue
        test "$state" = connected; or continue
        string replace -r '^.*/card[^/-]*-' '' -- $dir
    end
end

# True when the words before the cursor are: the subcommand is one of SUBS
# and exactly N arguments follow it (with --more, at least N).
function __cosmic_hdr_slot --argument-names subs n
    set -l words (commandline -opc)
    test (count $words) -ge 2; or return 1
    contains -- $words[2] (string split ' ' -- $subs); or return 1
    set -l typed (math (count $words) - 2)
    test $typed -eq $n
end

function __cosmic_hdr_past --argument-names subs n
    set -l words (commandline -opc)
    test (count $words) -ge 2; or return 1
    contains -- $words[2] (string split ' ' -- $subs); or return 1
    set -l typed (math (count $words) - 2)
    test $typed -ge $n
end

# ICC profiles (*.icc, *.icm) and directories; all files when there are none.
function __cosmic_hdr_profiles
    set -l cur (commandline -ct)
    set -l found 0
    for item in (__fish_complete_path $cur)
        set -l path (string split -m1 \t -- $item)[1]
        if test -d $path; or string match -q -r -i '\.(icc|icm)$' -- $path
            echo $item
            set found 1
        end
    end
    if test $found -eq 0
        __fish_complete_path $cur
    end
end

# The program after `run` and its arguments, completed as if typed by
# themselves.
function __cosmic_hdr_run
    set -l words (commandline -opc)
    if test (count $words) -ge 3; and test "$words[3]" = --print
        __fish_complete_subcommand --fcs-skip=3
    else
        __fish_complete_subcommand --fcs-skip=2
    end
end

complete -c cosmic-hdr -f

# The subcommand.
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a status -d 'show the settings and the connected outputs'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a on -d 'drive the output as HDR'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a off -d 'back to SDR'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a brightness -d 'luminance of SDR white (desktop brightness)'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a peak -d 'brightest luminance sent to the panel, or auto'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a gamut -d 'stretch SDR colours towards the panel gamut'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a calibrate -d 'find the panel peak by eye (needs mpv)'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a force -d 'send HDR although the display does not announce it'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a profile -d 'use an ICC profile for the output, or none'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a report -d 'write a file for a bug report'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a run -d 'start a game or a player set up for HDR'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a help -d 'show the usage text'
complete -c cosmic-hdr -n 'test (count (commandline -opc)) -eq 1' -a '--help --version'

# The output, after the setting that comes before it.
complete -c cosmic-hdr -n '__cosmic_hdr_slot "on off calibrate" 0' -a '(__cosmic_hdr_outputs)' -d output
complete -c cosmic-hdr -n '__cosmic_hdr_slot "brightness gamut" 1' -a '(__cosmic_hdr_outputs)' -d output
complete -c cosmic-hdr -n '__cosmic_hdr_slot "peak" 1' -a '(__cosmic_hdr_outputs)' -d output
complete -c cosmic-hdr -n '__cosmic_hdr_slot "force" 1' -a '(__cosmic_hdr_outputs)' -d output
complete -c cosmic-hdr -n '__cosmic_hdr_slot "profile" 1' -a '(__cosmic_hdr_outputs)' -d output

# The first argument of each subcommand.
complete -c cosmic-hdr -n '__cosmic_hdr_slot peak 0' -a auto -d 'what the display reports'
complete -c cosmic-hdr -n '__cosmic_hdr_slot force 0' -a 'on off'
complete -c cosmic-hdr -n '__cosmic_hdr_slot profile 0' -a none -d 'no profile'
complete -c cosmic-hdr -n '__cosmic_hdr_slot profile 0' -a '(__cosmic_hdr_profiles)' -d 'ICC profile'
complete -c cosmic-hdr -n '__cosmic_hdr_slot report 0' -a '(__fish_complete_path (commandline -ct))' -d file
complete -c cosmic-hdr -n '__cosmic_hdr_slot run 0' -a '--print' -d 'show the command, start nothing'
complete -c cosmic-hdr -n '__cosmic_hdr_past run 0' -a '(__cosmic_hdr_run)'
