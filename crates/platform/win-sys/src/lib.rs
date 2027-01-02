//! Win32 APIs for KikuLink that no Rust library covers. The only crate besides
//! the `*-sys` crates where `unsafe` is allowed; every function here is
//! safe to call.

/// Data without a Win32 call (crate driver-info), at its old paths
pub use driver_info::{binding, generated_package, inf};

pub mod accent;
pub mod acl;
pub mod app_icon;
pub mod audio_notify;
pub mod audio_policy;
pub mod authenticode;
pub mod autostart;
#[cfg(all(feature = "blood-pcm", target_arch = "x86_64"))]
pub mod blood_pcm;
pub mod bt_keys;
pub mod bt_paired;
pub mod bt_radios;
pub mod catalog;
pub mod com;
pub mod computer;
pub mod console;
pub mod crash;
pub mod device_health;
pub mod device_notify;
pub mod dpapi;
pub mod driver;
pub mod driver_port;
pub mod elevation;
pub mod environment;
pub mod file_dialog;
pub mod handle_notify;
pub mod handle_path;
pub mod hid_guard;
pub mod hotkey;
pub mod input_desktop;
pub mod input_inject;
pub mod job;
pub mod locale;
pub mod media_keys;
pub mod media_session;
pub mod mmcss;
pub mod notify;
pub mod perf;
pub mod pipe;
pub mod pipe_peer;
pub mod power;
pub mod process;
pub mod qos;
pub mod quick_settings;
pub mod service;
pub mod service_files;
pub mod service_query;
pub mod session_launch;
pub mod shell;
pub mod shm;
pub mod single_instance;
pub mod speech;
pub mod tcp_owner;
pub mod tray_badge;
pub mod usb_adapters;
pub mod usb_control;
pub mod usb_isoch;
pub mod vb_cable;
pub mod volume_indicator;
pub mod window;
pub mod wireless_audit;
pub mod wlan;
