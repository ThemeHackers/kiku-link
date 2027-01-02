//! Service mode: who may ask what. Once the core runs as a service, it
//! runs with more privilege than the processes that connect to it, so
//! every request is classified ([`access`]):
//!
//! - [`Access::Open`]: any client connected from an interactive session.
//! - [`Access::Admin`]: only a client whose token is elevated and whose
//!   program is KikuLink's own (the core checks both from the pipe, see
//!   `win_sys::pipe_peer`). The UAC prompt the user answered to start that
//!   client is the consent: Windows shows it on the secure desktop, where
//!   software running as the user cannot click it. A normal client gets
//!   [`NEEDS_ADMIN`] and asks the core to run the same request through the
//!   elevated helper (`app.run_as_admin`, `kikulink-core.exe --request`).
//! - [`Access::NotInService`]: refused in service mode ([`NOT_IN_SERVICE`]).
//! - [`Access::Depends`]: the parameters decide (the core's rules: which
//!   settings change, whether a profile names a file, whether a keyboard
//!   is on the list already, whether the text is masked).
//!
//! [`access`] matches every method without a wildcard: a new method does
//! not compile until it has a class. Without service mode nothing here
//! applies.

use crate::Method;

/// The error code: the request needs an elevated client
pub const NEEDS_ADMIN: &str = "ipc.needs_admin";
/// The error code: the request is not available in service mode
pub const NOT_IN_SERVICE: &str = "ipc.not_in_service";
/// The error code: the administrator prompt was declined
pub const ADMIN_DECLINED: &str = "ipc.admin_declined";

/// How a request is allowed in service mode
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Open,
    Admin,
    NotInService,
    Depends,
}

