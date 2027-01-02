//! A cable through WASAPI: finding its ends, their formats, one playing and
//! one recording stream.

use std::time::Duration;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED,
    AUDCLNT_SHAREMODE, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    DEVICE_STATE_ACTIVE, EDataFlow, ENDPOINT_HARDWARE_SUPPORT_MUTE, ENDPOINT_HARDWARE_SUPPORT_VOLUME,
    IAudioCaptureClient, IAudioClient, IAudioClient3, IAudioClock, IAudioRenderClient, IDeviceTopology, IMMDevice,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0, eCapture, eRender,
};
use windows::Win32::Media::KernelStreaming::{
    KSDATAFORMAT_SUBTYPE_PCM, SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL, WaitForSingleObject,
};
use windows::core::{GUID, HRESULT, Result};

use crate::rights::{Protected, Rights};

/// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
const SUBTYPE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// COM, and a priority that keeps other programs from delaying the audio
pub fn init() -> Result<()> {
    // SAFETY: once on every thread that plays or records.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL)
    }
}

/// A stereo format
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub container: u16,
    pub valid: u16,
    pub float: bool,
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = if self.float { "float" } else { "int" };
        write!(f, "{} Hz {}/{} {kind}", self.rate, self.valid, self.container)
    }
}

impl Format {
    pub fn block(&self) -> usize {
        2 * usize::from(self.container / 8)
    }

    /// "48000:24:32", "48000:32f"
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(':');
        let rate = parts.next()?.parse().ok()?;
        let valid = parts.next()?;
        let float = valid.ends_with('f');
        let valid = valid.trim_end_matches('f').parse().ok()?;
        let container = parts.next().map_or(Some(valid), |c| c.parse().ok())?;
        Some(Self { rate, container, valid, float })
    }

    fn wave(&self) -> WAVEFORMATEXTENSIBLE {
        let block = self.block() as u16;
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: 2,
                nSamplesPerSec: self.rate,
                nAvgBytesPerSec: self.rate * u32::from(block),
                nBlockAlign: block,
                wBitsPerSample: self.container,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: self.valid },
            dwChannelMask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
            SubFormat: if self.float { SUBTYPE_FLOAT } else { KSDATAFORMAT_SUBTYPE_PCM },
        }
    }

    /// # Safety
    /// `wave` points at a valid WAVEFORMATEX with its extension.
    unsafe fn read(wave: *const WAVEFORMATEX) -> Self {
        // SAFETY: guaranteed by the caller; the structures are packed.
        unsafe {
            let w = wave.read_unaligned();
            let extended = w.wFormatTag == WAVE_FORMAT_EXTENSIBLE as u16;
            let (valid, sub) = if extended {
                let e = wave.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned();
                (e.Samples.wValidBitsPerSample, e.SubFormat)
            } else {
                (w.wBitsPerSample, GUID::zeroed())
            };
            Self {
                rate: w.nSamplesPerSec,
                container: w.wBitsPerSample,
                valid,
                float: sub == SUBTYPE_FLOAT || w.wFormatTag == 3,
            }
        }
    }
}

/// The performance counter in 100 ns units, as IAudioClock reports it
pub fn now() -> u64 {
    let mut counter = 0;
    // SAFETY: the pointer is valid; the call does not fail on Windows XP and later.
    let _ = unsafe { QueryPerformanceCounter(&mut counter) };
    to_hns(counter.cast_unsigned())
}

/// A performance counter value in 100 ns units
pub fn to_hns(counter: u64) -> u64 {
    let mut frequency = 0;
    // SAFETY: as in now().
    let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
    (u128::from(counter) * 10_000_000 / u128::from(frequency.cast_unsigned())) as u64
}

/// Every active endpoint of one kind with its name
pub fn endpoints(flow: EDataFlow) -> Result<Vec<(String, IMMDevice)>> {
    // SAFETY: plain COM calls on live interfaces.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = all.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        (0..list.GetCount()?)
            .map(|i| {
                let device = list.Item(i)?;
                let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                Ok((name, device))
            })
            .collect()
    }
}

/// The speaker of cable AUDIO_CHECK_CABLE, or of the one with the lowest
/// number; with AUDIO_CHECK_DEVICE, the endpoint whose name contains that, to
/// compare with another driver
pub fn speaker() -> std::result::Result<IMMDevice, String> {
    endpoint(eRender)
}

/// The other end of the cable, found in the same way
pub fn microphone() -> std::result::Result<IMMDevice, String> {
    endpoint(eCapture)
}

