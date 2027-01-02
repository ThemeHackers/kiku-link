//! The driver's private device: the handshake, and a thread that keeps reads
//! pending the way the app will.

use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

use audio_driver_proto::rate::MAX_PPB;
use audio_driver_proto::{
    Format, MAX_READ, MAX_TARGET_US, MAX_WRITE, PacketHeader, Status, VersionInfo, WriteHeader, Written, ioctl,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL, WaitForSingleObject,
};
use windows::core::{HRESULT, PCWSTR, Result};

use crate::wasapi::now;

const ERROR_IO_PENDING: HRESULT = HRESULT::from_win32(997);
const ERROR_SHARING_VIOLATION: HRESULT = HRESULT::from_win32(32);
const ERROR_INVALID_DATA: HRESULT = HRESULT::from_win32(13);

/// A completed read
pub struct Packet {
    pub header: PacketHeader,
    pub audio: Vec<u8>,
    /// When the reading thread got it (100 ns units)
    pub arrived: u64,
}

pub struct Device(HANDLE);

// SAFETY: a file handle may be used from any thread.
unsafe impl Send for Device {}
// SAFETY: as above.
unsafe impl Sync for Device {}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: opened by open(), closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// AUDIO_CHECK_CABLE chooses the cable by its number; without it, the one
/// with the lowest number is used
pub fn wanted_cable() -> std::result::Result<Option<u32>, String> {
    match std::env::var("AUDIO_CHECK_CABLE") {
        Ok(text) => text.parse().map(Some).map_err(|_| "AUDIO_CHECK_CABLE is not a number".into()),
        Err(_) => Ok(None),
    }
}

impl Device {
    /// Opens the device and checks the protocol
    pub fn open() -> std::result::Result<Self, String> {
        let path = audio_cables::private_device::path(wanted_cable()?).map_err(|e| e.to_string())?;
        // SAFETY: the path ends with a zero.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        };
        let device = Self(handle.map_err(|e| format!("opening the private device: {e}"))?);
        let mut answer = [0; VersionInfo::SIZE];
        let length = device.call(ioctl::GET_VERSION, &mut answer).map_err(|e| format!("GET_VERSION: {e}"))?;
        let version = VersionInfo::decode(&answer[..length]).ok_or("GET_VERSION: wrong length")?;
        version.compatible().map_err(|e| e.to_string())?;
        Ok(device)
    }

    pub fn status(&self) -> std::result::Result<Status, String> {
        let mut answer = [0; Status::SIZE];
        let length = self.call(ioctl::GET_STATUS, &mut answer).map_err(|e| format!("GET_STATUS: {e}"))?;
        Status::decode(&answer[..length]).ok_or_else(|| "GET_STATUS: a wrong answer".into())
    }

    /// One request, waited for
    pub fn call(&self, code: u32, output: &mut [u8]) -> Result<usize> {
        self.call_with(code, &[], output)
    }

    fn call_with(&self, code: u32, input: &[u8], output: &mut [u8]) -> Result<usize> {
        let mut slot = Slot::new()?;
        // SAFETY: the slot and both buffers live until finish() returns.
        unsafe {
            slot.start(self, code, input, output.as_mut_ptr(), output.len())?;
            slot.finish(self)
        }
    }

    /// Puts audio on the microphone. `input`: the header and the audio
    pub fn write(&self, input: &[u8]) -> Result<Written> {
        let mut answer = [0; Written::SIZE];
        let length = self.call_with(ioctl::WRITE, input, &mut answer)?;
        Written::decode(&answer[..length]).ok_or_else(|| ERROR_INVALID_DATA.into())
    }

    /// Makes the cable faster than the PC's clock, in parts per billion. Only
    /// the handle that reads or writes may.
    pub fn set_rate(&self, ppb: i32) -> Result<()> {
        self.call_with(ioctl::SET_RATE, &ppb.to_le_bytes(), &mut []).map(|_| ())
    }
}

/// One overlapped request at a time
struct Slot(Box<OVERLAPPED>);

impl Slot {
    fn new() -> Result<Self> {
        // SAFETY: plain call.
        let event = unsafe { CreateEventW(None, true, false, None)? };
        Ok(Self(Box::new(OVERLAPPED { hEvent: event, ..Default::default() })))
    }

