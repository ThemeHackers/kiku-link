//! A chip loader (bt-chips) before the controller is set up: it downloads
//! the firmware some adapters start without. What it asks for is done here,
//! in turn, on the transport the stack goes on to use.

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::time::Duration;

use bt_chips::bringup::{Action, ChipLoader, ControlRequest, LoadError, LoaderHook, LoaderProgress, Outcome};
use bt_chips::probe::ProbeReport;
use bt_chips::tool::TOO_LATE;
use bt_engine::Time;
use bt_hci::UsbDescriptors;

/// A firmware download takes seconds. Beyond every timer of the loaders:
/// only so that a start always ends.
pub const LOADER_TIMEOUT: Duration = Duration::from_secs(60);

/// A chip loader to run first ([`crate::Setup::loader`])
pub struct LoaderSetup {
    /// Makes it, on the stack's thread
    pub make: Box<dyn FnOnce() -> Box<dyn ChipLoader> + Send>,
    /// Told of each step of it, on the stack's thread
    pub progress: Option<LoaderHook>,
    /// It is a chip tool ([`crate::run_tool`]): the stack ends after it
    pub(crate) report: Option<ReportTo>,
}

impl LoaderSetup {
    pub fn new(make: Box<dyn FnOnce() -> Box<dyn ChipLoader> + Send>, progress: Option<LoaderHook>) -> LoaderSetup {
        LoaderSetup { make, progress, report: None }
    }
}

/// Where a chip tool's report goes, and how long the tool may take
pub(crate) struct ReportTo {
    pub to: Sender<ProbeReport>,
    pub limit: Duration,
}

/// Why the firmware could not be loaded
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadFailure {
    /// The chip's maker
    pub vendor: &'static str,
    pub error: LoadError,
    /// The files to get, if one was missing
    pub missing: Vec<String>,
    /// The last step that ran; empty: none did
    pub step: &'static str,
    /// The controller answered the loader at least once
    pub answered: bool,
}

/// What the loader wants done now
pub enum Next {
    Command(Vec<u8>),
    /// A command for the data pipe
    BulkCommand(Vec<u8>),
    Control(ControlRequest),
    Bootloader(bool),
    Done(Result<(), LoadFailure>),
    /// A chip tool is done ([`Loading::report`])
    Report(Option<LoadError>),
}

/// A loader at work
pub struct Loading {
    loader: Box<dyn ChipLoader>,
    progress: Option<LoaderHook>,
    report: Option<ReportTo>,
    actions: VecDeque<Action>,
    /// When the loader is told that its time is up
    timer: Option<Time>,
    limit: Time,
    step: &'static str,
    answered: bool,
    shown: Option<(&'static str, Option<u8>)>,
}

impl Loading {
    pub fn start(now: Time, setup: LoaderSetup) -> Loading {
        let mut loader = (setup.make)();
        let actions = loader.start().into();
        let limit = now + setup.report.as_ref().map_or(LOADER_TIMEOUT, |r| r.limit);
        let mut l = Loading {
            loader,
            progress: setup.progress,
            report: setup.report,
            actions,
            timer: None,
            limit,
            step: "",
            answered: false,
            shown: None,
        };
        l.show();
        l
    }

    /// The packet type the next step needs room for; None: it needs none,
    /// or there is no step
    pub fn needs(&self) -> Option<Need> {
        match self.actions.front()? {
            Action::Command(_) => Some(Need::Command),
            Action::BulkCommand(_) => Some(Need::Data),
            // What was sent before it is out first
            Action::UsbControl(_) => Some(Need::Quiet),
            Action::Bootloader(_) | Action::Timer(_) | Action::Done(_) => None,
        }
    }

    pub fn next(&mut self, now: Time) -> Option<Next> {
        loop {
            return Some(match self.actions.pop_front()? {
                Action::Command(c) => Next::Command(c),
                Action::BulkCommand(c) => Next::BulkCommand(c),
                Action::UsbControl(request) => Next::Control(request),
                Action::Bootloader(on) => Next::Bootloader(on),
                Action::Timer(ms) => {
                    self.timer = Some(now + Duration::from_millis(ms.into()));
                    continue;
                }
                Action::Done(result) if self.report.is_some() => Next::Report(result.err()),
                Action::Done(result) => Next::Done(self.done(result)),
            });
        }
    }

    pub fn on_event(&mut self, event: &[u8]) {
        self.answered = true;
        self.actions.extend(self.loader.on_event(event));
        self.show();
    }

    /// The answer to a [`Next::Control`]: what the loader makes of it comes
    /// before the steps it had already asked for
    pub fn on_control(&mut self, result: Result<Vec<u8>, String>) {
        self.answered |= result.is_ok();
        for a in self.loader.on_control(result).into_iter().rev() {
            self.actions.push_front(a);
        }
        self.show();
    }

