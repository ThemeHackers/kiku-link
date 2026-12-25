use std::{
    mem::{align_of, offset_of, size_of},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    task::{Wake, Waker},
};

use io_kit_sys::ret::{kIOReturnIsoTooNew, kIOReturnNotResponding};

use super::*;
use crate::{platform::macos_iokit::iokit_usb::IoKitInterface, MaybeFuture};

/// A transfer the fake pipe has in flight
struct InFlight {
    start: u64,
    buffer: *mut u8,
    frames: *mut IOUSBIsocFrame,
    count: usize,
    refcon: *mut c_void,
}

#[derive(Default)]
struct FakeState {
    now: u64,
    /// What the next submissions return instead of success
    refuse: VecDeque<IOReturn>,
    /// Every start asked for, also the refused ones
    starts: Vec<u64>,
    in_flight: VecDeque<InFlight>,
}

#[derive(Default, Clone)]
struct FakePipe(Arc<Mutex<FakeState>>);

unsafe impl Send for FakePipe {}
unsafe impl Sync for FakePipe {}

impl IsochPipe for FakePipe {
    fn bus_frame(&self) -> Result<u64, IOReturn> {
        Ok(self.0.lock().unwrap().now)
    }

    unsafe fn submit(
        &self,
        start: u64,
        buffer: *mut u8,
        frames: *mut IOUSBIsocFrame,
        count: u32,
        refcon: *mut c_void,
    ) -> IOReturn {
        let mut s = self.0.lock().unwrap();
        s.starts.push(start);
        if let Some(status) = s.refuse.pop_front() {
            return status;
        }
        s.in_flight.push_back(InFlight {
            start,
            buffer,
            frames,
            count: count as usize,
            refcon,
        });
        kIOReturnSuccess
    }

    fn abort(&self) -> IOReturn {
        while !self.0.lock().unwrap().in_flight.is_empty() {
            self.complete(kIOReturnAborted, &[]);
        }
        kIOReturnSuccess
    }
}

impl FakePipe {
    /// Completes the oldest transfer. `packets`: status and data of each
    /// packet, which go where IOKit puts them.
    fn complete(&self, status: IOReturn, packets: &[(IOReturn, &[u8])]) {
        let t = self.0.lock().unwrap().in_flight.pop_front().unwrap();
        // SAFETY: what `submit` promises
        unsafe {
            let mut at = 0;
            for (i, (status, data)) in packets.iter().enumerate() {
                assert!(i < t.count);
                let frame = &mut *t.frames.add(i);
                assert!(data.len() <= frame.frReqCount as usize);
                std::ptr::copy_nonoverlapping(data.as_ptr(), t.buffer.add(at), data.len());
                frame.frStatus = *status;
                frame.frActCount = data.len() as u16;
                at += frame.frReqCount as usize;
            }
            isoch_callback(t.refcon, status, t.frames.cast());
        }
    }

    fn set_now(&self, now: u64) {
        self.0.lock().unwrap().now = now;
    }

    fn starts(&self) -> Vec<u64> {
        std::mem::take(&mut self.0.lock().unwrap().starts)
    }
}

fn stream(per_frame: usize) -> (FakePipe, Stream<FakePipe>) {
    let pipe = FakePipe::default();
    pipe.set_now(1000);
    (pipe.clone(), Stream::new(pipe, per_frame))
}

fn next(s: &mut Stream<FakePipe>) -> Option<IsochCompletion> {
    s.wait_next_complete(Duration::ZERO)
}

/// USB.h: IOReturn, UInt16, UInt16
#[test]
fn a_frame_is_laid_out_as_in_apples_header() {
    assert_eq!(size_of::<IOUSBIsocFrame>(), 8);
    assert_eq!(align_of::<IOUSBIsocFrame>(), 4);
    assert_eq!(offset_of!(IOUSBIsocFrame, frReqCount), 4);
    assert_eq!(offset_of!(IOUSBIsocFrame, frActCount), 6);
}

#[test]
fn the_list_holds_the_room_of_each_packet() {
    let list = frame_list(&[9, 0, 1023]).unwrap();
    let rooms: Vec<_> = list.iter().map(|f| f.frReqCount).collect();
    assert_eq!(rooms, [9, 0, 1023]);
    assert!(list
        .iter()
        .all(|f| f.frStatus == kIOReturnInvalid && f.frActCount == 0));
    assert!(frame_list(&[65536]).is_none());
}

