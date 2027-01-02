//! The profile modules, one file each

pub mod asha;
pub mod bap_sink;
pub mod bas;
pub mod ccp;
pub mod csip;
pub mod mcp;
pub mod tmap_gmap;
pub mod vcp;

use super::module::{LeModuleEntry, LeModuleSetup};

/// The modules of what is on; their hooks run in this order
pub fn create_all(setup: &mut LeModuleSetup) -> Vec<LeModuleEntry> {
    let mut all = Vec::new();
    if setup.asha {
        all.push(asha::create(setup));
    }
    if !setup.audio {
        return all;
    }
    all.extend([
        csip::create(setup),
        vcp::create(setup),
        mcp::create(setup),
        ccp::create(setup),
        tmap_gmap::create(setup),
        bas::create(setup),
        bap_sink::create(setup),
    ]);
    all
}