    /// # Safety
    /// The slot and both buffers stay in place until finish() returns.
    unsafe fn start(&mut self, device: &Device, code: u32, input: &[u8], buffer: *mut u8, length: usize) -> Result<()> {
        let taken = (!input.is_empty()).then_some(input.as_ptr().cast());
        // SAFETY: guaranteed by the caller.
        let sent = unsafe {
            DeviceIoControl(
                device.0,
                code,
                taken,
                input.len() as u32,
                Some(buffer.cast()),
                length as u32,
                None,
                Some(&raw mut *self.0),
            )
        };
        match sent {
            Err(e) if e.code() != ERROR_IO_PENDING => Err(e),
            _ => Ok(()),
        }
    }

    /// Waits for the request and returns how many bytes it returned
    fn finish(&self, device: &Device) -> Result<usize> {
        let mut bytes = 0;
        // SAFETY: start() used this structure.
        unsafe { GetOverlappedResult(device.0, &raw const *self.0, &mut bytes, true)? };
        Ok(bytes as usize)
    }

    /// Whether the request ends within `ms`, in whatever way
    fn ended(&self, ms: u32) -> bool {
        // SAFETY: the event is this slot's.
        unsafe { WaitForSingleObject(self.0.hEvent, ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        // SAFETY: created by new(), closed once.
        let _ = unsafe { CloseHandle(self.0.hEvent) };
    }
}

/// Keeps reads pending until it is stopped
pub struct Recorder {
    device: Arc<Device>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<std::result::Result<Vec<Packet>, String>>,
}

impl Recorder {
    pub fn start(pending: usize) -> std::result::Result<Self, String> {
        let device = Arc::new(Device::open()?);
        let stop = Arc::new(AtomicBool::new(false));
        let (on_device, on_stop) = (device.clone(), stop.clone());
        let (started, ready) = channel();
        let thread = std::thread::spawn(move || record(&on_device, &on_stop, pending, &started));
        // The first reads are pending before anything plays. If they fail,
        // the thread ends without a word, and finish() says why.
        let _ = ready.recv();
        Ok(Self { device, stop, thread })
    }

    /// Makes the cable faster than the PC's clock, in parts per billion
    pub fn set_rate(&self, ppb: i32) -> std::result::Result<(), String> {
        self.device.set_rate(ppb).map_err(|e| format!("SET_RATE: {e}"))
    }

    pub fn finish(self) -> std::result::Result<Vec<Packet>, String> {
        self.stop.store(true, Ordering::Release);
        // Again and again: the thread may just be sending a read that this
        // does not reach yet
        while !self.thread.is_finished() {
            // SAFETY: cancels this process's requests on the handle.
            let _ = unsafe { CancelIoEx(self.device.0, None) };
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self.thread.join().map_err(|_| "the reading thread panicked")?
    }
}

fn record(
    device: &Device,
    stop: &AtomicBool,
    pending: usize,
    ready: &Sender<()>,
) -> std::result::Result<Vec<Packet>, String> {
    // SAFETY: plain call on this thread.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) }.map_err(|e| e.to_string())?;
    let mut slots = Vec::new();
    for _ in 0..pending {
        slots.push((Slot::new().map_err(|e| e.to_string())?, vec![0; MAX_READ]));
    }
    let mut packets = Vec::new();
    let mut result = Ok(());
    let mut started = 0;
    for (slot, buffer) in &mut slots {
        // SAFETY: the slots outlive the requests: every started one is
        // finished below, and nothing moves the buffers' memory.
        match unsafe { slot.start(device, ioctl::READ, &[], buffer.as_mut_ptr(), buffer.len()) } {
            Ok(()) => started += 1,
            Err(e) => {
                result = Err(format!("READ: {e}"));
                break;
            }
        }
    }
    let mut running = result.is_ok();
    if running {
        let _ = ready.send(());
    }
    let mut open = started;
    let mut at = 0;
    while open > 0 {
        let (slot, buffer) = &mut slots[at];
        at = (at + 1) % started;
        let read = slot.finish(device);
        let arrived = now();
        open -= 1;
        if running {
            match read {
                Ok(length) => match PacketHeader::split(&buffer[..length]) {
                    Some((header, audio)) => packets.push(Packet { header, audio: audio.to_vec(), arrived }),
                    None => result = Err("a read with a header that makes no sense".into()),
                },
                Err(_) if stop.load(Ordering::Acquire) => {}
                Err(e) => result = Err(format!("READ: {e}")),
            }
        }
        if stop.load(Ordering::Acquire) || result.is_err() {
            if running {
                running = false;
                // SAFETY: cancels the reads that are still pending.
                let _ = unsafe { CancelIoEx(device.0, None) };
            }
            continue;
        }
        // SAFETY: as above.
        match unsafe { slot.start(device, ioctl::READ, &[], buffer.as_mut_ptr(), buffer.len()) } {
            Ok(()) => open += 1,
            Err(e) => result = Err(format!("READ: {e}")),
        }
    }
    result.map(|()| packets)
}

/// Requests the driver has to refuse, a second reader, and reads that are
/// cancelled over and over
pub fn misuse() -> std::result::Result<(), String> {
    let device = Device::open()?;
    // Asking is open to several handles, reading to the first one that does
    let recorder = Recorder::start(1)?;
    if !device.status()?.reader {
        return Err("the status does not know the reader".into());
    }
    match device.call(ioctl::READ, &mut vec![0; MAX_READ]) {
        Err(e) if e.code() == ERROR_SHARING_VIOLATION => println!("refused a second reader"),
        Err(e) => return Err(format!("a second reader got another error: {e}")),
        Ok(_) => return Err("two handles read at the same time".into()),
    }
    match device.set_rate(0) {
        Err(e) if e.code() == ERROR_SHARING_VIOLATION => println!("refused a rate from another handle"),
        Err(e) => return Err(format!("a rate from another handle got another error: {e}")),
        Ok(()) => return Err("a handle that does not read changed the rate".into()),
    }
    for ppb in [MAX_PPB + 1, i32::MIN] {
        if recorder.set_rate(ppb).is_ok() {
            return Err(format!("the driver accepted a rate of {ppb} ppb"));
        }
    }
    recorder.set_rate(-MAX_PPB)?;
    if device.status()?.rate_ppb != -MAX_PPB {
        return Err("the status does not know the rate".into());
    }
    let silence = silence(48_000, 480);
    match device.write(&silence) {
        Err(e) if e.code() == ERROR_SHARING_VIOLATION => println!("refused a writer beside the reader"),
        Err(e) => return Err(format!("a writer beside the reader got another error: {e}")),
        Ok(_) => return Err("the driver took audio while another handle reads".into()),
    }
    recorder.finish()?;
    let after = device.status()?;
    if after.reader || after.rate_ppb != 0 {
        return Err("the reader or its rate is still there after its handle closed".into());
    }
    let mut buffer = vec![0; MAX_READ + 1];
    for (what, code, length) in [
        ("GET_VERSION with a short buffer", ioctl::GET_VERSION, VersionInfo::SIZE - 1),
        ("READ without a buffer", ioctl::READ, 0),
        ("GET_STATUS with a short buffer", ioctl::GET_STATUS, Status::SIZE - 1),
        ("READ with a header's room only", ioctl::READ, PacketHeader::SIZE),
        ("READ with too much room", ioctl::READ, MAX_READ + 1),
        ("an unknown code", ioctl::WRITE + 4, 100),
        ("WRITE without a header", ioctl::WRITE, 100),
        ("SET_RATE without a rate", ioctl::SET_RATE, 0),
        ("READ as a buffered request", ioctl::READ & !3, MAX_READ),
    ] {
        match device.call(code, &mut buffer[..length]) {
            Ok(_) => return Err(format!("the driver accepted {what}")),
            Err(e) => println!("refused {what}: {:#010X}", e.code().0),
        }
    }
    drop(device);
    writers()?;
    for _ in 0..200 {
        let recorder = Recorder::start(16)?;
        recorder.finish()?;
    }
    println!("PASS: 200 rounds of 16 cancelled reads");
    late_reads()
}

/// Handles that close under threads which still send reads: none of the reads
/// may stay behind, and the closed handle must not keep the cable
fn late_reads() -> std::result::Result<(), String> {
    const ROUNDS: u64 = 3_000;
    /// Reads of one thread at most
    const MOST: usize = 200;
    let watcher = Device::open()?;
    let (mut stuck, mut owners, mut sent) = (0, 0, 0);
    for round in 0..ROUNDS {
        let device = Device::open()?;
        // Until the handle is gone. Nothing else opens one meanwhile
        let handle = device.0.0 as usize;
        let threads: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(move || {
                    // Closed by the main thread
                    let device = ManuallyDrop::new(Device(HANDLE(handle as *mut _)));
                    let mut reads = Vec::with_capacity(MOST);
                    while reads.len() < MOST {
                        let (mut slot, mut buffer) = (Slot::new()?, vec![0; 4096]);
                        // SAFETY: both live until the request is complete, or
                        // for ever if it does not end.
                        if unsafe { slot.start(&device, ioctl::READ, &[], buffer.as_mut_ptr(), buffer.len()) }.is_err()
                        {
                            break;
                        }
                        reads.push((slot, buffer));
                    }
                    let sent = reads.len();
                    let mut stuck = 0;
                    for (slot, buffer) in reads {
                        if !slot.ended(2_000) {
                            stuck += 1;
                            std::mem::forget((slot, buffer));
                        }
                    }
                    Result::Ok((sent, stuck))
                })
            })
            .collect();
        // Not at the same moment every time
        let until = now() + 500 + round % 100 * 50;
        while now() < until {
            std::hint::spin_loop();
        }
        drop(device);
        for thread in threads {
            let (more, left) = thread.join().map_err(|_| "a reading thread panicked")?.map_err(|e| e.to_string())?;
            sent += more;
            stuck += left;
        }
        owners += u32::from(watcher.status()?.reader);
    }
    println!("{sent} reads sent");
    if stuck > 0 || owners > 0 {
        return Err(format!(
            "handles that closed under reading threads left {stuck} reads and kept the cable {owners} times, \
             in {ROUNDS} rounds"
        ));
    }
    println!("PASS: {ROUNDS} handles closed under 4 threads that sent reads");
    Ok(())
}

/// A write of `frames` silent 16-bit frames
fn silence(sample_rate: u32, frames: usize) -> Vec<u8> {
    let format = Format { sample_rate, channels: 2, container_bits: 16, valid_bits: 16 };
    let mut input = WriteHeader { format, target_us: 40_000 }.to_bytes().to_vec();
    input.resize(input.len() + frames * format.block(), 0);
    input
}

/// What the driver has to refuse of a program that writes, and what it has to
/// forget when that one closes its handle
fn writers() -> std::result::Result<(), String> {
    let (writer, other) = (Device::open()?, Device::open()?);
    let good = silence(48_000, 480);
    writer.write(&good).map_err(|e| format!("WRITE: {e}"))?;
    let status = other.status()?;
    if status.writer.is_none_or(|f| f.sample_rate != 48_000) || status.reader {
        return Err("the status does not know the writer".into());
    }
    for (what, result) in [
        ("a second writer", other.write(&good).map(|_| ())),
        ("a reader beside the writer", other.call(ioctl::READ, &mut vec![0; MAX_READ]).map(|_| ())),
        ("the writer that also reads", writer.call(ioctl::READ, &mut vec![0; MAX_READ]).map(|_| ())),
        ("a rate from another handle", other.set_rate(0)),
    ] {
        match result {
            Err(e) if e.code() == ERROR_SHARING_VIOLATION => println!("refused {what}"),
            Err(e) => return Err(format!("{what} got another error: {e}")),
            Ok(()) => return Err(format!("the driver accepted {what}")),
        }
    }
    let changed = |at: usize, value: u8| {
        let mut input = good.clone();
        input[at] = value;
        input
    };
    let far = {
        let mut input = good.clone();
        input[12..16].copy_from_slice(&(MAX_TARGET_US + 1).to_le_bytes());
        input
    };
    for (what, input) in [
        ("half a header", good[..WriteHeader::SIZE / 2].to_vec()),
        ("a part of a frame", good[..good.len() - 1].to_vec()),
        ("too much audio", silence(48_000, (MAX_WRITE - WriteHeader::SIZE) / 4 + 1)),
        ("16 kHz", silence(16_000, 160)),
        ("one channel", changed(4, 1)),
        ("24-bit containers", changed(6, 24)),
        ("more bits than the container has", changed(8, 17)),
        ("a reserved field", changed(10, 1)),
        ("a target that is too long", far),
    ] {
        match writer.write(&input) {
            Ok(_) => return Err(format!("the driver accepted {what} in a write")),
            Err(e) => println!("refused a write with {what}: {:#010X}", e.code().0),
        }
    }
    // Neither the longest write nor an empty one is a problem
    writer.write(&silence(48_000, (MAX_WRITE - WriteHeader::SIZE) / 4)).map_err(|e| format!("a long WRITE: {e}"))?;
    writer.write(&silence(96_000, 0)).map_err(|e| format!("an empty WRITE: {e}"))?;
    writer.set_rate(MAX_PPB).map_err(|e| format!("SET_RATE of the writer: {e}"))?;
    drop(writer);
    let after = other.status()?;
    if after.writer.is_some() || after.rate_ppb != 0 {
        return Err("the writer or its rate is still there after its handle closed".into());
    }
    drop(other);
    // Handles that close while writes are on their way
    for _ in 0..200 {
        let device = Arc::new(Device::open()?);
        device.write(&good).map_err(|e| format!("WRITE: {e}"))?;
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (device, good) = (device.clone(), good.clone());
                std::thread::spawn(move || (0..20).try_for_each(|_| device.write(&good).map(|_| ())))
            })
            .collect();
        drop(device);
        for thread in threads {
            thread.join().map_err(|_| "a writing thread panicked")?.map_err(|e| format!("WRITE: {e}"))?;
        }
    }
    if Device::open()?.status()?.writer.is_some() {
        return Err("a writer is still there after all handles closed".into());
    }
    println!("PASS: 200 rounds of 4 writing threads");
    late_requests(&good)
}

