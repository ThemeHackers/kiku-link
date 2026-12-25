//! Keeping a source captured while a session runs: an application capture
//! that follows its app ([`AppSource`]: the app may quit and start again),
//! and a device capture that is opened again after Windows ended it
//! ([`DeviceSource`]: the device was removed, disabled, its format changed,
//! or another app took it in exclusive mode, when a virtual cable's
//! recording side stands in).
//!
//! The A2DP session (bluecaster-core's stream.rs) is the only user today; it
//! decides when to call these (its loop's ticks), restarts its pipeline on a
//! new format and gives the sink each capture writes into. What a session
//! knows and this crate does not (the running processes as the session
//! host sees them, the names a log may show, the developer overrides of the
//! capture options) comes in through [`AppHost`].
//!
//! The log lines keep the target they had in the core
//! (`bluecaster_core::stream`).

use crate::{Capture, CaptureError, CaptureOptions, Running, Sink, Source};

/// The log target this code had in bluecaster-core's stream.rs, which log
/// filters match on
const LOG_TARGET: &str = "bluecaster_core::stream";

/// What an [`AppSource`] asks the session around it
pub trait AppHost {
    /// The process ID of a running `exe`, if there is one
    fn find_process(&self, exe: &str) -> Option<u32>;
    /// Whether the process `process_id` has exited
    fn process_exited(&self, process_id: u32) -> bool;
    /// `name` as a log line may show it
    fn log_name<'a>(&self, name: &'a str) -> &'a str;
    /// The options of the next attach, at `rate` Hz (read at each attach)
    fn options(&self, rate: u32) -> CaptureOptions;
}

/// Application capture that follows the app: attaches by executable name and
/// notices when the process exits, so it can attach again when it is
/// started anew
pub struct AppSource {
    exe: String,
    sample_rate: u32,
    running: Option<Running>,
    process_id: u32,
    failed_pid: u32,
    host: Box<dyn AppHost>,
}

impl AppSource {
    /// Not attached yet ([`AppSource::attach`])
    pub fn new(exe: String, sample_rate: u32, host: Box<dyn AppHost>) -> AppSource {
        AppSource { exe, sample_rate, running: None, process_id: 0, failed_pid: 0, host }
    }

    /// The executable it follows
    pub fn exe(&self) -> &str {
        &self.exe
    }

    /// The capture while attached
    pub fn running(&self) -> Option<&Running> {
        self.running.as_ref()
    }

    /// Attaches to the app if it runs, capturing into a clone of `sink`
    pub fn attach<S: Sink + Clone>(&mut self, sink: &S) -> bool {
        let Some(pid) = self.host.find_process(&self.exe) else {
            tracing::trace!(target: LOG_TARGET, "app capture: {} not found", self.host.log_name(&self.exe));
            return false;
        };
        let exe = self.host.log_name(&self.exe);
        tracing::debug!(target: LOG_TARGET, "app capture: attaching to {exe} (PID {pid}) at {} Hz", self.sample_rate);
        let options = self.host.options(self.sample_rate);
        let started = Capture::open(&Source::Application { process_id: pid }, &options)
            .and_then(|c| c.start(Box::new(sink.clone())));
        match started {
            Ok(r) => {
                tracing::info!(target: LOG_TARGET, "capturing app {exe} (PID {pid})");
                self.running = Some(r);
                self.process_id = pid;
                true
            }
            Err(e) => {
                if self.failed_pid != pid {
                    tracing::warn!(target: LOG_TARGET, "cannot capture {exe} (PID {pid}): {e}");
                }
                self.failed_pid = pid;
                false
            }
        }
    }

    /// The attached app exited, or its capture ended
    pub fn exited(&self) -> bool {
        self.running.is_some()
            && (self.host.process_exited(self.process_id) || self.running.as_ref().is_some_and(|r| r.ended()))
    }

    pub fn detach(&mut self) {
        if let Some(r) = self.running.take() {
            r.stop();
        }
    }
}

/// Device capture (loopback of a device, or the test tone). Windows ends a
/// loopback capture when the device is removed, disabled or its format
/// changes, and when an app takes the device in exclusive mode
/// (AUDCLNT_E_DEVICE_INVALIDATED): it is opened again, until the device is
/// back. While an app holds a virtual cable exclusively, the cable's
/// recording side ("CABLE Output") stands in: the cable passes what that app
/// plays through to it (issue #625).
pub struct DeviceSource {
    source: Source,
    options: CaptureOptions,
    running: Option<Running>,
    /// Logged once per outage
    failed: bool,
    /// `running` records the device's recording side, not `source`
    on_recording_side: bool,
    /// Another app holds the device exclusively and nothing stands in
    held: bool,
}

