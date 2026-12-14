// SPDX-License-Identifier: GPL-3.0-only

//! `cosmic-hdr report`: one text file with what the hardware, the settings
//! and the compositor's log say, for a bug report.

use crate::{profile, settings, status};
use serde_json::Value;
use std::collections::BTreeSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Older versions print raw profile paths and descriptions in the state section.
pub const REPORT_MARKER: &[u8] = b"cosmic-comp HDR report (redacted v2)";

/// Whether `binary`'s contents hold `REPORT_MARKER`.
pub fn takes_report(contents: &[u8]) -> bool {
    contents
        .windows(REPORT_MARKER.len())
        .any(|window| window == REPORT_MARKER)
}

/// The text of a journal field: a string, or a list of byte values.
pub fn field_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let bytes: Vec<u8> = items
                .iter()
                .map(|item| item.as_u64().unwrap_or(0) as u8)
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        Value::Null => "None".to_owned(),
        other => other.to_string(),
    }
}

fn text_of(entry: &Value, key: &str) -> String {
    entry.get(key).map(field_text).unwrap_or_default()
}

/// An integer journal field; journalctl writes numbers as strings.
fn int_of(entry: &Value, key: &str) -> Option<i64> {
    match entry.get(key)? {
        Value::String(text) => text.trim().parse().ok(),
        other => other.as_i64(),
    }
}

fn monotonic(entry: &Value) -> i64 {
    int_of(entry, "__MONOTONIC_TIMESTAMP").unwrap_or(0)
}

/// Keep known event names and numeric fields only. Even HDR events can carry
/// profile paths, profile descriptions and a debug dump of the entire state.
pub fn compositor_line(entry: &Value) -> Option<String> {
    let priority = int_of(entry, "PRIORITY").unwrap_or(6);
    let target = match text_of(entry, "TARGET").as_str() {
        "cosmic_comp::hdr" => "cosmic_comp::hdr",
        name if name.starts_with("smithay::backend::drm::surface") => {
            "smithay::backend::drm::surface"
        }
        _ if priority <= 4 => "compositor",
        _ => return None,
    };
    let level = match priority {
        ..=2 => "CRIT",
        3 => "ERROR",
        4 => "WARN",
        _ => "INFO",
    };
    let message = text_of(entry, "MESSAGE");
    let event = [
        "HDR state",
        "HDR is active",
        "Changing HDR state",
        "Changing ICC profile",
        "ICC profile read",
        "ICC profile not used",
        "ICC profiles are not used",
        "New HDR metadata needs a modeset",
        "New HDR metadata set without a modeset",
        "New HDR metadata refused without a modeset",
        "New screen configuration invalid",
        "Setting new mode",
        "Initializing drm surface",
        "Output does not come up with HDR signalling",
        "Unable to change HDR state",
        "Output does not come up with its ICC profile",
        "Unable to go back to SDR signalling",
        "Failed to submit rendering",
        "Failed to set DPMS off",
        "Failed to screencopy",
        "Unable to write the HDR state",
        "Unable to write hdr_outputs",
        "HDR on a connector limited to less than 10 bits per channel",
        "HDR on a scanout format with less than 10 bits per channel",
        "cannot encode the cursor for the cursor plane",
        "several displays with this id",
        "moving HDR settings from the connector to the display",
        "COSMIC_HDR_SIGNAL sets the signal of every HDR output",
        "COSMIC_HDR_SIGNAL is neither",
    ]
    .into_iter()
    .find(|label| message.starts_with(label))
    .unwrap_or("details omitted");
    let mut line = format!("{level} {target}: {event}");
    for (field, label) in [("F_MAX_BPC", "max_bpc"), ("CODE_LINE", "line")] {
        if let Some(value) = int_of(entry, field) {
            let _ = write!(line, " {label}={value}");
        }
    }
    Some(line)
}

/// Runs `command` with stdout and stderr captured; kills it after `timeout`.
pub fn run(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(io::Error::other("no pipes to the child process"));
    };
    let out_reader = thread::spawn(move || read_all(stdout));
    let err_reader = thread::spawn(move || read_all(stderr));
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Output {
                status,
                stdout: out_reader.join().unwrap_or_default(),
                stderr: err_reader.join().unwrap_or_default(),
            });
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("timed out after {} s", timeout.as_secs()),
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn read_all(mut pipe: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = pipe.read_to_end(&mut bytes);
    bytes
}

