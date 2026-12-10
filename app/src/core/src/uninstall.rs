//! `kikulink-core.exe --uninstall-clean`: single elevated pass invoked by
//! Settings > Uninstall KikuLink to cleanly remove the Windows service,
//! restore WinUSB Bluetooth adapters back to Windows' drivers (from both
//! user and service driver records as well as unrecorded adapters), delete
//! `%ProgramData%\KikuLink`, and optionally uninstall VB-Audio virtual cables.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::service_setup::{
    EXIT_ARGS, EXIT_FAILED, EXIT_NOT_ELEVATED, EXIT_SOURCE_UNTRUSTED, delete_tree, remove_service_only,
    service_data_dir,
};

/// Command-line flag that triggers [`run`]
pub const UNINSTALL_CLEAN_ARG: &str = "--uninstall-clean";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub remove_service: bool,
    pub restore_drivers: bool,
    pub remove_cables: bool,
    pub records_dirs: Vec<PathBuf>,
}

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut opts = Options::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--remove-service" => opts.remove_service = true,
            "--restore-drivers" => opts.restore_drivers = true,
            "--remove-cables" => opts.remove_cables = true,
            "--records" => {
                let dir = it.next().ok_or("--records needs a directory")?;
                if dir.trim().is_empty() {
                    return Err("--records directory is empty".into());
                }
                opts.records_dirs.push(PathBuf::from(dir));
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(opts)
}

/// A records directory this elevated pass may read driver records
/// from (and delete consumed ones in): not a link, ending in `driver`,
/// and inside one of the config folders the UI itself derives records
/// from (the user's, APPDATA's, or the service's data folder). A
/// `--records` anywhere else would let the elevated helper delete
/// crafted `*.json` files and reinstall drivers named by them
fn records_dir_ok(dir: &Path) -> bool {
    if win_sys::service_files::is_reparse_point(dir).unwrap_or(true) {
        return false;
    }
    if dir.file_name().is_none_or(|n| !n.eq_ignore_ascii_case("driver")) {
        return false;
    }
    let Ok(canon) = dir.canonicalize() else { return false };
    if canon.file_name().is_none_or(|n| !n.eq_ignore_ascii_case("driver")) {
        return false;
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(custom) = kikulink_core::paths::user_config_location() {
        roots.push(custom);
    }
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        roots.push(appdata.join(kikulink_core::paths::FOLDER_NAME));
        roots.push(appdata.join(kikulink_core::paths::OLD_FOLDER_NAME));
    }
    if let Some(svc) = service_data_dir() {
        roots.push(svc);
    }
    roots.iter().any(|root| {
        let root = root.canonicalize().unwrap_or_else(|_| root.clone());
        canon.starts_with(&root)
    })
}

fn dir_has_json(dir: &Path) -> bool {
    std::fs::read_dir(dir).ok().is_some_and(|entries| {
        entries.flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
    })
}

fn verify_driver_helper(driver_exe: &Path) -> Result<(), i32> {
    if win_sys::service_files::is_reparse_point(driver_exe).unwrap_or(true) || !driver_exe.is_file() {
        eprintln!("driver helper is missing or unsafe");
        return Err(EXIT_FAILED);
    }
    let policy = match win_sys::authenticode::own_signature() {
        Ok(sig) => win_sys::authenticode::Policy::from_own(&sig),
        Err(e) => {
            eprintln!("this program's signature cannot be read: {e}");
            return Err(EXIT_SOURCE_UNTRUSTED);
        }
    };
    if !policy.checks() {
        return Ok(());
    }
    match win_sys::authenticode::check_path(driver_exe) {
        Ok(sig) => policy.admits(&sig).map_err(|why| {
            eprintln!("driver helper signature is untrusted: {why}");
            EXIT_SOURCE_UNTRUSTED
        }),
        Err(e) => {
            eprintln!("driver helper signature cannot be read: {e}");
            Err(EXIT_SOURCE_UNTRUSTED)
        }
    }
}

fn run_driver(driver_exe: &Path, args: &[&str]) -> Option<i32> {
    match Command::new(driver_exe).args(args).creation_flags(CREATE_NO_WINDOW).status() {
        Ok(s) => s.code(),
        Err(e) => {
            eprintln!("could not run driver helper: {e}");
            None
        }
    }
}

