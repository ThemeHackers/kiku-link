//! Measures WASAPI itself, so it runs on Windows only (`windows.rs`).

#[cfg(windows)]
mod windows;

fn main() {
    #[cfg(windows)]
    windows::main();
    #[cfg(not(windows))]
    eprintln!("This probe measures WASAPI: it runs on Windows only.");
}
