// SPDX-License-Identifier: GPL-3.0-only

//! `cosmic-hdr run`: start a program with what it needs to put out HDR.
//!
//! While no display is in HDR mode the program is started as it is, so the
//! command can stay in a game's launch options whatever session is running.

use crate::settings;
use cosmic_comp_config::HdrState;
use std::env;
use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

/// A game through Proton: its Wayland driver, which is the one that can put
/// out HDR, and HDR in Proton and in DXVK. Not every Proton build knows
/// `PROTON_ENABLE_HDR`; `DXVK_HDR` is what it sets in those that do.
const PROTON: &[(&str, &str)] = &[
    ("PROTON_ENABLE_WAYLAND", "1"),
    ("PROTON_ENABLE_HDR", "1"),
    ("DXVK_HDR", "1"),
];

/// A game inside gamescope talks to gamescope, not to the compositor: no
/// Wayland driver.
const IN_GAMESCOPE: &[(&str, &str)] = &[("DXVK_HDR", "1")];

const GAMESCOPE_HDR: &str = "--hdr-enabled";
const MPV_VO: &str = "--vo=gpu-next";

const USAGE: &str = "usage: cosmic-hdr run [--print] PROGRAM [ARGUMENT...]";

/// What is started: the variables added to the environment, and the command.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub env: Vec<(&'static str, &'static str)>,
    pub command: Vec<OsString>,
}

fn file_name(word: &OsStr) -> Option<&str> {
    Path::new(word).file_name()?.to_str()
}

/// Whether `word` gives mpv its video output: `--vo=x`, `-vo=x`, `--vo x`, `-vo x`.
fn names_vo(word: &OsStr) -> bool {
    let Some(word) = word.to_str() else {
        return false;
    };
    let Some(option) = word.strip_prefix("--").or_else(|| word.strip_prefix('-')) else {
        return false;
    };
    option == "vo" || option.starts_with("vo=")
}

/// What `command` becomes.
///
/// `hdr`: a display is in HDR mode. `in_gamescope`: this process runs inside
/// gamescope already. `is_set`: the environment has that variable; one that
/// is set is left as it is.
pub fn plan(
    command: &[OsString],
    hdr: bool,
    in_gamescope: bool,
    is_set: impl Fn(&str) -> bool,
) -> Plan {
    let mut words = command.to_vec();
    if !hdr || words.is_empty() {
        return Plan {
            env: Vec::new(),
            command: words,
        };
    }

    // The words of the outermost command: after `--` come those of the
    // command it starts (Steam's `%command%` is several such layers).
    let head = words
        .iter()
        .position(|word| word == "--")
        .unwrap_or(words.len());
    // Only the program (or gamemoderun's program) can be gamescope.
    // A media path or a game argument can have that basename too.
    let at = usize::from(file_name(&words[0]) == Some("gamemoderun"));
    let program = words[..head].get(at).and_then(|word| file_name(word));
    let gamescope = (program == Some("gamescope")).then_some(at);
    let mpv = program == Some("mpv");

    let wanted: &[(&str, &str)] = if mpv {
        &[]
    } else if gamescope.is_some() || in_gamescope {
        IN_GAMESCOPE
    } else {
        PROTON
    };
    let env = wanted
        .iter()
        .copied()
        .filter(|(name, _)| !is_set(name))
        .collect();

    if let Some(at) = gamescope {
        if !words[at + 1..head].iter().any(|word| word == GAMESCOPE_HDR) {
            words.insert(at + 1, GAMESCOPE_HDR.into());
        }
    } else if mpv && !words[at + 1..head].iter().any(|word| names_vo(word)) {
        words.insert(at + 1, MPV_VO.into());
    }

    Plan {
        env,
        command: words,
    }
}

/// Why nothing is added, when nothing is.
fn why_not(state: Option<&HdrState>) -> Option<&'static str> {
    let Some(state) = state.filter(|state| state.is_live()) else {
        return Some("this is not the COSMIC (HDR) session");
    };
    if state.outputs.values().any(|output| output.active) {
        None
    } else {
        Some("HDR is off for every display (`cosmic-hdr on` switches it on)")
    }
}