/// The class of `m` in service mode
pub fn access(m: &Method) -> Access {
    use Access::*;
    match m {
        Method::StateSnapshot
        | Method::StreamStart { .. }
        | Method::StreamStop
        | Method::StreamStartCustom { .. }
        // Developer mode only, and developer mode needs an elevated client
        | Method::StreamStartBroadcast { .. }
        | Method::StreamSetVolume { .. }
        | Method::StreamVolumeStep { .. }
        | Method::StreamSetNoiseControl { .. }
        | Method::StreamSetEqPreset { .. }
        | Method::StreamSetEqGains { .. }
        | Method::StreamSetMultipoint { .. }
        | Method::StreamRefreshBuds
        | Method::StreamSetLeQuality { .. }
        | Method::StreamSetChannelShift { .. }
        | Method::StreamSetChannelBalance { .. }
        | Method::StreamSetMono { .. }
        | Method::StreamResync
        // Nothing the methods above and profile.set_mic_muted do not do
        | Method::HotkeyPress { .. }
        // Only where the core shows no tray itself (macOS, no service mode)
        | Method::TrayChoose { .. } => Open,
        Method::DeviceScan { .. }
        | Method::DeviceScanStop
        // A plain LE scan, as device.scan (developer mode only, and
        // developer mode needs an elevated client)
        | Method::SharedRadioScan { .. }
        | Method::DeviceWindowsPaired
        | Method::DeviceServices { .. }
        | Method::DeviceWindowsPairedThrough { .. }
        // Audio devices: a rename or a codec note touches no pairing
        | Method::DeviceRename { .. }
        | Method::DeviceForgetCodecs { .. }
        | Method::DeviceCodecAssumed { .. } => Open,
        // Forgetting/repairing writes the shared device and pairing
        // files the SYSTEM service owns: an administrator's call, so
        // one interactive user cannot erase another's pairings
        Method::DeviceForget { .. }
        | Method::DeviceRepair { .. }
        // Returns link keys
        | Method::DevicePairing { .. }
        // Driver flows: the driver helper, Windows' keys
        | Method::DeviceImportWindowsPairings { .. }
        | Method::DevCompareWindowsKeys { .. } => Admin,
        // A .wav microphone output makes the core write that file
        Method::ProfileSave { .. } => Depends,
        Method::ProfileDelete { .. }
        | Method::MediaEqPreview { .. }
        | Method::MediaEqPresets
        | Method::MediaEqPresetSave { .. }
        | Method::MediaEqPresetDelete { .. }
        | Method::MicProcessingPreview { .. }
        | Method::ProfileSetActive { .. } => Open,
        // For tools: a switch of a saved profile, by its name. No path, no
        // device, nothing an ordinary client could not set with the window
        Method::ProfileSetHeadsetMic { .. }
        | Method::ProfileSetMicMuted { .. }
        | Method::ProfileSetMediaEq { .. }
        | Method::ProfileSetChannelBalance { .. }
        | Method::ProfileSetVolumeRamp { .. }
        | Method::ProfileSetEarbudsLowLatency { .. } => Open,
        // Developer mode only, as stream.start_broadcast: the mix of a
        // broadcast, its source and whether its volume follows Windows
        Method::AuracastMixGet { .. }
        | Method::AuracastMixSet { .. }
        | Method::AuracastMixPresetSave { .. }
        | Method::AuracastMixPresetDelete { .. }
        | Method::TwsMixGet { .. }
        | Method::TwsMixSet { .. }
        | Method::TwsMixPresetSave { .. }
        | Method::TwsMixPresetDelete { .. }
        | Method::AuracastSetSource { .. }
        | Method::AuracastSetQuality { .. }
        | Method::AuracastReconnectReceiver { .. }
        | Method::AuracastRepairReceiver { .. }
        | Method::AuracastMuteReceiver { .. }
        | Method::AuracastSetReceiverVolume { .. }
        | Method::AuracastAnnounce { .. }
        | Method::AuracastConfirmReceiver { .. }
        | Method::AuracastSetFollowVolume { .. }
        | Method::AuracastFollowVolume
        | Method::AuracastRestart
        | Method::AuracastRestartBoth
        | Method::AuracastVolume
        | Method::AuracastLastStart
        | Method::MeasureSignal
        | Method::MeasureSetSignal { .. }
        | Method::MeasurePlaying
        | Method::MeasurePlay { .. }
        | Method::MeasureSpectrum { .. }
        | Method::MeasureRecord { .. }
        | Method::MeasureSecondOutput { .. }
        | Method::MeasureMicMonitor { .. }
        | Method::MeasureMicRecord { .. }
        | Method::MeasureMicOpen { .. }
        | Method::MeasureMicPutBack
        | Method::AuracastReceivers
        | Method::ClassicStatus { .. }
        | Method::ClassicStart { .. }
        | Method::ClassicStop
        | Method::ClassicSave { .. }
        | Method::ClassicMeasure { .. }
        | Method::ClassicCalibrate { .. }
        | Method::ClassicCodec { .. }
        | Method::ClassicReconnect { .. }
        | Method::ClassicVolume { .. }
        | Method::ClassicSay { .. }
        | Method::ClassicLink
        | Method::ClassicRear { .. }
        | Method::ClassicClicks { .. }
        | Method::ClassicShift { .. } => Open,
        // Back to the defaults for the whole machine: an
        // administrator's call (see SettingsSet's Depends below)
        Method::SettingsReset => Admin,
        // Developer mode and what it sets, the chip and firmware settings
        Method::SettingsSet { .. } => Depends,
        // Files at a path the client names, and the service's protected
        // folder replaced or emptied
        Method::SettingsBackup { .. }
        | Method::SettingsInspectBackup { .. }
        | Method::SettingsRestore { .. } => NotInService,
        Method::AdapterList
        | Method::AdapterRecordedList
        | Method::AdapterWindowsDevices { .. }
        // Reads a script the client sends; runs nothing
        | Method::AdapterCheckScript { .. }
        | Method::AdapterFirmwareFiles => Open,
        // Restarting the shared adapter or fetching its firmware stops
        // every user's audio: an administrator's call
        Method::AdapterRestart
        // Only the files of the known list, from the known source
        | Method::AdapterDownloadFirmware { .. } => Admin,
        Method::AdapterAssignWinusb { .. }
        | Method::AdapterAssign { .. }
        // A setting only the confirmation turns on
        | Method::AdapterOwnDriverEnable { .. }
        | Method::AdapterRestoreDriver { .. }
        | Method::AdapterRestoreRecorded
        | Method::AdapterForgetRecorded { .. }
        // Enables, restarts or resets a device, or moves its driver
        | Method::AdapterRepair { .. }
        // Raw commands to the chip
        | Method::AdapterProbe { .. }
        | Method::AdapterRunScript { .. } => Admin,
        Method::AudioDevices
        | Method::AudioInputDevices
        | Method::AudioOwnMicrophone
        | Method::AdapterUsbip
        | Method::AudioApps
        | Method::AudioMixer
        | Method::AudioMixerSet { .. }
        | Method::AudioAutoConfigureMic { .. } => Open,
        // Installs or removes a driver
        Method::AudioInstallVbCable | Method::AudioUninstallCable { .. } | Method::AdapterInstallUsbip => Admin,
        // The log names a request, never its arguments, which can hold codes
        // and keys (the core's server). A device's address can be in it.
        Method::DiagSubscribe { .. } => Open,
        // HCI captures hold link keys and typed input; verbose logging
        // floods the shared logs, so both need an administrator
        Method::DiagCaptureStart
        | Method::DiagHciPipeStart
        | Method::DiagBundle(_)
        | Method::DiagSetVerbose { .. } => Admin,
        // Stopping is always safe
        Method::DiagCaptureStop | Method::DiagHciPipeStop => Open,
        // Unmasked: addresses, names, the user name, serial numbers
        Method::DiagInfo(_) => Depends,
        Method::DiagWifiScan
        | Method::DiagWirelessAudit
        | Method::DiagBtSurvey { .. }
        | Method::DiagFlow
        | Method::DiagRecentLogs { .. }
        | Method::DiagCrashesSeen
        | Method::AppSetAsideSeen
        | Method::ReportWorksAnswered
        | Method::DiagMark { .. } => Open,
        Method::ReceiverDiscover => Open,
        // Connects the service to any host the client names
        Method::ReceiverConnect { .. } => Admin,
        Method::ReceiverDisconnect | Method::ReceiverConfigure { .. } | Method::ReceiverStatus => Open,
        // Makes the PC discoverable and lets any device pair and play to it
        Method::SinkStart { .. } => Admin,
        // The way out, and what it shows
        Method::SinkStop | Method::SinkStatus => Open,
        // Makes the PC discoverable as an LE Audio sink and lets any source
        // connect and play to it
        Method::LeSinkStart { .. } => Admin,
        // The way out, and what it shows
        Method::LeSinkStop | Method::LeSinkStatus => Open,
        // Changes only the encoder of the stream that plays, for a while
        Method::RateTestPlan | Method::RateTestStart { .. } | Method::RateTestStop => Open,
        // PC audio link: asking the local networks who receives, closing
        // pairing and forgetting a PC change nothing others could use
        Method::PcLinkPairingClose | Method::PcLinkForget { .. } | Method::PcLinkReconnect => Open,
        // A host the client names is looked up and contacted by the service
        Method::PcLinkScan { .. } => Depends,
        // Lets another PC pair and then play to this one; pairs the
        // service with any PC the client names
        Method::PcLinkPairingOpen | Method::PcLinkPair { .. } => Admin,
        // Connects the service to any device the client names
        Method::OutputsAdd { .. } => Admin,
        // Only headphones added already
        Method::OutputsRemove { .. } | Method::OutputsOffset { .. } | Method::OutputsCodec { .. } | Method::OutputsChannel { .. } | Method::OutputsTws { .. } | Method::OutputsVolume { .. } => Open,
        Method::MicTestRecord
        | Method::MicTestStop
        | Method::MicTestPlay
        | Method::MicTestStatus
        | Method::MicTestEnd => Open,
        // Only the device being streamed to, never the headset's own links.
        // Open in service mode, reviewed: a channel belongs to the calling
        // connection (the one-shot elevated helper could not send on it), the
        // passthrough reaches no system state, and the documented integration
        // API serves tools running as the user without an administrator
        Method::RfcommOpen { .. } | Method::RfcommSend { .. } | Method::RfcommClose { .. } => Open,
        // Vendor services of the LE devices connected, never KikuLink's own.
        // Open for the same reason as rfcomm: a session belongs to the calling
        // connection, only vendor services of the active device can be opened
        // (SIG and KikuLink's own services are reserved), and a write is
        // capped at 512 bytes
        Method::GattDevices
        | Method::GattOpen { .. }
        | Method::GattRead { .. }
        | Method::GattWrite { .. }
        | Method::GattSubscribe { .. }
        | Method::GattClose { .. } => Open,
        // The headphones' own equalizer and noise control (developer mode).
        // Open so a developer-mode session needs no prompt on every gaia.watch;
        // gaia.rs checks developer mode and the GAIA feature at each setter,
        // and settings.set needs an administrator to change those settings
        Method::GaiaWatch
        | Method::GaiaSetPreset { .. }
        | Method::GaiaSetGains { .. }
        | Method::GaiaSetUserPreset { .. }
        | Method::GaiaSetAncMode { .. }
        | Method::GaiaSetAnc { .. } => Open,
        // The code only proves that someone read the dialog: it turns
        // nothing on. hid.enable checks it, and that request needs an
        // administrator, so the user is asked once, when the feature is
        // turned on, after the dialog's checks.
        Method::HidCode => Open,
        // Turning keyboards and mice on
        // Turning keyboards and mice on or off touches every user's
        // input devices: an administrator's call, like enabling is
        Method::HidEnable { .. } | Method::HidDisable => Admin,
        Method::HidStatus => Open,
        // A device not on the list yet would be a new keyboard
        Method::HidAdd { .. } => Admin,
        Method::HidConnect { .. } => Depends,
        // Forgets the pairing; adding it back needs an administrator
        Method::HidRemove { .. } => Admin,
        // Only removes a device being added (the way out, as hid.disable);
        // nothing confirms a device but its input reaching Windows
        Method::HidCheckCancel { .. } | Method::HidCheckDismiss => Open,
        // The UI's ping: reads nothing, answers at once
        Method::AppPing | Method::AppCheckUpdate | Method::AppHiddenToTray | Method::AppNotifyTest | Method::AppUpdateLater { .. } => Open,
        // Windows starts and stops a service; the UI's Exit closes the UI
        Method::AppQuit | Method::AppQuitForUpdate => NotInService,
        // The user's Exit: the UI and the tray close, the service runs on
        Method::AppClose => Open,
        // The call inside must be one that needs an administrator
        Method::AppRunAsAdmin { .. } => Open,
        // HID profiler & low-latency LE parameter request
        Method::HidProfiler | Method::HidProfilerReset | Method::HidRequestLowLatency { .. } => Open,
        // Multi-adapter secondary streams: starting or restarting one
        // spawns worker processes for the whole machine, so an
        // administrator's call; stopping or trimming volume is open
        Method::SecondaryStop { .. } | Method::SecondaryVolume { .. } => Open,
        Method::SecondaryStart { .. } | Method::SecondaryRestart { .. } => Admin,
        // Developer verification runner & AFH A/B benchmark: starting or
        // stopping the benchmark overrides the controller's AFH policy
        // (admin-only in settings.set), so require an administrator.
        Method::DevVerifyHardware | Method::DevAfhBenchmarkStatus => Open,
        Method::DevAfhBenchmarkStart | Method::DevAfhBenchmarkStop => Admin,
        // App process inventory and lifecycle management
        Method::AppProcesses => Open,
        Method::AppRestartCore => NotInService,
        Method::AppCleanupOrphans | Method::AppTerminateProcess { .. } => Admin,
        // Developer-mode tool, as the Measure tool: reads capabilities and
        // drives the ordinary stream path; no device secrets
        Method::CodecTestStore
        | Method::CodecTestScan { .. }
        | Method::CodecTestForce { .. }
        | Method::CodecTestForceCustom { .. }
        | Method::CodecPresetCatalogue
        | Method::CodecTestMark { .. }
        | Method::CodecTestReset { .. }
        | Method::CodecTestHeard { .. }
        | Method::CodecTestSignal { .. }
        | Method::CodecTestMicLevel => Open,
        // A .wav microphone output makes the core write that file
        Method::CodecTestMicOutput { .. } => Depends,
    }
}

