//! Windows only: it measures a link macOS does not have (see windows.rs).

#[cfg(windows)]
mod windows;

fn main() {
    #[cfg(windows)]
    windows::main();
    #[cfg(not(windows))]
    eprintln!("this measurement runs on Windows only");
}