fn restore_all_drivers(driver_exe: &Path, user_records: &[PathBuf], service_records: Option<&Path>) {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in user_records.iter().filter(|d| dir_has_json(d)) {
        if !dirs.iter().any(|existing| win_sys::service_files::same_path(existing, dir)) {
            dirs.push(dir.clone());
        }
    }
    if let Some(svc) = service_records.filter(|d| dir_has_json(d))
        && !dirs.iter().any(|existing| win_sys::service_files::same_path(existing, svc))
    {
        dirs.push(svc.to_path_buf());
    }
    if dirs.is_empty() {
        let placeholder = std::env::temp_dir().join("kikulink-no-driver-records");
        let placeholder_str = placeholder.to_string_lossy().into_owned();
        let code = run_driver(driver_exe, &["restore", "--records", &placeholder_str, "--unrecorded"]);
        println!("restore unrecorded adapters: exit {code:?}");
        return;
    }
    let last = dirs.len() - 1;
    for (i, dir) in dirs.iter().enumerate() {
        let dir_str = dir.to_string_lossy().into_owned();
        let code = if i == last {
            run_driver(driver_exe, &["restore", "--records", &dir_str, "--unrecorded"])
        } else {
            run_driver(driver_exe, &["restore", "--records", &dir_str])
        };
        println!("restore drivers from records ({}/{}): exit {code:?}", i + 1, dirs.len());
    }
}

fn remove_virtual_cables(driver_exe: &Path) {
    if let Some(setup) = win_sys::vb_cable::vb_cable_remover() {
        let setup_str = setup.to_string_lossy().into_owned();
        let code = run_driver(driver_exe, &["remove-cable", &setup_str]);
        println!("remove VB-CABLE: exit {code:?}");
    }
    if let Some(setup) = win_sys::vb_cable::hifi_remover() {
        let setup_str = setup.to_string_lossy().into_owned();
        let code = run_driver(driver_exe, &["remove-cable", &setup_str, "--hifi"]);
        println!("remove Hi-Fi Cable: exit {code:?}");
    }
}

pub fn run(args: &[String]) -> i32 {
    win_sys::console::attach_parent();
    let mut opts = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return EXIT_ARGS;
        }
    };
    if !win_sys::elevation::is_elevated() {
        eprintln!("{UNINSTALL_CLEAN_ARG} requires administrator rights.");
        return EXIT_NOT_ELEVATED;
    }
    // 1. Stop and delete the Windows service first so it releases any open
    //    WinUSB handle and virtual cable capture, keeping ProgramData until
    //    driver records stored there have been restored.
    if opts.remove_service
        && let Err(f) = remove_service_only()
    {
        eprintln!("{}", f.what);
        return f.code;
    }

    let svc_data = service_data_dir();
    if opts.restore_drivers || opts.remove_cables {
        let driver_exe = match std::env::current_exe() {
            Ok(exe) => exe.with_file_name(win_sys::service_files::DRIVER_EXE),
            Err(e) => {
                eprintln!("executable path unknown: {e}");
                return EXIT_FAILED;
            }
        };
        if let Err(code) = verify_driver_helper(&driver_exe) {
            return code;
        }
        if opts.restore_drivers {
            let svc_records = svc_data.as_ref().map(|d| d.join("adapters").join("driver"));
            opts.records_dirs.retain(|d| {
                if records_dir_ok(d) {
                    true
                } else {
                    eprintln!("refusing driver records outside the config folders: {}", d.display());
                    false
                }
            });
            restore_all_drivers(&driver_exe, &opts.records_dirs, svc_records.as_deref());
        }
        if opts.remove_cables {
            remove_virtual_cables(&driver_exe);
        }
    }

    // 2. Delete %ProgramData%\KikuLink after driver records have been read.
    if opts.remove_service
        && let Some(data_dir) = svc_data.as_deref()
        && let Err(f) = delete_tree(data_dir)
    {
        eprintln!("could not delete service data: {}", f.what);
        return f.code;
    }

    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_uninstall_clean_flags() {
        let opts = parse(&a(&[
            "--remove-service",
            "--restore-drivers",
            "--remove-cables",
            "--records",
            r"C:\Users\a\AppData\Roaming\KikuLink\adapters\driver",
            "--records",
            r"C:\Users\a\AppData\Roaming\A2DPWB\driver",
        ]))
        .unwrap();
        assert!(opts.remove_service);
        assert!(opts.restore_drivers);
        assert!(opts.remove_cables);
        assert_eq!(opts.records_dirs.len(), 2);

        assert!(parse(&a(&["--records"])).is_err());
        assert!(parse(&a(&["--records", "   "])).is_err());
        assert!(parse(&a(&["--bogus"])).is_err());
    }

    #[test]
    fn dir_has_json_detects_record_files() {
        let dir = std::env::temp_dir().join(format!("kl-uninstall-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!dir_has_json(&dir));
        std::fs::write(dir.join("note.txt"), b"x").unwrap();
        assert!(!dir_has_json(&dir));
        std::fs::write(dir.join("adapter.JSON"), b"{}").unwrap();
        assert!(dir_has_json(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
