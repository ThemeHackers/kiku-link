//! Admission of requests, before the driver looks at its own state: which
//! queue an IOCTL runs on, and the checks on the fields of a request that
//! `driver_proto::check` leaves to the driver.

use driver_proto::{ConfigRequest, InterfaceRequest, PipeRequest, check, ioctl};

use crate::status::{self, NtStatus};

/// Where an IOCTL is handled
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queue {
    /// The parallel default queue, at up to DISPATCH_LEVEL: never waits
    Default,
    /// The sequential queue at PASSIVE_LEVEL, for operations that wait
    Passive,
}

/// The queue of IOCTL `code`; None: not one of the driver's
pub const fn queue_of(code: u32) -> Option<Queue> {
    match code {
        ioctl::GET_VERSION
        | ioctl::GET_DEVICE_INFO
        | ioctl::GET_CONFIG_DESCRIPTOR
        | ioctl::GET_ALT_SETTING
        | ioctl::QUERY_PIPES
        | ioctl::CONTROL_IN
        | ioctl::CONTROL_OUT
        | ioctl::READ_PIPE
        | ioctl::WRITE_PIPE
        | ioctl::ISOCH_READ
        | ioctl::ISOCH_WRITE
        | ioctl::GET_STATS => Some(Queue::Default),
        ioctl::CLAIM_INTERFACE
        | ioctl::RELEASE_INTERFACE
        | ioctl::SET_ALT_SETTING
        | ioctl::ABORT_PIPE
        | ioctl::RESET_PIPE
        | ioctl::ISOCH_REGISTER
        | ioctl::ISOCH_UNREGISTER
        | ioctl::CYCLE_PORT => Some(Queue::Passive),
        _ => None,
    }
}

/// Whether a request of the passive queue runs with the operations lock
/// held. CYCLE_PORT does not: it touches no pipe, and the removal it causes
/// runs D0 exit, which takes the lock.
pub const fn holds_ops(code: u32) -> bool {
    code != ioctl::CYCLE_PORT
}

/// Requests without input: none may be sent
pub const fn no_input(input_len: usize) -> Result<(), NtStatus> {
    if input_len == 0 { Ok(()) } else { Err(status::INVALID_PARAMETER) }
}

/// Reserved fields must be 0, so a later version can give them a meaning
pub fn config(request: &ConfigRequest) -> Result<(), NtStatus> {
    if request.reserved == [0; 3] { Ok(()) } else { Err(status::INVALID_PARAMETER) }
}

/// As [`config`]
pub fn interface(request: &InterfaceRequest) -> Result<(), NtStatus> {
    if request.reserved == [0; 2] { Ok(()) } else { Err(status::INVALID_PARAMETER) }
}

/// ABORT_PIPE and RESET_PIPE: no flags
pub fn pipe_operation(request: &PipeRequest) -> Result<(), NtStatus> {
    if request.reserved == [0; 3] && request.flags == 0 { Ok(()) } else { Err(status::INVALID_PARAMETER) }
}

/// READ_PIPE (`read`) and WRITE_PIPE with a data buffer of `len` bytes.
/// Ok: the bytes the USB transfer moves at most.
pub fn pipe_transfer(request: &PipeRequest, read: bool, len: usize) -> Result<usize, NtStatus> {
    if request.reserved != [0; 3] || (request.pipe & 0x80 != 0) != read {
        return Err(status::INVALID_PARAMETER);
    }
    check::pipe_transfer(read, len, request.flags).map_err(status::invalid)
}

/// A decimal number of a version (`env!("CARGO_PKG_VERSION_MAJOR")`), at
/// compile time: anything else does not compile
pub const fn version_part(s: &str) -> u16 {
    let b = s.as_bytes();
    let mut v: u32 = 0;
    let mut i = 0;
    while i < b.len() {
        assert!(b[i].is_ascii_digit());
        v = v * 10 + (b[i] - b'0') as u32;
        assert!(v <= u16::MAX as u32);
        i += 1;
    }
    v as u16
}

