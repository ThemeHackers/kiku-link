//! Where decoded input goes: the HID engine (bt-host) hands every batch of
//! Windows inputs to one [`InputSink`], chosen by the core when the stack
//! starts:
//!
//! - input-helper's `LocalSink`: `SendInput` in this process. The resident
//!   app and the command line.
//! - [`DryRunSink`]: counted only (the emulator test).
//! - input-helper's `HelperSink`: queued for a helper process that passes
//!   the input to Windows on every desktop (a headless core, the service).
//!
//! A sink never blocks the BTstack thread for longer than a short lock.
//! The trait and its types are hid-types'.

pub use hid_types::{
    Delivery, DeliveryLog, DryRunSink, HidCounters, InputSink, SELF_TEST_INPUT, SelfTest, SelfTestFailure,
    StartVirtualKeyboard, VirtualKeyboard,
};
