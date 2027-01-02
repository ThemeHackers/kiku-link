//! The role `Links`: the classic links with devices

use std::time::Duration;

use bt_api::{Links, addr_str};
use bt_stack::{BdAddr, status};

use crate::StackHost;
use crate::state::Addr;

impl StackHost {
    /// Takes a link down in order; false: none was up
    fn end_link(&self, addr: Addr) -> bool {
        if self.shared.update(|s| s.link(addr).is_none()) {
            return false;
        }
        if let Err(e) = self.stack.disconnect(BdAddr(addr)) {
            tracing::warn!("the link to {} did not go down ({e})", addr_str(&addr));
        }
        true
    }
}

impl Links for StackHost {
    fn link_age(&self, addr: [u8; 6]) -> Option<Duration> {
        self.shared.update(|s| s.link(addr).map(|l| l.since.elapsed()))
    }

    fn device_came_back(&self, addr: [u8; 6]) -> bool {
        self.link_came_up() == Some(addr)
    }

    fn link_came_up(&self) -> Option<[u8; 6]> {
        self.shared.update(|s| s.came_up.take())
    }

    fn take_link_from_device(&self, addr: [u8; 6]) -> bool {
        self.shared.update(|s| s.link(addr).is_some_and(|l| std::mem::take(&mut l.from_device)))
    }

    fn lost_to_the_device(&self) -> bool {
        self.shared.update(|s| matches!(s.lost_reason, status::REMOTE_USER_TERMINATED | status::REMOTE_POWER_OFF))
    }

    /// The stack's own limits hold instead of `timeout`: it closes the
    /// channels first, and each step has a limit. Under a stream that is not
    /// over ([`bt_api::A2dpSource::disconnect`]), the connection is lost: the
    /// session connects again.
    fn drop_acl_link(&self, _timeout: Duration) {
        if let Some(addr) = self.shared.update(|s| s.target)
            && !self.end_link(addr)
        {
            tracing::debug!("drop ACL: no link to drop");
        }
    }

    fn release_classic_link(&self, addr: [u8; 6]) -> bool {
        self.shared.update(|s| s.leaving |= s.link(addr).is_some() && s.is_target(addr));
        let released = self.end_link(addr);
        if released {
            tracing::info!("{}: closed its classic link", addr_str(&addr));
        }
        released
    }

    fn set_afh_policy(&self, policy: &str) {
        match &self.afh {
            Some(afh) => afh.set_policy(policy),
            None => tracing::debug!("AFH policy {policy:?}: nobody chooses the channels here"),
        }
    }
}
