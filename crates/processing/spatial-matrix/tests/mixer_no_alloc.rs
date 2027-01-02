//! The matrix mixer allocates nothing once it is built, also while its
//! settings change. Counted by a global allocator, per thread, so the test
//! harness's own threads do not count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use chain_api::{SpatialModule, Stage};
use dsp::EqBand;
use dsp::eq::EqSettings;
use spatial_matrix::{MatrixStage, MixHandle, MixSettings, Mixer, Outputs, StereoPost, source_matrix};
use speaker_layout::LANES;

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

/// Settings with every stage at work, different ones for each `i`
fn settings(i: usize) -> MixSettings {
    let f = i as f32;
    let mut s = MixSettings {
        delay_ms: [f % 7.0, 0.0, 5.25, 5.0, 1.0, 12.0],
        invert: [i.is_multiple_of(2), false, true, false, false, true],
        width: [0.5, 1.5],
        width_rear: Some([1.2, 0.0]),
        crossover_hz: 80.0 + f,
        mains_full_range: i.is_multiple_of(3),
        sub_limit_db: Some(-18.0),
        out_db: [0.0, -f % 5.0, 0.0, 1.5, 0.0, 0.0],
        mono_rear: i.is_multiple_of(4),
        ..MixSettings::default()
    };
    s.mute_out[4] = i.is_multiple_of(20);
    s.eq[0] = EqSettings::new(true, &[EqBand::peaking(1000.0 + f, 6.0, 1.0), EqBand::peaking(80.0, -3.0, 0.7)]);
    s
}

const FRAMES: usize = 480;

#[test]
fn the_mixer_and_its_changes_do_not_allocate() {
    // The count sees an allocation on this thread
    assert_eq!(allocations_in(|| drop(std::hint::black_box(vec![0u8; 16]))), 1);

    let handle = MixHandle::default();
    handle.set(settings(0));
    let mut mixer = Mixer::new(handle.clone(), 6, 0x3f, Outputs::Surround, 48_000);
    let mut post = StereoPost::new(handle.clone(), 48_000, true);
    let mut matrix = MatrixStage::new(6, 0x3f, Outputs::Surround);
    let input: Vec<f32> = (0..FRAMES * 6).map(|i| (i * 37 % 101) as f32 / 101.0 - 0.5).collect();
    let mut buf = vec![0.0f32; FRAMES * LANES];
    let mut stereo = vec![0.1f32; FRAMES * 2];
    let mut heard = 0.0f32;
    let allocations = allocations_in(|| {
        for i in 0..200 {
            if i % 10 == 5 {
                handle.set(settings(i));
            }
            if i == 150 {
                mixer.reset();
                post.reset();
            }
            // As the encode threads do
            mixer.refresh();
            mixer.spatial().process(&input, &mut buf);
            for out in buf.as_chunks_mut::<LANES>().0 {
                mixer.map_outputs(out);
            }
            assert!(mixer.eq_active() && !mixer.transparent());
            mixer.eq_block(&mut buf, LANES);
            for out in buf.as_chunks_mut::<LANES>().0 {
                mixer.post(out, true);
                mixer.limit(out);
                heard = heard.max(out[0].abs());
            }
            post.refresh();
            assert!(post.eq_active());
            post.eq_block(&mut stereo);
            // As the spatial slot
            matrix.set(&source_matrix(6, 0x3f, Outputs::Surround, &settings(i)));
            matrix.process(&input, &mut buf);
        }
    });
    assert_eq!(allocations, 0, "allocations in 200 blocks");
    assert!(heard > 0.1, "{heard}");
}