/// What journalctl said beside its entries, as a line for the report: a
/// log that cannot be read (no permission, no journal) must not look like a
/// log with nothing in it. Exit status 1 with nothing said is how a search
/// without a match ends.
pub fn journal_note(matches: &[&str], code: i32, stderr: &str) -> Option<String> {
    let said = stderr.trim();
    if said.is_empty() && matches!(code, 0 | 1) {
        return None;
    }
    let note = if said.is_empty() {
        ""
    } else if said.contains("insufficient permissions") {
        ": insufficient permissions"
    } else if said.contains("No journal files") {
        ": no journal files"
    } else {
        ": diagnostic omitted"
    };
    Some(format!(
        "journalctl {} (exit {code}){note}",
        matches.join(" ")
    ))
}

/// This boot's journal entries matching `matches`, as JSON objects, and
/// what journalctl had to say about them.
fn journal(matches: &[&str]) -> io::Result<(Vec<Value>, Option<String>)> {
    let output = run(
        Command::new("journalctl")
            .args([
                "-b",
                "--no-pager",
                "-o",
                "json",
                "-n",
                "2000",
                "--output-fields=TARGET,PRIORITY,MESSAGE,F_MAX_BPC,CODE_LINE",
            ])
            .args(matches),
        Duration::from_secs(60),
    )?;
    let entries = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let note = journal_note(
        matches,
        exit_code(&output.status),
        &String::from_utf8_lossy(&output.stderr),
    );
    Ok((entries, note))
}

/// Report lines of `entries` (time in microseconds, text), a run of the same
/// text as one line: its first time, how often, and the time of the last.
/// A compositor that fails on every frame writes one warning a hundred times
/// a second, and that would push everything before it out of the report.
pub fn collapse(entries: &[(i64, String)]) -> Vec<String> {
    let seconds = |time: i64| time as f64 / 1e6;
    let mut lines = Vec::new();
    let mut index = 0;
    while index < entries.len() {
        let (first, line) = &entries[index];
        let mut end = index + 1;
        while end < entries.len() && entries[end].1 == *line {
            end += 1;
        }
        let mut text = format!("[{:>11.3}] {line}", seconds(*first));
        if end - index > 1 {
            text.push_str(&format!(
                " ({} times, until {:.3})",
                end - index,
                seconds(entries[end - 1].0)
            ));
        }
        lines.push(text);
        index = end;
    }
    lines
}

/// The compositor's HDR lines and warnings, and the kernel's flip timeouts,
/// oldest first, the last `limit` after repeats are taken together; and
/// what journalctl said about reading them.
fn log_lines(limit: usize) -> io::Result<(Vec<String>, Vec<String>)> {
    let mut entries: Vec<(i64, String)> = Vec::new();
    let mut notes = Vec::new();
    let (compositor, note) = journal(&["_COMM=cosmic-comp"])?;
    notes.extend(note);
    for entry in compositor {
        if let Some(line) = compositor_line(&entry) {
            entries.push((monotonic(&entry), line));
        }
    }
    let (kernel, note) = journal(&["-k", "-g", "Flip event timeout"])?;
    notes.extend(note);
    for entry in kernel {
        entries.push((monotonic(&entry), "kernel: Flip event timeout".to_owned()));
    }
    // Stable: equal timestamps keep the order they were read in.
    entries.sort_by_key(|(time, _)| *time);
    let lines = collapse(&entries);
    let start = lines.len().saturating_sub(limit);
    Ok((lines[start..].to_vec(), notes))
}

fn own_dir() -> Option<PathBuf> {
    env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// The first candidate that can be read and holds the marker. A candidate
/// that fails the check is never run.
fn find_binary() -> Option<PathBuf> {
    // Match install-files.sh. A saved PID or a process's command line
    // must never choose the program that runs during a diagnostic.
    let dir = own_dir()?;
    [
        dir.join("../lib/cosmic-hdr/cosmic-comp"),
        dir.join("cosmic-comp"),
    ]
    .into_iter()
    .find(|path| fs::read(path).is_ok_and(|contents| takes_report(&contents)))
}

fn exit_code(status: &ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| -signal))
        .unwrap_or(0)
}

/// Only accept a complete, marked report from the installed helper.
fn hardware_section(result: io::Result<Output>) -> String {
    let Ok(output) = result else {
        return "cannot run cosmic-comp --hdr-report".to_owned();
    };
    if !output.status.success()
        || output.stdout.split(|b| *b == b'\n').next() != Some(REPORT_MARKER)
    {
        return format!(
            "hardware section omitted (exit {})",
            exit_code(&output.status)
        );
    }
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned()
}