#[test]
fn only_documented_intervals_are_taken() {
    assert_eq!(packets_per_frame(1000, 1), Some(1));
    assert_eq!(packets_per_frame(125, 1), Some(8));
    assert_eq!(packets_per_frame(125, 4), None);
    assert_eq!(packets_per_frame(0, 1), None);
}

#[test]
fn transfers_follow_each_other_without_a_gap() {
    let (pipe, mut s) = stream(1);
    for _ in 0..3 {
        s.submit(vec![0; 27], &[9; 3]).unwrap();
    }
    assert_eq!(pipe.starts(), [1004, 1007, 1010]);
    // Late, but in time to continue
    pipe.set_now(1011);
    s.submit(vec![0; 27], &[9; 3]).unwrap();
    assert_eq!(pipe.starts(), [1013]);
    // The stream ran dry
    pipe.set_now(1015);
    s.submit(vec![0; 27], &[9; 3]).unwrap();
    assert_eq!(pipe.starts(), [1019]);
    assert_eq!(s.pending.len(), 5);
}

#[test]
fn eight_microframes_are_one_frame() {
    let (pipe, mut s) = stream(8);
    s.submit(vec![0; 9 * 24], &[9; 24]).unwrap();
    s.submit(vec![0; 9 * 8], &[9; 8]).unwrap();
    s.submit(vec![0; 9 * 8], &[9; 8]).unwrap();
    assert_eq!(pipe.starts(), [1004, 1007, 1008]);
    // Not a whole frame, or nothing at all
    let bad = Err(kIOReturnBadArgument as u32);
    assert_eq!(s.submit(vec![0; 9], &[9]), bad);
    assert_eq!(s.submit(Vec::new(), &[]), bad);
    assert_eq!(s.pending.len(), 3);
}

#[test]
fn a_start_that_is_too_late_is_tried_further_ahead() {
    let (pipe, mut s) = stream(1);
    pipe.0.lock().unwrap().refuse = [kIOReturnIsoTooOld; 2].into();
    s.submit(vec![1], &[1]).unwrap();
    assert_eq!(pipe.starts(), [1004, 1008, 1016]);
    // The lead stays, for the next time the stream starts
    pipe.set_now(2000);
    s.submit(vec![1], &[1]).unwrap();
    assert_eq!(pipe.starts(), [2016]);
    // Not for ever
    pipe.set_now(3000);
    pipe.0.lock().unwrap().refuse = [kIOReturnIsoTooOld; 9].into();
    assert_eq!(s.submit(vec![1], &[1]), Err(kIOReturnIsoTooOld as u32));
    assert_eq!(pipe.starts(), [3016, 3032]);
    assert_eq!(s.pending.len(), 2);
}

#[test]
fn a_refused_transfer_leaves_the_others_alone() {
    let (pipe, mut s) = stream(1);
    s.submit(vec![1], &[1]).unwrap();
    pipe.0.lock().unwrap().refuse = [kIOReturnIsoTooNew].into();
    assert_eq!(s.submit(vec![2], &[1]), Err(kIOReturnIsoTooNew as u32));
    s.submit(vec![3], &[1]).unwrap();
    // No gap where the refused one would have been
    assert_eq!(pipe.starts(), [1004, 1005, 1005]);
    pipe.complete(kIOReturnSuccess, &[(kIOReturnSuccess, &[1])]);
    pipe.complete(kIOReturnSuccess, &[(kIOReturnSuccess, &[3])]);
    assert_eq!(next(&mut s).unwrap().buffer, [1]);
    assert_eq!(next(&mut s).unwrap().buffer, [3]);
    assert!(next(&mut s).is_none());
}

#[test]
fn a_completion_tells_what_each_packet_brought() {
    let (pipe, mut s) = stream(1);
    s.submit(vec![0; 16], &[4; 4]).unwrap();
    assert!(next(&mut s).is_none());
    // The last packet is one IOKit did not get to
    pipe.complete(
        kIOReturnUnderrun,
        &[
            (kIOReturnSuccess, &[1, 2, 3, 4]),
            (kIOReturnUnderrun, &[5]),
            (kIOReturnNotResponding, &[]),
        ],
    );
    let c = next(&mut s).unwrap();
    assert_eq!(c.status, Ok(()));
    assert_eq!(c.buffer.len(), 16);
    assert_eq!(c.buffer[..5], [1, 2, 3, 4, 5]);
    let packets: Vec<_> = c
        .packets
        .iter()
        .map(|p| (p.length, p.actual_length, p.status))
        .collect();
    assert_eq!(
        packets,
        [
            (4, 4, 0),
            (4, 1, 0),
            (4, 0, kIOReturnNotResponding),
            (4, 0, kIOReturnInvalid)
        ]
    );
}