fn endpoint(flow: EDataFlow) -> std::result::Result<IMMDevice, String> {
    let all = endpoints(flow).map_err(|e| format!("enumerating endpoints: {e}"))?;
    if let Ok(wanted) = std::env::var("AUDIO_CHECK_DEVICE") {
        let found = all.into_iter().find(|(name, _)| name.contains(&wanted));
        return found.map(|(_, device)| device).ok_or_else(|| format!("no active {wanted} endpoint"));
    }
    let wanted = crate::reader::wanted_cable()?;
    all.into_iter()
        .filter_map(|(_, device)| cable_of(&device).map(|n| (n, device)))
        .filter(|(n, _)| wanted.is_none_or(|w| w == *n))
        .min_by_key(|(n, _)| *n)
        .map(|(_, device)| device)
        .ok_or_else(|| "the cable has no active endpoint".into())
}

/// The number of the cable an endpoint belongs to. Its names can be equal,
/// the path of the device behind it cannot.
pub fn cable_of(device: &IMMDevice) -> Option<u32> {
    // SAFETY: plain COM calls on live interfaces; the text is freed after its
    // use.
    let path = unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None).ok()?;
        let path = topology.GetConnector(0).ok()?.GetDeviceIdConnectedTo().ok()?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        text.ok()?
    };
    cable_in(&path)
}

/// The cable's number in a path like
/// `{2}.\\?\root#bluecasteraudio#0001#{6994ad04-...}\speaker0`
fn cable_in(path: &str) -> Option<u32> {
    let mut parts = path.split('#').map(|part| part.rsplit('\\').next().unwrap_or(part));
    let id = [parts.next()?, parts.next()?, parts.next()?].join("\\");
    audio_driver_proto::cable::number(&id)
}

pub fn client(device: &IMMDevice) -> Result<IAudioClient> {
    // SAFETY: the device is live.
    unsafe { device.Activate(CLSCTX_ALL, None) }
}

/// The master volume at 0 dB and unmuted, so that Windows does not scale the
/// samples
pub fn full_volume(device: &IMMDevice) -> Result<()> {
    // SAFETY: plain COM calls on a live interface.
    unsafe {
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        volume.SetMute(false, std::ptr::null())?;
        volume.SetMasterVolumeLevelScalar(1.0, std::ptr::null())
    }
}

/// The volume of an endpoint, and what it was before
pub struct Volume {
    volume: IAudioEndpointVolume,
    levels: [f32; 2],
    muted: bool,
}

impl Volume {
    pub fn of(device: &IMMDevice) -> Result<Self> {
        // SAFETY: plain COM calls on a live interface.
        unsafe {
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let levels = [volume.GetChannelVolumeLevel(0)?, volume.GetChannelVolumeLevel(1)?];
            let muted = volume.GetMute()?.as_bool();
            Ok(Self { volume, levels, muted })
        }
    }

    /// The lowest and the highest level and the step, in dB; and whether the
    /// driver does both the volume and the mute
    pub fn range(&self) -> Result<([f32; 3], bool)> {
        let mut range = [0.0; 3];
        let [min, max, step] = &mut range;
        // SAFETY: as above.
        let hardware = unsafe {
            self.volume.GetVolumeRange(min, max, step)?;
            self.volume.QueryHardwareSupport()?
        };
        let both = ENDPOINT_HARDWARE_SUPPORT_VOLUME | ENDPOINT_HARDWARE_SUPPORT_MUTE;
        Ok((range, hardware & both == both))
    }

    /// `levels`: left and right, in dB
    pub fn set(&self, levels: [f32; 2], muted: bool) -> Result<()> {
        // SAFETY: as above.
        unsafe {
            for (channel, level) in (0..).zip(levels) {
                self.volume.SetChannelVolumeLevel(channel, level, std::ptr::null())?;
            }
            self.volume.SetMute(muted, std::ptr::null())
        }
    }

    pub fn restore(&self) -> Result<()> {
        self.set(self.levels, self.muted)
    }
}

/// The loudest sample of the endpoint's last period, 0 to 1
pub fn peak(device: &IMMDevice) -> Result<f32> {
    // SAFETY: plain COM calls on a live interface.
    unsafe { device.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)?.GetPeakValue() }
}

/// The format the audio engine mixes in
pub fn mix_format(client: &IAudioClient) -> Result<Format> {
    // SAFETY: GetMixFormat returns a format the caller frees.
    unsafe {
        let wave = client.GetMixFormat()?;
        let format = Format::read(wave);
        CoTaskMemFree(Some(wave.cast()));
        Ok(format)
    }
}

/// Whether exclusive mode takes the format
pub fn takes(client: &IAudioClient, format: &Format) -> HRESULT {
    let wave = format.wave();
    // SAFETY: the format is valid for the call; exclusive mode has no closest match.
    unsafe { client.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, (&raw const wave).cast(), None) }
}

