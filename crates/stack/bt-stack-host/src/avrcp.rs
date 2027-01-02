//! The role `Avrcp`: the headphones' volume and their buttons

use std::sync::atomic::Ordering;

use bt_api::on_air::receiver_silenced;
use bt_api::{Avrcp, Button, HostEvent, MediaKey, VolumeWatch};
use bt_stack::{AvrcpEvent, BdAddr, operation};

use crate::StackHost;
use crate::state::{Addr, Shared};

/// A volume that is not known
const UNKNOWN: i32 = -1;

fn percent(volume: u8) -> u32 {
    u32::from(volume) * 100 / 127
}

fn button(op: u8) -> Option<Button> {
    Some(match op {
        operation::PLAY => Button::Play,
        operation::PAUSE => Button::Pause,
        operation::STOP => Button::Stop,
        operation::FORWARD => Button::Next,
        operation::BACKWARD => Button::Previous,
        operation::FAST_FORWARD => Button::FastForward,
        operation::REWIND => Button::Rewind,
        operation::VOLUME_UP => Button::VolumeUp,
        operation::VOLUME_DOWN => Button::VolumeDown,
        operation::MUTE => Button::Mute,
        _ => return None,
    })
}

/// Windows has one key for play and pause. Headphones send the one that fits
/// the state they believe in, which may be an old one: switching does what
/// the tap meant. Those that turn the volume themselves have no key here.
fn media_key(op: u8) -> Option<MediaKey> {
    Some(match op {
        operation::PLAY | operation::PAUSE => MediaKey::PlayPause,
        operation::STOP => MediaKey::Stop,
        operation::FORWARD => MediaKey::Next,
        operation::BACKWARD => MediaKey::Previous,
        _ => return None,
    })
}

impl Shared {
    /// On the stack's thread
    pub(crate) fn on_avrcp(&self, addr: Addr, event: AvrcpEvent) {
        let store = |volume: i32| self.volume.store(volume, Ordering::Release);
        match event {
            AvrcpEvent::Connected { cid } => tracing::info!("AVRCP connected (cid 0x{cid:04x})"),
            AvrcpEvent::Disconnected { cid } => {
                tracing::info!("AVRCP disconnected (cid 0x{cid:04x})");
                store(UNKNOWN);
            }
            AvrcpEvent::Failed(why) => tracing::warn!("AVRCP connection failed ({why:?})"),
            AvrcpEvent::VolumeSent { volume, restored } => {
                if restored {
                    tracing::info!("AVRCP: restoring volume {volume} ({}%)", percent(volume));
                } else {
                    tracing::debug!("volume: set absolute volume {volume} sent");
                }
                store(volume.into());
            }
            AvrcpEvent::VolumeConfirmed(volume) => {
                tracing::info!("AVRCP absolute volume confirmed: {volume} ({}%)", percent(volume));
                store(volume.into());
                self.send(HostEvent::Volume(volume));
            }
            AvrcpEvent::VolumeRefused(last) => {
                tracing::info!("AVRCP: the headphones refused the volume");
                store(last.map_or(UNKNOWN, i32::from));
            }
            AvrcpEvent::Volume(volume) => {
                tracing::info!("AVRCP volume changed to {volume} ({}%)", percent(volume));
                store(volume.into());
                self.send(HostEvent::Volume(volume));
            }
            AvrcpEvent::Button { operation, pressed } => {
                tracing::debug!("AVRCP operation 0x{operation:02X} {}", if pressed { "pressed" } else { "released" });
                self.on_button(addr, operation, pressed);
            }
        }
    }

    pub(crate) fn on_button(&self, addr: Addr, op: u8, pressed: bool) {
        // A receiver of the broadcast that may not control the player
        if receiver_silenced(&addr) {
            if pressed {
                tracing::info!("AVRCP button 0x{op:02x} ignored (Auracast receiver)");
            }
            return;
        }
        // IPC clients get every button, also with the media keys off
        if let Some(button) = button(op) {
            self.send(HostEvent::Button { button, pressed, le_audio: false });
        }
        if !pressed {
            return;
        }
        match media_key(op) {
            None => tracing::info!("AVRCP button 0x{op:02x} ignored"),
            Some(key) if !self.media_keys.load(Ordering::Acquire) => {
                tracing::info!("AVRCP button {key:?} ignored (media keys off)");
            }
            Some(key) => {
                tracing::info!("AVRCP button {key:?} -> media key");
                self.send(HostEvent::MediaKey(key));
            }
        }
    }
}

impl Avrcp for StackHost {
    fn remote_volume(&self) -> Option<u8> {
        u8::try_from(self.shared.volume.load(Ordering::Acquire)).ok()
    }

    fn volume_watch(&self) -> VolumeWatch {
        VolumeWatch::new(self.shared.volume.clone())
    }

    fn request_volume(&self, volume: u8) {
        if let Some(addr) = self.shared.update(|s| s.target) {
            self.stack.set_volume(BdAddr(addr), volume);
        }
    }

    fn set_restore_volume(&self, volume: Option<u8>) {
        self.stack.set_restore_volume(volume);
    }

    fn set_media_keys(&self, enabled: bool) {
        self.shared.media_keys.store(enabled, Ordering::Release);
        self.stack.set_media_keys(enabled);
    }
}
