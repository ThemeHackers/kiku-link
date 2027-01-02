//! Assigning Windows' WinUSB driver to a USB Bluetooth adapter, and putting
//! the adapter back on the driver Windows picks for it (design.md "ドライバ
//! （WinUSB）")
//!
//! What Zadig does with a generated, self-signed INF is done here with the
//! INF Windows ships: `%SystemRoot%\INF\winusb.inf` (Microsoft-signed, so no
//! certificate is installed). It is the same as Device Manager's "Update
//! driver > Browse > Let me pick > Have Disk > winusb.inf > WinUsb Device":
//!
//! 1. open the device by its instance ID
//! 2. write `DeviceInterfaceGUIDs` (REG_MULTI_SZ, KikuLink's own GUID) into
//!    its `Device Parameters` key, the value Zadig's INF writes: WinUSB
//!    registers a device interface only for the GUIDs found there
//! 3. point the device's install parameters at winusb.inf alone
//!    (DI_ENUMSINGLEINF + DriverPath), build the class driver list from it
//!    and select its "WinUsb Device" model (install section WINUSB)
//! 4. DiInstallDevice
//!
//! Restoring puts the driver recorded by `assign_winusb` (INF name, install
//! section, class) back the same way, on the running device; Zadig's
//! library (libwdi) installs like that too and never uninstalls. On a
//! MediaTek adapter (issue #86) DiUninstallDevice alone took 20 s, while
//! installing WinUSB took about 2 s. When the recorded driver cannot be
//! installed (no record, its package gone, another driver after the
//! install), the device is removed instead: CM_Query_And_Remove_SubTree (the
//! stop, timed on its own) and DiUninstallDevice, then CM_Reenumerate_DevNode
//! on the parent (the hub): the device comes back as new and Windows ranks
//! its drivers again, picking BTHUSB or the vendor driver. WinUSB was a
//! manual choice (winusb.inf matches only `USB\MS_COMP_WINUSB`), so it is
//! not picked again. Either way the driver afterwards is compared with the
//! record.
//!
//! When Windows cannot stop the old driver to load the new one (Windows'
//! Bluetooth with a device connected, issue #86), the adapter's USB port is
//! reset instead of asking for a restart of Windows: Windows handles that as
//! unplugging the adapter, which no driver can refuse. Before the switch,
//! Windows' Bluetooth is turned off if devices were connected, so they cannot
//! reconnect; the restore turns it on again.
//!
//! Both need administrator rights (`kikulink-driver.exe`, started elevated);
//! `driver_state` is read-only and needs none.
//!
//! KikuLink's own kernel driver is the second binding method
//! (crate::binding): `assign` installs its package (an INF beside the
//! helper) instead of winusb.inf, in the same steps, with the same
//! disconnect, radio switch, record, port reset and rollback; restore,
//! repair and move treat a device on it as one on WinUSB. Its package
//! leaves the driver store with the last adapter restored from it.
//! `update_own_driver` puts an adapter on the package the app ships now
//! when that is newer, and removes the package it had.
//!
//! Whether SetupDiBuildDriverInfoList offers winusb.inf (class USBDevice)
//! for a device of another class (Bluetooth) varies (both paths have run on
//! real adapters). If it does not, the class is changed to USBDevice first
//! (what installing a driver of another class does anyway) and the list is
//! built again; if that fails too, the device is put back as by `restore`.

use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_DevNode_PropertyW, CM_Get_Device_IDW,
    CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CM_Query_And_Remove_SubTreeW, CM_REENUMERATE_ASYNCHRONOUS,
    CM_REENUMERATE_FLAGS, CM_REENUMERATE_RETRY_INSTALLATION, CM_REENUMERATE_SYNCHRONOUS, CM_REMOVE_NO_RESTART,
    CM_REMOVE_UI_NOT_OK, CM_Reenumerate_DevNode, CM_Set_DevNode_PropertyW, CMP_WaitNoPendingInstallEvents, CR_SUCCESS,
    DI_ENUMSINGLEINF, DI_FLAGSEX_ALLOWEXCLUDEDDRVS, DI_NEEDREBOOT, DI_NEEDRESTART, DICS_ENABLE, DICS_FLAG_GLOBAL,
    DICS_PROPCHANGE, DIF_PROPERTYCHANGE, DIGCF_ALLCLASSES, DIGCF_PRESENT, DIIDFLAG_NOFINISHINSTALLUI, DIREG_DEV,
    DIUNINSTALLDRIVER_FLAGS, DiInstallDevice, DiUninstallDevice, DiUninstallDriverW, PNP_VETO_TYPE,
    SETUP_DI_STATE_CHANGE, SP_CLASSINSTALL_HEADER, SP_DEVINFO_DATA, SP_DEVINSTALL_PARAMS_W, SP_DRVINFO_DATA_V2_W,
    SP_DRVINFO_DETAIL_DATA_W, SP_PROPCHANGE_PARAMS, SPDIT_CLASSDRIVER, SPDRP_CLASSGUID, SetupDiBuildDriverInfoList,
    SetupDiCallClassInstaller, SetupDiCreateDevRegKeyW, SetupDiDestroyDriverInfoList, SetupDiEnumDeviceInfo,
    SetupDiEnumDriverInfoW, SetupDiGetClassDevsW, SetupDiGetDeviceInstallParamsW, SetupDiGetDriverInfoDetailW,
    SetupDiOpenDevRegKey, SetupDiSetClassInstallParamsW, SetupDiSetDeviceInstallParamsW,
    SetupDiSetDeviceRegistryPropertyW, SetupDiSetSelectedDriverW,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_Address, DEVPKEY_Device_DriverInfPath, DEVPKEY_Device_SafeRemovalRequiredOverride,
    DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_EMPTY, DEVPROP_TYPE_UINT32, DEVPROPTYPE,
};
use windows::Win32::Devices::Usb::{GUID_DEVINTERFACE_USB_HUB, IOCTL_USB_HUB_CYCLE_PORT, USB_CYCLE_PORT_PARAMS};
use windows::Win32::Foundation::{
    ERROR_INVALID_DEVINST_NAME, ERROR_NO_MORE_ITEMS, ERROR_NO_SUCH_DEVINST, GENERIC_WRITE, HWND,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Registry::{KEY_READ, REG_DWORD, REG_MULTI_SZ};
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::core::{BOOL, GUID, PCWSTR};

pub use driver_info::binding::{BindingMethod, OWN_DRIVER_INTERFACE_GUID, OWN_DRIVER_SERVICE};
pub use driver_info::version::{DriverVer, is_update};
pub use driver_info::{DriverInfo, DriverKind};

use crate::autostart::RegKey;
use crate::device_health::{DevNodeStatus, LadderOutcome, RepairGoal, RepairStep, run_ladder};
use crate::device_health::{locate, parent as parent_of};
use crate::elevation::is_elevated;
use crate::generated_package::{self, Generated, InfUser, Refusal};
use crate::usb_adapters::{DevInfoSet, OwnedHandle, format_guid, model_of, parse_multi_sz};

/// The device interface GUID KikuLink registers for adapters it puts on
/// WinUSB (`DeviceInterfaceGUIDs`), so its own adapters can be told apart
/// from other WinUSB devices
pub const INTERFACE_GUID: &str = "{03D8E127-01B1-4A98-9F22-AC8E41AA0CFD}";
/// The registry value WinUSB reads its interface GUIDs from
pub const INTERFACE_GUIDS_VALUE: &str = "DeviceInterfaceGUIDs";
/// Setup class of winusb.inf ("USBDevice", Universal Serial Bus devices)
pub const USB_DEVICE_CLASS: GUID = GUID::from_u128(0x88BAE032_5A81_49F0_BC3D_A4FF138216D6);
/// Install section of winusb.inf's "WinUsb Device" model. Matched instead of
/// the model's description, which is translated on non-English Windows.
const WINUSB_SECTION: &str = "WINUSB";
/// How long a restore waits for Windows to install the adapter again
const RESTORE_WAIT: Duration = Duration::from_secs(30);
/// How often the restored device is looked at meanwhile
const RESTORE_POLL: Duration = Duration::from_millis(250);
/// How long a restored device's problem code must stay to be the result
const PROBLEM_SETTLE: Duration = Duration::from_secs(3);
/// How long a restore waits for driver installs Windows is running already
const PENDING_INSTALL_WAIT_MS: u32 = 10_000;
/// How long a USB port reset may take to remove the adapter
const REPLUG_GONE_WAIT: Duration = Duration::from_secs(3);
/// Hardware key value: the switch to WinUSB turned Windows' Bluetooth off
const RADIO_OFF_VALUE: &str = "KikuLinkSwitchedBluetoothOff";
/// How long turning Windows' Bluetooth back on waits for its radio
const RADIO_BACK_WAIT: Duration = Duration::from_secs(15);

/// What `driver_state` reports
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverState {
    pub instance_id: String,
    /// Plugged in (a removed adapter keeps its settings in Windows)
    pub present: bool,
    pub kind: DriverKind,
    pub driver: DriverInfo,
    /// Device Manager's problem code, None if it works
    pub problem_code: Option<u32>,
    /// `DeviceInterfaceGUIDs` in its Device Parameters
    pub interface_guids: Vec<String>,
    /// Device Manager's status (default while not present)
    pub status: DevNodeStatus,
}

impl DriverState {
    /// On WinUSB with KikuLink's interface GUID
    pub fn has_kikulink_interface(&self) -> bool {
        self.interface_guids.iter().any(|g| g.eq_ignore_ascii_case(INTERFACE_GUID))
    }
}

/// The driver a device had before WinUSB was assigned; the caller keeps it
/// (the helper prints it as JSON) and passes it back to `restore`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DriverRecord {
    pub inf_name: String,
    /// Install section as Windows recorded it (`Composite.Dev.NT`); empty in
    /// records from 3.0.0-beta.3 and earlier
    pub inf_section: String,
    pub version: String,
    pub service: String,
    pub provider: String,
    pub description: String,
    pub class_guid: String,
}

impl DriverRecord {
    pub fn from_info(info: &DriverInfo) -> DriverRecord {
        DriverRecord {
            inf_name: info.inf_name.clone(),
            inf_section: info.inf_section.clone(),
            version: info.version.clone(),
            service: info.service.clone(),
            provider: info.provider.clone(),
            description: info.description.clone(),
            class_guid: info.class_guid.clone(),
        }
    }

    /// The same driver package is installed again: INF name, version and
    /// service (oemNN.inf names stay the same for one package in the store)
    pub fn matches(&self, info: &DriverInfo) -> bool {
        self.inf_name.eq_ignore_ascii_case(&info.inf_name)
            && self.version == info.version
            && self.service.eq_ignore_ascii_case(&info.service)
    }

    /// The recorded driver is back, perhaps in a newer version: the same INF
    /// and service. Windows Update replaces inbox INFs (usb.inf, bth.inf) in
    /// place while the adapter is on WinUSB, so `restore` installs a newer
    /// build of the same driver (#86)
    pub fn is_back(&self, info: &DriverInfo) -> bool {
        self.inf_name.eq_ignore_ascii_case(&info.inf_name) && self.service.eq_ignore_ascii_case(&info.service)
    }
}

/// Whether a failed assignment was undone
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rollback {
    /// Nothing had changed but KikuLink's interface GUID, which was removed
    NotNeeded,
    /// The device was put back as by `restore`
    Restored,
    /// Putting it back failed too: the user must reinstall the driver in
    /// Device Manager (or unplug and replug the adapter)
    Failed,
}

impl Rollback {
    fn note(self) -> &'static str {
        match self {
            Rollback::NotNeeded => "",
            Rollback::Restored => " (the adapter was put back on its previous driver)",
            Rollback::Failed => " (putting the adapter back failed as well)",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("administrator rights are needed to change a device's driver")]
    NotElevated,
    /// The own driver's package is not beside the helper (none ships yet)
    #[error("KikuLink's driver package is not installed ({0})")]
    DriverPackageMissing(String),
    #[error("the driver package offered no driver for this device (class {class}){}", .rollback.note())]
    DriverModelNotFound { class: String, rollback: Rollback },
    /// The device is bound by the other method: restore it first
    #[error("the device is bound to KikuLink by {} already", .now.as_str())]
    OtherMethod { now: BindingMethod },
    /// `update_own_driver` of a device that is not on the own driver
    #[error("the device is not on KikuLink's driver")]
    NotOnOwnDriver,
    #[error("no device with the instance ID {0}")]
    DeviceNotFound(String),
    #[error("{0} is not a USB device")]
    NotUsb(String),
    #[error("Windows' WinUSB driver is missing ({0})")]
    WinUsbInfMissing(String),
    #[error("winusb.inf offered no \"WinUsb Device\" driver for this device (class {class}){}", .rollback.note())]
    WinUsbModelNotFound { class: String, rollback: Rollback },
    /// A driver package was not removed: not one a tool generated for this
    /// adapter, or another device uses it (generated_package::Refusal)
    #[error("{name} was not removed ({})", .reason.as_str())]
    PackageRefused { name: String, reason: Refusal },
    #[error("{step} failed: {source}{}", .rollback.note())]
    Win32 {
        step: &'static str,
        #[source]
        source: windows::core::Error,
        rollback: Rollback,
    },
}

impl DriverError {
    fn win32(step: &'static str) -> impl FnOnce(windows::core::Error) -> DriverError {
        move |source| DriverError::Win32 { step, source, rollback: Rollback::NotNeeded }
    }

    /// The step that failed (a Win32 failure only)
    pub fn step(&self) -> Option<&'static str> {
        match self {
            DriverError::Win32 { step, .. } => Some(step),
            _ => None,
        }
    }

    /// The Win32 or SetupAPI error code of a Win32 failure
    pub fn win32_code(&self) -> Option<u32> {
        match self {
            DriverError::Win32 { source, .. } => Some(crate::usb_adapters::win32_code(source)),
            _ => None,
        }
    }

    /// Whether the failed assignment was undone (the failures after a
    /// change only)
    pub fn rollback(&self) -> Option<Rollback> {
        match self {
            DriverError::WinUsbModelNotFound { rollback, .. }
            | DriverError::DriverModelNotFound { rollback, .. }
            | DriverError::Win32 { rollback, .. } => Some(*rollback),
            _ => None,
        }
    }
}

