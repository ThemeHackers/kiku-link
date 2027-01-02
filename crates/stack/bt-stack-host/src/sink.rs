//! The role `SinkTool`: this PC as a Bluetooth speaker. The media packets go
//! to the caller as they came; nothing of a codec belongs here. The LE Audio
//! speaker is `le_audio/modules/bap_sink.rs`.

use std::sync::atomic::Ordering;
use std::sync::mpsc::TrySendError;
use std::sync::{Arc, Mutex};

use bt_api::{HostEvent, SinkConfig, SinkPacket, SinkRadio, SinkSetup, SinkShared, SinkState, SinkTool};
use bt_stack::{Detail, LocalEndpoint, SinkEvent};
use media_queue::stats::RemoteFeatures;

use crate::StackHost;
use crate::state::{Addr, Shared, lock};

/// Audio service, rendering service; audio / video, loudspeaker: phones list
/// the PC as an audio receiver
const CLASS_OF_DEVICE: u32 = 0x24_0414;

/// The tool while it is on
struct On {
    setup: SinkSetup,
    /// The endpoints offered, in order: tag and label
    endpoints: Vec<(u16, &'static str)>,
}

#[derive(Default)]
pub struct Tool {
    on: Mutex<Option<On>>,
    shared: Arc<SinkShared>,
}

impl SinkTool for StackHost {
    fn sink_enable(&self, setup: SinkSetup) -> Option<Arc<SinkShared>> {
        let all = &self.a2dp.sink;
        let offered: Vec<_> = all.iter().filter(|e| setup.listed.contains(&e.tag)).collect();
        let endpoints = offered.iter().map(|e| LocalEndpoint { codec_type: e.codec_type, info: e.caps.clone() });
        let (endpoints, visible) = (endpoints.collect(), setup.visible);
        let labels: Vec<_> = offered.iter().map(|e| e.label).collect();
        tracing::info!(
            "A2DP sink: on, discoverable for {} s, {} of {} endpoint(s): {}",
            visible.as_secs(),
            offered.len(),
            all.len(),
            labels.join(", ")
        );
        let tool = &self.shared.sink;
        *lock(&tool.on) = Some(On { setup, endpoints: offered.iter().map(|e| (e.tag, e.label)).collect() });
        tool.shared.update(|s| {
            *s = SinkState { on: true, visible: true, generation: s.generation, ..SinkState::default() };
        });
        if !self.stack.sink_on(endpoints, CLASS_OF_DEVICE, visible) {
            *lock(&tool.on) = None;
            tool.shared.update(|s| *s = SinkState { generation: s.generation, ..SinkState::default() });
            return None;
        }
        self.shared.send(HostEvent::Sink);
        Some(tool.shared.clone())
    }

    fn sink_disable(&self) {
        let tool = &self.shared.sink;
        if lock(&tool.on).take().is_none() {
            return;
        }
        self.stack.sink_off();
        tracing::info!("A2DP sink: off");
        tool.shared.update(|s| *s = SinkState { generation: s.generation, ..SinkState::default() });
        self.shared.send(HostEvent::Sink);
    }
}

impl Tool {
    /// On the stack's thread. True: the state changed.
    fn on_event(&self, event: &SinkEvent) -> bool {
        let on = lock(&self.on);
        // What still comes after it was turned off is nobody's
        let Some(on) = on.as_ref() else { return false };
        let change = |f: &dyn Fn(&mut SinkState)| {
            self.shared.update(f);
            true
        };
        match event {
            SinkEvent::Media(data) => {
                self.shared.packets.fetch_add(1, Ordering::Relaxed);
                self.shared.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                let generation = self.shared.update(|s| s.generation);
                let packet = SinkPacket { generation, data: data.clone() };
                if let Err(TrySendError::Full(_)) = on.setup.media.try_send(packet) {
                    self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                }
                false
            }
            SinkEvent::Hidden => {
                tracing::info!("A2DP sink: no longer discoverable");
                change(&|s| s.visible = false)
            }
            SinkEvent::Connected { addr, cid } => {
                tracing::info!("A2DP sink: a source connected (cid 0x{cid:04x})");
                change(&|s| {
                    (s.remote, s.config, s.streaming) = (Some(addr.0), None, false);
                    s.radio = SinkRadio::default();
                })
            }
            SinkEvent::Configured(config) => {
                let (seid, info) = (config.local_seid, &config.info);
                let Some(&(tag, label)) = usize::from(seid).checked_sub(1).and_then(|i| on.endpoints.get(i)) else {
                    return false;
                };
                tracing::info!("A2DP sink: configured {label} (local SEID {seid}, {info:02X?})");
                change(&|s| {
                    s.config = Some(SinkConfig { tag, info: info.clone() });
                    s.streaming = false;
                    s.generation = s.generation.wrapping_add(1);
                })
            }
            SinkEvent::MediaOpen => {
                tracing::info!("A2DP sink: media channel open");
                false
            }
            SinkEvent::Started | SinkEvent::Stopped => {
                let starts = *event == SinkEvent::Started;
                tracing::info!("A2DP sink: stream {}", if starts { "started" } else { "stopped" });
                change(&|s| s.streaming = starts)
            }
            SinkEvent::Closed => {
                tracing::info!("A2DP sink: media channel closed");
                change(&|s| (s.config, s.streaming) = (None, false))
            }
            SinkEvent::Disconnected { cid } => {
                tracing::info!("A2DP sink: the source disconnected (cid 0x{cid:04x})");
                change(&|s| {
                    (s.remote, s.config, s.streaming, s.volume) = (None, None, false, None);
                    s.radio = SinkRadio::default();
                })
            }
            SinkEvent::ControlOpen { cid } => {
                tracing::info!("A2DP sink: AVRCP connected (cid 0x{cid:04x})");
                false
            }
            SinkEvent::ControlClosed => {
                tracing::info!("A2DP sink: AVRCP disconnected");
                false
            }
            SinkEvent::Volume(volume) => {
                tracing::info!(
                    "A2DP sink: the source set the volume to {volume} ({}%)",
                    u32::from(*volume) * 100 / 127
                );
                change(&|s| s.volume = Some(*volume))
            }
        }
    }

