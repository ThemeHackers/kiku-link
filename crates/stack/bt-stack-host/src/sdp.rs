//! The role `Sdp`: the services a device lists, with its Device ID

use bt_api::rfcomm::uuid_str;
use bt_api::sdp::{DeviceId, ID_SOURCE_BLUETOOTH, device_id};
use bt_api::{Sdp, SdpRecord, ServicesError};
use bt_stack::sdp::{Element, Record, Uuid, attribute, uuid};
use bt_stack::{BdAddr, QueryError, status};

use crate::StackHost;
use crate::state::Addr;

/// The attributes asked for, in ascending order
const ATTRIBUTES: [u16; 6] = [
    attribute::SERVICE_CLASS_ID_LIST,
    attribute::PROTOCOL_DESCRIPTOR_LIST,
    attribute::SERVICE_NAME,
    attribute::VENDOR_ID,
    attribute::PRODUCT_ID,
    attribute::VENDOR_ID_SOURCE,
];
/// RFCOMM's server channels
const CHANNELS: std::ops::RangeInclusive<u32> = 1..=30;

fn record(r: &Record) -> SdpRecord {
    let classes: Vec<Uuid> = r
        .get(attribute::SERVICE_CLASS_ID_LIST)
        .and_then(Element::as_list)
        .into_iter()
        .flatten()
        .filter_map(|e| if let Element::Uuid(u) = e { Some(*u) } else { None })
        .collect();
    let name = match r.get(attribute::SERVICE_NAME) {
        // Some devices end it with a NUL
        Some(Element::Text(t)) => {
            Some(String::from_utf8_lossy(t).trim_end_matches('\0').trim().to_owned()).filter(|n| !n.is_empty())
        }
        _ => None,
    };
    let channel = r.protocol_parameter(&uuid::RFCOMM).filter(|c| CHANNELS.contains(c));
    // Other records have other things in these attributes
    let id = |a| if let Some(Element::U16(v)) = r.get(a) { Some(*v) } else { None };
    let device_id = if classes.contains(&uuid::PNP_INFORMATION) {
        // Without a source the vendor ID is the SIG's (Device ID 1.3)
        let source = id(attribute::VENDOR_ID_SOURCE).unwrap_or(ID_SOURCE_BLUETOOTH);
        let ids = id(attribute::VENDOR_ID).zip(id(attribute::PRODUCT_ID));
        ids.map(|(vendor, product)| DeviceId { source, vendor, product })
    } else {
        None
    };
    SdpRecord {
        classes: classes.iter().map(|u| uuid_str(&u.0).to_lowercase()).collect(),
        name,
        rfcomm_channel: channel.map(|c| c as u8),
        device_id,
    }
}

/// The records worth listing, each once
fn records(all: &[Record]) -> Vec<SdpRecord> {
    let mut list: Vec<SdpRecord> = Vec::new();
    for r in all.iter().map(record) {
        if !(r.classes.is_empty() && r.name.is_none()) && !list.contains(&r) {
            list.push(r);
        }
    }
    list
}

impl StackHost {
    fn ask_services(&self, addr: Addr) -> Result<Vec<SdpRecord>, ServicesError> {
        let ask = |uuid| match self.stack.query(BdAddr(addr), uuid, ATTRIBUTES.map(|a| (a, a)).to_vec()) {
            Ok(records) => Ok(records),
            // Never a list cut short
            Err(QueryError::NoAnswer | QueryError::Lost) => Err(ServicesError::NoAnswer),
            Err(QueryError::Refused) => Err(ServicesError::Failed(status::UNSPECIFIED_ERROR)),
        };
        let mut all = ask(uuid::L2CAP)?;
        // The Device ID record need not list L2CAP
        all.extend(ask(uuid::PNP_INFORMATION)?);
        Ok(records(&all))
    }
}

impl Sdp for StackHost {
    fn device_services(&self, addr: [u8; 6]) -> Result<Vec<SdpRecord>, ServicesError> {
        if self.shared.update(|s| s.link(addr).is_none()) {
            return Err(ServicesError::NotConnected);
        }
        let Ok(_one) = self.services.try_lock() else { return Err(ServicesError::Busy) };
        tracing::info!("SDP: asking the device for its services");
        let result = self.ask_services(addr);
        tracing::info!("SDP: services query ended: {:?}", result.as_ref().map(Vec::len));
        if let Ok(records) = &result {
            let id = device_id(records);
            self.shared.update(|s| {
                if let Some(l) = s.link(addr) {
                    l.details.device_id = id;
                }
            });
            self.shared.publish_link();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(list: &[Uuid]) -> (u16, Element) {
        (attribute::SERVICE_CLASS_ID_LIST, Element::Sequence(list.iter().map(|u| Element::Uuid(*u)).collect()))
    }

    #[test]
    fn what_a_record_says() {
        let vendor =
            Uuid([0xDF, 0x21, 0xFE, 0x2C, 0x25, 0x15, 0x4F, 0xDB, 0x88, 0x86, 0xF1, 0x2C, 0x4D, 0x67, 0x92, 0x7C]);
        let protocols = Element::Sequence(vec![
            Element::Sequence(vec![Element::Uuid(uuid::L2CAP)]),
            Element::Sequence(vec![Element::Uuid(uuid::RFCOMM), Element::U8(5)]),
        ]);
        let serial = Record(vec![
            classes(&[vendor]),
            (attribute::PROTOCOL_DESCRIPTOR_LIST, protocols),
            (attribute::SERVICE_NAME, Element::Text(b" Control\0".to_vec())),
            // Not a Device ID here
            (attribute::VENDOR_ID, Element::U16(1)),
            (attribute::PRODUCT_ID, Element::U16(2)),
        ]);
        let pnp = |more: &[(u16, u16)]| {
            let mut r = vec![classes(&[uuid::PNP_INFORMATION])];
            r.extend(more.iter().map(|(a, v)| (*a, Element::U16(*v))));
            Record(r)
        };
        let id = pnp(&[(attribute::VENDOR_ID, 0x4C), (attribute::PRODUCT_ID, 0x2014)]);
        let list = records(&[serial, id.clone(), Record::default(), id, pnp(&[(attribute::VENDOR_ID, 0x4C)])]);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].classes, ["df21fe2c-2515-4fdb-8886-f12c4d67927c"]);
        assert_eq!(
            (list[0].name.as_deref(), list[0].rfcomm_channel, list[0].device_id),
            (Some("Control"), Some(5), None)
        );
        assert_eq!(list[1].classes, ["00001200-0000-1000-8000-00805f9b34fb"]);
        assert_eq!(device_id(&list), Some(DeviceId { source: 1, vendor: 0x4C, product: 0x2014 }));
        assert_eq!(list[2].device_id, None);
    }
}