impl Rollback {
    /// "not_needed", "restored", "failed": the helper's JSON
    pub fn as_str(self) -> &'static str {
        match self {
            Rollback::NotNeeded => "not_needed",
            Rollback::Restored => "restored",
            Rollback::Failed => "failed",
        }
    }
}

/// What `assign` did
#[derive(Debug, Clone)]
pub struct AssignOutcome {
    /// How the device was bound
    pub method: BindingMethod,
    /// The driver before; pass it to `restore` later
    pub previous: DriverRecord,
    /// It was bound by `method` already (on WinUSB, for WinUSB); nothing
    /// was changed
    pub already_bound: bool,
    /// The device's setup class had to be changed first (to USBDevice for
    /// WinUSB, to the package's class for the own driver)
    pub class_changed: bool,
    pub reboot_required: bool,
    /// The driver now
    pub state: DriverState,
    /// The devices Windows had connected through the adapter, disconnected
    /// first
    pub disconnected: Vec<String>,
    /// Windows did not finish the install within INSTALL_LIMIT (its old
    /// driver never stopped)
    pub timed_out: bool,
    /// What was tried to bring WinUSB into effect without a restart of
    /// Windows, in order (empty when it took effect at once)
    pub repair_steps: Vec<RepairStep>,
}

/// How long installing WinUSB (with the restart of the device) may take.
/// Windows stops the old driver first; when it cannot (its Bluetooth still
/// holds the radio), DiInstallDevice does not return until Windows
/// restarts. Normally it takes under a second, with the restart up to ~15 s.
const INSTALL_LIMIT: Duration = Duration::from_secs(45);

/// The device set and element, handed to the install thread
struct InstallJob(DevInfoSet, SP_DEVINFO_DATA);
// SAFETY: the set is used by one thread at a time: the install thread owns
// it, and gives it back only when done (or keeps it if Windows never
// returns; the process then exits with it).
unsafe impl Send for InstallJob {}

/// What `restore` did
#[derive(Debug, Clone)]
pub struct RestoreOutcome {
    /// It was bound by neither method; nothing was changed
    pub already_restored: bool,
    /// It was on the own driver: whether that package left the driver
    /// store (false: another adapter still runs on it, or Windows refused);
    /// None for WinUSB
    pub own_package_removed: Option<bool>,
    pub reboot_required: bool,
    /// The driver now; None if the device did not come back in time
    pub state: Option<DriverState>,
    /// The driver now is the recorded one (None without a record or state)
    pub matches_previous: Option<bool>,
}

/// The driver a device has now. Read-only; no administrator rights needed.
pub fn driver_state(instance_id: &str) -> Result<DriverState, DriverError> {
    let (set, data) = open(instance_id)?;
    let driver = set.driver_info(&data);
    let devnode = locate(instance_id);
    let present = devnode.is_some();
    let status = devnode.map(crate::device_health::status_of).unwrap_or_default();
    let state = DriverState {
        instance_id: instance_id.to_string(),
        present,
        kind: DriverKind::classify(&driver.service, &driver.class_name),
        problem_code: status.problem,
        interface_guids: read_interface_guids(&set, &data),
        driver,
        status,
    };
    tracing::debug!(
        "driver: state of {adapter}: present {}, {:?}, service {:?}, {} {} ({}), class {} {}, problem {:?}, interface GUIDs {:?}",
        state.present,
        state.kind,
        state.driver.service,
        state.driver.inf_name,
        state.driver.version,
        state.driver.provider,
        state.driver.class_name,
        state.driver.class_guid,
        state.problem_code,
        state.interface_guids,
        adapter = model_of(instance_id)
    );
    Ok(state)
}

/// A step of `assign` / `assign_winusb`, as it happens
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignStage {
    /// Windows' Bluetooth devices are disconnected and its radio switched off
    Disconnecting,
    /// Windows is installing the driver on the adapter
    Installing,
    /// The adapter's USB port is reset so the new driver loads
    ResettingPort,
}

impl AssignStage {
    /// As `kikulink-driver assign --progress` writes it, and as
    /// `ipc::DriverStage` reads it
    pub fn as_str(self) -> &'static str {
        match self {
            AssignStage::Disconnecting => "disconnecting",
            AssignStage::Installing => "installing",
            AssignStage::ResettingPort => "resetting_port",
        }
    }
}

/// What a binding method installs: the INF, the model taken from it and
/// the class the device moves to when the INF is not offered for its own
struct Target {
    method: BindingMethod,
    /// Full path, as SP_DEVINSTALL_PARAMS.DriverPath wants it
    inf: [u16; 260],
    /// "winusb.inf", "kikulinkusb.inf": for the log and install_selected
    inf_name: String,
    /// The class driver list may hold only drivers of the device's class:
    /// the class to move the device to when the INF is not offered
    class: GUID,
    /// The model to take, by install section and description
    wanted: fn(&str, &str) -> bool,
}

impl Target {
    /// "WinUSB", "KikuLink's driver": for the log
    fn name(&self) -> &'static str {
        method_name(self.method)
    }
}

fn method_name(method: BindingMethod) -> &'static str {
    match method {
        BindingMethod::WinUsb => "WinUSB",
        BindingMethod::OwnDriver => "KikuLink's driver",
    }
}

/// Every model of the own driver's INF: the list built from that INF alone
/// holds only the models that match the device
fn any_model(_section: &str, _description: &str) -> bool {
    true
}

/// What `method` installs; for the own driver `package` is its INF (beside
/// the helper), checked to be there
fn target(method: BindingMethod, package: Option<&std::path::Path>) -> Result<Target, DriverError> {
    match method {
        BindingMethod::WinUsb => Ok(Target {
            method,
            inf: inf_path("winusb.inf").map_err(DriverError::WinUsbInfMissing)?,
            inf_name: "winusb.inf".into(),
            class: USB_DEVICE_CLASS,
            wanted: is_winusb_model,
        }),
        BindingMethod::OwnDriver => {
            let Some(path) = package.filter(|p| p.is_file()) else {
                let shown = package.map(|p| p.display().to_string()).unwrap_or_else(|| "no path".into());
                return Err(DriverError::DriverPackageMissing(shown));
            };
            let text = path.to_string_lossy();
            let inf = wide_path(&text).ok_or_else(|| DriverError::DriverPackageMissing(text.to_string()))?;
            // The package's own class (its [Version] ClassGuid), else USBDevice
            let class = std::fs::read(path)
                .ok()
                .map(|data| crate::inf::Inf::parse(&crate::inf::text(&data)))
                .and_then(|inf| inf.version_value("ClassGuid"))
                .and_then(|g| parse_guid(&g))
                .unwrap_or(USB_DEVICE_CLASS);
            let inf_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Ok(Target { method, inf, inf_name, class, wanted: any_model })
        }
    }
}

/// Puts the device on WinUSB (see the module documentation). Needs
/// administrator rights; changes the driver of a real device, so it is
/// never called from tests.
pub fn assign_winusb(instance_id: &str) -> Result<AssignOutcome, DriverError> {
    assign(instance_id, BindingMethod::WinUsb, None)
}

/// `assign_winusb`, telling `tell` each step (see [`assign_telling`]).
pub fn assign_winusb_telling(
    instance_id: &str,
    tell: &mut dyn FnMut(AssignStage),
) -> Result<AssignOutcome, DriverError> {
    assign_telling(instance_id, BindingMethod::WinUsb, None, tell)
}

/// Binds the device to KikuLink by `method` (see the module
/// documentation): for the own driver `package` is the INF of its package
/// (DriverError::DriverPackageMissing when it is not there). A device bound
/// by the other method is refused (DriverError::OtherMethod): it is
/// restored first. Needs administrator rights; changes the driver of a
/// real device, so it is never called from tests.
pub fn assign(
    instance_id: &str,
    method: BindingMethod,
    package: Option<&std::path::Path>,
) -> Result<AssignOutcome, DriverError> {
    assign_telling(instance_id, method, package, &mut |_| {})
}

/// `assign`, telling `tell` each step: the helper writes them to its
/// `--progress` file, which the core reads for the window (a switch takes
/// seconds when Windows stops the old driver, up to a minute when it cannot,
/// and a spinner alone looks like a hang)
pub fn assign_telling(
    instance_id: &str,
    method: BindingMethod,
    package: Option<&std::path::Path>,
    tell: &mut dyn FnMut(AssignStage),
) -> Result<AssignOutcome, DriverError> {
    if !is_elevated() {
        return Err(DriverError::NotElevated);
    }
    require_usb(instance_id)?;
    let (set, data) = open(instance_id)?;
    // Windows remembers unplugged devices; installing on one would only
    // take effect when it is plugged in, and could not be checked
    if locate(instance_id).is_none() {
        return Err(DriverError::DeviceNotFound(instance_id.to_string()));
    }
    let before = set.driver_info(&data);
    let previous = DriverRecord::from_info(&before);
    let kind_before = DriverKind::classify(&before.service, &before.class_name);
    if kind_before == DriverKind::of_method(method) {
        tracing::info!("driver: {adapter} is on {} already", method_name(method), adapter = model_of(instance_id));
        hide_from_safe_removal(instance_id, true);
        return Ok(AssignOutcome {
            method,
            previous,
            already_bound: true,
            class_changed: false,
            reboot_required: false,
            state: driver_state(instance_id)?,
            disconnected: Vec::new(),
            timed_out: false,
            repair_steps: Vec::new(),
        });
    }
    if let Some(now) = kind_before.method() {
        // Its record names the driver before that method: a switch would
        // record the other method as the driver to go back to
        tracing::info!(
            "driver: {adapter} is on {} already; restore it first",
            method_name(now),
            adapter = model_of(instance_id)
        );
        return Err(DriverError::OtherMethod { now });
    }
    let target = target(method, package)?;
    let running: fn(&DriverState) -> bool = match method {
        BindingMethod::WinUsb => running_on_winusb,
        BindingMethod::OwnDriver => running_on_own_driver,
    };
    // Windows cannot stop its Bluetooth on a radio with a connected device
    // (an audio link above all): the install would hang
    tell(AssignStage::Disconnecting);
    let disconnected = crate::bt_radios::disconnect_through(instance_id);
    // Earbuds often reconnect right after the disconnect (issue #86). With
    // Windows' Bluetooth off they cannot; the restore turns it on again.
    let radio_off = !disconnected.is_empty() && crate::bt_radios::set_switch(false);
    if radio_off {
        mark_radio_off(instance_id, true);
    }
    // While Windows still runs the adapter (a restart is needed, or the
    // switch failed), its Bluetooth goes back on
    let radio_back_on = || {
        if radio_off {
            mark_radio_off(instance_id, false);
            // After a rollback that reinstalled the adapter, the radio
            // comes back a moment later
            crate::bt_radios::switch_on_when_back(RADIO_BACK_WAIT);
        }
    };
    tracing::info!(
        "driver: assigning {} to {adapter} (now {} {} {})",
        target.name(),
        before.service,
        before.inf_name,
        before.version,
        adapter = model_of(instance_id)
    );
    tracing::debug!(
        "driver: previous driver {:?} ({}), section {}, class {} {}; INF {}",
        before.description,
        before.provider,
        before.inf_section,
        before.class_name,
        before.class_guid,
        crate::autostart::utf16_string(&target.inf)
    );

    // Step 2 (WinUSB only): the interface GUID, kept beside any GUIDs
    // already there. The own driver registers its interface itself.
    let guids_before = match method {
        BindingMethod::WinUsb => {
            Some(write_interface_guid(&set, &data).map_err(DriverError::win32("writing DeviceInterfaceGUIDs"))?)
        }
        BindingMethod::OwnDriver => None,
    };

    // Steps 3 and 4, on a thread: Windows may not return (INSTALL_LIMIT)
    tell(AssignStage::Installing);
    let (tx, rx) = std::sync::mpsc::channel();
    let job = InstallJob(set, data);
    std::thread::spawn(move || {
        let InstallJob(set, mut data) = job;
        let mut class_changed = false;
        let mut restarted = false;
        let mut result = install(&set, &mut data, &target, &mut class_changed);
        if let Ok(true) = result {
            // Windows could not stop the device to load the new driver
            // (issue #81: the core then fails with "failed to initialize
            // WinUSB (error 50)" until the adapter is replugged or Windows
            // restarts). Restart it as Device Manager does; only what still
            // needs a restart after that is reported
            restarted = true;
            result = Ok(restart_device(&set, &mut data));
        }
        let _ = tx.send((result, class_changed, restarted, InstallJob(set, data)));
    });
    let (result, class_changed, restarted, InstallJob(set, _)) = match rx.recv_timeout(INSTALL_LIMIT) {
        Ok(done) => done,
        Err(_) => {
            // The driver is on the device, but its old driver never
            // stopped: a port reset loads it, otherwise the next restart
            // of Windows
            tracing::warn!(
                "driver: installing {} on {adapter} did not finish in {INSTALL_LIMIT:?}; resetting the USB port",
                method_name(method),
                adapter = model_of(instance_id)
            );
            tell(AssignStage::ResettingPort);
            let replugged = replug(instance_id).filter(running);
            let reboot_required = replugged.is_none();
            let state = match replugged {
                Some(state) => state,
                None => driver_state(instance_id)?,
            };
            if reboot_required {
                tracing::warn!(
                    "driver: {adapter} now {} ({:?}), problem {:?}: restart needed",
                    state.driver.service,
                    state.kind,
                    state.problem_code,
                    adapter = model_of(instance_id)
                );
                radio_back_on();
            }
            let class_changed = !state.driver.class_guid.eq_ignore_ascii_case(&before.class_guid);
            hide_from_safe_removal(instance_id, true);
            return Ok(AssignOutcome {
                method,
                previous,
                already_bound: false,
                class_changed,
                reboot_required,
                state,
                disconnected,
                timed_out: true,
                repair_steps: vec![RepairStep::CyclePort],
            });
        }
    };
    tracing::debug!(
        "driver: install on {adapter}: {}, class changed {class_changed}",
        match &result {
            Ok(reboot) => format!("ok (reboot flag {reboot})"),
            Err(Failure::ModelNotFound(class)) => format!("no wanted model for class {class}"),
            Err(Failure::Win32(step, e)) =>
                format!("{step} failed: {e} (error {})", crate::usb_adapters::win32_code(e)),
        },
        adapter = model_of(instance_id)
    );
    match result {
        Ok(mut reboot_required) => {
            drop(set); // the port reset removes the device
            let mut repair_steps = if restarted { vec![RepairStep::Restart] } else { Vec::new() };
            if reboot_required {
                // Windows could not restart the device: the hub looks for
                // it again, then its port is reset, which a driver cannot
                // refuse. Each once; what still needs Windows restarted
                // after that is reported.
                tell(AssignStage::ResettingPort);
                let ladder = bring_up(instance_id, &[RepairStep::Reenumerate, RepairStep::CyclePort], running);
                repair_steps.extend(ladder.tried.iter().map(|t| t.0));
                reboot_required = ladder.fixed_by.is_none();
                if reboot_required {
                    radio_back_on();
                }
            }
            hide_from_safe_removal(instance_id, true);
            let state = driver_state(instance_id)?;
            tracing::info!(
                "driver: {adapter} is now on {} ({:?}){}",
                state.driver.service,
                state.kind,
                if reboot_required { ", restart needed" } else { "" },
                adapter = model_of(instance_id)
            );
            Ok(AssignOutcome {
                method,
                previous,
                already_bound: false,
                class_changed,
                reboot_required,
                state,
                disconnected,
                timed_out: false,
                repair_steps,
            })
        }
        Err(failure) => {
            drop(set); // release the device before putting it back
            let rollback = undo_assign(instance_id, &previous, class_changed, guids_before);
            radio_back_on();
            tracing::debug!("driver: rollback of {adapter}: {rollback:?}", adapter = model_of(instance_id));
            Err(match failure {
                Failure::ModelNotFound(class) => match method {
                    BindingMethod::WinUsb => DriverError::WinUsbModelNotFound { class, rollback },
                    BindingMethod::OwnDriver => DriverError::DriverModelNotFound { class, rollback },
                },
                Failure::Win32(step, source) => DriverError::Win32 { step, source, rollback },
            })
        }
    }
}

