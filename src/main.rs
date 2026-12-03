// SPDX-License-Identifier: GPL-3.0-only

fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--hdr-guard")
    {
        cosmic_comp::hdr_guard::main();
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--hdr-report")
    {
        cosmic_comp::hdr_report::main();
    }
    if let Err(err) = cosmic_comp::run(Default::default()) {
        tracing::error!("Error occured in main(): {}", err);
        std::process::exit(1);
    }
}