/// The launcher's free text contains installation paths and package details.
fn login_summary(result: io::Result<Output>) -> String {
    let Ok(output) = result else {
        return "cannot run start-cosmic-hdr --check".to_owned();
    };
    if !output.status.success() {
        return format!("login check failed (exit {})", exit_code(&output.status));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let release = if text
        .lines()
        .any(|s| s.starts_with("stock COSMIC is the release"))
    {
        "matches"
    } else if text.contains("is not the release the HDR build was made from") {
        "differs"
    } else {
        "unknown"
    };
    format!("login check passed, stock release {release}")
}

/// The start-cosmic-hdr file beside this binary, when it is there and executable.
fn login_entry() -> Option<PathBuf> {
    let path = own_dir()?.join("start-cosmic-hdr");
    let meta = fs::metadata(&path).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(path)
}

/// Never include the raw files or parser errors, even for broken settings.
/// Number unknown displays locally and name profiles by their presence only.
fn config_section(
    outputs: Result<settings::Outputs, String>,
    profiles: Result<profile::Profiles, String>,
    connected: &[String],
    ids: &settings::Ids,
) -> String {
    let mut text = String::from("== hdr_outputs and icc_outputs (settings)\n");
    if outputs.is_err() {
        text.push_str("hdr_outputs unreadable\n");
    }
    if profiles.is_err() {
        text.push_str("icc_outputs unreadable\n");
    }
    let outputs = outputs.unwrap_or_default();
    let profiles = profiles.unwrap_or_default();
    let keys: BTreeSet<_> = outputs.keys().chain(profiles.keys()).collect();
    for (index, key) in keys.into_iter().enumerate() {
        let _ = write!(text, "display {}", index + 1);
        if let Some(name) = connected
            .iter()
            .find(|name| *name == key || ids.get(*name) == Some(key))
        {
            let _ = write!(text, " ({name})");
        }
        if let Some(config) = outputs.get(key) {
            let _ = write!(
                text,
                " enabled={} brightness={} peak={} gamut={} force={}",
                config.enabled,
                config.sdr_brightness_nits,
                config.peak_nits,
                config.sdr_gamut_wideness,
                config.force
            );
        }
        if profiles.contains_key(key) {
            text.push_str(" ICC configured");
        }
        text.push('\n');
    }
    text
}

/// The sections of the report, in order, as text.
fn sections(state: Option<&cosmic_comp_config::HdrState>) -> Vec<String> {
    let mut parts = Vec::new();
    match find_binary() {
        Some(binary) => {
            let result = run(
                Command::new(&binary).arg("--hdr-report"),
                Duration::from_secs(60),
            );
            parts.push(hardware_section(result));
        }
        None => parts
            .push("no compositor with redacted reports found; hardware section missing".to_owned()),
    }

    parts.push(config_section(
        settings::load(),
        profile::load(),
        &status::connected(),
        &settings::ids(state),
    ));

    if let Some(script) = login_entry() {
        let result = run(
            Command::new(&script).arg("--check"),
            Duration::from_secs(10),
        );
        let body = login_summary(result);
        parts.push(format!("== login entry (start-cosmic-hdr --check)\n{body}"));
    }

    if let Ok(version) = fs::read_to_string("/sys/module/nvidia/version") {
        parts.push(format!("== NVIDIA driver\n{}", version.trim()));
    }

    let log = match log_lines(200) {
        Ok((lines, mut notes)) => {
            notes.push(if lines.is_empty() {
                "no lines".to_owned()
            } else {
                lines.join("\n")
            });
            notes.join("\n")
        }
        Err(err) => format!("journalctl failed: {err}"),
    };
    parts.push(format!(
        "== log, this boot (the compositor's HDR lines and warnings, the kernel's\n\
         == flip timeouts; seconds since boot, newest last)\n{log}"
    ));
    parts
}

/// The ways the home directory `home` (`$HOME`; `real`: with links followed)
/// can be written in a log, longest first: where /home is a link to
/// /var/home (Fedora Atomic and its relatives) programs print either.
pub fn home_spellings(home: &str, real: Option<&str>) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for path in [Some(home), real].into_iter().flatten() {
        let path = path.trim_end_matches('/');
        // "" and "/" (root's home on some systems) name nobody.
        if path.is_empty() {
            continue;
        }
        let other = match path.strip_prefix("/var/home/") {
            Some(rest) => format!("/home/{rest}"),
            None if path.starts_with("/home/") => format!("/var{path}"),
            None => path.to_owned(),
        };
        for spelling in [path.to_owned(), other] {
            if !list.contains(&spelling) {
                list.push(spelling);
            }
        }
    }
    list.sort_by_key(|spelling| std::cmp::Reverse(spelling.len()));
    list
}

