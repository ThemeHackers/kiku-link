//! Stereo channel balance, mono downmix, and L/R swap (`channel_balance` in
//! profiles.json). Applied live on the encode thread before resampling/encoding.

use std::sync::LazyLock;

use pipeline::balance::{BalanceHandle, BalanceSettings};

static HANDLE: LazyLock<BalanceHandle> = LazyLock::new(BalanceHandle::default);

/// Shared handle read by the active A2DP / LE Audio encode stage.
pub fn handle() -> BalanceHandle {
    HANDLE.clone()
}

/// Converts an IPC [`ipc::ChannelBalance`] into clamped pipeline DSP settings.
pub fn settings(b: &ipc::ChannelBalance) -> BalanceSettings {
    BalanceSettings { balance: b.balance, mono: b.mono, swap: b.swap_lr }.clamped()
}

/// Updates the active stream's channel balance in place without reconnecting.
pub fn apply(b: Option<&ipc::ChannelBalance>) {
    let s = b.map(settings).unwrap_or_default();
    if HANDLE.get() != s {
        tracing::info!("channel balance: {} (mono {}, swap {})", s.balance, s.mono, s.swap);
        HANDLE.set(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_clamp_and_apply_round_trip() {
        let s = settings(&ipc::ChannelBalance { balance: 120, mono: true, swap_lr: true });
        assert_eq!(s, BalanceSettings { balance: 100, mono: true, swap: true });
        apply(Some(&ipc::ChannelBalance { balance: -35, mono: false, swap_lr: true }));
        assert_eq!(HANDLE.get(), BalanceSettings { balance: -35, mono: false, swap: true });
        apply(None);
        assert_eq!(HANDLE.get(), BalanceSettings::default());
    }
}
