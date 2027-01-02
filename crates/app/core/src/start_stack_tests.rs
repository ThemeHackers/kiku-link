//! What the core adds around the start of an audio path, on a thread with
//! [`START_BUDGET`](pipeline::path_thread::START_BUDGET) of stack: the capture
//! and the calls down to the encode thread's start, and the sink tool's
//! decoders. `pipeline`'s `stack_tests` start each kind of pipeline alone and
//! say what such a test proves.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use a2dp_sink::{Decoder, StreamFormat};
use bt_api::{LeStreamStarted, LeStreamStatus};
use codec::CodecKind;
use le_audio::broadcast::{self, BroadcastConfig, BroadcastLayout, SingleMode};
use le_audio::sdu_queue::SduQueue;
use media_queue::LeSduSink;
use media_queue::stats::LinkStats;
use pipeline::gain::GainHandle;
use pipeline::mix::MixHandle;
use pipeline::path_thread::START_BUDGET;

use crate::le_stream::{LeAudioPath, LeAudioTo, le_silence_set};
use crate::stream::SourceRequest;

const _: () = pipeline::path_thread::assert_state_on_heap::<Decoder>();

fn within_budget(f: impl FnOnce() + Send) {
    std::thread::scope(|s| {
        std::thread::Builder::new().stack_size(START_BUDGET).spawn_scoped(s, f).unwrap().join().unwrap();
    });
}

/// The broadcast of the second adapter's process (5.1 on two adapters), as
/// `RearRun::capture` starts it. With the encoder's state moved by value this
/// took more stack than the process's main thread has.
#[test]
fn the_rears_capture_starts_within_the_budget() {
    let mode = SingleMode::SurroundPair;
    let rear = BroadcastConfig {
        name: "Test".into(),
        code: None,
        preset: broadcast::find_preset(broadcast::DEFAULT_PRESET).unwrap(),
        rear_preset: None,
        layout: BroadcastLayout::Single(mode),
        broadcast_id: 1,
    }
    .half(0)
    .unwrap();
    let plan = broadcast::plan(&rear);
    let queue = Arc::new(Mutex::new(SduQueue::new()));
    queue.lock().unwrap().configure(1, le_silence_set(&plan));
    let status = LeStreamStatus { active: true, summary: broadcast::describe(&plan), plan, devices: Vec::new() };
    let sink = LeSduSink::new(queue.clone());
    let mix = MixHandle::default();
    mix.set_half(true);
    within_budget(|| {
        let started = LeStreamStarted { status, sink, rx: None };
        let path = LeAudioPath::start(
            &SourceRequest::TestTone,
            &started,
            Arc::new(LinkStats::default()),
            LeAudioTo::Broadcast,
            Some(mix),
            Some(GainHandle::default()),
            None,
        )
        .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while queue.lock().unwrap().is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        path.stop();
    });
    assert!(!queue.lock().unwrap().is_empty(), "no audio came through");
}

#[test]
fn the_sink_tools_decoders_start_within_the_budget() {
    for kind in codec::caps::SINK_CODECS {
        let format = StreamFormat { kind, rate: 48_000, channels: 2, bits: 16, description: String::new() };
        within_budget(|| {
            let mut decoder = Decoder::new(&format).unwrap_or_else(|e| panic!("{kind}: {e}"));
            // Not a packet of any codec: the way into each decoder
            decoder.decode(&[0x5A; 600], &mut Vec::new());
        });
    }
    assert!(codec::caps::SINK_CODECS.contains(&CodecKind::Sbc));
}
