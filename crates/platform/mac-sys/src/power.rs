//! Sleep and wake, and what powers the Mac.

use std::ffi::{c_long, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::runloop::{
    CFRunLoop, CFRunLoopSource, CFRunLoopSourceContext, CFRunLoopSourceCreate, CFRunLoopSourceSignal, CFRunLoopWakeUp,
    kCFRunLoopDefaultMode,
};
use core_foundation::string::CFString;
use io_kit_sys::ps::power_sources::{
    IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList, IOPSGetPowerSourceDescription, IOPSGetProvidingPowerSourceType,
};
use io_kit_sys::types::{io_connect_t, io_object_t};
use io_kit_sys::{
    IONotificationPortDestroy, IONotificationPortGetRunLoopSource, IONotificationPortRef, IOServiceClose,
    IOServiceInterestCallback,
};

use crate::Error;

// IOKit/pwr_mgt/IOPMLib.h; io-kit-sys, which links the framework, lacks them
unsafe extern "C" {
    fn IORegisterForSystemPower(
        refcon: *mut c_void,
        port: *mut IONotificationPortRef,
        callback: IOServiceInterestCallback,
        notifier: *mut io_object_t,
    ) -> io_connect_t;
    fn IODeregisterForSystemPower(notifier: *mut io_object_t) -> i32;
    fn IOAllowPowerChange(root: io_connect_t, notification: c_long) -> i32;
}

/// kIOMessageCanSystemSleep: the Mac has been idle and asks whether it may
/// sleep
const CAN_SLEEP: u32 = 0xE000_0270;
/// kIOMessageSystemWillSleep
const WILL_SLEEP: u32 = 0xE000_0280;

type Callback = Box<dyn Fn(u32) + Send + Sync>;

/// What the notifications' callback works with
struct Context {
    /// The connection that answers go through; 0 until it is known, which is
    /// before the run loop delivers a message
    root: AtomicU32,
    callback: Callback,
}

/// Calls back with each of the system's power messages (kIOMessageSystem...
/// of IOKit/IOMessage.h) until it is dropped. A thread of its own waits for
/// them.
///
/// macOS waits up to 30 seconds for an answer before it sleeps. It is given
/// as soon as the callback returns, and never objects.
pub struct SleepWatch {
    stop: Stop,
    thread: Option<JoinHandle<()>>,
}

impl SleepWatch {
    /// `callback` runs on the watch's thread. It should return quickly, and
    /// must not drop the watch, which waits for that thread.
    pub fn new(callback: impl Fn(u32) + Send + Sync + 'static) -> Result<SleepWatch, Error> {
        let (started, start) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("sleep-watch".into())
            .spawn(move || watch(Box::new(callback), &started))
            .map_err(|e| Error { call: "pthread_create", code: e.raw_os_error().unwrap_or(0) })?;
        // Without an answer the thread panicked
        let stop = start.recv().unwrap_or(Err(Error { call: "IORegisterForSystemPower", code: 0 }))?;
        Ok(SleepWatch { stop, thread: Some(thread) })
    }
}

impl Drop for SleepWatch {
    fn drop(&mut self) {
        self.stop.signal();
        if let Some(thread) = self.thread.take() {
            // It ends without the callback's panics, which are caught
            let _ = thread.join();
        }
    }
}

/// Ends a thread's run loop from another thread
struct Stop {
    run_loop: CFRunLoop,
    source: CFRunLoopSource,
}

// SAFETY: Core Foundation counts references atomically, and its run loop
// functions for signalling a source and waking a loop may be called from any
// thread.
unsafe impl Send for Stop {}
// SAFETY: as above; `signal` is all a shared reference allows.
unsafe impl Sync for Stop {}

impl Stop {
    /// For the calling thread's run loop. CFRunLoopStop alone is lost on a
    /// loop that does not run yet; a signalled source waits for it.
    fn of_this_thread() -> Result<Stop, Error> {
        extern "C" fn stop(_: *const c_void) {
            CFRunLoop::get_current().stop();
        }
        let mut context = CFRunLoopSourceContext {
            version: 0,
            info: ptr::null_mut(),
            retain: None,
            release: None,
            copyDescription: None,
            equal: None,
            hash: None,
            schedule: None,
            cancel: None,
            perform: stop,
        };
        // SAFETY: a valid context, which Core Foundation copies
        let source = unsafe { CFRunLoopSourceCreate(ptr::null(), 0, &mut context) };
        if source.is_null() {
            return Err(Error { call: "CFRunLoopSourceCreate", code: 0 });
        }
        // SAFETY: a source just created, whose reference is passed on
        let source = unsafe { CFRunLoopSource::wrap_under_create_rule(source) };
        let run_loop = CFRunLoop::get_current();
        // SAFETY: a constant of Core Foundation
        run_loop.add_source(&source, unsafe { kCFRunLoopDefaultMode });
        Ok(Stop { run_loop, source })
    }

    fn signal(&self) {
        // SAFETY: both objects live as long as `self`
        unsafe {
            CFRunLoopSourceSignal(self.source.as_concrete_TypeRef());
            CFRunLoopWakeUp(self.run_loop.as_concrete_TypeRef());
        }
    }
}

/// The watch's thread: registers, tells `started` how that went, and hands
/// out messages until it is stopped
fn watch(callback: Callback, started: &mpsc::Sender<Result<Stop, Error>>) {
    let stop = match Stop::of_this_thread() {
        Ok(stop) => stop,
        Err(e) => {
            let _ = started.send(Err(e));
            return;
        }
    };
    // Outlives the registration: both end with this function
    let context = Context { root: AtomicU32::new(0), callback };
    let mut port: IONotificationPortRef = ptr::null_mut();
    let mut notifier: io_object_t = 0;
    // SAFETY: valid out pointers, and `context` stays in place until the
    // notifier is deregistered below
    let root = unsafe {
        IORegisterForSystemPower((&raw const context).cast_mut().cast(), &mut port, on_message, &mut notifier)
    };
    if root == 0 {
        let _ = started.send(Err(Error { call: "IORegisterForSystemPower", code: 0 }));
        return;
    }
    context.root.store(root, Ordering::Release);
    // SAFETY: the port of a registration that worked. It owns its source, so
    // this takes a reference of its own.
    let messages = unsafe { CFRunLoopSource::wrap_under_get_rule(IONotificationPortGetRunLoopSource(port)) };
    let run_loop = CFRunLoop::get_current();
    // SAFETY: a constant of Core Foundation
    let mode = unsafe { kCFRunLoopDefaultMode };
    run_loop.add_source(&messages, mode);
    let _ = started.send(Ok(stop));
    CFRunLoop::run_current();
    // The order of Apple's Technical Q&A QA1340
    run_loop.remove_source(&messages, mode);
    // SAFETY: what the registration returned, each given back once. This
    // thread runs no loop any more, so no callback runs or follows.
    unsafe {
        IODeregisterForSystemPower(&mut notifier);
        IOServiceClose(root);
        IONotificationPortDestroy(port);
    }
}

unsafe extern "C" fn on_message(refcon: *mut c_void, _service: io_object_t, message: u32, argument: *mut c_void) {
    // SAFETY: the context `watch` registered, which outlives the registration
    let context = unsafe { &*refcon.cast::<Context>() };
    // A panic must not unwind into IOKit. Its hook has reported it, and the
    // Mac still gets its answer.
    let _ = catch_unwind(AssertUnwindSafe(|| (context.callback)(message)));
    if matches!(message, CAN_SLEEP | WILL_SLEEP) {
        // SAFETY: plain numbers; the argument of these two messages is the ID
        // the answer names. A refused answer only delays the sleep.
        unsafe { IOAllowPowerChange(context.root.load(Ordering::Acquire), argument as c_long) };
    }
}

/// What powers the Mac now
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerSources {
    /// "AC Power", "Battery Power" or "UPS Power"
    pub providing: String,
    /// It has a battery of its own
    pub internal_battery: bool,
}

/// None if macOS does not tell
pub fn power_sources() -> Option<PowerSources> {
    // SAFETY: takes nothing
    let info = unsafe { IOPSCopyPowerSourcesInfo() };
    if info.is_null() {
        return None;
    }
    // SAFETY: not null, and a "Copy" function passes its reference on
    let info = unsafe { CFType::wrap_under_create_rule(info) };
    // SAFETY: the snapshot just taken
    let providing = unsafe { IOPSGetProvidingPowerSourceType(info.as_CFTypeRef()) };
    if providing.is_null() {
        return None;
    }
    // SAFETY: not null, and a "Get" function keeps its reference
    let providing = unsafe { CFString::wrap_under_get_rule(providing) }.to_string();
    Some(PowerSources { providing, internal_battery: has_internal_battery(&info) })
}

fn has_internal_battery(info: &CFType) -> bool {
    // SAFETY: the snapshot is alive
    let list: CFArrayRef = unsafe { IOPSCopyPowerSourcesList(info.as_CFTypeRef()) };
    if list.is_null() {
        return false;
    }
    // SAFETY: not null, a "Copy" function's, and an array of objects
    let list: CFArray<CFType> = unsafe { CFArray::wrap_under_create_rule(list) };
    let type_key = CFString::from_static_string("Type");
    list.iter().any(|source| {
        // SAFETY: a source of this snapshot; both are alive
        let about: CFDictionaryRef =
            unsafe { IOPSGetPowerSourceDescription(info.as_CFTypeRef(), source.as_CFTypeRef()) };
        if about.is_null() {
            return false;
        }
        // SAFETY: not null, a "Get" function's, and its keys are strings
        let about: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_get_rule(about) };
        about.find(&type_key).and_then(|t| t.downcast::<CFString>()).is_some_and(|t| t == "InternalBattery")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No sleep is caused: only that the thread starts, and ends when asked,
    /// also right after its start
    #[test]
    fn a_watch_starts_and_stops() {
        for _ in 0..20 {
            drop(SleepWatch::new(|_| {}).unwrap());
        }
        let watch = SleepWatch::new(|_| {}).unwrap();
        // Dropped on another thread than the one it was made on
        std::thread::spawn(move || drop(watch)).join().unwrap();
    }

    #[test]
    fn something_powers_the_mac() {
        assert!(power_sources().is_some_and(|p| p.providing.ends_with(" Power")));
    }
}