/// Puts a WinUSB device back on the driver Windows picks for it (see the
/// module documentation); `previous` from `assign_winusb` is compared with
/// the result. Needs administrator rights; never called from tests.
///
/// An adapter Zadig put on WinUSB is different: Zadig's generated INF stays
/// in the driver store and matches the adapter's hardware ID, which ranks
/// above Windows' Bluetooth driver (a compatible-ID match), so Windows picks
/// WinUSB again. The outcome then shows kind WinUsb; the package is removed
/// apart, on the user's word (`remove_generated_packages`, run first).
pub fn restore(instance_id: &str, previous: Option<&DriverRecord>) -> Result<RestoreOutcome, DriverError> {
    if !is_elevated() {
        return Err(DriverError::NotElevated);
    }
    require_usb(instance_id)?;
    let (set, data) = open(instance_id)?;
    let now = set.driver_info(&data);
    let kind_now = DriverKind::classify(&now.service, &now.class_name);
    if !kind_now.is_kikulink() {
        // Not ours to undo (also when the user already fixed it by hand, or
        // removing a generated WinUSB package gave it back): only what the
        // switch to WinUSB left on the device goes
        tracing::info!(
            "driver: {adapter} is not on WinUSB ({}); nothing to restore",
            now.service,
            adapter = model_of(instance_id)
        );
        drop(set);
        hide_from_safe_removal(instance_id, false);
        remove_interface_guid(instance_id);
        if take_radio_off_mark(instance_id) {
            crate::bt_radios::switch_on_when_back(RADIO_BACK_WAIT);
        }
        return Ok(RestoreOutcome {
            already_restored: true,
            own_package_removed: None,
            reboot_required: false,
            matches_previous: previous.map(|p| p.is_back(&now)),
            state: Some(driver_state(instance_id)?),
        });
    }
    tracing::info!(
        "driver: restoring {adapter} from {}",
        if kind_now == DriverKind::WinUsb { "WinUSB" } else { "KikuLink's driver" },
        adapter = model_of(instance_id)
    );
    // The own driver's package (its published oemNN.inf), removed from the
    // driver store at the end when no other device runs on it
    let own_package = (kind_now == DriverKind::OwnDriver).then(|| now.inf_name.clone());
    // A record that names a KikuLink driver as the one before is of no use
    // (the own driver only: WinUSB's goes the way it always went)
    let previous =
        previous.filter(|p| kind_now != DriverKind::OwnDriver || !DriverKind::classify(&p.service, "").is_kikulink());
    hide_from_safe_removal(instance_id, false);
    // Read before the restore: removing the device deletes its key
    let radio_was_switched_off = take_radio_off_mark(instance_id);
    tracing::debug!(
        "driver: now {} {} {} (class {}), record {:?}",
        now.service,
        now.inf_name,
        now.version,
        now.class_guid,
        previous
    );
    let started = Instant::now();
    let in_place = match previous.filter(|p| !p.inf_name.is_empty()) {
        Some(p) => reinstall_previous(set, data, p),
        None => {
            tracing::info!("driver: no record of the driver before; removing the device");
            InPlace::Failed(set, data)
        }
    };
    let (mut reboot_required, mut state) = match in_place {
        InPlace::Done(reboot) => {
            let state = wait_for_driver(instance_id);
            let recorded = state.as_ref().is_some_and(|s| {
                !s.kind.is_kikulink() && previous.is_some_and(|p| p.service.eq_ignore_ascii_case(&s.driver.service))
            });
            if recorded {
                remove_interface_guid(instance_id);
                tracing::info!("driver: put back in place in {} ms", started.elapsed().as_millis());
                // Read again: the state above still lists the GUID
                (reboot, driver_state(instance_id).ok().or(state))
            } else {
                tracing::warn!(
                    "driver: after the install {adapter} is on {:?}, not the recorded driver; removing the device",
                    state.as_ref().map(|s| s.driver.service.as_str()),
                    adapter = model_of(instance_id)
                );
                let (set, data) = open(instance_id)?;
                let reboot = uninstall_and_reenumerate(&set, &data, instance_id)?;
                drop(set);
                (reboot, wait_for_driver(instance_id))
            }
        }
        InPlace::Hung => {
            // As in assign_winusb: Windows finishes it at the next restart
            tracing::warn!(
                "driver: installing the previous driver did not finish in {INSTALL_LIMIT:?}: restart needed"
            );
            (true, driver_state(instance_id).ok())
        }
        InPlace::Failed(set, data) => {
            let reboot = uninstall_and_reenumerate(&set, &data, instance_id)?;
            drop(set);
            (reboot, wait_for_driver(instance_id))
        }
    };
    if reboot_required {
        tracing::info!("driver: Windows asks for a restart; resetting the USB port");
        if let Some(back) = replug(instance_id).filter(|s| !s.kind.is_kikulink() && s.problem_code.is_none()) {
            reboot_required = false;
            state = Some(back);
        }
    }
    let own_package_removed = own_package.map(|name| {
        let (removed, after) = remove_own_package(&name, instance_id);
        if let Some(s) = after {
            state = Some(s);
        }
        // Older ones an update had to leave (an unplugged adapter had them)
        remove_unused_own_packages(own_packages().into_iter().filter(|n| !n.eq_ignore_ascii_case(&name)), true);
        removed
    });
    if radio_was_switched_off {
        if reboot_required {
            tracing::info!("driver: Windows' Bluetooth was switched off for WinUSB; it stays off until the restart");
        } else {
            crate::bt_radios::switch_on_when_back(RADIO_BACK_WAIT);
        }
    }
    let matches_previous = match (previous, &state) {
        (Some(p), Some(s)) => Some(p.is_back(&s.driver)),
        _ => None,
    };
    if let (Some(p), Some(s)) = (previous, &state)
        && p.is_back(&s.driver)
        && p.version != s.driver.version
    {
        tracing::info!("driver: recorded version {}, Windows installed {}", p.version, s.driver.version);
    }
    if let Some(s) = &state {
        tracing::info!(
            "driver: {adapter} is now on {} {} {} (matches the record: {matches_previous:?})",
            s.driver.service,
            s.driver.inf_name,
            s.driver.version,
            adapter = model_of(instance_id)
        );
    } else {
        tracing::warn!("driver: {adapter} did not come back within {RESTORE_WAIT:?}", adapter = model_of(instance_id));
    }
    Ok(RestoreOutcome { already_restored: false, own_package_removed, reboot_required, state, matches_previous })
}

/// How putting the recorded driver back in place went
enum InPlace {
    /// Installed; whether Windows still asks for a restart
    Done(bool),
    /// DiInstallDevice did not return within INSTALL_LIMIT
    Hung,
    /// Not installed (the device is given back for the removal)
    Failed(DevInfoSet, SP_DEVINFO_DATA),
}

/// Installs the recorded driver on the running device, as `assign_winusb`
/// installs WinUSB (on a thread for the same reason: Windows may not return)
fn reinstall_previous(set: DevInfoSet, data: SP_DEVINFO_DATA, previous: &DriverRecord) -> InPlace {
    let inf = match inf_path(&previous.inf_name) {
        Ok(inf) => inf,
        Err(missing) => {
            tracing::info!("driver: the previous driver's INF is gone ({missing}); removing the device");
            return InPlace::Failed(set, data);
        }
    };
    let class = parse_guid(&previous.class_guid);
    wait_for_pending_installs();
    let record = previous.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let job = InstallJob(set, data);
    std::thread::spawn(move || {
        let InstallJob(set, mut data) = job;
        let mut result = install_previous(&set, &mut data, &inf, &record, class);
        if let Ok(true) = result {
            result = Ok(restart_device(&set, &mut data));
        }
        let _ = tx.send((result, InstallJob(set, data)));
    });
    match rx.recv_timeout(INSTALL_LIMIT) {
        Ok((Ok(reboot), _)) => InPlace::Done(reboot),
        Ok((Err(failure), InstallJob(set, data))) => {
            match failure {
                Failure::ModelNotFound(class) => tracing::info!(
                    "driver: {} offers no model of the record (class {class}); removing the device",
                    previous.inf_name
                ),
                Failure::Win32(step, e) => tracing::warn!(
                    "driver: putting {} back in place: {step} failed: {e} (error {}); removing the device",
                    previous.inf_name,
                    crate::usb_adapters::win32_code(&e)
                ),
            }
            InPlace::Failed(set, data)
        }
        Err(_) => InPlace::Hung,
    }
}

/// The class of the record first (the device is in winusb.inf's class now),
/// then its model from its INF
fn install_previous(
    set: &DevInfoSet,
    data: &mut SP_DEVINFO_DATA,
    inf: &[u16; 260],
    record: &DriverRecord,
    class: Option<GUID>,
) -> Result<bool, Failure> {
    if let Some(class) = class
        && data.ClassGuid != class
    {
        set_class(set, data, class)?;
    }
    let found = find_driver(set, data, inf, |section, description| is_recorded_model(record, section, description))?;
    let Some(mut driver) = found else {
        return Err(Failure::ModelNotFound(format_guid(&data.ClassGuid)));
    };
    install_selected(set, data, &mut driver, &record.inf_name)
}

/// Whether a model of the record's INF is the recorded driver: by install
/// section (Windows records it with its .NT decoration: `Composite.Dev.NT`
/// for the model section `Composite.Dev`), or by description in records
/// without one
fn is_recorded_model(record: &DriverRecord, section: &str, description: &str) -> bool {
    if record.inf_section.is_empty() {
        return !record.description.is_empty() && record.description == description;
    }
    let installed = record.inf_section.to_ascii_lowercase();
    let section = section.to_ascii_lowercase();
    !section.is_empty()
        && (installed == section || installed.strip_prefix(&section).is_some_and(|rest| rest.starts_with(".nt")))
}

/// Moves the device to another setup class (the class driver list holds
/// only drivers of the device's class)
fn set_class(set: &DevInfoSet, data: &mut SP_DEVINFO_DATA, class: GUID) -> Result<(), Failure> {
    tracing::info!("driver: changing the class from {} to {}", format_guid(&data.ClassGuid), format_guid(&class));
    // SAFETY: valid set and element; a list that does not exist is no error.
    let _ = unsafe { SetupDiDestroyDriverInfoList(set.0, Some(data), SPDIT_CLASSDRIVER) };
    let text: Vec<u16> = multi_sz(&[format_guid(&class)]);
    let bytes = u16_bytes(&text[..text.len() - 1]); // one string, one terminator
    // SAFETY: valid set and element; REG_SZ data with its terminator.
    unsafe { SetupDiSetDeviceRegistryPropertyW(set.0, data, SPDRP_CLASSGUID, Some(&bytes)) }
        .map_err(step("changing the device class"))?;
    tracing::debug!("driver: element class now {}", format_guid(&data.ClassGuid));
    Ok(())
}

/// `{...}` as `DriverInfo::class_guid` holds it
fn parse_guid(text: &str) -> Option<GUID> {
    let inner = text.trim().trim_start_matches('{').trim_end_matches('}');
    GUID::try_from(inner).ok()
}

