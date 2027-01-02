//! Sleep and resume, and the power settings that bear on a USB adapter

use std::time::Duration;

use crate::OsError;

/// Sleep and resume, and how the PC is powered
pub trait Power: Send + Sync {
    /// Tells `callback` when the PC goes to sleep and when it wakes, until
    /// the watch is dropped. It runs on a thread of Windows' power manager,
    /// so it should return quickly (set a flag, send on a channel).
    fn watch_sleep(&self, callback: SleepCallback) -> Result<Box<dyn SleepWatch>, OsError>;
    fn power_source(&self) -> PowerSource;
    fn plan_usb(&self) -> PlanUsb;
    fn sleep_setup(&self) -> SleepSetup;
    /// Time since Windows started (sleep included); a fast startup counts as
    /// a wake, not a start
    fn uptime(&self) -> Duration;
    /// How long ago the PC last woke from sleep or hibernation (a fast
    /// startup too); None if it has not slept since Windows started
    fn since_last_wake(&self) -> Option<Duration>;
    /// What that wake was. May take a moment (Windows' event log is read)
    fn last_wake_kind(&self) -> WakeKind {
        WakeKind::Sleep
    }
}

/// What the PC last woke from
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WakeKind {
    #[default]
    Sleep,
    Hibernation,
    /// Turned on after "Shut down" with fast startup on: users were signed
    /// out, but the kernel and its drivers go on from a hibernation file
    FastStartup,
    /// Not readable
    Unknown,
}

/// What [`Power::watch_sleep`] calls
pub type SleepCallback = Box<dyn Fn(PowerEvent) + Send + Sync>;

/// A running [`Power::watch_sleep`]; dropping it ends the calls
pub trait SleepWatch: Send + Sync {}

/// A change of the PC's power state
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerEvent {
    /// The PC is about to sleep or hibernate
    Suspend,
    /// The PC woke up. Windows sends two notifications for one resume
    /// (PBT_APMRESUMEAUTOMATIC, and PBT_APMRESUMESUSPEND when a user is
    /// present); both arrive as `Resume`, and the caller keeps only the
    /// first, as v1 does.
    Resume,
}

/// Sleep and fast startup as Windows has them set
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SleepSetup {
    /// Fast startup (HiberbootEnabled): None if not readable
    pub fast_startup: Option<bool>,
    /// The hibernation file exists (fast startup needs it)
    pub hibernation_file: Option<bool>,
    /// Modern Standby (S0 low power idle) instead of classic sleep (S3)
    pub modern_standby: Option<bool>,
    /// Classic sleep (S3) is available
    pub s3: Option<bool>,
}

/// The power source now
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PowerSource {
    /// On mains power; None if Windows does not know
    pub ac: Option<bool>,
    /// The PC has a battery
    pub battery: Option<bool>,
    /// Battery saver (energy saver) is on
    pub saver: bool,
}

/// The active power plan and its "USB selective suspend setting"
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanUsb {
    /// The active plan's GUID (only Windows' own plans are named; a plan
    /// the user made has a name of their choosing, which is not read)
    pub scheme: Option<u128>,
    /// USB selective suspend on mains power and on battery: 0 disabled,
    /// 1 enabled; None if the plan does not have the setting
    pub ac: Option<u32>,
    pub dc: Option<u32>,
}
