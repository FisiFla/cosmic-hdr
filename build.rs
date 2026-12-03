// SPDX-License-Identifier: GPL-3.0-only
use std::process::Command;

fn main() {
    // A source archive has no git data: the script that makes it writes the
    // commit of each tree into SOURCES in the directory above this one.
    let archived = std::fs::read_to_string("../SOURCES").ok().and_then(|text| {
        text.lines()
            .find_map(|line| line.strip_prefix("cosmic-comp ").map(str::to_owned))
    });
    let git_hash = archived.or_else(|| {
        let output = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()?;
        String::from_utf8(output.stdout).ok()
    });
    if let Some(git_hash) = git_hash {
        println!("cargo:rustc-env=GIT_HASH={}", git_hash.trim());
    }
}
