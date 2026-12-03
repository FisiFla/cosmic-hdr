// SPDX-License-Identifier: GPL-3.0-only

//! Command-line control of HDR in the COSMIC (HDR) session. A port of the
//! `cosmic-hdr` Python script that uses the compositor's own config types.

mod calibrate;
mod profile;
mod report;
mod run;
mod settings;
mod status;

use cosmic_comp_config::HdrState;
use settings::{Outputs, Setting};
use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

/// The script's docstring: what `help` prints and what wrong arguments show.
const USAGE: &str = r#"Switch HDR on and off for an output of the COSMIC (HDR) session.

  cosmic-hdr                       show the settings and the connected outputs
  cosmic-hdr on [OUTPUT]           drive the output as HDR
  cosmic-hdr off [OUTPUT]          back to SDR
  cosmic-hdr brightness NITS [OUTPUT]   luminance of SDR white (desktop brightness)
  cosmic-hdr peak NITS|auto [OUTPUT]    brightest luminance sent to the panel;
                                        auto: what the display itself reports
  cosmic-hdr gamut PERCENT [OUTPUT]     stretch SDR colours towards the panel's
                                        gamut: 0 as intended, 100 most vivid
  cosmic-hdr calibrate [OUTPUT]         find the panel's peak by eye (needs mpv)
  cosmic-hdr force on|off [OUTPUT]      send HDR even though the display does not
                                        announce it (e.g. behind a receiver)
  cosmic-hdr profile FILE [OUTPUT]      use the ICC profile FILE for the output
  cosmic-hdr profile none [OUTPUT]      stop using a profile
  cosmic-hdr report [FILE]              write what the hardware and the compositor
                                        say into one file, for a bug report
  cosmic-hdr run PROGRAM [ARGUMENT...]  start a game or a player set up for HDR;
                                        in Steam's launch options:
                                        cosmic-hdr run %command%

OUTPUT is a connector name such as HDMI-A-1. It can be left out when exactly
one output has settings already, or exactly one output is connected. A profile
needs OUTPUT unless exactly one output is connected.

Settings are stored per display, under an id that the display gives itself
(its EDID), so they follow the display when it moves to another port; a
connector name is used for a display that does not identify itself.

The settings are the `hdr_outputs` key of the compositor's config
(~/.config/cosmic/com.system76.CosmicComp/v1/hdr_outputs). The HDR build of
cosmic-comp applies a change at once; the stock build ignores the key. What
the compositor made of them is its `hdr_state` state key
(~/.local/state/cosmic/com.system76.CosmicComp/v1/hdr_state).

run: while a display is in HDR mode, PROGRAM is started with
PROTON_ENABLE_WAYLAND=1, PROTON_ENABLE_HDR=1 and DXVK_HDR=1 in its environment
(a variable that is set already is left alone). gamescope gets DXVK_HDR=1 and
its option --hdr-enabled instead, mpv gets --vo=gpu-next. While no display is
in HDR mode, PROGRAM is started as it is. `cosmic-hdr run --print PROGRAM ...`
shows the command and starts nothing.

Profiles: only matrix display profiles are taken; a LUT profile is refused.
The file is copied to ~/.local/share/cosmic-hdr/profiles/ and the copy is
what the `icc_outputs` key names. A profile is used while the output is in
SDR mode, not while HDR is on."#;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Status,
    Help,
    Version,
    /// File name; default "cosmic-hdr-report.txt"
    Report(String),
    Enable(bool, Option<String>),
    Force(bool, Option<String>),
    PeakAuto(Option<String>),
    Set(Setting, u32, Option<String>),
    Calibrate(Option<String>),
    /// The profile file (None for `none`), and the output.
    Profile(Option<String>, Option<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Wrong arguments: the usage text.
    Usage,
    /// A message for stderr.
    Message(String),
}