/// As Zadig's library does before installing: lets installs Windows runs
/// already finish first
fn wait_for_pending_installs() {
    let start = Instant::now();
    // SAFETY: no pointers; waits at most the given time.
    let r = unsafe { CMP_WaitNoPendingInstallEvents(PENDING_INSTALL_WAIT_MS) };
    let ms = start.elapsed().as_millis();
    if r != 0 || ms >= 100 {
        tracing::info!("driver: waited {ms} ms for installs Windows was running (result {r})");
    }
}

/// After a restore in place: KikuLink's GUID out of DeviceInterfaceGUIDs
/// (the removal deletes the whole key; in place it would stay)
fn remove_interface_guid(instance_id: &str) {
    let Ok((set, data)) = open(instance_id) else { return };
    // SAFETY: valid set and element; the existing hardware key.
    let key = unsafe { SetupDiCreateDevRegKeyW(set.0, &data, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, None, PCWSTR::null()) };
    let Ok(key) = key else { return };
    let key = RegKey(key);
    let guids = match key.query(INTERFACE_GUIDS_VALUE) {
        Ok(Some((_, d))) => parse_multi_sz(&d),
        _ => return,
    };
    let rest: Vec<String> = guids.iter().filter(|g| !g.eq_ignore_ascii_case(INTERFACE_GUID)).cloned().collect();
    if rest.len() == guids.len() {
        return;
    }
    let r = if rest.is_empty() {
        key.delete_value(INTERFACE_GUIDS_VALUE).map(|_| ())
    } else {
        key.set(INTERFACE_GUIDS_VALUE, REG_MULTI_SZ, &multi_sz(&rest)).map(|_| ())
    };
    tracing::debug!("driver: KikuLink's {INTERFACE_GUIDS_VALUE} entry removed: {r:?}");
}

/// A REG_MULTI_SZ value: each string NUL-terminated, then one more NUL
pub fn multi_sz<S: AsRef<str>>(strings: &[S]) -> Vec<u16> {
    let mut out = Vec::new();
    for s in strings {
        out.extend(s.as_ref().encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

/// `a.b.c.d` from a driver version packed in 64 bits (SP_DRVINFO_DATA)
pub fn format_driver_version(v: u64) -> String {
    format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xFFFF, (v >> 16) & 0xFFFF, v & 0xFFFF)
}

enum Failure {
    ModelNotFound(String),
    Win32(&'static str, windows::core::Error),
}

fn step(name: &'static str) -> impl FnOnce(windows::core::Error) -> Failure {
    move |e| Failure::Win32(name, e)
}

/// Steps 3 and 4; returns whether Windows asks for a restart
fn install(
    set: &DevInfoSet,
    data: &mut SP_DEVINFO_DATA,
    target: &Target,
    class_changed: &mut bool,
) -> Result<bool, Failure> {
    let mut found = find_driver(set, data, &target.inf, target.wanted)?;
    if found.is_none() && data.ClassGuid != target.class {
        // The class driver list may hold only drivers of the device's own
        // class. Move the device to the INF's class first, as installing
        // it would; undone by the rollback if this fails.
        tracing::info!("driver: {} not offered for class {}", target.inf_name, format_guid(&data.ClassGuid));
        set_class(set, data, target.class)?;
        *class_changed = true;
        found = find_driver(set, data, &target.inf, target.wanted)?;
    }
    let Some(mut driver) = found else {
        return Err(Failure::ModelNotFound(format_guid(&data.ClassGuid)));
    };
    install_selected(set, data, &mut driver, &target.inf_name)
}

/// Selects `driver` from the element's class driver list and installs it;
/// returns whether Windows asks for a restart
fn install_selected(
    set: &DevInfoSet,
    data: &mut SP_DEVINFO_DATA,
    driver: &mut SP_DRVINFO_DATA_V2_W,
    inf_name: &str,
) -> Result<bool, Failure> {
    tracing::info!(
        "driver: selected \"{}\" {} from {inf_name}",
        crate::autostart::utf16_string(&driver.Description),
        format_driver_version(driver.DriverVersion)
    );
    // SAFETY: the driver came from this element's class driver list.
    unsafe { SetupDiSetSelectedDriverW(set.0, Some(data), Some(driver)) }.map_err(step("SetupDiSetSelectedDriver"))?;
    tracing::debug!("driver: driver selected; calling DiInstallDevice");
    let started = Instant::now();
    let mut reboot = BOOL(0);
    // SAFETY: valid set, element and its selected driver; no window (no
    // UI is shown with DIIDFLAG_NOFINISHINSTALLUI).
    unsafe { DiInstallDevice(None, set.0, data, Some(driver), DIIDFLAG_NOFINISHINSTALLUI, Some(&mut reboot)) }
        .map_err(step("DiInstallDevice"))?;
    tracing::info!("driver: installed in {} ms, reboot flag {}", started.elapsed().as_millis(), reboot.as_bool());
    Ok(reboot.as_bool())
}

/// Restarts the device (DIF_PROPERTYCHANGE / DICS_PROPCHANGE, as Device
/// Manager and devcon restart do) so that the driver just installed loads.
/// Returns whether Windows still needs a restart for it.
fn restart_device(set: &DevInfoSet, data: &mut SP_DEVINFO_DATA) -> bool {
    restart_device_ran(set, data).unwrap_or(true)
}

/// `restart_device`, None when Windows refused the restart
fn restart_device_ran(set: &DevInfoSet, data: &mut SP_DEVINFO_DATA) -> Option<bool> {
    tracing::debug!("driver: restarting the device (DIF_PROPERTYCHANGE)");
    if let Err(e) = property_change(set, data, DICS_PROPCHANGE) {
        tracing::warn!("driver: restarting the device failed: {e}");
        return None;
    }
    let mut install =
        SP_DEVINSTALL_PARAMS_W { cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32, ..Default::default() };
    // SAFETY: valid set and element; out structure with its size set.
    if let Err(e) = unsafe { SetupDiGetDeviceInstallParamsW(set.0, Some(data), &mut install) } {
        tracing::warn!("driver: reading the install parameters failed: {e}");
        return Some(true);
    }
    let still = (install.Flags & (DI_NEEDRESTART | DI_NEEDREBOOT)).0 != 0;
    tracing::debug!("driver: install flags after the restart 0x{:08X}", install.Flags.0);
    tracing::info!("driver: device restarted{}", if still { ", Windows still asks for a restart" } else { "" });
    Some(still)
}

/// DIF_PROPERTYCHANGE with `change` for the whole device (all hardware
/// profiles), as Device Manager does: DICS_PROPCHANGE restarts it,
/// DICS_ENABLE enables it
fn property_change(
    set: &DevInfoSet,
    data: &mut SP_DEVINFO_DATA,
    change: SETUP_DI_STATE_CHANGE,
) -> windows::core::Result<()> {
    let params = SP_PROPCHANGE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_PROPERTYCHANGE,
        },
        StateChange: change,
        Scope: DICS_FLAG_GLOBAL,
        HwProfile: 0,
    };
    // SAFETY: valid set and element; the header starts the parameters,
    // which are passed with their full size.
    unsafe {
        SetupDiSetClassInstallParamsW(
            set.0,
            Some(data),
            Some(&params.ClassInstallHeader),
            size_of::<SP_PROPCHANGE_PARAMS>() as u32,
        )
    }?;
    // SAFETY: valid set and element with its class install parameters.
    unsafe { SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, set.0, Some(data)) }
}

/// How long a repair step waits for the device to run before the next
const SETTLE_WAIT: Duration = Duration::from_secs(5);

/// What `repair` did
#[derive(Debug, Clone)]
pub struct RepairOutcome {
    /// The steps run and the one that helped
    pub ladder: LadderOutcome,
    /// The device afterwards
    pub state: DriverState,
}

/// Brings up a device that does not run (or whose new driver is not in
/// effect yet) without a restart of Windows: the steps of `goal` in order,
/// each once, until it runs (see `device_health::RepairGoal`). None of the
/// steps changes the driver, so a repair that does not help leaves the
/// device as it was. Needs administrator rights; changes a real device, so
/// it is never called from tests.
pub fn repair(instance_id: &str, goal: RepairGoal) -> Result<RepairOutcome, DriverError> {
    if !is_elevated() {
        return Err(DriverError::NotElevated);
    }
    require_usb(instance_id)?;
    if locate(instance_id).is_none() {
        return Err(DriverError::DeviceNotFound(instance_id.to_string()));
    }
    let before = driver_state(instance_id)?;
    tracing::info!(
        "driver: repair ({goal:?}) of a device on {} ({:?}), problem {:?}, restart pending {}",
        before.driver.service,
        before.kind,
        before.status.problem,
        before.status.need_restart
    );
    let ladder = if !goal.needed(&before.status) {
        tracing::info!("driver: the device runs already; nothing to repair");
        LadderOutcome::default()
    } else {
        bring_up(instance_id, goal.steps(), |s| s.status.working())
    };
    Ok(RepairOutcome { ladder, state: driver_state(instance_id)? })
}

/// What `move_to_device` did
#[derive(Debug, Clone)]
pub struct MoveOutcome {
    /// The function is back on the driver Windows picks for it (false:
    /// Windows put WinUSB on it again, from a driver package of its own)
    pub function_restored: bool,
    /// Assigning WinUSB to the device itself
    pub assign: AssignOutcome,
}

/// WinUSB on one function of a composite device (`function_id`, a child of
/// `instance_id`) moved to the device itself, which KikuLink opens (issue
/// #674): the function goes back to the driver Windows picks, then the
/// device gets WinUSB as by `assign_winusb` (with its rollback). A failure
/// in the second step leaves the function on Windows' driver, as Windows
/// set the adapter up. Needs administrator rights; never called from tests.
pub fn move_to_device(instance_id: &str, function_id: &str) -> Result<MoveOutcome, DriverError> {
    move_to_device_by(instance_id, function_id, BindingMethod::WinUsb, None)
}

/// `move_to_device` with the device bound by `method` (`package` as for
/// `assign`); a function on either method goes back to Windows first
pub fn move_to_device_by(
    instance_id: &str,
    function_id: &str,
    method: BindingMethod,
    package: Option<&std::path::Path>,
) -> Result<MoveOutcome, DriverError> {
    if !is_elevated() {
        return Err(DriverError::NotElevated);
    }
    require_usb(instance_id)?;
    require_usb(function_id)?;
    let device = locate(instance_id).ok_or_else(|| DriverError::DeviceNotFound(instance_id.to_string()))?;
    let function = locate(function_id).ok_or_else(|| DriverError::DeviceNotFound(function_id.to_string()))?;
    // Only a function of this very device
    if parent_of(function) != Some(device) {
        tracing::warn!("driver: the function to move is not one of the device's");
        return Err(DriverError::DeviceNotFound(function_id.to_string()));
    }
    let now = driver_state(function_id)?;
    let function_restored = if now.kind.is_kikulink() {
        tracing::info!("driver: giving the function on WinUSB back to Windows before the device gets WinUSB");
        let back = restore(function_id, None)?;
        let restored = back.state.as_ref().is_some_and(|s| !s.kind.is_kikulink());
        tracing::info!(
            "driver: the function is now on {:?}",
            back.state.as_ref().map(|s| s.driver.service.as_str()).unwrap_or("-")
        );
        restored
    } else {
        true
    };
    let assign = assign(instance_id, method, package)?;
    Ok(MoveOutcome { function_restored, assign })
}

/// A driver package a tool generated for an adapter
/// (generated_package), checked for removal
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedPackage {
    /// Its name in %SystemRoot%\INF ("oem14.inf")
    pub name: String,
    pub generated: Generated,
    /// The adapter or one of its functions runs on it now
    pub bound: bool,
}

/// What `remove_generated_packages` did with one package
#[derive(Debug, Clone)]
pub struct PackageRemoval {
    pub package: CheckedPackage,
    /// It left the driver store
    pub removed: bool,
    /// Windows' error code when it refused
    pub win32: Option<u32>,
}

/// What `remove_generated_packages` did
#[derive(Debug, Clone)]
pub struct RemovalOutcome {
    pub packages: Vec<PackageRemoval>,
    pub reboot_required: bool,
    /// The adapter afterwards; None if it did not come back in time
    pub state: Option<DriverState>,
}

/// The present devices that run on the installed INF `name`, each with
/// whether it is the adapter `instance_id` or one of its functions.
/// Read-only; no administrator rights needed.
pub fn inf_users(name: &str, instance_id: &str) -> Vec<InfUser> {
    let adapter = locate(instance_id);
    present_devices_on_inf(name)
        .into_iter()
        .map(|devinst| InfUser { adapter: adapter.is_some_and(|a| devinst == a || parent_of(devinst) == Some(a)) })
        .collect()
}

/// [`inf_users`] of several INFs with one pass over the present devices:
/// each name (as given) with its users
pub fn inf_users_of(names: &[String], instance_id: &str) -> Vec<(String, Vec<InfUser>)> {
    if names.is_empty() {
        return Vec::new();
    }
    let adapter = locate(instance_id);
    let on: Vec<(u32, String)> = devices_with_infs(true);
    names
        .iter()
        .map(|name| {
            let users = on
                .iter()
                .filter(|(_, inf)| inf.eq_ignore_ascii_case(name))
                .map(|(devinst, _)| InfUser {
                    adapter: adapter.is_some_and(|a| *devinst == a || parent_of(*devinst) == Some(a)),
                })
                .collect();
            (name.clone(), users)
        })
        .collect()
}

/// The devinsts of the present devices whose driver is the INF `name`
fn present_devices_on_inf(name: &str) -> Vec<u32> {
    devices_with_infs(true).into_iter().filter(|(_, inf)| inf.eq_ignore_ascii_case(name)).map(|(d, _)| d).collect()
}