impl DeviceSource {
    /// `source` opened with `options` ([`open_or_recording_side`]), not
    /// started yet; `on_recording_side`: what was opened is its recording side
    pub fn new(source: Source, options: CaptureOptions, on_recording_side: bool) -> DeviceSource {
        DeviceSource { source, options, running: None, failed: false, on_recording_side, held: false }
    }

    /// The capture while one runs
    pub fn running(&self) -> Option<&Running> {
        self.running.as_ref()
    }

    /// The first capture, started by the caller
    pub fn set_running(&mut self, running: Running) {
        self.running = Some(running);
    }

    /// The running capture records the device's recording side
    pub fn on_recording_side(&self) -> bool {
        self.on_recording_side
    }

    /// The last open failed because another app holds the device
    /// exclusively, and nothing stands in
    pub fn held(&self) -> bool {
        self.held
    }

    pub fn ended(&self) -> bool {
        self.running.as_ref().is_some_and(Running::ended)
    }

    pub fn detach(&mut self) {
        if let Some(r) = self.running.take() {
            r.stop();
        }
    }

    /// Opens the source again; the caller starts it (its format may differ).
    /// A device another app holds exclusively: its recording side instead,
    /// if it has one.
    pub fn reopen(&mut self) -> Option<Capture> {
        match open_or_recording_side(&self.source, &self.options) {
            Ok((c, side)) => {
                self.on_recording_side = side;
                self.held = false;
                Some(c)
            }
            Err(e) => {
                self.held = e.in_exclusive_use();
                if !self.failed {
                    tracing::warn!(target: LOG_TARGET, "audio capture: cannot open the device again yet: {e}");
                }
                self.failed = true;
                None
            }
        }
    }

    /// While the recording side stands in: the device itself, once the app
    /// that held it lets go (the loopback opens again)
    pub fn device_free(&mut self) -> Option<Capture> {
        if !self.on_recording_side {
            return None;
        }
        let capture = Capture::open(&self.source, &self.options).ok()?;
        tracing::info!(
            target: LOG_TARGET,
            "audio capture: the device is free again, capturing it instead of its recording side"
        );
        self.on_recording_side = false;
        Some(capture)
    }

    /// Nothing to capture: another app holds the device exclusively
    pub fn waiting(&self) -> bool {
        self.held && self.running.is_none()
    }

    /// Starts what [`DeviceSource::reopen`] or [`DeviceSource::device_free`]
    /// opened, into a clone of `sink`
    pub fn start<S: Sink + Clone>(&mut self, capture: Capture, sink: &S) -> bool {
        match capture.start(Box::new(sink.clone())) {
            Ok(r) => {
                tracing::info!(target: LOG_TARGET, "audio capture: device opened again, capturing");
                self.running = Some(r);
                self.failed = false;
                true
            }
            Err(e) => {
                if !self.failed {
                    tracing::warn!(target: LOG_TARGET, "audio capture: cannot start the device again yet: {e}");
                }
                self.failed = true;
                false
            }
        }
    }
}

/// Opens `source`. A render device another app holds exclusively: its paired
/// recording side instead (true), if it has one. A virtual cable passes the
/// exclusive app's audio through to that side; a loopback gets nothing.
pub fn open_or_recording_side(source: &Source, options: &CaptureOptions) -> Result<(Capture, bool), CaptureError> {
    let held = match Capture::open(source, options) {
        Ok(c) => return Ok((c, false)),
        Err(e) if e.in_exclusive_use() => e,
        Err(e) => return Err(e),
    };
    let render = match source {
        Source::RenderDevice { id } => Some(id.clone()),
        Source::SystemLoopback => crate::default_render_device(),
        _ => None,
    };
    let Some(side) = render.as_deref().and_then(crate::paired_capture_device) else {
        tracing::info!(
            target: LOG_TARGET,
            "audio capture: another app holds the device exclusively; it has no recording side"
        );
        return Err(held);
    };
    match Capture::open(&Source::CaptureDevice { id: side }, options) {
        Ok(c) => {
            tracing::info!(
                target: LOG_TARGET,
                "audio capture: another app holds the device exclusively, capturing its recording side"
            );
            Ok((c, true))
        }
        Err(e) => {
            tracing::warn!(
                target: LOG_TARGET,
                "audio capture: another app holds the device exclusively; its recording side: {e}"
            );
            Err(held)
        }
    }
}