/// The script's `main` grammar, with its order of checks.
pub fn parse(args: &[String]) -> Result<Command, ParseError> {
    let Some((command, rest)) = args.split_first() else {
        return Ok(Command::Status);
    };
    let command = command.as_str();
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    let first = rest.first().copied();
    let second = rest.get(1).map(|text| (*text).to_owned());
    let count = rest.len();

    match command {
        "status" => Ok(Command::Status),
        "help" | "-h" | "--help" if args.len() == 1 => Ok(Command::Help),
        "--version" | "-V" if args.len() == 1 => Ok(Command::Version),
        "report" if count <= 1 => Ok(Command::Report(
            first.unwrap_or("cosmic-hdr-report.txt").to_owned(),
        )),
        "force" if (1..=2).contains(&count) && matches!(first, Some("on" | "off")) => {
            Ok(Command::Force(first == Some("on"), second))
        }
        "peak" if (1..=2).contains(&count) && first == Some("auto") => {
            Ok(Command::PeakAuto(second))
        }
        "on" | "off" if count <= 1 => {
            Ok(Command::Enable(command == "on", first.map(str::to_owned)))
        }
        "calibrate" if count <= 1 => Ok(Command::Calibrate(first.map(str::to_owned))),
        "profile" if (1..=2).contains(&count) => Ok(Command::Profile(
            first.filter(|file| *file != "none").map(str::to_owned),
            second,
        )),
        "brightness" | "peak" | "gamut" if (1..=2).contains(&count) => {
            let setting = match command {
                "brightness" => Setting::Brightness,
                "peak" => Setting::Peak,
                _ => Setting::Gamut,
            };
            let value = settings::number(rest[0], setting).map_err(ParseError::Message)?;
            Ok(Command::Set(setting, value, second))
        }
        _ => Err(ParseError::Usage),
    }
}

fn print_lines(lines: &[String]) {
    for line in lines {
        println!("{line}");
    }
}

/// Saves the settings, then shows them.
fn finish(outputs: &Outputs, profiles: &profile::Profiles) -> Result<(), String> {
    settings::save(outputs)?;
    let state = settings::load_state();
    let live = state.as_ref().is_some_and(HdrState::is_live);
    print_lines(&status::lines(
        outputs,
        profiles,
        state.as_ref(),
        live,
        &status::connected(),
    ));
    Ok(())
}

fn run(command: Command) -> Result<(), String> {
    // Before the settings are read: a settings file that cannot be read is
    // one of the things a report is for.
    if let Command::Report(path) = &command {
        return report::report(path);
    }
    let mut outputs = settings::load()?;
    let mut profiles = profile::load()?;
    let state = settings::load_state();
    let live_now = state.as_ref().is_some_and(HdrState::is_live);
    let ids = settings::ids(state.as_ref());
    let live = settings::ids(state.as_ref().filter(|state| state.is_live()));
    let connected = status::connected();
    let pick = |outputs: &Outputs, given: Option<&str>| {
        settings::pick_output(outputs, given, &ids, &connected)
    };

    match command {
        Command::Status => {
            print_lines(&status::lines(
                &outputs,
                &profiles,
                state.as_ref(),
                live_now,
                &connected,
            ));
            Ok(())
        }
        Command::Help | Command::Version | Command::Report(_) => Ok(()),
        Command::Profile(file, given) => {
            let name = profile::pick_output(given.as_deref(), &connected)?;
            let Some(file) = file else {
                profile::set(&mut profiles, &name, &ids, None);
                profile::save(&profiles)?;
                println!("{name}: no profile");
                return Ok(());
            };
            let path = Path::new(&file);
            let data = profile::read_file(path)?;
            let description = profile::check(&data)
                .map_err(|reason| format!("{}: the file {reason}", path.display()))?;
            let dir = profile::data_dir().ok_or(
                "cannot find where to keep profiles: neither XDG_DATA_HOME nor HOME is an absolute path",
            )?;
            let stored = profile::store(path, &data, &dir)?;
            profile::set(&mut profiles, &name, &ids, Some(&stored));
            profile::save(&profiles)?;
            let shown = description.unwrap_or_else(|| profile::file_label(path));
            println!("{name}: using {shown} ({})", stored.display());
            let in_hdr = state
                .as_ref()
                .and_then(|state| state.outputs.get(&name))
                .is_some_and(|output| output.active);
            if live_now && in_hdr {
                println!("{name} is in HDR mode now: the profile takes effect once HDR is off");
            }
            if !connected.contains(&name) {
                println!("note: no output called {name} is connected now");
            }
            Ok(())
        }
        Command::Enable(on, given) => {
            let name = pick(&outputs, given.as_deref())?;
            settings::edit(&mut outputs, &name, &ids, &live).enabled = on;
            finish(&outputs, &profiles)
        }
        Command::Force(on, given) => {
            let name = pick(&outputs, given.as_deref())?;
            settings::edit(&mut outputs, &name, &ids, &live).force = on;
            finish(&outputs, &profiles)
        }
        Command::PeakAuto(given) => {
            let name = pick(&outputs, given.as_deref())?;
            settings::edit(&mut outputs, &name, &ids, &live).peak_nits = 0;
            finish(&outputs, &profiles)
        }
        Command::Set(setting, value, given) => {
            let name = pick(&outputs, given.as_deref())?;
            setting.set(settings::edit(&mut outputs, &name, &ids, &live), value);
            finish(&outputs, &profiles)
        }
        Command::Calibrate(given) => {
            let name = pick(&outputs, given.as_deref())?;
            let running = state.as_ref().filter(|state| state.is_live());
            match calibrate::calibrate(&mut outputs, &name, &ids, running)? {
                None => {
                    println!("nothing chosen, peak unchanged");
                    Ok(())
                }
                Some(peak) => {
                    settings::edit(&mut outputs, &name, &ids, &live).peak_nits = peak;
                    finish(&outputs, &profiles)
                }
            }
        }
    }
}

