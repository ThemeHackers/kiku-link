//! The fan-out allocates nothing per captured block once the outputs run:
//! the stream's own audio held back, an output at the capture's rate, one
//! at another rate, silence, and the look at the outputs' delay reports.
//! Counted by a global allocator, per thread, so the encode threads and the
//! test harness's own threads do not count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use codec::{CodecKind, EncoderConfig, PeerParams, Quality};
use media_queue::LinkStats;
use multi_output::{FanOut, Output};
use pipeline::{BufferPreset, CaptureInput, InputFormat, Pipeline, PipelineConfig, SampleType};

struct Counting;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

fn count() {
    if COUNTING.with(Cell::get) {
        ALLOCATIONS.with(|a| a.set(a.get() + 1));
    }
}

// SAFETY: forwards to the system allocator; the counting touches only
// const-initialized thread locals (no allocation, no reentrancy)
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: same contract as the caller's
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: same contract as the caller's
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        // SAFETY: same contract as the caller's
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: same contract as the caller's
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocations_in(f: impl FnOnce()) -> u64 {
    ALLOCATIONS.with(|a| a.set(0));
    COUNTING.with(|c| c.set(true));
    f();
    COUNTING.with(|c| c.set(false));
    ALLOCATIONS.with(Cell::get)
}

/// An SBC encode thread that takes stereo float at `rate`, for an output
/// that reports `delay_ms`
fn encode_thread(rate: u32, delay_ms: u16) -> (Pipeline, CaptureInput, Arc<LinkStats>) {
    let stats = Arc::new(LinkStats::default());
    stats.set_sink_delay(Some(delay_ms * 10));
    let (sink, _packets, _streaming) = media_queue::media::detached_queue(stats.clone());
    let config = EncoderConfig {
        sample_rate: rate,
        channels: 2,
        quality: Quality::High,
        mtu: 1011,
        bits_per_sample: 16,
        abr: false,
        peer: PeerParams::default(),
    };
    let config = PipelineConfig {
        encoder: codec::create(CodecKind::Sbc, &config).unwrap(),
        input: InputFormat { sample_rate: rate, channels: 2, sample: SampleType::F32 },
        channels: 2,
        mtu: 1011,
        abr: false,
        buffer: BufferPreset::Standard,
        hold: false,
        mute: None,
        media_eq: None,
        crossfeed: None,
        swap: None,
        map: None,
        mix: None,
        channel_mask: 0,
        balance: None,
        gain: None,
        volume_ramp: None,
    };
    let (pipeline, input) = Pipeline::start(config, sink, stats.clone());
    (pipeline, input, stats)
}

#[test]
fn captured_blocks_do_not_allocate() {
    // The count sees an allocation on this thread
    assert_eq!(allocations_in(|| drop(std::hint::black_box(vec![0u8; 16]))), 1);

    // 200 ms is the latest: the stream's own audio waits 160 ms, the
    // second output's 100 ms
    let (own_thread, mut own, own_stats) = encode_thread(48000, 40);
    let (same_thread, same, same_stats) = encode_thread(48000, 200);
    let (other_thread, other, other_stats) = encode_thread(44100, 100);
    let format = InputFormat { sample_rate: 48000, channels: 2, sample: SampleType::F32 };
    let mut fan = FanOut::new(own_stats.clone());
    fan.add(Output::new(0, same, 48000, 48000, 2, same_stats.clone(), Arc::new(AtomicI32::new(0))));
    fan.add(Output::new(1, other, 48000, 44100, 2, other_stats.clone(), Arc::new(AtomicI32::new(0))));

    // 10 ms of a tone
    let block: Vec<u8> = (0..480)
        .flat_map(|n| {
            let v = ((n as f32 * 0.05).sin() * 0.3).to_le_bytes();
            [v, v].concat()
        })
        .collect();
    let mut round = |i: usize| {
        let (data, silence): (&[u8], usize) = if i % 10 == 9 { (&[], 480) } else { (&block, 0) };
        assert!(fan.primary(&mut own, data, silence, format));
        fan.feed(data, silence, format);
    };
    (0..20).for_each(&mut round);
    let allocations = allocations_in(|| {
        (20..220).for_each(&mut round);
        // Long enough for the next look at the reports
        std::thread::sleep(Duration::from_millis(250));
        (220..420).for_each(&mut round);
    });
    assert_eq!(allocations, 0, "allocations in 400 captured blocks");
    assert_eq!((fan.added_ms(0), fan.added_ms(1)), (0, 100));
    // Each one got as much audio as was captured, at its rate
    let frames = |s: &LinkStats| s.capture_frames.load(Ordering::Relaxed);
    assert_eq!((frames(&own_stats), frames(&same_stats), frames(&other_stats)), (420 * 480, 420 * 480, 420 * 441));
    for thread in [own_thread, same_thread, other_thread] {
        thread.stop();
    }
}