/// Every device with the INF its driver came from: the `present` ones, or
/// also the unplugged ones Windows remembers
fn devices_with_infs(present: bool) -> Vec<(u32, String)> {
    let flags = if present { DIGCF_ALLCLASSES | DIGCF_PRESENT } else { DIGCF_ALLCLASSES };
    // SAFETY: no class or enumerator, flags as documented; no window.
    let set = match unsafe { SetupDiGetClassDevsW(None, PCWSTR::null(), None, flags) } {
        Ok(set) => DevInfoSet(set),
        Err(e) => {
            tracing::debug!("driver: listing the devices failed: {e}");
            return Vec::new();
        }
    };
    let mut found = Vec::new();
    for index in 0.. {
        let mut data = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        // SAFETY: valid set; out structure with its size set.
        if unsafe { SetupDiEnumDeviceInfo(set.0, index, &mut data) }.is_err() {
            break;
        }
        if let Some(inf) = set.property_string(&data, &DEVPKEY_Device_DriverInfPath) {
            found.push((data.DevInst, inf));
        }
    }
    found
}

/// The installed INF `name` (%SystemRoot%\INF), parsed; None without one
fn installed_inf(name: &str) -> Option<crate::inf::Inf> {
    let path = inf_path(name).ok()?;
    let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    let data = std::fs::read(String::from_utf16_lossy(&path[..end])).ok()?;
    Some(crate::inf::Inf::parse(&crate::inf::text(&data)))
}

/// Checks each of `names` as generated_package::check_removal does, from
/// the INF on disk and the devices that run on it now, whatever the caller
/// says they are: the first refusal ends it, before anything changed.
/// Read-only.
pub fn check_generated_packages(instance_id: &str, names: &[String]) -> Result<Vec<CheckedPackage>, DriverError> {
    require_usb(instance_id)?;
    let (vid, pid) =
        crate::usb_adapters::parse_vid_pid(instance_id).ok_or_else(|| DriverError::NotUsb(instance_id.to_string()))?;
    let mut checked: Vec<CheckedPackage> = Vec::new();
    for name in names {
        if checked.iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
            continue;
        }
        // A name that is no installed third-party INF never reaches the disk
        let (inf, users) = if generated_package::published_name(name) {
            (installed_inf(name), inf_users(name, instance_id))
        } else {
            (None, Vec::new())
        };
        match generated_package::check_removal(name, inf.as_ref(), vid, pid, &users) {
            Ok(generated) => checked.push(CheckedPackage {
                name: name.to_ascii_lowercase(),
                generated,
                bound: users.iter().any(|u| u.adapter),
            }),
            Err(reason) => {
                tracing::warn!(
                    "driver: driver package {name} refused for {vid:04X}:{pid:04X}: {} ({} present device(s) on it)",
                    reason.as_str(),
                    users.len()
                );
                return Err(DriverError::PackageRefused { name: name.clone(), reason });
            }
        }
    }
    Ok(checked)
}

/// Removes the driver packages `names` that a tool generated for the
/// adapter `instance_id` (Zadig's WinUSB package, generated_package): each
/// checked first (`check_generated_packages`; none is removed when one is
/// refused), then taken out of the driver store with DiUninstallDriver,
/// which also reinstalls the devices that ran on it with the best driver
/// left (the check made sure those are the adapter and its functions
/// only). The adapter's hub is enumerated again afterwards. Never a
/// forced removal, never Windows' own INFs. Needs administrator rights;
/// changes the driver store, so it is never called from tests.
pub fn remove_generated_packages(instance_id: &str, names: &[String]) -> Result<RemovalOutcome, DriverError> {
    if !is_elevated() {
        return Err(DriverError::NotElevated);
    }
    require_usb(instance_id)?;
    let Some(device) = locate(instance_id) else {
        return Err(DriverError::DeviceNotFound(instance_id.to_string()));
    };
    let checked = check_generated_packages(instance_id, names)?;
    let hub = parent_of(device);
    wait_for_pending_installs();
    let mut reboot_required = false;
    let mut packages = Vec::new();
    for package in checked {
        let g = &package.generated;
        let what = format!(
            "{} ({} {} for {:04X}:{:04X}{}, {})",
            package.name,
            g.provider,
            g.service.as_str(),
            g.vid,
            g.pid,
            g.interface.map(|i| format!("&MI_{i:02X}")).unwrap_or_default(),
            if package.bound { "in use by the adapter" } else { "not in use" }
        );
        let path = match inf_path(&package.name) {
            Ok(p) => p,
            Err(_) => {
                tracing::info!("driver: driver package {what} is gone already");
                packages.push(PackageRemoval { package, removed: true, win32: None });
                continue;
            }
        };
        let started = Instant::now();
        let mut reboot = BOOL(0);
        // SAFETY: NUL-terminated full path of an installed INF; no window.
        // Flags 0: the package leaves the driver store, its devices are
        // installed again with the best driver left.
        let r =
            unsafe { DiUninstallDriverW(None, PCWSTR(path.as_ptr()), DIUNINSTALLDRIVER_FLAGS(0), Some(&mut reboot)) };
        match r {
            Ok(()) => {
                reboot_required |= reboot.as_bool();
                tracing::info!(
                    "driver: driver package {what} removed in {} ms, reboot flag {}",
                    started.elapsed().as_millis(),
                    reboot.as_bool()
                );
                packages.push(PackageRemoval { package, removed: true, win32: None });
            }
            Err(e) => {
                let code = crate::usb_adapters::win32_code(&e);
                tracing::warn!("driver: removing driver package {what} failed: {e} (error {code})");
                packages.push(PackageRemoval { package, removed: false, win32: Some(code) });
            }
        }
    }
    let rebound = packages.iter().any(|p| p.removed && p.package.bound);
    if packages.iter().any(|p| p.removed) && !hub.is_some_and(reenumerate) && !rescan_devices(false) {
        tracing::warn!("driver: re-enumerating devices failed; replugging the adapter brings it back");
    }
    let state = if rebound { wait_for_driver(instance_id) } else { driver_state(instance_id).ok() };
    if rebound && let Some(s) = &state {
        tracing::info!("driver: the adapter is now on {} ({:?})", s.driver.service, s.kind);
    }
    Ok(RemovalOutcome { packages, reboot_required, state })
}

/// After restoring an adapter from the own driver: its package `name`
/// (the published oemNN.inf) leaves the driver store when no present device
/// but this adapter and its functions runs on it, so that Windows never
/// ranks it above its own driver again. DiUninstallDriver installs the
/// adapter anew with the best driver left if it is still on the package
/// (Windows picked it again). Whether it went, and the adapter's state
/// when that changed it.
fn remove_own_package(name: &str, instance_id: &str) -> (bool, Option<DriverState>) {
    if !generated_package::published_name(name) {
        tracing::info!("driver: KikuLink's driver package has no published name ({name:?}); it stays");
        return (false, None);
    }
    let others = inf_users(name, instance_id).iter().filter(|u| !u.adapter).count();
    if others > 0 {
        tracing::info!("driver: KikuLink's driver package stays: {others} other device(s) run on it");
        return (false, None);
    }
    let Ok(path) = inf_path(name) else {
        tracing::info!("driver: KikuLink's driver package is gone already");
        return (true, None);
    };
    let still_on = driver_state(instance_id).is_ok_and(|s| s.kind == DriverKind::OwnDriver);
    tracing::debug!("driver: removing KikuLink's driver package (adapter still on it {still_on})");
    if !uninstall_own_package(&path) {
        return (false, None);
    }
    (true, still_on.then(|| wait_for_driver(instance_id)).flatten())
}

/// Takes the package with the installed INF `path` out of the driver store
fn uninstall_own_package(path: &[u16; 260]) -> bool {
    wait_for_pending_installs();
    let mut reboot = BOOL(0);
    // SAFETY: NUL-terminated full path of an installed INF; no window.
    // Flags 0: never forced.
    let r = unsafe { DiUninstallDriverW(None, PCWSTR(path.as_ptr()), DIUNINSTALLDRIVER_FLAGS(0), Some(&mut reboot)) };
    match r {
        Ok(()) => {
            tracing::info!("driver: KikuLink's driver package removed (reboot flag {})", reboot.as_bool());
            true
        }
        Err(e) => {
            tracing::warn!(
                "driver: removing KikuLink's driver package failed: {e} (error {})",
                crate::usb_adapters::win32_code(&e)
            );
            false
        }
    }
}

/// The published names (oemNN.inf) of every installed package of
/// KikuLink's own driver, any version. Read-only.
fn own_packages() -> Vec<String> {
    published_packages(driver_info::version::is_own_package)
}

/// Whether the driver store has a package for `hardware_id`, of any
/// version. Without administrator rights; read-only.
pub fn package_installed(hardware_id: &str) -> bool {
    !published_packages(|inf| inf.hardware_ids().iter().any(|id| id.eq_ignore_ascii_case(hardware_id))).is_empty()
}

/// The published names of the installed packages whose INF `is_wanted`
fn published_packages(is_wanted: impl Fn(&crate::inf::Inf) -> bool) -> Vec<String> {
    let Some(entries) = windows_dir().and_then(|d| std::fs::read_dir(format!(r"{d}\INF")).ok()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| generated_package::published_name(name))
        .filter(|name| installed_inf(name).is_some_and(|inf| is_wanted(&inf)))
        .collect()
}

/// Removes those of the own driver's packages `names` that no device runs
/// on; how many went. `present_only`: an unplugged adapter does not keep
/// its package (a restore). Otherwise it does: its driver would be missing
/// when it is plugged in again.
fn remove_unused_own_packages(names: impl IntoIterator<Item = String>, present_only: bool) -> usize {
    let names: Vec<String> = names.into_iter().collect();
    if names.is_empty() {
        return 0;
    }
    let on = devices_with_infs(present_only);
    let mut removed = 0;
    for name in names {
        let users = on.iter().filter(|(_, inf)| inf.eq_ignore_ascii_case(&name)).count();
        if users > 0 {
            tracing::info!("driver: another KikuLink driver package stays: {users} device(s) use it");
        } else if inf_path(&name).is_ok_and(|path| uninstall_own_package(&path)) {
            removed += 1;
        }
    }
    removed
}

/// What `update_own_driver` did
#[derive(Debug, Clone)]
pub struct UpdateOutcome {
    /// The package is not newer than the installed driver; nothing was
    /// changed
    pub already_current: bool,
    /// The device has the package's version now
    pub updated: bool,
    pub reboot_required: bool,
    /// Older packages taken out of the driver store
    pub packages_removed: usize,
    pub before: Option<DriverVer>,
    pub shipped: DriverVer,
    /// The driver now
    pub state: DriverState,
}

/// Puts a device on the own driver onto the newer `package` (the INF
/// beside the helper), then removes the packages this replaced from the
/// driver store unless another device has them, plugged in or not. The
/// device stays on the own driver whatever happens: a failed install puts
/// the old package back. Needs administrator rights; changes the driver of
/// a real device, so it is never called from tests.
pub fn update_own_driver(instance_id: &str, package: Option<&std::path::Path>) -> Result<UpdateOutcome, DriverError> {
    if !is_elevated() {
        return Err(DriverError::NotElevated);
    }
    require_usb(instance_id)?;
    let (set, data) = open(instance_id)?;
    if locate(instance_id).is_none() {
        return Err(DriverError::DeviceNotFound(instance_id.to_string()));
    }
    let now = set.driver_info(&data);
    if DriverKind::classify(&now.service, &now.class_name) != DriverKind::OwnDriver {
        return Err(DriverError::NotOnOwnDriver);
    }
    let target = target(BindingMethod::OwnDriver, package)?;
    let shipped = package
        .and_then(package_version)
        .ok_or_else(|| DriverError::DriverPackageMissing("no DriverVer in the package".into()))?;
    let before = DriverVer::of_device(&now);
    if !is_update(Some(shipped), before) {
        tracing::info!("driver: the package ({shipped}) is not newer than the installed driver; nothing to update");
        return Ok(UpdateOutcome {
            already_current: true,
            updated: false,
            reboot_required: false,
            packages_removed: 0,
            before,
            shipped,
            state: driver_state(instance_id)?,
        });
    }
    tracing::info!(
        "driver: updating KikuLink's driver from {} to {shipped}",
        before.map(|v| v.to_string()).unwrap_or_default()
    );
    let previous = DriverRecord::from_info(&now);
    let packages_before = own_packages();
    wait_for_pending_installs();

    // On a thread, as in `assign`: Windows may not return (INSTALL_LIMIT)
    let (tx, rx) = std::sync::mpsc::channel();
    let job = InstallJob(set, data);
    std::thread::spawn(move || {
        let InstallJob(set, mut data) = job;
        let mut class_changed = false;
        let mut result = install(&set, &mut data, &target, &mut class_changed);
        if let Ok(true) = result {
            result = Ok(restart_device(&set, &mut data));
        }
        drop(set); // the port reset removes the device
        let _ = tx.send(result);
    });
    let mut reboot_required = match rx.recv_timeout(INSTALL_LIMIT) {
        Ok(Ok(reboot)) => reboot,
        Ok(Err(failure)) => {
            let rollback = undo_update(instance_id, &previous);
            // The package may be in the driver store already
            let new = own_packages().into_iter().filter(|n| !packages_before.contains(n));
            remove_unused_own_packages(new, false);
            tracing::warn!("driver: the update failed; the old driver: {}", rollback.as_str());
            return Err(match failure {
                Failure::ModelNotFound(class) => DriverError::DriverModelNotFound { class, rollback },
                Failure::Win32(step, source) => DriverError::Win32 { step, source, rollback },
            });
        }
        Err(_) => {
            tracing::warn!("driver: the update did not finish in {INSTALL_LIMIT:?}");
            true
        }
    };
    if reboot_required {
        let steps = [RepairStep::Reenumerate, RepairStep::CyclePort];
        reboot_required = bring_up(instance_id, &steps, running_on_own_driver).fixed_by.is_none();
    }
    hide_from_safe_removal(instance_id, true);
    let state = driver_state(instance_id)?;
    let updated = state.kind == DriverKind::OwnDriver && DriverVer::of_device(&state.driver) == Some(shipped);
    // While a restart is pending, Windows may still run the old one
    let packages_removed = if updated && !reboot_required {
        let old = own_packages().into_iter().filter(|n| !n.eq_ignore_ascii_case(&state.driver.inf_name));
        remove_unused_own_packages(old, false)
    } else {
        0
    };
    tracing::info!(
        "driver: KikuLink's driver updated {updated}, restart needed {reboot_required}, {packages_removed} old package(s) removed"
    );
    Ok(UpdateOutcome { already_current: false, updated, reboot_required, packages_removed, before, shipped, state })
}

