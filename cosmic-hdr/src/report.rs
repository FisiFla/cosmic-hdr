// SPDX-License-Identifier: GPL-3.0-only

//! `cosmic-hdr report`: one text file with what the hardware, the settings
//! and the compositor's log say, for a bug report.

use crate::{profile, settings};
use serde_json::Value;
use std::env;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// A compositor binary that takes `--hdr-report`.
pub const REPORT_MARKER: &[u8] = b"cosmic-comp HDR report";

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

/// One journal entry of the compositor as a report line (without the time
/// prefix), or None when it is not wanted: the HDR target and the flip
/// timing at any level, everything else from warnings up.
pub fn compositor_line(entry: &Value) -> Option<String> {
    let object = entry.as_object()?;
    let target = text_of(entry, "TARGET");
    let priority = int_of(entry, "PRIORITY").unwrap_or(6);
    let wanted =
        target == "cosmic_comp::hdr" || target.starts_with("smithay::backend::drm::surface");
    if !wanted && priority > 4 {
        return None;
    }
    let mut fields: Vec<(&String, &Value)> = object
        .iter()
        .filter(|(key, _)| key.starts_with("F_"))
        .collect();
    fields.sort_by(|a, b| a.0.cmp(b.0));
    let fields = fields
        .iter()
        // An error with its causes is several lines; a report line is one.
        .map(|(key, value)| {
            format!(
                "{}={}",
                key[2..].to_lowercase(),
                field_text(value).replace('\n', " ")
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    let level = if priority >= 3 {
        match priority {
            3 => "ERROR",
            4 => "WARN",
            _ => "INFO",
        }
    } else {
        "CRIT"
    };
    let message: String = text_of(entry, "MESSAGE")
        .replace('\n', " ")
        .chars()
        .take(600)
        .collect();
    Some(
        format!("{level} {target}: {message} {fields}")
            .trim_end()
            .to_owned(),
    )
}

fn kernel_line(entry: &Value) -> String {
    format!("kernel: {}", text_of(entry, "MESSAGE"))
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
    let said: String = said.replace('\n', " ").chars().take(300).collect();
    Some(
        format!("journalctl {} (exit {code}): {said}", matches.join(" "))
            .trim_end_matches([' ', ':'])
            .to_owned(),
    )
}

/// This boot's journal entries matching `matches`, as JSON objects, and
/// what journalctl had to say about them.
fn journal(matches: &[&str]) -> io::Result<(Vec<Value>, Option<String>)> {
    let output = run(
        Command::new("journalctl")
            .args(["-b", "--no-pager", "-o", "json"])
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
        entries.push((monotonic(&entry), kernel_line(&entry)));
    }
    // Stable: equal timestamps keep the order they were read in.
    entries.sort_by_key(|(time, _)| *time);
    let lines = collapse(&entries);
    let start = lines.len().saturating_sub(limit);
    Ok((lines[start..].to_vec(), notes))
}

/// Candidates for the binary that takes `--hdr-report`, in order. The running
/// compositor's binary first (from its command line, since /proc/PID/exe may
/// be unreadable), then the ones installed beside this binary.
fn candidates(pid: Option<u32>) -> Vec<PathBuf> {
    let mut list = Vec::new();
    if let Some(pid) = pid {
        list.push(PathBuf::from(format!("/proc/{pid}/exe")));
        if let Ok(cmdline) = fs::read(format!("/proc/{pid}/cmdline")) {
            let first = cmdline.split(|byte| *byte == 0).next().unwrap_or(&[]);
            if let Ok(text) = std::str::from_utf8(first) {
                let path = PathBuf::from(text);
                if path.is_absolute() {
                    list.push(path);
                }
            }
        }
    }
    if let Some(dir) = own_dir() {
        list.push(dir.join("cosmic-comp"));
        list.push(
            dir.join("..")
                .join("lib")
                .join("cosmic-hdr")
                .join("cosmic-comp"),
        );
    }
    list
}

fn own_dir() -> Option<PathBuf> {
    env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// The first candidate that can be read and holds the marker. A candidate
/// that fails the check is never run.
fn find_binary(pid: Option<u32>) -> Option<PathBuf> {
    candidates(pid)
        .into_iter()
        .find(|path| fs::read(path).is_ok_and(|contents| takes_report(&contents)))
}

fn exit_code(status: &ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| -signal))
        .unwrap_or(0)
}

/// The output of running `program` as the report shows it: stdout (or a
/// note when it is empty), then stderr when there is any.
fn output_parts(result: io::Result<Output>, program: &Path, args: &[&str]) -> Vec<String> {
    let output = match result {
        Ok(output) => output,
        Err(err) => {
            return vec![format!(
                "cannot run {} {}: {err}",
                program.display(),
                args.join(" ")
            )];
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned();
    let mut parts = vec![if stdout.is_empty() {
        format!("(no output, exit {})", exit_code(&output.status))
    } else {
        stdout
    }];
    let stderr = String::from_utf8_lossy(&output.stderr)
        .trim_end()
        .to_owned();
    if !stderr.trim().is_empty() {
        parts.push(format!("stderr:\n{stderr}"));
    }
    parts
}

/// The start-cosmic-hdr file beside this binary, when it is there and executable.
fn login_entry() -> Option<PathBuf> {
    let path = own_dir()?.join("start-cosmic-hdr");
    let meta = fs::metadata(&path).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(path)
}

/// The sections of the report, in order, as text.
fn sections(pid: Option<u32>) -> Vec<String> {
    let mut parts = Vec::new();
    match find_binary(pid) {
        Some(binary) => {
            let result = run(
                Command::new(&binary).arg("--hdr-report"),
                Duration::from_secs(60),
            );
            parts.extend(output_parts(result, &binary, &["--hdr-report"]));
        }
        None => parts.push("cosmic-comp HDR build not found; hardware section missing".to_owned()),
    }

    for key in [settings::CONFIG_KEY, profile::CONFIG_KEY] {
        let text = settings::key_file(key)
            .and_then(|path| fs::read_to_string(path).ok())
            .map(|text| text.trim_end().to_owned())
            .unwrap_or_else(|| "none saved".to_owned());
        parts.push(format!("== {key} (settings)\n{text}"));
    }

    if let Some(script) = login_entry() {
        let result = run(
            Command::new(&script).arg("--check"),
            Duration::from_secs(10),
        );
        let body = output_parts(result, &script, &["--check"]).join("\n");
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
    let pid = settings::load_state()
        .filter(|state| state.is_live())
        .map(|state| state.pid);
    let mut text = format!("{}\n", sections(pid).join("\n\n"));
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
            journal_note(&["-k"], 0, "Hint: You are currently not seeing messages\nfrom the system.\n"),
            Some(
                "journalctl -k (exit 0): Hint: You are currently not seeing messages from the system."
                    .to_owned()
            )
        );
        assert_eq!(
            journal_note(&["-k"], 1, "No journal files were opened due to insufficient permissions."),
            Some(
                "journalctl -k (exit 1): No journal files were opened due to insufficient permissions."
                    .to_owned()
            )
        );
        assert_eq!(
            journal_note(&["-k"], -9, ""),
            Some("journalctl -k (exit -9)".to_owned())
        );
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
        assert!(takes_report(b"\x7fELF...cosmic-comp HDR report...\0"));
        assert!(!takes_report(b"a stock compositor with no such option"));
        assert!(!takes_report(b""));
    }

    #[test]
    fn field_text_of_a_string_and_of_bytes() {
        assert_eq!(field_text(&json!("plain text")), "plain text");
        assert_eq!(field_text(&json!([72, 105, 33])), "Hi!");
    }

    #[test]
    fn compositor_line_keeps_hdr_info_with_sorted_fields() {
        let entry = json!({
            "TARGET": "cosmic_comp::hdr",
            "PRIORITY": "6",
            "MESSAGE": "output changed",
            "F_SIZE": "3",
            "F_ALPHA": "1",
            "UNRELATED": "x",
        });
        assert_eq!(
            compositor_line(&entry),
            Some("INFO cosmic_comp::hdr: output changed alpha=1 size=3".to_owned())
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
            Some(
                "WARN cosmic_comp::shell: something odd err=failed Caused by:     0: this"
                    .to_owned()
            )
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
    fn compositor_line_cuts_long_messages() {
        let long = "x".repeat(700);
        let entry = json!({"TARGET": "cosmic_comp::hdr", "PRIORITY": "6", "MESSAGE": long});
        let line = compositor_line(&entry).unwrap_or_default();
        assert_eq!(line.len(), "INFO cosmic_comp::hdr: ".len() + 600);
    }
}