/// The hello name of the elevated helper (`kikulink-core.exe --request`)
/// that runs the request of `ticket` (from `app.run_as_admin`)
pub fn helper_client_name(version: &str, ticket: &str) -> String {
    format!("kikulink-request/{version}{TICKET_MARK}{ticket}")
}

const TICKET_MARK: &str = " ticket=";

/// A hello name and the ticket it carries (only the elevated helper's has
/// one); the name alone is what the logs show
pub fn split_client_name(client: &str) -> (&str, Option<&str>) {
    match client.split_once(TICKET_MARK) {
        Some((name, ticket)) if !ticket.is_empty() => (name, Some(ticket)),
        Some((name, _)) => (name, None),
        None => (client, None),
    }
}

/// The Windows service's name (the service control manager's key)
pub const SERVICE_NAME: &str = "KikuLink";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_classes() {
        assert_eq!(access(&Method::StateSnapshot), Access::Open);
        assert_eq!(access(&Method::AppPing), Access::Open);
        assert_eq!(access(&Method::HidCode), Access::Open);
        let enable = Method::HidEnable { code: "1".into(), other_input_at_hand: true, risk_understood: true };
        assert_eq!(access(&enable), Access::Admin);
        assert_eq!(access(&Method::AppClose), Access::Open);
        assert_eq!(access(&Method::HidDisable), Access::Admin);
        assert_eq!(access(&Method::HidCheckCancel { address: String::new() }), Access::Open);
        assert_eq!(access(&Method::HidCheckDismiss), Access::Open);
        assert_eq!(access(&Method::SharedRadioScan { seconds: 8 }), Access::Open);
        assert_eq!(access(&Method::AppQuit), Access::NotInService);
        assert_eq!(access(&Method::AppRestartCore), Access::NotInService);
        assert_eq!(access(&Method::AppProcesses), Access::Open);
        assert_eq!(access(&Method::SecondaryRestart { id: "1".into() }), Access::Admin);
        // Machine-wide and destructive calls are an administrator's too
        assert_eq!(access(&Method::DeviceForget { address: "A".into(), le_audio: None }), Access::Admin);
        assert_eq!(access(&Method::SettingsReset), Access::Admin);
        assert_eq!(access(&Method::AdapterRestart), Access::Admin);
        assert_eq!(access(&Method::AdapterDownloadFirmware { file: "x".into() }), Access::Admin);
        assert_eq!(access(&Method::DiagSetVerbose { level: None }), Access::Admin);
        assert_eq!(access(&Method::AppCleanupOrphans), Access::Admin);
        assert_eq!(access(&Method::AppTerminateProcess { pid: 42 }), Access::Admin);
        assert_eq!(access(&Method::HidConnect { address: String::new() }), Access::Depends);
        // Session-bound passthrough and the developer-mode GAIA tool stay
        // Open; gaia.rs enforces developer mode and the GAIA feature
        assert_eq!(access(&Method::RfcommSend { channel_id: 1, data: String::new() }), Access::Open);
        assert_eq!(
            access(&Method::GattWrite {
                session_id: 1,
                characteristic: String::new(),
                data: String::new(),
                without_response: false,
            }),
            Access::Open
        );
        assert_eq!(access(&Method::GaiaSetPreset { preset: 0 }), Access::Open);
        assert_eq!(access(&Method::CodecTestMicOutput { device: None }), Access::Depends);
    }

    #[test]
    fn ticket_names() {
        let n = helper_client_name("3.0.3", "ab12");
        assert_eq!(split_client_name(&n), ("kikulink-request/3.0.3", Some("ab12")));
        assert_eq!(split_client_name("kikulink-ui/3.0.3"), ("kikulink-ui/3.0.3", None));
        assert_eq!(split_client_name("x ticket="), ("x", None));
    }
}