/// After a failed update: the driver before runs still, or is put back
fn undo_update(instance_id: &str, previous: &DriverRecord) -> Rollback {
    let back = |s: &DriverState| previous.matches(&s.driver) && running_on_own_driver(s);
    if driver_state(instance_id).is_ok_and(|s| back(&s)) {
        return Rollback::NotNeeded;
    }
    let Ok((set, data)) = open(instance_id) else { return Rollback::Failed };
    match reinstall_previous(set, data, previous) {
        InPlace::Done(_) if wait_for_driver(instance_id).is_some_and(|s| back(&s)) => Rollback::Restored,
        _ => Rollback::Failed,
    }
}

/// The date and version of the package with the INF at `path`; None when
/// it is not there or not stamped
fn package_version(path: &std::path::Path) -> Option<DriverVer> {
    let data = std::fs::read(path).ok()?;
    DriverVer::of_inf(&crate::inf::Inf::parse(&crate::inf::text(&data)))
}

/// Runs the repair `steps` on a present device until `fixed` says the
/// state is right (device_health::run_ladder: each step once)
fn bring_up(instance_id: &str, steps: &[RepairStep], fixed: fn(&DriverState) -> bool) -> LadderOutcome {
    let outcome = run_ladder(
        steps,
        |step| run_step(instance_id, step, fixed),
        || driver_state(instance_id).is_ok_and(|s| fixed(&s)),
    );
    tracing::info!(
        "driver: repair steps [{}], fixed by {:?}",
        outcome
            .tried
            .iter()
            .map(|(s, ran)| format!("{}{}", s.as_str(), if *ran { "" } else { " (refused)" }))
            .collect::<Vec<_>>()
            .join(", "),
        outcome.fixed_by.map(RepairStep::as_str)
    );
    outcome
}

/// One repair step; false when Windows refused it. Waits up to SETTLE_WAIT
/// for the device to come up after it.
fn run_step(instance_id: &str, step: RepairStep, fixed: fn(&DriverState) -> bool) -> bool {
    let started = Instant::now();
    let ran = match step {
        RepairStep::Enable => open(instance_id).is_ok_and(|(set, mut data)| {
            property_change(&set, &mut data, DICS_ENABLE)
                .inspect_err(|e| tracing::warn!("driver: enabling the device failed: {e}"))
                .is_ok()
        }),
        RepairStep::Restart => {
            open(instance_id).ok().and_then(|(set, mut data)| restart_device_ran(&set, &mut data)).is_some()
        }
        // Retry the installation of the device's subtree: completes an
        // install that waits for a restart where Windows can
        RepairStep::Reenumerate => locate(instance_id)
            .is_some_and(|d| reenumerate_with(d, CM_REENUMERATE_ASYNCHRONOUS | CM_REENUMERATE_RETRY_INSTALLATION)),
        // Waits for the device itself
        RepairStep::CyclePort => replug(instance_id).is_some(),
    };
    if ran && step != RepairStep::CyclePort {
        let wait = Instant::now();
        while wait.elapsed() < SETTLE_WAIT && !driver_state(instance_id).is_ok_and(|s| fixed(&s)) {
            std::thread::sleep(RESTORE_POLL);
        }
    }
    tracing::info!(
        "driver: repair step {} {} after {} ms",
        step.as_str(),
        if ran { "done" } else { "refused" },
        started.elapsed().as_millis()
    );
    ran
}

/// The parent device node (a USB device's hub, a function's device)
fn is_winusb_model(section: &str, _description: &str) -> bool {
    section.eq_ignore_ascii_case(WINUSB_SECTION)
}

/// Step 3: the class driver list from one INF alone (winusb.inf, or the
/// recorded driver's INF for a restore); the first model `wanted` takes by
/// its install section and description
fn find_driver(
    set: &DevInfoSet,
    data: &mut SP_DEVINFO_DATA,
    inf: &[u16; 260],
    wanted: impl Fn(&str, &str) -> bool,
) -> Result<Option<SP_DRVINFO_DATA_V2_W>, Failure> {
    let mut params =
        SP_DEVINSTALL_PARAMS_W { cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32, ..Default::default() };
    // SAFETY: valid set and element; out structure with its size set.
    unsafe { SetupDiGetDeviceInstallParamsW(set.0, Some(data), &mut params) }
        .map_err(step("SetupDiGetDeviceInstallParams"))?;
    params.Flags |= DI_ENUMSINGLEINF;
    // winusb.inf's models are not ExcludeFromSelect today; harmless if so
    params.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
    params.DriverPath = *inf;
    // SAFETY: as above, with the structure filled in.
    unsafe { SetupDiSetDeviceInstallParamsW(set.0, Some(data), &params) }
        .map_err(step("SetupDiSetDeviceInstallParams"))?;
    tracing::debug!(
        "driver: building the driver list from {} for class {} (flags 0x{:08X}, ex 0x{:08X})",
        crate::autostart::utf16_string(inf),
        format_guid(&data.ClassGuid),
        params.Flags.0,
        params.FlagsEx.0
    );
    // SAFETY: valid set and element.
    unsafe { SetupDiBuildDriverInfoList(set.0, Some(data), SPDIT_CLASSDRIVER) }
        .map_err(step("SetupDiBuildDriverInfoList"))?;
    for index in 0.. {
        let mut driver =
            SP_DRVINFO_DATA_V2_W { cbSize: size_of::<SP_DRVINFO_DATA_V2_W>() as u32, ..Default::default() };
        // SAFETY: valid set and element; out structure with its size set.
        if let Err(e) = unsafe { SetupDiEnumDriverInfoW(set.0, Some(data), SPDIT_CLASSDRIVER, index, &mut driver) } {
            if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() {
                break;
            }
            return Err(Failure::Win32("SetupDiEnumDriverInfo", e));
        }
        let section = driver_section(set, data, &driver).unwrap_or_default();
        let description = crate::autostart::utf16_string(&driver.Description);
        tracing::debug!("driver: the INF offers \"{description}\" (section {section:?})");
        if wanted(&section, &description) {
            return Ok(Some(driver));
        }
    }
    tracing::debug!("driver: no wanted model in the list for class {}", format_guid(&data.ClassGuid));
    Ok(None)
}

/// Install section name of a driver in the list
fn driver_section(set: &DevInfoSet, data: &SP_DEVINFO_DATA, driver: &SP_DRVINFO_DATA_V2_W) -> Option<String> {
    let mut size = 0u32;
    // SAFETY: size query without a buffer.
    let _ = unsafe { SetupDiGetDriverInfoDetailW(set.0, Some(data), driver, None, 0, Some(&mut size)) };
    let size = (size as usize).max(size_of::<SP_DRVINFO_DETAIL_DATA_W>());
    // u64 units keep the structure aligned
    let mut buf = vec![0u64; size.div_ceil(8)];
    let detail = buf.as_mut_ptr().cast::<SP_DRVINFO_DETAIL_DATA_W>();
    // SAFETY: the buffer holds `size` bytes, aligned; cbSize is the fixed
    // structure size, as the API requires.
    unsafe { (*detail).cbSize = size_of::<SP_DRVINFO_DETAIL_DATA_W>() as u32 };
    // SAFETY: buffer of `size` bytes.
    unsafe { SetupDiGetDriverInfoDetailW(set.0, Some(data), driver, Some(detail), size as u32, None) }.ok()?;
    // SAFETY: filled in by the call above.
    Some(crate::autostart::utf16_string(unsafe { &(*detail).SectionName }))
}

/// Adds INTERFACE_GUID to DeviceInterfaceGUIDs in the hardware key
/// (Device Parameters); returns the value as it was, None if absent
fn write_interface_guid(set: &DevInfoSet, data: &SP_DEVINFO_DATA) -> windows::core::Result<Option<Vec<u16>>> {
    // SAFETY: valid set and element; the hardware key of the device
    // (created if missing), no INF section to run.
    let key = RegKey(unsafe {
        SetupDiCreateDevRegKeyW(set.0, data, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, None, PCWSTR::null())
    }?);
    let before = key.query(INTERFACE_GUIDS_VALUE)?.map(|(_, d)| d);
    let mut guids = before.as_deref().map(parse_multi_sz).unwrap_or_default();
    if !guids.iter().any(|g| g.eq_ignore_ascii_case(INTERFACE_GUID)) {
        guids.push(INTERFACE_GUID.to_string());
        key.set(INTERFACE_GUIDS_VALUE, REG_MULTI_SZ, &multi_sz(&guids))?;
        tracing::debug!("driver: {INTERFACE_GUIDS_VALUE} written: {guids:?}");
    } else {
        tracing::debug!("driver: {INTERFACE_GUIDS_VALUE} has KikuLink's GUID already: {guids:?}");
    }
    Ok(before)
}

fn read_interface_guids(set: &DevInfoSet, data: &SP_DEVINFO_DATA) -> Vec<String> {
    // SAFETY: valid set and element; read access only. Fails (nothing to
    // read) when the device has no hardware key.
    let Ok(key) = (unsafe { SetupDiOpenDevRegKey(set.0, data, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, KEY_READ.0) }) else {
        return Vec::new();
    };
    let key = RegKey(key);
    match key.query(INTERFACE_GUIDS_VALUE) {
        Ok(Some((ty, d))) if ty == REG_MULTI_SZ => parse_multi_sz(&d),
        Ok(Some((_, d))) => vec![crate::autostart::utf16_string(&d)], // REG_SZ written by hand
        _ => Vec::new(),
    }
}

/// After a failed assignment: if the driver is still the one from before
/// (nothing but the interface GUID changed), put the GUID value back as it
/// was; otherwise uninstall and re-enumerate as `restore` does
fn undo_assign(
    instance_id: &str,
    previous: &DriverRecord,
    class_changed: bool,
    guids_before: Option<Option<Vec<u16>>>,
) -> Rollback {
    let (set, data) = match open(instance_id) {
        Ok(o) => o,
        Err(e) => {
            tracing::debug!("driver: undo: cannot open {adapter}: {e}", adapter = model_of(instance_id));
            return Rollback::Failed;
        }
    };
    let now = set.driver_info(&data);
    tracing::debug!(
        "driver: undo: now {} {} {}, class changed {class_changed}, same driver as before {}",
        now.service,
        now.inf_name,
        now.version,
        previous.matches(&now)
    );
    if !class_changed && previous.matches(&now) {
        // The own driver's assignment wrote no interface GUID
        let Some(guids_before) = guids_before else { return Rollback::NotNeeded };
        // SAFETY: valid set and element; the existing hardware key.
        let key =
            unsafe { SetupDiCreateDevRegKeyW(set.0, &data, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, None, PCWSTR::null()) };
        match key {
            Ok(key) => {
                let key = RegKey(key);
                let had = guids_before.is_some();
                let r = match guids_before {
                    Some(d) => key.set(INTERFACE_GUIDS_VALUE, REG_MULTI_SZ, &d).map(|_| true),
                    None => key.delete_value(INTERFACE_GUIDS_VALUE),
                };
                tracing::debug!(
                    "driver: undo: {INTERFACE_GUIDS_VALUE} {}: {r:?}",
                    if had { "put back" } else { "removed" }
                );
            }
            Err(e) => tracing::debug!("driver: undo: cannot open the device key: {e}"),
        }
        return Rollback::NotNeeded;
    }
    tracing::warn!("driver: assignment failed half way; putting {adapter} back", adapter = model_of(instance_id));
    match uninstall_and_reenumerate(&set, &data, instance_id) {
        Ok(_) => {
            drop(set);
            if wait_for_driver(instance_id).is_some() { Rollback::Restored } else { Rollback::Failed }
        }
        Err(e) => {
            tracing::error!("driver: putting {adapter} back failed: {e}", adapter = model_of(instance_id));
            Rollback::Failed
        }
    }
}

/// Removes the device and lets Windows find it again; returns whether a
/// restart is needed
fn uninstall_and_reenumerate(set: &DevInfoSet, data: &SP_DEVINFO_DATA, instance_id: &str) -> Result<bool, DriverError> {
    // The parent (the hub port) must be found before the device is gone
    let devnode = locate(instance_id);
    let parent = devnode.and_then(parent_of);
    tracing::debug!("driver: uninstalling {adapter} (parent devnode {parent:?})", adapter = model_of(instance_id));
    if let Some(devnode) = devnode {
        stop_device(devnode);
    }
    let mut reboot = BOOL(0);
    let start = Instant::now();
    // SAFETY: valid set and element; no window, default flags (the driver
    // package stays in the driver store).
    unsafe { DiUninstallDevice(HWND::default(), set.0, data, 0, Some(&mut reboot)) }
        .map_err(DriverError::win32("DiUninstallDevice"))?;
    tracing::info!("driver: uninstalled in {} ms, reboot {}", start.elapsed().as_millis(), reboot.as_bool());
    let start = Instant::now();
    let reenumerated = parent.is_some_and(reenumerate);
    tracing::info!(
        "driver: re-enumeration of the parent requested in {} ms: {reenumerated}",
        start.elapsed().as_millis()
    );
    if !reenumerated {
        // No parent known (the device was not present) or it failed: the
        // whole tree
        if !rescan_devices(false) {
            tracing::warn!("driver: re-enumerating devices failed; replugging the adapter brings it back");
        }
    }
    Ok(reboot.as_bool())
}