    /// A reading of the source's link; false: it is of another one
    pub fn on_detail(&self, addr: Addr, detail: &Detail) -> bool {
        self.shared.update(|s| {
            if s.remote != Some(addr) {
                return false;
            }
            match *detail {
                Detail::Rssi(rssi) => s.radio.rssi = rssi,
                Detail::Channels { adaptive, map } => {
                    // Adaptive hopping off: all of them
                    let mut map = map.map(|m| if adaptive { m } else { [0xFF; 10] });
                    if let Some(m) = &mut map {
                        // There are 79
                        m[9] &= 0x7F;
                    }
                    s.radio.afh_in_use = map.map(|m| m.iter().map(|b| b.count_ones()).sum());
                    s.radio.afh_map = map;
                }
                Detail::Features(f) => s.radio.features = Some(RemoteFeatures(f)),
                _ => {}
            }
            true
        })
    }
}

impl Shared {
    pub(crate) fn on_sink(&self, event: &SinkEvent) {
        if self.sink.on_event(event) {
            self.send(HostEvent::Sink);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use bt_stack::{BdAddr, StreamConfig};

    use super::*;

    const SOURCE: Addr = [1, 2, 3, 4, 5, 6];

    fn configured(local_seid: u8) -> SinkEvent {
        let info = vec![0x21, 0x15, 2, 53];
        SinkEvent::Configured(StreamConfig { local_seid, remote_seid: 1, codec_type: 0, info, delay_reporting: false })
    }

    #[test]
    fn a_source_from_its_connection_to_its_end() {
        let tool = Tool::default();
        assert!(!tool.on_event(&SinkEvent::Started));
        let (media, packets) = mpsc::sync_channel(1);
        let setup = SinkSetup { media, visible: Duration::ZERO, listed: vec![7, 9] };
        *lock(&tool.on) = Some(On { setup, endpoints: vec![(7, "SBC"), (9, "AAC")] });

        assert!(tool.on_event(&SinkEvent::Connected { addr: BdAddr(SOURCE), cid: 0x40 }));
        assert!(!tool.on_event(&configured(3)) && !tool.on_event(&configured(0)));
        assert!(tool.on_event(&configured(2)) && tool.on_event(&SinkEvent::Started));
        for n in 0..2 {
            tool.on_event(&SinkEvent::Media(vec![n; 10]));
        }
        let state = tool.shared.state();
        assert_eq!((state.config.unwrap().tag, state.streaming, state.generation), (9, true, 1));
        let packet = packets.recv().unwrap();
        assert_eq!((packet.generation, packet.data), (1, vec![0; 10]));
        let count = |n: &std::sync::atomic::AtomicU64| n.load(Ordering::Relaxed);
        assert_eq!((count(&tool.shared.packets), count(&tool.shared.dropped), count(&tool.shared.bytes)), (2, 1, 20));

        assert!(tool.on_detail(SOURCE, &Detail::Rssi(Some(-6))) && !tool.on_detail([0; 6], &Detail::Rssi(Some(1))));
        assert!(tool.on_detail(SOURCE, &Detail::Channels { adaptive: false, map: Some([0; 10]) }));
        let radio = tool.shared.state().radio;
        assert_eq!((radio.rssi, radio.afh_in_use, radio.afh_map.unwrap()[9]), (Some(-6), Some(79), 0x7F));

        assert!(tool.on_event(&SinkEvent::Volume(64)) && tool.on_event(&SinkEvent::Disconnected { cid: 0x40 }));
        assert_eq!(tool.shared.state(), SinkState { generation: 1, ..SinkState::default() });
        assert!(!tool.on_detail(SOURCE, &Detail::Rssi(None)));
    }
}