fn main() -> ExitCode {
    let raw: Vec<OsString> = env::args_os().skip(1).collect();
    // `run` hands its arguments on as they are, whatever bytes are in them
    if raw.first().is_some_and(|word| word == "run") {
        return run::main(&raw[1..]);
    }
    let args: Vec<String> = raw
        .iter()
        .map(|word| word.to_string_lossy().into_owned())
        .collect();
    let command = match parse(&args) {
        Ok(Command::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("cosmic-hdr {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(command) => command,
        Err(ParseError::Usage) => {
            eprintln!("{USAGE}");
            return ExitCode::from(1);
        }
        Err(ParseError::Message(text)) => {
            eprintln!("{text}");
            return ExitCode::from(1);
        }
    };
    match run(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(text) => {
            eprintln!("{text}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|text| (*text).to_owned()).collect()
    }

    #[test]
    fn parse_every_command_form() {
        assert_eq!(parse(&args(&[])), Ok(Command::Status));
        assert_eq!(parse(&args(&["status"])), Ok(Command::Status));
        assert_eq!(parse(&args(&["help"])), Ok(Command::Help));
        assert_eq!(parse(&args(&["-h"])), Ok(Command::Help));
        assert_eq!(parse(&args(&["--help"])), Ok(Command::Help));
        assert_eq!(parse(&args(&["--version"])), Ok(Command::Version));
        assert_eq!(parse(&args(&["-V"])), Ok(Command::Version));
        assert_eq!(
            parse(&args(&["report"])),
            Ok(Command::Report("cosmic-hdr-report.txt".to_owned()))
        );
        assert_eq!(
            parse(&args(&["report", "out.txt"])),
            Ok(Command::Report("out.txt".to_owned()))
        );
        assert_eq!(parse(&args(&["on"])), Ok(Command::Enable(true, None)));
        assert_eq!(
            parse(&args(&["on", "HDMI-A-1"])),
            Ok(Command::Enable(true, Some("HDMI-A-1".to_owned())))
        );
        assert_eq!(parse(&args(&["off"])), Ok(Command::Enable(false, None)));
        assert_eq!(
            parse(&args(&["off", "DP-3"])),
            Ok(Command::Enable(false, Some("DP-3".to_owned())))
        );
        assert_eq!(
            parse(&args(&["force", "on"])),
            Ok(Command::Force(true, None))
        );
        assert_eq!(
            parse(&args(&["force", "off", "DP-3"])),
            Ok(Command::Force(false, Some("DP-3".to_owned())))
        );
        assert_eq!(parse(&args(&["peak", "auto"])), Ok(Command::PeakAuto(None)));
        assert_eq!(
            parse(&args(&["peak", "auto", "DP-3"])),
            Ok(Command::PeakAuto(Some("DP-3".to_owned())))
        );
        assert_eq!(
            parse(&args(&["brightness", "150"])),
            Ok(Command::Set(Setting::Brightness, 150, None))
        );
        assert_eq!(
            parse(&args(&["peak", "900", "DP-3"])),
            Ok(Command::Set(Setting::Peak, 900, Some("DP-3".to_owned())))
        );
        assert_eq!(
            parse(&args(&["gamut", "30", "HDMI-A-1"])),
            Ok(Command::Set(
                Setting::Gamut,
                30,
                Some("HDMI-A-1".to_owned())
            ))
        );
        assert_eq!(
            parse(&args(&["profile", "/tmp/p3.icc"])),
            Ok(Command::Profile(Some("/tmp/p3.icc".to_owned()), None))
        );
        assert_eq!(
            parse(&args(&["profile", "p3.icc", "DP-3"])),
            Ok(Command::Profile(
                Some("p3.icc".to_owned()),
                Some("DP-3".to_owned())
            ))
        );
        assert_eq!(
            parse(&args(&["profile", "none"])),
            Ok(Command::Profile(None, None))
        );
        assert_eq!(
            parse(&args(&["profile", "none", "DP-3"])),
            Ok(Command::Profile(None, Some("DP-3".to_owned())))
        );
        assert_eq!(parse(&args(&["calibrate"])), Ok(Command::Calibrate(None)));
        assert_eq!(
            parse(&args(&["calibrate", "HDMI-A-1"])),
            Ok(Command::Calibrate(Some("HDMI-A-1".to_owned())))
        );
    }

    #[test]
    fn parse_wrong_forms_give_usage() {
        assert_eq!(parse(&args(&["on", "a", "b"])), Err(ParseError::Usage));
        assert_eq!(parse(&args(&["profile"])), Err(ParseError::Usage));
        assert_eq!(
            parse(&args(&["profile", "a.icc", "DP-3", "x"])),
            Err(ParseError::Usage)
        );
        assert_eq!(
            parse(&args(&["profile", "none", "DP-3", "x"])),
            Err(ParseError::Usage)
        );
        assert_eq!(parse(&args(&["brightness"])), Err(ParseError::Usage));
        assert_eq!(
            parse(&args(&["peak", "auto", "X", "Y"])),
            Err(ParseError::Usage)
        );
        assert_eq!(parse(&args(&["force", "maybe"])), Err(ParseError::Usage));
        assert_eq!(parse(&args(&["frobnicate"])), Err(ParseError::Usage));
        assert_eq!(parse(&args(&["report", "a", "b"])), Err(ParseError::Usage));
        assert_eq!(parse(&args(&["help", "x"])), Err(ParseError::Usage));
        // `run` never gets here: `main` takes it before the arguments are text
        assert_eq!(parse(&args(&["run", "game"])), Err(ParseError::Usage));
    }

    #[test]
    fn parse_out_of_range_number_is_a_message() {
        assert_eq!(
            parse(&args(&["brightness", "5"])),
            Err(ParseError::Message(
                "sdr_brightness_nits must be between 40 and 1000".to_owned()
            ))
        );
        assert_eq!(
            parse(&args(&["peak", "abc"])),
            Err(ParseError::Message("not a number: abc".to_owned()))
        );
    }

    #[test]
    fn usage_is_the_docstring() {
        assert!(USAGE.starts_with("Switch HDR on and off"));
        assert!(USAGE.ends_with("SDR mode, not while HDR is on."));
    }
}