/// `text` with `path` written as `~` wherever it is a whole path or the
/// start of one: /home/al is not taken out of /home/alice.
pub fn hide_path(text: &str, path: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(path) {
        let after = &rest[at + path.len()..];
        let more_name = after
            .chars()
            .next()
            .is_some_and(|next| next.is_alphanumeric() || matches!(next, '_' | '-'));
        out.push_str(&rest[..at]);
        out.push_str(if more_name { path } else { "~" });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The script's `report`: writes the file and prints the closing note.
pub fn report(path: &str) -> Result<(), String> {
    let state = settings::load_state().filter(|state| state.is_live());
    let mut text = format!("{}\n", sections(state.as_ref()).join("\n\n"));
    // Warnings can quote paths; the home directory names the user.
    if let Some(home) = env::var_os("HOME").and_then(|home| home.into_string().ok()) {
        let real = fs::canonicalize(&home)
            .ok()
            .and_then(|path| path.into_os_string().into_string().ok());
        for spelling in home_spellings(&home, real.as_deref()) {
            text = hide_path(&text, &spelling);
        }
    }
    fs::write(path, text).map_err(|err| format!("cannot write {path}: {err}"))?;
    println!(
        "wrote {path}\n\
         It names your displays' models and holds their EDIDs with the serial\n\
         numbers removed. Read it before posting it anywhere."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn journal_note_tells_an_unreadable_log_from_an_empty_one() {
        // no match for -g
        assert_eq!(journal_note(&["-k", "-g", "x"], 1, ""), None);
        assert_eq!(journal_note(&["_COMM=cosmic-comp"], 0, "\n"), None);
        assert_eq!(
            journal_note(
                &["-k"],
                0,
                "Hint: You are currently not seeing messages\nfrom the system.\n"
            ),
            Some("journalctl -k (exit 0): diagnostic omitted".to_owned())
        );
        assert_eq!(
            journal_note(
                &["-k"],
                1,
                "No journal files were opened due to insufficient permissions."
            ),
            Some("journalctl -k (exit 1): insufficient permissions".to_owned())
        );
        assert_eq!(
            journal_note(&["-k"], -9, ""),
            Some("journalctl -k (exit -9)".to_owned())
        );
    }

    #[test]
    fn diagnostic_helpers_cannot_add_raw_paths_or_unmarked_output() {
        let reply = |text: &str| {
            Ok(Output {
                status: ExitStatus::from_raw(0),
                stdout: text.as_bytes().to_owned(),
                stderr: b"SECRET error".to_vec(),
            })
        };
        let old = "cosmic-comp HDR report\nSECRET profile";
        assert!(hardware_section(reply(old)).contains("omitted"));
        let current = "cosmic-comp HDR report (redacted v2)\nknown fields";
        assert_eq!(hardware_section(reply(current)), current);
        let path = "COSMIC would start with /private/SECRET/cosmic-comp";
        assert_eq!(
            login_summary(reply(path)),
            "login check passed, stock release unknown"
        );
    }

    #[test]
    fn report_omits_sensitive_values_even_with_a_broken_config() {
        let config = config_section(
            Err("invalid: SECRET".to_owned()),
            Ok([("SECRET ID".to_owned(), "/private/SECRET.icc".to_owned())].into()),
            &["DP-1".to_owned()],
            &[("DP-1".to_owned(), "SECRET ID".to_owned())].into(),
        );
        assert!(config.contains("hdr_outputs unreadable"), "{config}");
        assert!(config.contains("(DP-1) ICC configured"), "{config}");
        assert!(!config.contains("SECRET"), "{config}");
    }

    #[test]
    fn home_spellings_cover_var_home() {
        assert_eq!(
            home_spellings("/var/home/al", None),
            vec!["/var/home/al".to_owned(), "/home/al".to_owned()]
        );
        assert_eq!(
            home_spellings("/home/al/", Some("/var/home/al")),
            vec!["/var/home/al".to_owned(), "/home/al".to_owned()]
        );
        assert_eq!(home_spellings("/root", None), vec!["/root".to_owned()]);
        assert!(home_spellings("/", Some("/")).is_empty());
        assert!(home_spellings("", None).is_empty());
    }

    #[test]
    fn hide_path_stops_at_the_end_of_the_name() {
        let hide = |text: &str| {
            home_spellings("/var/home/al", None)
                .iter()
                .fold(text.to_owned(), |text, path| hide_path(&text, path))
        };
        assert_eq!(hide("open /home/al/.config/x: no"), "open ~/.config/x: no");
        assert_eq!(hide("/var/home/al/x and /home/al"), "~/x and ~");
        assert_eq!(hide("in /home/al."), "in ~.");
        assert_eq!(hide("\"/home/al\""), "\"~\"");
        assert_eq!(
            hide("/home/alice/x /home/al-2 /home/al_b"),
            "/home/alice/x /home/al-2 /home/al_b"
        );
        assert_eq!(
            hide("/home/al/a /home/alice /home/al/b"),
            "~/a /home/alice ~/b"
        );
    }

    #[test]
    fn collapse_takes_a_run_of_the_same_line_together() {
        let entry = |time: i64, text: &str| (time, text.to_owned());
        let lines = collapse(&[
            entry(1_000_000, "a"),
            entry(2_000_000, "b"),
            entry(2_500_000, "b"),
            entry(3_250_000, "b"),
            entry(4_000_000, "a"),
        ]);
        assert_eq!(
            lines,
            [
                "[      1.000] a",
                "[      2.000] b (3 times, until 3.250)",
                "[      4.000] a",
            ]
        );
        assert!(collapse(&[]).is_empty());
    }

    #[test]
    fn takes_report_needs_the_marker() {
        assert!(takes_report(
            b"\x7fELF...cosmic-comp HDR report (redacted v2)...\0"
        ));
        assert!(!takes_report(b"\x7fELF...cosmic-comp HDR report...\0"));
        assert!(!takes_report(b"a stock compositor with no such option"));
        assert!(!takes_report(b""));
    }

    #[test]
    fn field_text_of_a_string_and_of_bytes() {
        assert_eq!(field_text(&json!("plain text")), "plain text");
        assert_eq!(field_text(&json!([72, 105, 33])), "Hi!");
    }

    #[test]
    fn compositor_line_only_keeps_numeric_diagnostics() {
        let entry = json!({
            "TARGET": "cosmic_comp::hdr",
            "PRIORITY": "6",
            "MESSAGE": "ICC profile read: SECRET",
            "F_MAX_BPC": "10",
            "CODE_LINE": "514",
            "F_PROFILE": "SECRET", "F_STATE": "SECRET",
            "F_DESCRIPTION": "SECRET", "F_PATH": "/private/SECRET.icc",
        });
        assert_eq!(
            compositor_line(&entry),
            Some("INFO cosmic_comp::hdr: ICC profile read max_bpc=10 line=514".to_owned())
        );
    }

    #[test]
    fn compositor_line_keeps_a_warning_of_another_target() {
        let entry = json!({
            "TARGET": "cosmic_comp::shell",
            "PRIORITY": "4",
            "MESSAGE": "something\nodd",
            "F_ERR": "failed\nCaused by:\n    0: this",
        });
        assert_eq!(
            compositor_line(&entry),
            Some("WARN compositor: details omitted".to_owned())
        );
    }

    #[test]
    fn compositor_line_drops_info_of_another_target() {
        let entry = json!({
            "TARGET": "cosmic_comp::shell",
            "PRIORITY": "6",
            "MESSAGE": "chatter",
        });
        assert_eq!(compositor_line(&entry), None);
    }

    #[test]
    fn run_captures_output_and_times_out() {
        let done = run(
            Command::new("sh").args(["-c", "printf out; printf err >&2"]),
            Duration::from_secs(10),
        );
        let done = done.expect("sh runs");
        assert_eq!(done.stdout, b"out");
        assert_eq!(done.stderr, b"err");
        assert!(done.status.success());

        let started = Instant::now();
        let late = run(Command::new("sleep").arg("5"), Duration::from_millis(200));
        assert_eq!(late.map_err(|err| err.kind()), Err(io::ErrorKind::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn compositor_line_omits_arbitrary_free_text() {
        let long = "x".repeat(700);
        let entry = json!({"TARGET": "cosmic_comp::hdr", "PRIORITY": "6", "MESSAGE": long});
        let line = compositor_line(&entry).unwrap_or_default();
        assert_eq!(line, "INFO cosmic_comp::hdr: details omitted");
    }
}
