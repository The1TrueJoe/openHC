//! `ohc-flash`: the CLI on its own, for machines that will never show a window.

use std::process::ExitCode;

fn main() -> ExitCode {
    ohc_flash_transport::askpass_hook();
    ohc_flash_cli::run(std::env::args().skip(1).collect())
}
