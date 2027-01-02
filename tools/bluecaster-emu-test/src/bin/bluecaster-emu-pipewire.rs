//! `bluecaster-emu-pipewire`: runs a command in a PipeWire session of its own
//! (docs/emu-test-dev.md)

use std::path::Path;
use std::process::ExitCode;

use bluecaster_emu_test::pipewire::{DAEMONS, Session, missing};
use bluecaster_emu_test::process::Command;
use bluecaster_emu_test::read_text;

const USAGE: &str = "\
bluecaster-emu-pipewire COMMAND [ARGUMENT ...]

Runs a command on Linux in a PipeWire session of its own with one silent
output device, and exits as the command does. Neither the user's session nor a
sound card is touched.

A daemon that ends is started again. Its process ID is in
$XDG_RUNTIME_DIR/<name>.pid.

Needs PipeWire with pw-cli, pw-cat and pw-metadata, and WirePlumber. Without a
desktop it needs dbus-daemon, too.";

/// The end of a log that is shown
const SHOWN: usize = 4000;

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    let Some(program) = arguments.next().filter(|p| p != "--help" && p != "-h") else {
        println!("{USAGE}");
        return ExitCode::from(2);
    };
    let logs = std::env::temp_dir().join(format!("bc-pw-logs-{}", std::process::id()));
    let result = run(Command::new(program).args(arguments), &logs);
    let _ = std::fs::remove_dir_all(&logs);
    result.unwrap_or_else(|e| {
        eprintln!("bluecaster-emu-pipewire: {e}");
        ExitCode::FAILURE
    })
}

fn run(command: Command, logs: &Path) -> Result<ExitCode, String> {
    if let Some(why) = missing() {
        return Err(why.to_string());
    }
    std::fs::create_dir(logs).map_err(|e| format!("{}: {e}", logs.display()))?;
    let session = Session::start(logs).map_err(|e| said(logs, &e))?;
    let status = session.command(command).status()?;
    // None: ended by a signal
    Ok(status.code().map_or(ExitCode::FAILURE, |code| ExitCode::from(code as u8)))
}

/// With what the daemons said, to tell why none came up
fn said(logs: &Path, error: &str) -> String {
    let logs = DAEMONS.map(|name| {
        let text = read_text(&logs.join(format!("{name}.log")));
        let start = (text.len().saturating_sub(SHOWN)..=text.len()).find(|&i| text.is_char_boundary(i));
        format!("--- {name}\n{}", &text[start.unwrap_or_default()..])
    });
    format!("{error}\n{}", logs.join("\n"))
}