/// Takes the running device out before DiUninstallDevice, which otherwise
/// does it inside: done apart, the log shows whether a slow restore (issue
/// #86, MediaTek) is spent stopping the WinUSB stack or in the uninstall
/// itself, and who refuses the removal if anyone does. A refusal is only
/// logged: DiUninstallDevice still runs and asks for a restart if needed.
fn stop_device(devnode: u32) {
    let mut veto = PNP_VETO_TYPE(0);
    let mut name = [0u16; 260];
    let start = Instant::now();
    // SAFETY: a devinst from CM_Locate_DevNode; out pointer and buffer valid
    // for the call. No UI; the device stays removed until it is uninstalled.
    let cr = unsafe {
        CM_Query_And_Remove_SubTreeW(
            devnode,
            Some(&mut veto),
            Some(&mut name),
            CM_REMOVE_UI_NOT_OK | CM_REMOVE_NO_RESTART,
        )
    };
    let ms = start.elapsed().as_millis();
    if cr == CR_SUCCESS {
        tracing::info!("driver: device stopped in {ms} ms");
        return;
    }
    // App and service names are logged; device instance IDs and paths are not
    let name = crate::autostart::utf16_string(&name);
    let by = if name.is_empty() {
        "-"
    } else if name.contains('\\') {
        "a device or file"
    } else {
        name.as_str()
    };
    tracing::info!("driver: stopping the device refused after {ms} ms: CR {}, veto type {}, by {by}", cr.0, veto.0);
}

/// Asks Windows to look for devices under `devinst` again, without waiting:
/// `wait_for_driver` watches for the adapter itself. A synchronous request
/// returns only once the whole subtree is done, which on a composite adapter
/// (MediaTek's, issue #86) is the interfaces, the radio and a node per
/// paired device.
fn reenumerate(devinst: u32) -> bool {
    reenumerate_with(devinst, CM_REENUMERATE_ASYNCHRONOUS)
}

fn reenumerate_with(devinst: u32, flags: CM_REENUMERATE_FLAGS) -> bool {
    // SAFETY: a devinst from CM_Locate_DevNode / CM_Get_Parent.
    let cr = unsafe { CM_Reenumerate_DevNode(devinst, flags) };
    if cr != CR_SUCCESS {
        tracing::debug!("driver: CM_Reenumerate_DevNode({devinst}) returned CR {}", cr.0);
    }
    cr == CR_SUCCESS
}

/// Device Manager's "Scan for hardware changes": the whole device tree
/// enumerated again; `wait` returns only once that is done. A device whose
/// driver was removed leaves Windows' lists then, without a restart (issue
/// #86: the Hi-Fi Cable's output stayed in Sound until a rescan). Needs
/// administrator rights (CR_ACCESS_DENIED otherwise).
pub fn rescan_devices(wait: bool) -> bool {
    let mut root = 0u32;
    // SAFETY: a NULL device ID locates the root of the device tree.
    let cr = unsafe { CM_Locate_DevNodeW(&mut root, PCWSTR::null(), CM_LOCATE_DEVNODE_NORMAL) };
    if cr != CR_SUCCESS {
        tracing::debug!("driver: locating the device tree's root returned CR {}", cr.0);
        return false;
    }
    reenumerate_with(root, if wait { CM_REENUMERATE_SYNCHRONOUS } else { CM_REENUMERATE_ASYNCHRONOUS })
}

/// After a re-enumeration: waits until Windows has installed the device
/// again and returns its state, None if it did not come back in time.
///
/// Only the device itself is waited for, not every install it sets off
/// (issue #86: on a composite adapter, such as MediaTek's, the interfaces,
/// the radio and a device node per paired device follow it, and waiting
/// for all of them took most of the restore's time).
fn wait_for_driver(instance_id: &str) -> Option<DriverState> {
    let start = Instant::now();
    let mut problem_since: Option<Instant> = None;
    loop {
        // A device back without a driver (problem 28) may only be waiting
        // for its install to start, so that is accepted only at the end
        if let Ok(state) = driver_state(instance_id)
            && state.present
            && state.kind != DriverKind::None
        {
            match state.problem_code {
                None => {
                    tracing::info!("driver: back after {} ms", start.elapsed().as_millis());
                    return Some(state);
                }
                // A problem may only last while the driver starts; one that
                // stays is the answer (Code 31: Windows runs another radio)
                Some(code) => {
                    let since = *problem_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= PROBLEM_SETTLE {
                        tracing::info!(
                            "driver: back after {} ms with problem code {code}",
                            start.elapsed().as_millis()
                        );
                        return Some(state);
                    }
                }
            }
        } else {
            problem_since = None;
        }
        if start.elapsed() >= RESTORE_WAIT {
            let last = driver_state(instance_id);
            tracing::debug!(
                "driver: waited {:?} for {adapter}; last state {:?}",
                start.elapsed(),
                last.as_ref().map(|s| (s.present, s.kind, s.problem_code)).ok(),
                adapter = model_of(instance_id)
            );
            return last.ok().filter(|s| s.present);
        }
        std::thread::sleep(RESTORE_POLL);
    }
}

/// Whether Windows lists the device under "Safely Remove Hardware". An
/// adapter on WinUSB is listed (a removable USB device whose driver does
/// not say that pulling it out is fine, as Windows' Bluetooth driver does),
/// with an Eject entry that only takes the adapter away from KikuLink
/// (issue #86). `hide` takes it off the list, `!hide` leaves it to Windows
/// again. Best effort: the list is all that depends on it.
fn hide_from_safe_removal(instance_id: &str, hide: bool) {
    let Some(devinst) = locate(instance_id) else { return };
    // DEVPROP_FALSE: safe removal not required. No value (type empty)
    // deletes the property.
    let (ty, value): (_, Option<&[u8]>) =
        if hide { (DEVPROP_TYPE_BOOLEAN, Some(&[0])) } else { (DEVPROP_TYPE_EMPTY, None) };
    // SAFETY: valid devinst, a key constant and a buffer of the type's size.
    let cr = unsafe { CM_Set_DevNode_PropertyW(devinst, &DEVPKEY_Device_SafeRemovalRequiredOverride, ty, value, 0) };
    tracing::debug!("driver: safe removal override {}: {}", if hide { "set" } else { "removed" }, cr.0);
}

/// Marks (or unmarks) in the device's hardware key that the switch to WinUSB
/// turned Windows' Bluetooth off, so that the restore turns it on again
fn mark_radio_off(instance_id: &str, marked: bool) {
    let Ok((set, data)) = open(instance_id) else { return };
    // SAFETY: valid set and element; the hardware key (created if missing).
    let key = unsafe { SetupDiCreateDevRegKeyW(set.0, &data, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, None, PCWSTR::null()) };
    let Ok(key) = key else { return };
    let key = RegKey(key);
    let r = if marked {
        key.set(RADIO_OFF_VALUE, REG_DWORD, &[1, 0])
    } else {
        key.delete_value(RADIO_OFF_VALUE).map(|_| ())
    };
    tracing::debug!("driver: {RADIO_OFF_VALUE} {}: {r:?}", if marked { "set" } else { "removed" });
}

/// Whether the switch to WinUSB turned Windows' Bluetooth off; the mark is
/// removed
fn take_radio_off_mark(instance_id: &str) -> bool {
    let Ok((set, data)) = open(instance_id) else { return false };
    // SAFETY: valid set and element; read access only.
    let marked = unsafe { SetupDiOpenDevRegKey(set.0, &data, DICS_FLAG_GLOBAL.0, 0, DIREG_DEV, KEY_READ.0) }
        .ok()
        .map(RegKey)
        .is_some_and(|key| matches!(key.query(RADIO_OFF_VALUE), Ok(Some(_))));
    drop(set);
    if marked {
        mark_radio_off(instance_id, false);
    }
    marked
}

