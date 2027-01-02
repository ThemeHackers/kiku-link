//! Tells of USB devices that come and go, through nusb's watch on IOKit's
//! notifications. What an event says is made in `macos_usb`, where it is
//! tested on every system.
//!
//! Not run on a Mac yet. Opening an adapter does not re-enumerate it
//! (hci-transport's `usb_link::iokit` never resets one), so BlueCaster should
//! cause no events of its own.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{JoinHandle, Thread};

use futures_core::Stream as _;
use nusb::hotplug::{HotplugEvent, HotplugWatch};
use nusb::{DeviceId, MaybeFuture as _};
use os_api::adapters::{AdapterCallback, AdapterWatch};

use crate::macos_usb::{Listed, Present};

/// Wakes the watch's thread. A wake before it parks is not lost.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Hands events out until `stop` is set and the thread unparked
fn run(mut events: HotplugWatch, mut present: Present<DeviceId>, stop: &AtomicBool, callback: &AdapterCallback) {
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    while !stop.load(Ordering::Acquire) {
        match Pin::new(&mut events).poll_next(&mut context) {
            Poll::Ready(Some(HotplugEvent::Connected(device))) => {
                present.arrived(device.id(), &Listed::from(&device)).into_iter().for_each(callback);
            }
            Poll::Ready(Some(HotplugEvent::Disconnected(id))) => {
                present.left(id).into_iter().for_each(callback);
            }
            // It never ends by itself
            Poll::Ready(None) => return,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// Until it is dropped
pub(crate) struct Watch {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AdapterWatch for Watch {}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

pub(crate) fn watch(callback: AdapterCallback) -> io::Result<Watch> {
    // Before the list, so that no device is missed between the two
    let events = nusb::watch_devices()?;
    let present = Present::new(nusb::list_devices().wait()?.map(|d| (d.id(), Listed::from(&d))));
    let stop = Arc::new(AtomicBool::new(false));
    let its_stop = stop.clone();
    let thread = std::thread::Builder::new()
        .name("usb-events".into())
        .spawn(move || run(events, present, &its_stop, &callback))?;
    Ok(Watch { stop, thread: Some(thread) })
}
