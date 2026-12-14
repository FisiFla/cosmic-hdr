// SPDX-License-Identifier: GPL-3.0-only

//! Exercise the real read/modify/write paths with private settings and no display.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

struct Session {
    root: PathBuf,
    config: PathBuf,
}

impl Session {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("cosmic-hdr-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let config = root.join("cosmic/com.system76.CosmicComp/v1");
        fs::create_dir_all(&config).unwrap();
        let state = cosmic_comp_config::HdrState::for_this_process();
        fs::write(config.join("hdr_state"), format!(
            r#"(pid:{},start_time:{},outputs:{{"TEST-99":(id:Some("PANEL"),active:true,capable:true)}})"#,
            state.pid, state.start_time
        )).unwrap();
        fs::write(
            config.join("hdr_outputs"),
            r#"{"PANEL":(enabled:true,peak_nits:800)}"#,
        )
        .unwrap();
        Self { root, config }
    }

    fn cli(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cosmic-hdr"));
        cmd.env_clear()
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", &self.root)
            .env("XDG_STATE_HOME", &self.root)
            .env("XDG_DATA_HOME", &self.root)
            .env("PATH", &self.root)
            .env("COSMIC_HDR_CALIBRATE_NITS", "500 800")
            .args(args);
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        let output = self.cli(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        output
    }

    fn mpv(&self, script: &str) {
        let path = self.root.join("mpv");
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn check_peak(&self, peak: u32) {
        let written = fs::read_to_string(self.config.join("hdr_outputs")).unwrap();
        assert!(
            written.contains(&format!("peak_nits: {peak},")),
            "{written}"
        );
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn profile_writes_use_only_live_display_ids() {
    let session = Session::new("profile");
    let profiles = session.config.join("icc_outputs");
    let original = r#"{"PANEL":"/original.icc"}"#;
    fs::write(&profiles, original).unwrap();

    let changed = session
        .cli(&["profile", "none", "TEST-99"])
        .env("COSMIC_HDR_EXPECTED_KEY", "OTHER")
        .output()
        .unwrap();
    assert!(!changed.status.success());
    assert_eq!(fs::read_to_string(&profiles).unwrap(), original);

    fs::write(
        session.config.join("hdr_state"),
        r#"(pid:0,outputs:{"TEST-99":(id:Some("PANEL"))})"#,
    )
    .unwrap();
    session.run(&["profile", "none", "TEST-99"]);
    assert!(
        fs::read_to_string(&profiles)
            .unwrap()
            .contains("/original.icc")
    );
    session.run(&[
        "profile",
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../cosmic-comp-color/tests/data/icc/srgb-v4-para.icc"
        ),
        "TEST-99",
    ]);
    let written = fs::read_to_string(&profiles).unwrap();
    assert!(
        written.contains("/original.icc") && written.contains("TEST-99"),
        "{written}"
    );
}

#[test]
fn an_unreadable_secondary_map_cannot_block_recovery_or_be_replaced() {
    let session = Session::new("recovery");
    let profiles = session.config.join("icc_outputs");
    let hdr = session.config.join("hdr_outputs");
    fs::write(&profiles, "broken").unwrap();
    let output = session.run(&["off", "TEST-99"]);
    assert!(!output.stderr.is_empty());
    assert!(fs::read_to_string(&hdr).unwrap().contains("enabled: false"));
    assert_eq!(fs::read_to_string(&profiles).unwrap(), "broken");
    assert!(
        !session
            .cli(&["profile", "none", "TEST-99"])
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::write(&hdr, "broken").unwrap();
    fs::write(&profiles, r#"{"PANEL":"/profile.icc"}"#).unwrap();
    session.run(&["profile", "none", "TEST-99"]);
    assert_eq!(fs::read_to_string(&hdr).unwrap(), "broken");
    assert!(
        !session
            .cli(&["on", "TEST-99"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn calibration_excludes_an_overlap_and_preserves_a_new_peak() {
    let session = Session::new("overlap");
    session.mpv(
        r#"
        : > "$HOME/ready"
        for i in $(/usr/bin/seq 1 200); do
            [ -e "$HOME/done" ] && exit 0
            /bin/sleep .05
        done
        exit 1"#,
    );
    let args = ["calibrate", "TEST-99"];
    let first = session
        .cli(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !session.root.join("ready").exists() {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(20));
    }
    session.check_peak(10000);
    let second = session.cli(&args).output().unwrap();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("already"));
    session.run(&["peak", "650", "TEST-99"]);
    fs::write(session.root.join("done"), "").unwrap();
    let output = first.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    session.check_peak(650);
}

#[test]
fn calibration_distinguishes_player_failure_from_cancel_and_selection() {
    let session = Session::new("player");
    let args = ["calibrate", "TEST-99"];
    session.mpv("exit 2");
    let failed = session.cli(&args).output().unwrap();
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("mpv"));
    session.check_peak(800);
    session.mpv("kill -TERM \"$PPID\"; exit 0");
    let interrupted = session.cli(&args).output().unwrap();
    assert!(!interrupted.status.success());
    assert!(String::from_utf8_lossy(&interrupted.stderr).contains("interrupted"));
    session.check_peak(800);
    session.mpv("exit 0");
    session.run(&args);
    session.check_peak(800);
    session.mpv(
        r#"for arg in "$@"; do
        case "$arg" in --input-conf=*) conf=${arg#*=}; echo 500 > "${conf%/*}/result";; esac
    done"#,
    );
    session.run(&args);
    session.check_peak(500);
}