#[cfg(test)]
mod tests {
    use driver_proto::{METHOD_BUFFERED, PIPE_READ_TIME, READ_TIME_LEN, method_of};

    use super::*;

    #[test]
    fn every_ioctl_has_a_queue_and_nothing_else_does() {
        for code in ioctl::ALL {
            assert!(queue_of(code).is_some(), "{code:#x}");
        }
        assert_eq!(queue_of(0), None);
        assert_eq!(queue_of(driver_proto::ctl_code(driver_proto::DEVICE_TYPE, 0x8FF, 0, 0)), None);
        // The same function with another method or access is another code
        assert_eq!(queue_of(ioctl::READ_PIPE ^ 3), None);
        assert_eq!(queue_of(ioctl::GET_VERSION | (3 << 14)), None);
    }

    #[test]
    fn transfers_never_wait_for_the_passive_queue() {
        for code in ioctl::ALL {
            if method_of(code) != METHOD_BUFFERED {
                assert_eq!(queue_of(code), Some(Queue::Default), "{code:#x}");
            }
        }
    }

    #[test]
    fn only_cycle_port_runs_without_the_operations_lock() {
        let without: std::vec::Vec<u32> =
            ioctl::ALL.into_iter().filter(|&c| queue_of(c) == Some(Queue::Passive) && !holds_ops(c)).collect();
        assert_eq!(without, [ioctl::CYCLE_PORT]);
    }

    #[test]
    fn reserved_fields_must_be_zero() {
        assert_eq!(no_input(0), Ok(()));
        assert_eq!(no_input(1), Err(status::INVALID_PARAMETER));
        assert_eq!(config(&ConfigRequest { index: 3, reserved: [0; 3] }), Ok(()));
        assert_eq!(interface(&InterfaceRequest { interface: 1, alt: 2, reserved: [0; 2] }), Ok(()));
        for i in 0..3 {
            let mut reserved = [0; 3];
            reserved[i] = 1;
            assert!(config(&ConfigRequest { index: 0, reserved }).is_err());
            let r = PipeRequest { pipe: 0x81, reserved, ..Default::default() };
            assert!(pipe_operation(&r).is_err());
            assert!(pipe_transfer(&r, true, 64).is_err());
        }
        assert!(interface(&InterfaceRequest { reserved: [0, 1], ..Default::default() }).is_err());
    }

    #[test]
    fn pipe_requests() {
        let read = PipeRequest { pipe: 0x81, ..Default::default() };
        let write = PipeRequest { pipe: 0x02, ..Default::default() };
        assert_eq!(pipe_transfer(&read, true, 64), Ok(64));
        assert_eq!(pipe_transfer(&write, false, 0), Ok(0));
        // The direction bit must match the IOCTL
        assert_eq!(pipe_transfer(&read, false, 64), Err(status::INVALID_PARAMETER));
        assert_eq!(pipe_transfer(&write, true, 64), Err(status::INVALID_PARAMETER));
        assert_eq!(pipe_transfer(&read, true, 0), Err(status::INVALID_PARAMETER));
        let timed = PipeRequest { flags: PIPE_READ_TIME, ..read };
        assert_eq!(pipe_transfer(&timed, true, 64 + READ_TIME_LEN), Ok(64));
        // Flags belong to transfers only; a timeout is ignored
        assert!(pipe_operation(&timed).is_err());
        assert_eq!(pipe_operation(&PipeRequest { timeout_ms: 5, ..read }), Ok(()));
    }

    #[test]
    fn version_parts() {
        assert_eq!(version_part("0"), 0);
        assert_eq!(version_part("65535"), u16::MAX);
    }

    #[test]
    #[should_panic]
    fn a_version_part_above_16_bits_is_refused() {
        version_part("65536");
    }
}