/// Default and minimum device period, in 100 ns units
pub fn periods(client: &IAudioClient) -> Result<(i64, i64)> {
    let (mut default, mut min) = (0, 0);
    // SAFETY: both pointers are valid.
    unsafe { client.GetDevicePeriod(Some(&mut default), Some(&mut min))? };
    Ok((default, min))
}

/// The engine's periods in frames: default, step, minimum, maximum
pub fn engine_periods(device: &IMMDevice) -> Result<[u32; 4]> {
    let mut p = [0; 4];
    // SAFETY: the pointers are valid; the format is freed after its use.
    unsafe {
        let client: IAudioClient3 = device.Activate(CLSCTX_ALL, None)?;
        let wave = client.GetMixFormat()?;
        let [default, step, min, max] = &mut p;
        let result = client.GetSharedModeEnginePeriod(wave, default, step, min, max);
        CoTaskMemFree(Some(wave.cast()));
        result?;
    }
    Ok(p)
}

/// An event that closes itself
struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: created by try_initialize(), closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Waits until a stream has something to do; false after a second without
/// an event
fn wait(event: Option<&Event>) -> bool {
    match event {
        // SAFETY: the event is open.
        Some(event) => unsafe { WaitForSingleObject(event.0, 1000) == WAIT_OBJECT_0 },
        None => {
            std::thread::sleep(Duration::from_millis(5));
            true
        }
    }
}

/// A client that is ready to start, with the event it signals
fn initialize(device: &IMMDevice, options: &Options) -> Result<(IAudioClient, Option<Event>)> {
    match try_initialize(device, options, options.period) {
        // The device wants a whole number of its alignment units: ask again
        // with the length it proposes, as the documentation says
        Err((e, Some(frames))) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
            let period = (10_000_000.0 * f64::from(frames) / f64::from(options.format.rate)).round() as i64;
            try_initialize(device, options, period)
        }
        other => other,
    }
    .map_err(|(e, _)| e)
}

fn try_initialize(
    device: &IMMDevice,
    options: &Options,
    period: i64,
) -> std::result::Result<(IAudioClient, Option<Event>), (windows::core::Error, Option<u32>)> {
    let plain = |e| (e, None);
    let client = client(device).map_err(plain)?;
    let period = match (period, options.exclusive) {
        (0, true) => periods(&client).map_err(plain)?.0,
        (p, _) => p,
    };
    let mode: AUDCLNT_SHAREMODE =
        if options.exclusive { AUDCLNT_SHAREMODE_EXCLUSIVE } else { AUDCLNT_SHAREMODE_SHARED };
    let flags = if options.event { AUDCLNT_STREAMFLAGS_EVENTCALLBACK } else { 0 };
    // A timer client asks for room for several of its rounds
    let buffer = if options.event { period } else { 1_000_000 };
    let client_period = if options.exclusive { period } else { 0 };
    let wave = options.format.wave();
    // SAFETY: the format is valid for the call; the interfaces are live.
    unsafe {
        if let Err(e) = client.Initialize(mode, flags, buffer, client_period, (&raw const wave).cast(), None) {
            let frames = client.GetBufferSize().ok();
            return Err((e, frames));
        }
        let event = if options.event {
            let event = Event(CreateEventW(None, false, false, None).map_err(plain)?);
            client.SetEventHandle(event.0).map_err(plain)?;
            Some(event)
        } else {
            None
        };
        Ok((client, event))
    }
}

/// A stream that plays what a closure writes
pub struct Render {
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: IAudioClock,
    clock_frequency: u64,
    event: Option<Event>,
    exclusive: bool,
    pub format: Format,
    /// The buffer's length in frames
    pub buffer: u32,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub exclusive: bool,
    /// Wait for the driver's events; otherwise write on a timer
    pub event: bool,
    pub format: Format,
    /// 100 ns units; 0 for the default
    pub period: i64,
}

impl Render {
    pub fn open(device: &IMMDevice, options: &Options) -> Result<Self> {
        let (client, event) = initialize(device, options)?;
        // SAFETY: the client is initialised.
        unsafe {
            let clock: IAudioClock = client.GetService()?;
            Ok(Self {
                render: client.GetService()?,
                clock_frequency: clock.GetFrequency()?,
                clock,
                event,
                exclusive: options.exclusive,
                format: options.format,
                buffer: client.GetBufferSize()?,
                client,
            })
        }
    }

    /// The stream's own volume at full and unmuted (shared mode); returns
    /// what it was: the level and whether it was muted
    pub fn full_volume(&self) -> Result<(f32, bool)> {
        // SAFETY: plain COM calls on live interfaces.
        unsafe {
            let volume: ISimpleAudioVolume = self.client.GetService()?;
            let before = (volume.GetMasterVolume()?, volume.GetMute()?.as_bool());
            volume.SetMasterVolume(1.0, std::ptr::null())?;
            volume.SetMute(false, std::ptr::null())?;
            Ok(before)
        }
    }