    /// The loader's timer runs once everything before it is done
    pub fn next_timeout(&self) -> Time {
        self.timer.filter(|_| self.actions.is_empty()).map_or(self.limit, |t| t.min(self.limit))
    }

    pub fn on_timeout(&mut self, now: Time) {
        if self.limit <= now {
            let tool = self.report.is_some();
            return self.give_up(if tool { TOO_LATE } else { "the firmware was not loaded in time" });
        }
        if self.actions.is_empty() && self.timer.is_some_and(|t| t <= now) {
            self.timer = None;
            self.actions.extend(self.loader.on_timeout());
            self.show();
        }
    }

    /// The transport failed the loader
    pub fn give_up(&mut self, why: &'static str) {
        self.actions = [Action::Done(Err(LoadError::Host(why)))].into();
    }

    /// Hands over what a chip tool read, also of one cut short by `error`.
    /// Nothing for a loader of firmware.
    pub fn report(mut self, error: Option<String>, usb: Option<UsbDescriptors>) {
        let Some(ReportTo { to, .. }) = self.report.take() else { return };
        let mut report = self.loader.take_report().unwrap_or_default();
        report.error = error.or(report.error);
        report.usb = usb;
        let _ = to.send(report);
    }

    fn show(&mut self) {
        let step = self.loader.step();
        if step.is_empty() {
            return;
        }
        self.step = step;
        let percent = self.loader.progress().filter(|(_, all)| *all > 0).map(|(n, all)| (n * 100 / all).min(100) as u8);
        let now = Some((step, percent));
        if self.shown != now {
            self.shown = now;
            self.tell(step.into(), percent, None);
        }
    }

    fn tell(&self, step: String, percent: Option<u8>, done: Option<bool>) {
        if let Some(hook) = &self.progress {
            hook(&LoaderProgress { vendor: self.loader.vendor(), step, percent, done });
        }
    }

    /// The log lines are bt-host's: the diagnostics read them
    fn done(&mut self, result: Result<Outcome, LoadError>) -> Result<(), LoadFailure> {
        let vendor = self.loader.vendor();
        let error = match result {
            Ok(outcome) => {
                let said = match outcome {
                    Outcome::AlreadyRunning => "firmware running already".to_owned(),
                    Outcome::Loaded { firmware, detail: Some(d) } => format!("firmware {firmware} loaded ({d})"),
                    Outcome::Loaded { firmware, detail: None } => format!("firmware {firmware} loaded"),
                    Outcome::Rom => {
                        bt_chips::driver_files::note_rom();
                        "ROM firmware, nothing to load".to_owned()
                    }
                    Outcome::Probed => String::new(),
                };
                tracing::info!("{vendor} controller: {said}");
                self.tell(said, None, Some(true));
                return Ok(());
            }
            Err(e) => e,
        };
        let mut missing = Vec::new();
        let mut said = error.to_string();
        match &error {
            // File names only: the folder's path holds the user's name
            LoadError::MissingFile(file) => {
                let files = self.loader.missing_file_hint(file);
                tracing::error!(
                    "{vendor} firmware download failed: {file} was not found. Put {files} in the firmware folder and \
                     connect again."
                );
                said = format!("{files} missing");
                missing = self.loader.missing_files(file);
            }
            e if self.step.is_empty() => tracing::error!("{vendor} firmware download failed: {e}"),
            e => tracing::error!("{vendor} firmware download failed at the step \"{}\": {e}", self.step),
        }
        self.tell(said, None, Some(false));
        Err(LoadFailure { vendor, error, missing, step: self.step, answered: self.answered })
    }
}

/// What a step of the loader waits for ([`Loading::needs`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Command,
    Data,
    Quiet,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chip_tool_out_of_time_keeps_what_it_read() {
        let (to, reports) = std::sync::mpsc::channel();
        let limit = Duration::from_secs(20);
        let make = Box::new(|| bt_chips::tool::Tool::probe().loader("".as_ref()));
        let mut l = Loading::start(
            Time::ZERO,
            LoaderSetup { report: Some(ReportTo { to, limit }), ..LoaderSetup::new(make, None) },
        );
        assert!(matches!(l.next(Time::ZERO), Some(Next::Bootloader(true))));
        assert!(matches!(l.next(Time::ZERO), Some(Next::Command(_))));
        l.on_timeout(limit - Duration::from_millis(1));
        assert!(!matches!(l.next(Time::ZERO), Some(Next::Report(_))));
        l.on_timeout(limit);
        let Some(Next::Report(Some(error))) = l.next(limit) else { panic!("it goes on") };
        l.report(Some(error.to_string()), None);
        let report = reports.recv().unwrap();
        assert_eq!(report.error.as_deref(), Some(TOO_LATE));
        assert!(!report.steps.is_empty());
    }
}
