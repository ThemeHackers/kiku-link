//! The process's power throttling (Windows' quality of service).
//!
//! Windows decides how fast each process may run. A process it takes for
//! background work gets a low quality of service: on a CPU with performance
//! and efficiency cores, its normal-priority threads then wait for a core
//! although the PC is idle. The Windows service is such a process (session
//! 0, no window): on a Core i9-13900K its USB completion callbacks and
//! reader threads waited 50 to 130 ms at a time, the controller ran out of
//! audio, and 1 to 5 % of the LDAC packets were dropped as stale. The same
//! core in the user's session ran without a single drop.
//!
//! [`run_at_full_speed`] tells Windows not to throttle this process
//! (ProcessPowerThrottling with the control bits set and the state bits
//! clear), which also keeps the timer resolution it asks for.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetProcessInformation, OpenProcess,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, ProcessPowerThrottling, SetProcessInformation,
};

/// The throttling kinds this process opts out of
const CONTROL: u32 = PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;

const STATE_SIZE: u32 = std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32;

/// Opts the calling process out of Windows' power throttling, for as long
/// as it runs. Windows 10 before 1709 does not know the call, and Windows
/// 10 does not know the timer bit: the execution speed alone is tried then.
pub fn run_at_full_speed() -> windows::core::Result<()> {
    set(CONTROL, 0).or_else(|_| set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0))
}

/// Opts the calling process into Windows 11 EcoQoS efficiency throttling
/// (`ControlMask = EXEC_SPEED`, `StateMask = EXEC_SPEED`), useful when an
/// overlay process is folded or hidden on battery.
pub fn enable_eco_qos() -> windows::core::Result<()> {
    set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_EXECUTION_SPEED)
}

/// Returns Windows' power-throttling decision for the calling process back to
/// OS defaults (ControlMask = 0, StateMask = 0).
pub fn restore_default_throttling() -> windows::core::Result<()> {
    set(0, 0)
}

fn set(control: u32, state: u32) -> windows::core::Result<()> {
    let throttling = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: control,
        StateMask: state,
    };
    // SAFETY: `throttling` is a PROCESS_POWER_THROTTLING_STATE of STATE_SIZE
    // bytes that outlives the call; the pseudo handle needs no closing.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            std::ptr::from_ref(&throttling).cast(),
            STATE_SIZE,
        )
    }
}

/// (control bits, state bits) as set for the calling process; (0, 0) while
/// Windows decides by itself
pub fn power_throttling() -> windows::core::Result<(u32, u32)> {
    // SAFETY: GetCurrentProcess returns a pseudo handle that needs no closing.
    read_throttling_handle(unsafe { GetCurrentProcess() })
}

/// (control bits, state bits) for any accessible process `pid`.
pub fn process_power_throttling(pid: u32) -> Option<(u32, u32)> {
    // SAFETY: GetCurrentProcessId takes no pointers.
    if pid == unsafe { GetCurrentProcessId() } {
        return power_throttling().ok();
    }
    // SAFETY: plain call; closed immediately after reading.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let res = read_throttling_handle(handle).ok();
    // SAFETY: `handle` was opened above and is closed once here.
    let _ = unsafe { CloseHandle(handle) };
    res
}

/// True when `ProcessPowerThrottling` explicitly disables execution-speed throttling.
pub fn is_throttling_disabled(control: u32, state: u32) -> bool {
    (control & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0 && (state & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) == 0
}

/// True when `ProcessPowerThrottling` explicitly forces EcoQoS execution-speed throttling.
pub fn is_throttling_forced(control: u32, state: u32) -> bool {
    (control & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0 && (state & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0
}

fn read_throttling_handle(handle: HANDLE) -> windows::core::Result<(u32, u32)> {
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    // SAFETY: `state` is a valid PROCESS_POWER_THROTTLING_STATE of STATE_SIZE bytes.
    unsafe {
        GetProcessInformation(handle, ProcessPowerThrottling, std::ptr::from_mut(&mut state).cast(), STATE_SIZE)?;
    }
    Ok((state.ControlMask, state.StateMask))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_process_opts_out_and_windows_keeps_it() {
        run_at_full_speed().expect("ProcessPowerThrottling is set");
        let (control, state) = power_throttling().expect("ProcessPowerThrottling is read");
        assert_ne!(control & PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0, "the execution speed is under our control");
        assert_eq!(state, 0, "nothing is throttled");
        assert!(is_throttling_disabled(control, state));
        assert!(!is_throttling_forced(control, state));

        let by_pid = process_power_throttling(std::process::id()).expect("read own pid throttling");
        assert_eq!(by_pid, (control, state));

        restore_default_throttling().expect("restore default throttling");
        let (control_after, state_after) = power_throttling().expect("read restored throttling");
        assert_eq!((control_after, state_after), (0, 0));
        assert!(!is_throttling_disabled(control_after, state_after));

        enable_eco_qos().expect("enable EcoQoS");
        let (control_eco, state_eco) = power_throttling().expect("read EcoQoS throttling");
        assert!(is_throttling_forced(control_eco, state_eco));
        assert!(!is_throttling_disabled(control_eco, state_eco));

        restore_default_throttling().expect("restore default throttling after EcoQoS");
    }
}