#[test]
fn a_transfer_fails_without_a_good_packet() {
    let good = frame_list(&[1, 1]).map(|mut l| {
        l[1].frStatus = kIOReturnSuccess;
        l
    });
    let good = good.unwrap();
    let bad = frame_list(&[1, 1]).unwrap();
    let error = |e: IOReturn| Err(e as u32);
    let failed = kIOReturnNotResponding;
    assert_eq!(transfer_result(failed, &good), Ok(()));
    assert_eq!(transfer_result(failed, &bad), error(failed));
    // Cut off, whatever came before
    for e in [kIOReturnAborted, kIOReturnNoDevice] {
        assert_eq!(transfer_result(e, &good), error(e));
    }
    assert!(is_disconnected(0xE000_02C0) && is_disconnected(0xE000_02D9));
    assert!(!is_disconnected(kIOReturnAborted as u32) && !is_disconnected(failed as u32));
}

#[test]
fn cancelled_transfers_come_back_and_the_stream_starts_anew() {
    let (pipe, mut s) = stream(1);
    for _ in 0..3 {
        s.submit(vec![0; 9], &[9]).unwrap();
    }
    s.cancel_all();
    for _ in 0..3 {
        let c = next(&mut s).unwrap();
        assert_eq!(c.status, Err(kIOReturnAborted as u32));
    }
    assert!(next(&mut s).is_none() && s.pending.is_empty());
    pipe.starts();
    s.submit(vec![0; 9], &[9]).unwrap();
    assert_eq!(pipe.starts(), [1004]);
}

/// The memory belongs to IOKit until the callback, also without the endpoint
#[test]
fn a_transfer_outlives_its_endpoint() {
    let (pipe, mut s) = stream(1);
    s.submit(vec![0; 2], &[2]).unwrap();
    let transfer = pipe.0.lock().unwrap().in_flight.pop_front().unwrap();
    let inner = Arc::downgrade(&s.inner);
    // The fake has nothing left to abort
    drop(s);
    assert!(inner.upgrade().is_some());
    assert_eq!(transfer.start, 1004);
    pipe.0.lock().unwrap().in_flight.push_back(transfer);
    pipe.complete(kIOReturnAborted, &[(kIOReturnSuccess, &[1, 2])]);
    assert!(inner.upgrade().is_none());
}

#[test]
fn a_completion_on_another_thread_wakes_the_task() {
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);

    let (pipe, mut s) = stream(1);
    s.submit(vec![0], &[1]).unwrap();
    assert!(s.poll_next_complete(&mut cx).is_pending());
    let other = pipe.clone();
    std::thread::spawn(move || other.complete(kIOReturnSuccess, &[(kIOReturnSuccess, &[7])]))
        .join()
        .unwrap();
    assert_eq!(count.0.load(Ordering::SeqCst), 1);
    let Poll::Ready(c) = s.poll_next_complete(&mut cx) else {
        panic!("not completed");
    };
    assert_eq!(c.buffer, [7]);
}

/// The two questions to IOKit that work without opening the interface, on
/// whatever USB devices this Mac has. Passes without any, and says so. The
/// bus of a virtual Mac answers, but its frame number stands still.
#[test]
fn a_real_interface_tells_the_time_of_its_bus() {
    let devices = match crate::list_devices().wait() {
        Ok(devices) => devices,
        Err(e) => return println!("no list of USB devices: {e}"),
    };
    let mut asked = 0;
    for info in devices {
        let Ok(service) = super::super::service_by_registry_id(info.registry_id) else {
            continue;
        };
        let Ok(device) = super::super::IoKitDevice::new(&service) else {
            continue;
        };
        let Ok(interfaces) = device.create_interface_iterator() else {
            continue;
        };
        for interface in interfaces.filter_map(|i| IoKitInterface::new(i).ok()) {
            let time = interface.frame_list_time().unwrap();
            assert!(time == 1000 || time == 125, "{time}");
            let before = interface.bus_frame().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            let after = interface.bus_frame().unwrap();
            println!("{time} us a frame, bus frame {before}, 50 ms later {after}");
            assert!(after >= before);
            asked += 1;
        }
    }
    println!("{asked} USB interface(s) asked");
}