/// Handles that close under threads which still write and set the rate: a
/// request that is on its way then must not leave a writer or a rate behind
fn late_requests(good: &[u8]) -> std::result::Result<(), String> {
    const ROUNDS: u32 = 3_000;
    let watcher = Device::open()?;
    let (mut writers, mut rates, mut cut_off) = (0, 0, 0);
    for round in 0..ROUNDS {
        let device = Device::open()?;
        device.write(good).map_err(|e| format!("round {round}: WRITE: {e}"))?;
        // Until the handle is gone. Nothing else opens one meanwhile
        let handle = device.0.0 as usize;
        let threads: Vec<_> = (0..4)
            .map(|n| {
                let good = good.to_vec();
                std::thread::spawn(move || {
                    // Closed by the main thread
                    let device = ManuallyDrop::new(Device(HANDLE(handle as *mut _)));
                    let request = || if n == 3 { device.set_rate(1_000) } else { device.write(&good).map(|_| ()) };
                    (0..100_000).find_map(|_| request().err())
                })
            })
            .collect();
        // Not at the same moment every time
        let until = now() + u64::from(round % 100) * 50;
        while now() < until {
            std::hint::spin_loop();
        }
        drop(device);
        for thread in threads {
            cut_off += u32::from(thread.join().map_err(|_| "a writing thread panicked")?.is_some());
        }
        let status = watcher.status()?;
        writers += u32::from(status.writer.is_some());
        rates += u32::from(status.rate_ppb != 0);
    }
    if cut_off != ROUNDS * 4 {
        return Err(format!("only {cut_off} of {} threads noticed that their handle closed", ROUNDS * 4));
    }
    if writers + rates > 0 {
        return Err(format!(
            "handles that closed under writing threads left a writer {writers} times and a rate {rates} times, \
             in {ROUNDS} rounds"
        ));
    }
    println!("PASS: {ROUNDS} handles closed under 4 threads that used them");
    Ok(())
}

/// Ends the process with reads pending, or as the one that writes
pub fn abandon(writes: bool) -> ! {
    if writes {
        let device = Device::open().and_then(|d| match d.write(&silence(48_000, 480)) {
            Ok(_) => Ok(d),
            Err(e) => Err(e.to_string()),
        });
        println!("leaving as the writer: {}", if device.is_ok() { "ok" } else { "no device" });
        std::process::exit(i32::from(device.is_err()))
    }
    let recorder = Recorder::start(16);
    println!("leaving with 16 pending reads: {}", if recorder.is_ok() { "ok" } else { "no device" });
    std::process::exit(i32::from(recorder.is_err()))
}