/// Resets the adapter's USB port (IOCTL_USB_HUB_CYCLE_PORT), which Windows
/// handles as unplugging and plugging the adapter in again. A driver that
/// would not stop for a reinstall (Windows' Bluetooth with a device
/// connected) cannot refuse that, so the driver just installed loads
/// without a restart of Windows. Returns the state once the device is back.
fn replug(instance_id: &str) -> Option<DriverState> {
    let devinst = locate(instance_id)?;
    let Some((hub, port)) = hub_port(devinst) else {
        tracing::info!("driver: no USB hub port found for the adapter; cannot reset it");
        return None;
    };
    // SAFETY: NUL-terminated interface path; the hub's IOCTLs need write
    // access (administrator rights).
    let handle = unsafe {
        CreateFileW(
            PCWSTR(hub.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    let handle = match handle {
        Ok(h) => OwnedHandle(h),
        Err(e) => {
            tracing::warn!("driver: cannot open the USB hub: {e}");
            return None;
        }
    };
    let mut params = USB_CYCLE_PORT_PARAMS { ConnectionIndex: port, StatusReturned: 0 };
    let mut returned = 0u32;
    let size = size_of::<USB_CYCLE_PORT_PARAMS>() as u32;
    let started = Instant::now();
    // SAFETY: valid handle; the parameters are both input and output, with
    // their size passed.
    let r = unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_USB_HUB_CYCLE_PORT,
            Some(std::ptr::from_ref(&params).cast()),
            size,
            Some(std::ptr::from_mut(&mut params).cast()),
            size,
            Some(&mut returned),
            None,
        )
    };
    drop(handle);
    let status = params.StatusReturned;
    if let Err(e) = r {
        tracing::warn!("driver: resetting USB port {port} failed: {e} (status {status})");
        return None;
    }
    tracing::info!("driver: USB port {port} reset (status {status}); waiting for the adapter");
    // The adapter leaves first; the state before that is the old one
    while locate(instance_id).is_some() && started.elapsed() < REPLUG_GONE_WAIT {
        std::thread::sleep(Duration::from_millis(100));
    }
    tracing::debug!(
        "driver: adapter {} after {} ms",
        if locate(instance_id).is_some() { "still listed" } else { "gone" },
        started.elapsed().as_millis()
    );
    wait_for_driver(instance_id)
}

/// The interface path of the USB hub the device is plugged into (NUL
/// included) and the port number. A composite adapter's interface sits
/// below its USB device, so the tree is walked up to the hub.
fn hub_port(devinst: u32) -> Option<(Vec<u16>, u32)> {
    let mut dev = devinst;
    for _ in 0..4 {
        let parent = parent_of(dev)?;
        if let Some(path) = hub_interface(parent) {
            // A USB device's address is its port number on the hub
            let mut ty = DEVPROPTYPE::default();
            let mut buf = [0u8; 4];
            let mut size = 4u32;
            // SAFETY: valid key, out type and a buffer of the size passed.
            let cr = unsafe {
                CM_Get_DevNode_PropertyW(dev, &DEVPKEY_Device_Address, &mut ty, Some(buf.as_mut_ptr()), &mut size, 0)
            };
            if cr != CR_SUCCESS || ty != DEVPROP_TYPE_UINT32 {
                tracing::debug!("driver: no port number (CR {}, type {})", cr.0, ty.0);
                return None;
            }
            return Some((path, u32::from_le_bytes(buf)));
        }
        dev = parent;
    }
    None
}

/// The first USB hub interface of a device node, None if it is no hub
fn hub_interface(devinst: u32) -> Option<Vec<u16>> {
    let mut id = [0u16; 512];
    // SAFETY: valid devinst; the buffer length is passed.
    if unsafe { CM_Get_Device_IDW(devinst, &mut id, 0) } != CR_SUCCESS {
        return None;
    }
    let mut len = 0u32;
    // SAFETY: NUL-terminated ID that lives for the call; out pointer.
    let cr = unsafe {
        CM_Get_Device_Interface_List_SizeW(
            &mut len,
            &GUID_DEVINTERFACE_USB_HUB,
            PCWSTR(id.as_ptr()),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    if cr != CR_SUCCESS || len <= 1 {
        return None;
    }
    let mut list = vec![0u16; len as usize];
    // SAFETY: as above, with a buffer of the size Windows gave.
    let cr = unsafe {
        CM_Get_Device_Interface_ListW(
            &GUID_DEVINTERFACE_USB_HUB,
            PCWSTR(id.as_ptr()),
            &mut list,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    if cr != CR_SUCCESS {
        return None;
    }
    let end = list.iter().position(|&c| c == 0)?;
    if end == 0 {
        return None;
    }
    list.truncate(end + 1);
    Some(list)
}

/// Present on WinUSB and working: the switch is done
fn running_on_winusb(state: &DriverState) -> bool {
    state.present && state.kind == DriverKind::WinUsb && state.problem_code.is_none() && !state.status.need_restart
}

/// Present on the own driver and working: the switch is done
fn running_on_own_driver(state: &DriverState) -> bool {
    state.present && state.kind == DriverKind::OwnDriver && state.problem_code.is_none() && !state.status.need_restart
}

fn open(instance_id: &str) -> Result<(DevInfoSet, SP_DEVINFO_DATA), DriverError> {
    DevInfoSet::open(instance_id).map_err(|e| {
        tracing::debug!(
            "driver: SetupDiOpenDeviceInfo({adapter}): {e} (error {})",
            crate::usb_adapters::win32_code(&e),
            adapter = model_of(instance_id)
        );
        if e.code() == ERROR_NO_SUCH_DEVINST.to_hresult() || e.code() == ERROR_INVALID_DEVINST_NAME.to_hresult() {
            DriverError::DeviceNotFound(instance_id.to_string())
        } else {
            DriverError::Win32 { step: "SetupDiOpenDeviceInfo", source: e, rollback: Rollback::NotNeeded }
        }
    })
}

/// Only USB devices: a guard against an instance ID of anything else
/// (a PCI controller, a system device) reaching the install code
fn require_usb(instance_id: &str) -> Result<(), DriverError> {
    if instance_id.len() > 4 && instance_id[..4].eq_ignore_ascii_case("USB\\") {
        Ok(())
    } else {
        Err(DriverError::NotUsb(instance_id.to_string()))
    }
}

/// `%SystemRoot%\INF\<name>` as SP_DEVINSTALL_PARAMS.DriverPath wants it;
/// the error names what is missing
fn inf_path(name: &str) -> Result<[u16; 260], String> {
    if name.is_empty() || name.contains(['\\', '/', ':']) {
        return Err(format!("not an INF name: {name:?}"));
    }
    let dir = windows_dir().ok_or("%SystemRoot% not found")?;
    let path = format!(r"{dir}\INF\{name}");
    if !std::path::Path::new(&path).is_file() {
        return Err(path);
    }
    wide_path(&path).ok_or(path)
}

/// `%SystemRoot%`
fn windows_dir() -> Option<String> {
    let mut dir = [0u16; 260];
    // SAFETY: the buffer length is passed.
    let n = unsafe { GetWindowsDirectoryW(Some(&mut dir)) } as usize;
    (n > 0 && n < dir.len()).then(|| String::from_utf16_lossy(&dir[..n]))
}

/// A full path as SP_DEVINSTALL_PARAMS.DriverPath wants it (NUL-terminated
/// in MAX_PATH units); None when it does not fit
fn wide_path(path: &str) -> Option<[u16; 260]> {
    let mut out = [0u16; 260];
    let units: Vec<u16> = path.encode_utf16().collect();
    if units.len() >= out.len() {
        return None;
    }
    out[..units.len()].copy_from_slice(&units);
    Some(out)
}

fn u16_bytes(data: &[u16]) -> Vec<u8> {
    data.iter().flat_map(|u| u.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_driver_guid_is_its_own() {
        let inner = OWN_DRIVER_INTERFACE_GUID.trim_start_matches('{').trim_end_matches('}');
        let g = GUID::try_from(inner).expect("valid GUID");
        assert_eq!(format_guid(&g), OWN_DRIVER_INTERFACE_GUID);
        assert!(!OWN_DRIVER_INTERFACE_GUID.eq_ignore_ascii_case(INTERFACE_GUID));
    }

    #[test]
    fn multi_sz_layout() {
        let v = multi_sz(&[INTERFACE_GUID]);
        assert_eq!(v.len(), INTERFACE_GUID.len() + 2);
        assert_eq!(&v[v.len() - 2..], &[0, 0]);
        assert_eq!(parse_multi_sz(&v), [INTERFACE_GUID]);
        let two = multi_sz(&["{A}", "{B}"]);
        assert_eq!(String::from_utf16(&two).unwrap(), "{A}\0{B}\0\0");
        assert_eq!(multi_sz::<&str>(&[]), [0]);
    }

    #[test]
    fn interface_guid_is_well_formed() {
        let inner = INTERFACE_GUID.trim_start_matches('{').trim_end_matches('}');
        let g = GUID::try_from(inner).expect("valid GUID");
        assert_eq!(format_guid(&g), INTERFACE_GUID);
    }

    #[test]
    fn driver_version_unpacks() {
        let v = (10u64 << 48) | (26100u64 << 16) | 9444; // 10.0.26100.9444
        assert_eq!(format_driver_version(v), "10.0.26100.9444");
    }

    #[test]
    fn classify_drivers() {
        assert_eq!(DriverKind::classify("WINUSB", "USBDevice"), DriverKind::WinUsb);
        assert_eq!(DriverKind::classify("WinUSB", "Bluetooth"), DriverKind::WinUsb);
        assert_eq!(DriverKind::classify("BTHUSB", "Bluetooth"), DriverKind::Bluetooth);
        assert_eq!(DriverKind::classify("ibtusb", "Bluetooth"), DriverKind::Bluetooth);
        assert_eq!(DriverKind::classify("usbccgp", "USB"), DriverKind::Other);
        assert_eq!(DriverKind::classify("", ""), DriverKind::None);
        // KikuLink's own driver, whatever class its INF gives the device
        assert_eq!(DriverKind::classify("KikuLinkUsb", "USBDevice"), DriverKind::OwnDriver);
        assert_eq!(DriverKind::classify("kikulinkusb", "Bluetooth"), DriverKind::OwnDriver);
        assert_eq!(DriverKind::OwnDriver.as_str(), "own_driver");
    }

    #[test]
    fn both_methods_are_kikulinks() {
        assert!(DriverKind::WinUsb.is_kikulink() && DriverKind::OwnDriver.is_kikulink());
        for k in [DriverKind::Bluetooth, DriverKind::Other, DriverKind::None] {
            assert!(!k.is_kikulink());
            assert_eq!(k.method(), None);
        }
        for m in [BindingMethod::WinUsb, BindingMethod::OwnDriver] {
            assert_eq!(DriverKind::of_method(m).method(), Some(m));
        }
    }

    #[test]
    fn a_missing_driver_package_is_its_own_error() {
        let e = target(BindingMethod::OwnDriver, Some(std::path::Path::new(r"Z:\no\driver\kikulinkusb.inf")));
        assert!(matches!(e, Err(DriverError::DriverPackageMissing(_))));
        assert!(matches!(target(BindingMethod::OwnDriver, None), Err(DriverError::DriverPackageMissing(_))));
        // WinUSB needs no package of ours
        let w = target(BindingMethod::WinUsb, None).expect("winusb.inf");
        assert_eq!((w.inf_name.as_str(), w.class), ("winusb.inf", USB_DEVICE_CLASS));
        assert_eq!(DriverError::DriverPackageMissing("x".into()).rollback(), None);
        let e = DriverError::DriverModelNotFound { class: "{X}".into(), rollback: Rollback::Restored };
        assert_eq!(e.rollback(), Some(Rollback::Restored));
    }

    #[test]
    fn own_package_class_comes_from_its_inf() {
        let dir = std::env::temp_dir().join(format!("kikulink_own_inf_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inf = dir.join("kikulinkusb.inf");
        std::fs::write(&inf, "[Version]\r\nSignature=\"$WINDOWS NT$\"\r\nClass=Bluetooth\r\nClassGuid={e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\r\n").unwrap();
        let t = target(BindingMethod::OwnDriver, Some(&inf)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(format_guid(&t.class), "{E0CBF06C-CD8B-4647-BB8A-263B43F0F974}");
        assert_eq!(t.inf_name, "kikulinkusb.inf");
        assert!((t.wanted)("anything", ""));
    }

    #[test]
    fn filters_in_one_line() {
        assert_eq!(DriverInfo::default().filters_text(), "");
        let info = DriverInfo {
            lower_filters: vec!["RtkBtFilter".into()],
            class_upper_filters: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        assert_eq!(info.filters_text(), "lower filters RtkBtFilter; class upper filters a b");
    }

    #[test]
    fn record_matching() {
        let info = DriverInfo {
            service: "BTHUSB".into(),
            inf_name: "bth.inf".into(),
            version: "10.0.26100.1".into(),
            class_name: "Bluetooth".into(),
            ..Default::default()
        };
        let rec = DriverRecord::from_info(&info);
        assert!(rec.matches(&info));
        assert!(rec.matches(&DriverInfo { inf_name: "BTH.INF".into(), service: "bthusb".into(), ..info.clone() }));
        assert!(!rec.matches(&DriverInfo { version: "10.0.26100.2".into(), ..info.clone() }));
        assert!(!rec.matches(&DriverInfo { service: "WINUSB".into(), inf_name: "winusb.inf".into(), ..info.clone() }));
        // Windows Update replaced the inbox INF while the adapter was on WinUSB
        assert!(rec.is_back(&DriverInfo { version: "10.0.26100.2".into(), ..info.clone() }));
        assert!(!rec.is_back(&DriverInfo { service: "WINUSB".into(), inf_name: "winusb.inf".into(), ..info.clone() }));
        assert!(!rec.is_back(&DriverInfo { inf_name: "oem12.inf".into(), ..info }));
    }

    #[test]
    fn recorded_model_by_section_or_description() {
        let record = DriverRecord {
            inf_name: "usb.inf".into(),
            inf_section: "Composite.Dev.NT".into(),
            description: "USB Composite Device".into(),
            ..Default::default()
        };
        assert!(is_recorded_model(&record, "Composite.Dev", "anything"));
        assert!(is_recorded_model(&record, "composite.dev.nt", ""));
        assert!(!is_recorded_model(&record, "Composite.DevX", "USB Composite Device"));
        assert!(!is_recorded_model(&record, "Composite", "USB Composite Device"));
        assert!(!is_recorded_model(&record, "", "USB Composite Device"));
        // Records from before the section was kept
        let old = DriverRecord { inf_section: String::new(), ..record };
        assert!(is_recorded_model(&old, "Composite.Dev", "USB Composite Device"));
        assert!(!is_recorded_model(&old, "Composite.Dev", "USB Generic Parent"));
        assert!(!is_recorded_model(&DriverRecord::default(), "Composite.Dev", ""));
    }

    #[test]
    fn errors_tell_their_step_code_and_rollback() {
        let e = DriverError::Win32 {
            step: "DiInstallDevice",
            source: windows::core::Error::from_hresult(windows::core::HRESULT(0x8007_0005_u32 as i32)),
            rollback: Rollback::Restored,
        };
        assert_eq!(
            (e.step(), e.win32_code(), e.rollback()),
            (Some("DiInstallDevice"), Some(5), Some(Rollback::Restored))
        );
        // A SetupAPI error keeps its own value
        let e = DriverError::Win32 {
            step: "DiInstallDevice",
            source: windows::core::Error::from_hresult(windows::core::HRESULT(0xE000_0248_u32 as i32)),
            rollback: Rollback::NotNeeded,
        };
        assert_eq!(e.win32_code(), Some(0xE000_0248));
        let e = DriverError::WinUsbModelNotFound { class: "{X}".into(), rollback: Rollback::Failed };
        assert_eq!((e.step(), e.win32_code(), e.rollback()), (None, None, Some(Rollback::Failed)));
        assert_eq!(DriverError::NotElevated.rollback(), None);
        assert_eq!(Rollback::NotNeeded.as_str(), "not_needed");
    }

    #[test]
    fn class_guids_parse() {
        assert_eq!(parse_guid("{88BAE032-5A81-49F0-BC3D-A4FF138216D6}"), Some(USB_DEVICE_CLASS));
        assert_eq!(parse_guid("88bae032-5a81-49f0-bc3d-a4ff138216d6"), Some(USB_DEVICE_CLASS));
        assert_eq!(parse_guid(""), None);
    }

    #[test]
    fn inf_names_only() {
        assert!(inf_path("usb.inf").is_ok());
        assert!(inf_path("").is_err());
        assert!(inf_path(r"..\system32\x.inf").is_err());
        assert!(inf_path("C:x.inf").is_err());
        assert!(inf_path("oem99999.inf").is_err());
    }

    #[test]
    fn only_usb_instance_ids_pass_the_guard() {
        assert!(require_usb(r"USB\VID_0BDA&PID_8771\00E04C239987").is_ok());
        assert!(require_usb(r"usb\vid_0bda&pid_8771\1").is_ok());
        assert!(matches!(require_usb(r"PCI\VEN_8086&DEV_A0F0\3"), Err(DriverError::NotUsb(_))));
        assert!(matches!(require_usb("USB\\"), Err(DriverError::NotUsb(_))));
    }

    #[test]
    fn winusb_inf_is_found() {
        let p = inf_path("winusb.inf").expect("winusb.inf ships with Windows 8 and later");
        let s = crate::autostart::utf16_string(&p);
        assert!(s.to_ascii_lowercase().ends_with(r"\inf\winusb.inf"), "{s}");
    }

    #[test]
    fn unknown_device_is_not_found() {
        assert!(matches!(driver_state(r"USB\VID_FFFF&PID_FFFF\KIKULINK_TEST"), Err(DriverError::DeviceNotFound(_))));
    }

    #[test]
    fn a_package_tells_its_version() {
        let dir = std::env::temp_dir().join(format!("kikulink_own_ver_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inf = dir.join("kikulinkusb.inf");
        std::fs::write(&inf, "[Version]\r\nDriverVer = 12/22/2026,0.1.0.0\r\n").unwrap();
        let stamped = package_version(&inf);
        std::fs::write(&inf, "[Version]\r\nDriverVer =\r\n").unwrap();
        let unstamped = package_version(&inf);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(stamped.map(|v| v.to_string()).as_deref(), Some("0.1.0.0 (2026-12-22)"));
        assert_eq!((unstamped, package_version(&inf)), (None, None));
    }

    /// Read-only: Windows tells the date and version of the drivers on this
    /// PC's USB devices. Prints counts and versions only.
    #[test]
    fn versions_of_present_devices() {
        let devices = crate::usb_adapters::enumerate(false).unwrap();
        let versions: Vec<DriverVer> = devices.iter().filter_map(|d| DriverVer::of_device(&d.driver)).collect();
        for v in &versions {
            eprintln!("{v}");
        }
        let with_driver = devices.iter().filter(|d| !d.driver.inf_name.is_empty()).count();
        eprintln!("{} device(s), {with_driver} with a driver, {} own package(s)", devices.len(), own_packages().len());
        // An INF may leave the version out: not every driver must tell one
        assert!(versions.len() <= with_driver && (with_driver == 0 || !versions.is_empty()));
    }

    /// Read-only: the driver state of every present USB device that looks
    /// like Bluetooth
    #[test]
    fn driver_state_of_present_devices() {
        for d in crate::usb_adapters::enumerate(false).unwrap().iter().filter(|d| d.looks_like_bluetooth()) {
            let s = driver_state(&d.instance_id).unwrap();
            assert!(s.present);
            assert_eq!(s.driver, d.driver);
            eprintln!(
                "{} -> {:?} {:?} guids={:?} kikulink={}",
                s.instance_id,
                s.kind,
                s.driver,
                s.interface_guids,
                s.has_kikulink_interface()
            );
        }
    }
}