    /// Frames that can be written now
    pub fn room(&self) -> Result<u32> {
        // An exclusive event-driven stream has one free half after each event
        if self.exclusive && self.event.is_some() {
            return Ok(self.buffer);
        }
        // SAFETY: the client is live.
        Ok(self.buffer - unsafe { self.client.GetCurrentPadding()? })
    }

    pub fn write(&self, frames: u32, fill: impl FnOnce(&mut [u8])) -> Result<()> {
        if frames == 0 {
            return Ok(());
        }
        // SAFETY: GetBuffer returns room for `frames` frames until ReleaseBuffer.
        unsafe {
            let data = self.render.GetBuffer(frames)?;
            fill(std::slice::from_raw_parts_mut(data, frames as usize * self.format.block()));
            self.render.ReleaseBuffer(frames, 0)
        }
    }

    pub fn write_silence(&self, frames: u32) -> Result<()> {
        // SAFETY: as in write(); the flag tells WASAPI to clear the buffer.
        unsafe {
            self.render.GetBuffer(frames)?;
            self.render.ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
        }
    }

    pub fn start(&self) -> Result<()> {
        // SAFETY: the client is live.
        unsafe { self.client.Start() }
    }

    pub fn stop(&self) -> Result<()> {
        // SAFETY: as above.
        unsafe { self.client.Stop() }
    }

    pub fn reset(&self) -> Result<()> {
        // SAFETY: as above.
        unsafe { self.client.Reset() }
    }

    /// Waits until there is something to write; false after a second
    /// without an event
    pub fn wait(&self) -> bool {
        wait(self.event.as_ref())
    }

    /// The stream's position in seconds and the time it was read (100 ns units)
    pub fn position(&self) -> Result<(f64, u64)> {
        let (mut position, mut time) = (0, 0);
        // SAFETY: both pointers are valid.
        unsafe { self.clock.GetPosition(&mut position, Some(&mut time))? };
        Ok((position as f64 / self.clock_frequency as f64, time))
    }

    /// Sets the stream's copy protection; the stream runs
    pub fn protect(&self, rights: Rights) -> Result<Protected> {
        // SAFETY: the client is live.
        Protected::new(unsafe { self.client.GetService()? }, rights)
    }

    /// The delay the stream reports, in 100 ns units
    pub fn latency(&self) -> Result<i64> {
        // SAFETY: the client is live.
        unsafe { self.client.GetStreamLatency() }
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// A stream that records
pub struct Capture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: Option<Event>,
    pub format: Format,
}

impl Capture {
    pub fn open(device: &IMMDevice, options: &Options) -> Result<Self> {
        let (client, event) = initialize(device, options)?;
        // SAFETY: the client is initialised.
        let capture = unsafe { client.GetService()? };
        Ok(Self { client, capture, event, format: options.format })
    }

    pub fn start(&self) -> Result<()> {
        // SAFETY: the client is live.
        unsafe { self.client.Start() }
    }

    pub fn wait(&self) -> bool {
        wait(self.event.as_ref())
    }

    /// Hands everything that is recorded to `take`, with whether Windows says
    /// that audio got lost before it, and its place in frames
    pub fn read(&self, mut take: impl FnMut(&[u8], bool, u64)) -> Result<()> {
        // SAFETY: GetBuffer returns `frames` frames, valid until
        // ReleaseBuffer. With the silent flag they may hold anything.
        unsafe {
            loop {
                let (mut data, mut frames, mut flags, mut place) = (std::ptr::null_mut(), 0, 0, 0);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, Some(&mut place), None)?;
                if frames == 0 {
                    return Ok(());
                }
                let length = frames as usize * self.format.block();
                let lost = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    take(&vec![0; length], lost, place);
                } else {
                    take(std::slice::from_raw_parts(data, length), lost, place);
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: the client is live.
        let _ = unsafe { self.client.Stop() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_endpoints_path_names_its_cable() {
        let tail = r"#{6994ad04-93ef-11d0-a3cc-00a0c9223196}\speaker0";
        for (id, number) in [
            (r"root#bluecasteraudio#0001", Some(1)),
            (r"ROOT#BLUECASTERAUDIO#0012", Some(12)),
            (r"root#media#0001", None),
            (r"hdaudio#func_01&ven_15ad#5&217be3d6&0&0001", None),
        ] {
            assert_eq!(cable_in(&format!(r"{{2}}.\\?\{id}{tail}")), number, "{id}");
        }
        assert_eq!(cable_in("nothing"), None);
    }
}