/// One word as a shell would take it, for `--print`.
fn quoted(word: &OsStr) -> String {
    let text = word.to_string_lossy();
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_=+./:,%@".contains(c));
    if plain {
        text.into_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// The plan as one line: `NAME=value ... program argument ...`.
pub fn shown(plan: &Plan) -> String {
    plan.env
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .chain(plan.command.iter().map(|word| quoted(word)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `cosmic-hdr run`, with what follows `run` on the command line.
pub fn main(args: &[OsString]) -> ExitCode {
    let mut rest = args;
    let mut print = false;
    if rest.first().is_some_and(|word| word == "--print") {
        print = true;
        rest = &rest[1..];
    }
    if rest.first().is_some_and(|word| word == "--") {
        rest = &rest[1..];
    } else if rest
        .first()
        .is_some_and(|word| word.as_encoded_bytes().starts_with(b"-"))
    {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }
    if rest.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }

    let state = settings::load_state();
    let reason = why_not(state.as_ref());
    let plan = plan(
        rest,
        reason.is_none(),
        env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_some(),
        |name| env::var_os(name).is_some(),
    );
    if let Some(reason) = reason {
        eprintln!(
            "cosmic-hdr: {reason}: {} is started as it is",
            plan.command[0].to_string_lossy()
        );
    }
    if print {
        println!("{}", shown(&plan));
        return ExitCode::SUCCESS;
    }

    // Returns only when the program could not be started.
    let error = Command::new(&plan.command[0])
        .args(&plan.command[1..])
        .envs(plan.env.iter().copied())
        .exec();
    eprintln!(
        "cosmic-hdr: cannot start {}: {error}",
        plan.command[0].to_string_lossy()
    );
    // what a shell answers
    ExitCode::from(if error.kind() == ErrorKind::NotFound {
        127
    } else {
        126
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_comp_config::HdrOutputState;

    fn words(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    fn unset(_: &str) -> bool {
        false
    }

    #[test]
    fn run_without_hdr_changes_nothing() {
        for command in [
            words(&["game", "-fullscreen"]),
            words(&["gamescope", "-f", "--", "game"]),
            words(&["mpv", "film.mkv"]),
        ] {
            let plan = plan(&command, false, false, unset);
            assert_eq!(plan.env, []);
            assert_eq!(plan.command, command);
        }
    }

    #[test]
    fn run_gives_a_game_protons_hdr_variables() {
        // what Steam makes of `cosmic-hdr run %command%`
        let command = words(&[
            "/steam/steam-launch-wrapper",
            "--",
            "/steam/reaper",
            "SteamLaunch",
            "AppId=1",
            "--",
            "/proton/proton",
            "waitforexitandrun",
            "/games/gamescope/game.exe",
        ]);
        let plan = plan(&command, true, false, unset);
        assert_eq!(plan.env, PROTON);
        assert_eq!(plan.command, command);
    }

    #[test]
    fn run_leaves_set_variables_alone() {
        let plan = plan(&words(&["game"]), true, false, |name| name == "DXVK_HDR");
        assert_eq!(
            plan.env,
            [("PROTON_ENABLE_WAYLAND", "1"), ("PROTON_ENABLE_HDR", "1")]
        );
    }

    #[test]
    fn run_switches_hdr_on_in_gamescope() {
        let plan = plan(
            &words(&["gamescope", "-f", "--", "game", "--", "x"]),
            true,
            false,
            unset,
        );
        assert_eq!(plan.env, IN_GAMESCOPE);
        assert_eq!(
            plan.command,
            words(&["gamescope", "--hdr-enabled", "-f", "--", "game", "--", "x"])
        );

        // behind another launcher, with a path, and with the option there
        let command = words(&[
            "gamemoderun",
            "/usr/bin/gamescope",
            "-f",
            "--hdr-enabled",
            "--",
            "game",
        ]);
        let plan = super::plan(&command, true, false, unset);
        assert_eq!(plan.env, IN_GAMESCOPE);
        assert_eq!(plan.command, command);
    }

    #[test]
    fn run_ignores_gamescope_outside_the_executable_position() {
        for command in [
            words(&["echo", "gamescope"]),
            words(&["gamemoderun", "game", "gamescope"]),
        ] {
            let plan = plan(&command, true, false, unset);
            assert_eq!(plan.command, command);
            assert_eq!(plan.env, PROTON);
        }
        assert_eq!(
            plan_of(&words(&["mpv", "/media/gamescope"])),
            words(&["mpv", "--vo=gpu-next", "/media/gamescope"])
        );
        assert_eq!(
            plan_of(&words(&["gamemoderun", "gamescope", "game"])),
            words(&["gamemoderun", "gamescope", "--hdr-enabled", "game"])
        );
    }

    #[test]
    fn run_inside_gamescope_does_not_ask_for_the_wayland_driver() {
        let plan = plan(&words(&["game"]), true, true, unset);
        assert_eq!(plan.env, IN_GAMESCOPE);
        assert_eq!(plan.command, words(&["game"]));
    }

    #[test]
    fn run_gives_mpv_its_hdr_output() {
        let plan = plan(&words(&["/usr/bin/mpv", "film.mkv"]), true, false, unset);
        assert_eq!(plan.env, []);
        assert_eq!(
            plan.command,
            words(&["/usr/bin/mpv", "--vo=gpu-next", "film.mkv"])
        );

        for chosen in [
            words(&["mpv", "--vo=dmabuf-wayland", "film.mkv"]),
            words(&["mpv", "-vo", "gpu", "film.mkv"]),
            words(&["mpv", "film.mkv", "--vo", "gpu"]),
        ] {
            assert_eq!(plan_of(&chosen), chosen);
        }
        // a file called like the option is not the option
        assert_eq!(
            plan_of(&words(&["mpv", "--", "--vo=x"])),
            words(&["mpv", "--vo=gpu-next", "--", "--vo=x"])
        );
        assert!(!names_vo(OsStr::new("--volume=50")));
        assert!(!names_vo(OsStr::new("vo=gpu")));
    }

    fn plan_of(command: &[OsString]) -> Vec<OsString> {
        plan(command, true, false, unset).command
    }

    #[test]
    fn run_says_why_nothing_is_added() {
        assert_eq!(why_not(None), Some("this is not the COSMIC (HDR) session"));
        // a state file whose compositor is gone
        let stale = HdrState {
            pid: 0,
            ..HdrState::default()
        };
        assert_eq!(
            why_not(Some(&stale)),
            Some("this is not the COSMIC (HDR) session")
        );
    }

    #[test]
    fn run_looks_for_an_active_output() {
        // this process stands in for the compositor
        let pid = std::process::id();
        let mut state = HdrState {
            pid,
            start_time: cosmic_comp_config::process_start_time(pid).unwrap(),
            ..HdrState::default()
        };
        state
            .outputs
            .insert("DP-3".to_owned(), HdrOutputState::default());
        assert_eq!(
            why_not(Some(&state)),
            Some("HDR is off for every display (`cosmic-hdr on` switches it on)")
        );
        state.outputs.insert(
            "HDMI-A-1".to_owned(),
            HdrOutputState {
                active: true,
                ..HdrOutputState::default()
            },
        );
        assert_eq!(why_not(Some(&state)), None);
    }

    #[test]
    fn run_shows_the_plan_as_a_shell_line() {
        let plan = Plan {
            env: vec![("DXVK_HDR", "1")],
            command: words(&["gamescope", "--", "my game", "it's", ""]),
        };
        assert_eq!(
            shown(&plan),
            r"DXVK_HDR=1 gamescope -- 'my game' 'it'\''s' ''"
        );
    }
}
