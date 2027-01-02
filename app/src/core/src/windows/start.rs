//! The program's modes on Windows. Without an option: the resident process.
//! A GUI-subsystem program: the resident process opens no console window;
//! `--cli` attaches to the console it was started from.
//! `--quit` asks a running core to exit (the installer uses it).
//! `--resync` asks a running core to restart its A2DP stream (a shortcut
//! key's target: headphones that grew their buffer drop the delay).
//! `--headless` runs the core without a tray of its own: the session agent
//! shows it (what a Windows service will host).

use crate::{agent, cli, headless, logging, quit, request, resident, resync, service_host, uninstall, worker};

/// Runs what `args` ask for; the exit code
pub fn run(args: &[String]) -> i32 {
    // The keyboards and mice guard (win_sys::hid_guard), started by a core
    // that passes their input to Windows: no logs, no settings, no window
    if args.first().map(String::as_str) == Some(win_sys::hid_guard::GUARD_ARG) {
        return win_sys::hid_guard::run(&args[1..]);
    }
    // The input helper (crate input-helper), started by a headless core or
    // the service: no logs, no settings, no window
    if args.first().map(String::as_str) == Some(input_helper::HELPER_ARG) {
        return input_helper::helper::run(&args[1..]);
    }
    // The session agent (session_host::run_agent), started by hand or by a
    // core with --session-agent: logs to that core, no settings, no window
    if args.first().map(String::as_str) == Some(agent::AGENT_ARG) {
        return agent::run(&args[1..]);
    }
    // Service mode's elevated helper: one request to the service, then
    // exit; neither logs nor the settings folder
    if args.first().map(String::as_str) == Some(request::REQUEST_ARG) {
        return request::run(args);
    }
    // The Windows service (`--service`, started by the service control
    // manager: the headless core in service mode), and creating or
    // removing it (`--install-service`, `--uninstall-service`)
    if let Some(code) = service_host::dispatch(args) {
        return code;
    }
    if args.first().map(String::as_str) == Some(uninstall::UNINSTALL_CLEAN_ARG) {
        return uninstall::run(&args[1..]);
    }
    // Secondary multi-adapter audio worker process
    if args.first().map(String::as_str) == Some(worker::STREAM_WORKER_ARG) {
        return worker::run_worker(&args[1..]);
    }
    if args.iter().any(|a| a == "--quit") {
        // Neither logs nor the settings folder: only the running core's
        win_sys::console::attach_parent();
        return quit::run();
    }
    if args.iter().any(|a| a == "--resync") {
        // As --quit: the running core logs it
        win_sys::console::attach_parent();
        return resync::run();
    }
    let cli_mode = args.iter().any(|a| a == "--cli");
    if cli_mode {
        win_sys::console::attach_parent();
    }
    // The command line logs to the console only; the resident process to
    // daily files in the settings folder. The folder of 2.0.x is moved only
    // once no 2.0.x core or v1 writes to it any more (resident::run stops
    // them, then calls config_dir again)
    kikulink_core::paths::set_old_app_check(old_app_runs);
    // Service mode (`--headless --service-data <dir>`): the data root is
    // that folder, before anything reads a path
    if args.iter().any(|a| a == headless::HEADLESS_ARG)
        && let Some(code) = headless::enter_service_mode(args)
    {
        return code;
    }
    let config = kikulink_core::paths::config_dir();
    // Developer mode's logging from the first line (the settings are read
    // again, with their log lines, when the service starts)
    let dev = if cli_mode { Default::default() } else { kikulink_core::settings::Settings::load(&config).log() };
    // Dropped on return, before main's process::exit skips destructors: the
    // log is flushed
    let _log = logging::init(&logging::LogOptions {
        dir: (!cli_mode).then(|| kikulink_core::paths::log_dir(&config)),
        console: cli_mode,
        crash_dir: Some(kikulink_core::paths::crash_dir(&config)),
        dev,
        agent: false,
    });
    if let Some(note) = kikulink_core::paths::take_folder_note() {
        tracing::info!("{note}");
    }
    #[cfg(all(feature = "blood-pcm", target_arch = "x86_64"))]
    if !args.iter().any(|a| a == headless::HEADLESS_ARG) {
        use win_sys::blood_pcm;
        match blood_pcm::install() {
            Ok(()) => {
                pipeline::convert::set_float_converter(blood_pcm::bytes, blood_pcm::samples);
                tracing::info!("PCM: Blood SIMD enabled for float to i32");
            }
            Err(e) => tracing::warn!("PCM: using Rust conversion ({e})"),
        }
    }
    // The driver packages tell unlisted adapters' chips and every adapter's
    // driver facts: read from the start, on their own thread (the first
    // read after Windows started takes a while; the kept list of the
    // store's USB INFs shortens it while the store is unchanged)
    if !cli_mode {
        bt_chips::driver_package::set_kept_file(kikulink_core::paths::driver_packages_file(&config));
        bt_chips::driver_package::start_reading();
    }
    if cli_mode {
        cli::run(args)
    } else if args.iter().any(|a| a == headless::HEADLESS_ARG) {
        headless::run(args)
    } else {
        resident::run(args)
    }
}

/// A 2.0.x core or v1 runs (paths::set_old_app_check). Not when a core of
/// this version runs already: it holds their mutexes itself, and has dealt
/// with their folder.
fn old_app_runs() -> bool {
    use win_sys::single_instance::{V1_MUTEX_NAME, is_held};
    !is_held(&ipc::core_mutex_name()) && (is_held(&ipc::old_core_mutex_name()) || is_held(V1_MUTEX_NAME))
}
