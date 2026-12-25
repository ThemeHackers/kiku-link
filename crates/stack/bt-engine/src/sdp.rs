//! SDP (Core Vol 3 Part B): asking a device for service records, and the
//! records of this side

use std::collections::VecDeque;
use std::time::Duration;

use bt_proto::l2cap::{DEFAULT_MTU, psm};
use bt_proto::sdp::{Element, Pdu, Record, Uuid, attribute, error, transaction_of, uuid};
use bt_proto::wire::Reader;

use crate::Time;
use crate::acl::Class;
use crate::l2cap::{ChannelConfig, ChannelEvent, Client, CloseReason, L2cap};

/// The whole query, its channel included
const QUERY_TIMEOUT: Duration = Duration::from_secs(15);
/// The answer of a query is put together up to this size
const MAX_ANSWER: usize = 64 * 1024;
/// Attribute bytes asked for per response: it fits the default MTU
const MAX_BYTES: u16 = DEFAULT_MTU - 32;
/// SDP's own bytes around a part of an answer: the PDU header, the part's
/// length, and a continuation state of 2 bytes with its length
const RESPONSE_OVERHEAD: usize = 5 + 2 + 3;

pub const CHANNEL: ChannelConfig = ChannelConfig { mtu: DEFAULT_MTU, flush_timeout: None, secure: false };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryError {
    /// The device does not answer SDP, or answers with an error
    Refused,
    NoAnswer,
    /// The channel or the link went away
    Lost,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub asker: Client,
    pub handle: u16,
    pub result: Result<Vec<Record>, QueryError>,
}

#[derive(Debug)]
struct Query {
    asker: Client,
    handle: u16,
    cid: u16,
    uuid: Uuid,
    ranges: Vec<(u16, u16)>,
    transaction: u16,
    collected: Vec<u8>,
    deadline: Time,
    /// Told once the channel is closed, so that nothing else of ours
    /// crosses it
    result: Option<Result<Vec<Record>, QueryError>>,
}

/// Queries, one channel each
#[derive(Debug, Default)]
pub struct SdpClient {
    queries: Vec<Query>,
    transaction: u16,
    out: VecDeque<Answer>,
}

impl SdpClient {
    pub fn next_answer(&mut self) -> Option<Answer> {
        self.out.pop_front()
    }

    /// Asks the device of a link for the records with `uuid` in them, their
    /// attributes within `ranges`. An [`Answer`] always follows.
    pub fn query(
        &mut self,
        now: Time,
        l2cap: &mut L2cap,
        asker: Client,
        handle: u16,
        uuid: Uuid,
        ranges: &[(u16, u16)],
    ) {
        let Some(cid) = l2cap.open(now, handle, psm::SDP, Client::SdpClient, CHANNEL) else {
            self.out.push_back(Answer { asker, handle, result: Err(QueryError::Lost) });
            return;
        };
        self.transaction = self.transaction.wrapping_add(1);
        self.queries.push(Query {
            asker,
            handle,
            cid,
            uuid,
            ranges: ranges.to_vec(),
            transaction: self.transaction,
            collected: Vec::new(),
            deadline: now + QUERY_TIMEOUT,
            result: None,
        });
    }

    /// Drops the queries of `asker` on a link without an answer
    pub fn cancel(&mut self, now: Time, l2cap: &mut L2cap, asker: Client, handle: u16) {
        while let Some(i) = self.queries.iter().position(|q| q.asker == asker && q.handle == handle) {
            l2cap.close(now, self.queries.remove(i).cid);
        }
    }

    pub fn on_channel(&mut self, now: Time, l2cap: &mut L2cap, event: ChannelEvent) {
        let cid = match event {
            ChannelEvent::Incoming { cid, .. }
            | ChannelEvent::Open { cid, .. }
            | ChannelEvent::Data { cid, .. }
            | ChannelEvent::Closed { cid, .. } => cid,
        };
        let Some(i) = self.queries.iter().position(|q| q.cid == cid) else { return };
        let q = &mut self.queries[i];
        match event {
            ChannelEvent::Open { .. } => q.ask(l2cap, Vec::new()),
            ChannelEvent::Data { data, .. } if q.result.is_none() => {
                q.on_response(l2cap, &data);
                if q.result.is_some() {
                    l2cap.close(now, cid);
                }
            }
            ChannelEvent::Closed { reason, .. } => {
                let q = self.queries.remove(i);
                let result = q.result.unwrap_or(Err(match reason {
                    CloseReason::Refused(_) => QueryError::Refused,
                    CloseReason::NoAnswer | CloseReason::ConfigStalled => QueryError::NoAnswer,
                    _ => QueryError::Lost,
                }));
                self.out.push_back(Answer { asker: q.asker, handle: q.handle, result });
            }
            ChannelEvent::Incoming { .. } | ChannelEvent::Data { .. } => {}
        }
    }

    pub fn next_timeout(&self) -> Option<Time> {
        self.queries.iter().filter(|q| q.result.is_none()).map(|q| q.deadline).min()
    }

    pub fn on_timeout(&mut self, now: Time, l2cap: &mut L2cap) {
        for q in self.queries.iter_mut().filter(|q| q.result.is_none() && q.deadline <= now) {
            q.result = Some(Err(QueryError::NoAnswer));
            l2cap.close(now, q.cid);
        }
    }
}

impl Query {
    fn ask(&self, l2cap: &mut L2cap, continuation: Vec<u8>) {
        let pdu = Pdu::ServiceSearchAttributeRequest {
            uuids: vec![self.uuid],
            max_bytes: MAX_BYTES,
            ranges: self.ranges.clone(),
            continuation,
        };
        l2cap.send(self.cid, &pdu.encode(self.transaction), Class::Control);
    }

    fn on_response(&mut self, l2cap: &mut L2cap, data: &[u8]) {
        let (part, continuation) = match Pdu::parse(data) {
            Ok((t, Pdu::ServiceSearchAttributeResponse { part, continuation })) if t == self.transaction => {
                (part, continuation)
            }
            Ok((t, Pdu::ErrorResponse { .. })) if t == self.transaction => {
                self.result = Some(Err(QueryError::Refused));
                return;
            }
            // Not the answer: the timeout ends the wait
            _ => return,
        };
        self.collected.extend_from_slice(&part);
        if !continuation.is_empty() {
            // A part without bytes would go on for ever
            if part.is_empty() || self.collected.len() > MAX_ANSWER {
                self.result = Some(Err(QueryError::Refused));
            } else {
                self.ask(l2cap, continuation);
            }
            return;
        }
        let lists = Element::parse(&mut Reader::new(&self.collected));
        self.result = Some(match lists.as_ref().map(Element::as_list) {
            Ok(Some(lists)) => Ok(lists.iter().filter_map(Record::from_list).collect()),
            _ => Err(QueryError::Refused),
        });
    }
}

/// The record of an A2DP source (A2DP 1.4, 5.3)
pub fn a2dp_source_record(handle: u32) -> Record {
    let class = |u| Element::Uuid(u);
    let versioned = |u, v| Element::Sequence(vec![Element::Uuid(u), Element::U16(v)]);
    Record(vec![
        (attribute::SERVICE_RECORD_HANDLE, Element::U32(handle)),
        (attribute::SERVICE_CLASS_ID_LIST, Element::Sequence(vec![class(uuid::AUDIO_SOURCE)])),
        (
            attribute::PROTOCOL_DESCRIPTOR_LIST,
            Element::Sequence(vec![versioned(uuid::L2CAP, psm::AVDTP), versioned(uuid::AVDTP, 0x0103)]),
        ),
        (attribute::BROWSE_GROUP_LIST, Element::Sequence(vec![class(uuid::PUBLIC_BROWSE_ROOT)])),
        (attribute::PROFILE_DESCRIPTOR_LIST, Element::Sequence(vec![versioned(uuid::ADVANCED_AUDIO, 0x0104)])),
        // Player
        (attribute::SUPPORTED_FEATURES, Element::U16(0x0001)),
    ])
}

/// The record of an A2DP sink: a speaker (A2DP 1.4, 5.3)
pub fn a2dp_sink_record(handle: u32) -> Record {
    let mut record = a2dp_source_record(handle);
    for (id, value) in &mut record.0 {
        match *id {
            attribute::SERVICE_CLASS_ID_LIST => *value = Element::Sequence(vec![Element::Uuid(uuid::AUDIO_SINK)]),
            attribute::SUPPORTED_FEATURES => *value = Element::U16(0x0002),
            _ => {}
        }
    }
    record
}

/// Answers devices that ask for this side's records. Keeps nothing between
/// requests: a continuation state is the place where the answer goes on.
#[derive(Debug, Default)]
pub struct SdpServer {
    pub records: Vec<Record>,
    channels: Vec<(u16, u16)>,
}

impl SdpServer {
    pub fn on_channel(&mut self, now: Time, l2cap: &mut L2cap, event: ChannelEvent) {
        match event {
            ChannelEvent::Incoming { cid, .. } => l2cap.accept(now, cid),
            ChannelEvent::Open { cid, mtu, .. } => self.channels.push((cid, mtu)),
            ChannelEvent::Closed { cid, .. } => self.channels.retain(|c| c.0 != cid),
            ChannelEvent::Data { cid, data } => {
                let Some(&(_, mtu)) = self.channels.iter().find(|c| c.0 == cid) else { return };
                if let Some(answer) = self.answer(&data, mtu.into()) {
                    l2cap.send(cid, &answer, Class::Control);
                }
            }
        }
    }

    /// The response to a request, on a channel that takes `mtu` bytes; None
    /// when it has not even a transaction to answer
    fn answer(&self, request: &[u8], mtu: usize) -> Option<Vec<u8>> {
        let (transaction, result) = match Pdu::parse(request) {
            Ok((t, pdu)) => (t, self.respond(pdu, mtu)?),
            Err(_) => (transaction_of(request)?, Err(error::INVALID_SYNTAX)),
        };
        Some(result.unwrap_or_else(|code| Pdu::ErrorResponse { code }).encode(transaction))
    }

    /// None for a PDU that is no request
    fn respond(&self, request: Pdu, mtu: usize) -> Option<Result<Pdu, u16>> {
        let room = |max_bytes: u16| usize::from(max_bytes).min(mtu.saturating_sub(RESPONSE_OVERHEAD));
        Some(match request {
            Pdu::ServiceSearchRequest { uuids, max_records, continuation } => {
                let handles: Vec<u32> =
                    self.matching(&uuids).filter_map(Record::handle).take(max_records.into()).collect();
                // The total and the count take 4 bytes instead of 2
                let at_once = mtu.saturating_sub(RESPONSE_OVERHEAD + 2) / 4;
                part(&handles, at_once, &continuation).map(|(handles_part, continuation)| Pdu::ServiceSearchResponse {
                    total: handles.len() as u16,
                    handles: handles_part,
                    continuation,
                })
            }
            Pdu::ServiceAttributeRequest { handle, max_bytes, ranges, continuation } => {
                match self.records.iter().find(|r| r.handle() == Some(handle)) {
                    None => Err(error::INVALID_RECORD_HANDLE),
                    Some(r) => part(&r.select(&ranges).to_bytes(), room(max_bytes), &continuation)
                        .map(|(part, continuation)| Pdu::ServiceAttributeResponse { part, continuation }),
                }
            }
            Pdu::ServiceSearchAttributeRequest { uuids, max_bytes, ranges, continuation } => {
                let lists = Element::Sequence(self.matching(&uuids).map(|r| r.select(&ranges)).collect());
                part(&lists.to_bytes(), room(max_bytes), &continuation)
                    .map(|(part, continuation)| Pdu::ServiceSearchAttributeResponse { part, continuation })
            }
            _ => return None,
        })
    }

    /// The records that have all of `uuids` in them
    fn matching<'a>(&'a self, uuids: &'a [Uuid]) -> impl Iterator<Item = &'a Record> {
        self.records.iter().filter(|r| uuids.iter().all(|u| r.0.iter().any(|(_, value)| value.contains(u))))
    }
}

/// The items of `all` from where `continuation` says, at most `room`, and
/// the continuation state for the rest
fn part<T: Copy>(all: &[T], room: usize, continuation: &[u8]) -> Result<(Vec<T>, Vec<u8>), u16> {
    let start = match continuation {
        [] => 0,
        [a, b] => usize::from(u16::from_be_bytes([*a, *b])),
        _ => return Err(error::INVALID_CONTINUATION),
    };
    if start > all.len() || (start == all.len() && start > 0) {
        return Err(error::INVALID_CONTINUATION);
    }
    if room == 0 {
        return Err(error::INVALID_SYNTAX);
    }
    let end = all.len().min(start + room);
    let next = if end < all.len() { (end as u16).to_be_bytes().to_vec() } else { Vec::new() };
    Ok((all[start..end].to_vec(), next))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> SdpServer {
        SdpServer { records: vec![a2dp_source_record(0x10001)], channels: vec![] }
    }

    fn ask(s: &SdpServer, pdu: Pdu, mtu: usize) -> Pdu {
        let answer = s.answer(&pdu.encode(7), mtu).unwrap();
        assert!(answer.len() <= mtu);
        let (t, pdu) = Pdu::parse(&answer).unwrap();
        assert_eq!(t, 7);
        pdu
    }

    #[test]
    fn the_source_record_is_found_in_parts() {
        let s = server();
        for mtu in [48, 672] {
            let (mut all, mut continuation, mut rounds) = (Vec::new(), Vec::new(), 0);
            loop {
                let request = Pdu::ServiceSearchAttributeRequest {
                    uuids: vec![uuid::AUDIO_SOURCE, uuid::L2CAP],
                    max_bytes: 0xFFFF,
                    ranges: vec![(0, 0xFFFF)],
                    continuation,
                };
                let Pdu::ServiceSearchAttributeResponse { part, continuation: next } = ask(&s, request, mtu) else {
                    panic!()
                };
                all.extend(part);
                continuation = next;
                rounds += 1;
                if continuation.is_empty() {
                    break;
                }
            }
            assert_eq!(rounds > 1, mtu == 48);
            let lists = Element::parse(&mut Reader::new(&all)).unwrap();
            let record = Record::from_list(&lists.as_list().unwrap()[0]).unwrap();
            assert_eq!(record, s.records[0]);
            assert_eq!(record.protocol_parameter(&uuid::AVDTP), Some(0x0103));
        }
    }

    #[test]
    fn search_and_attribute_requests() {
        let s = server();
        let search = |uuids| Pdu::ServiceSearchRequest { uuids, max_records: 10, continuation: vec![] };
        let found = |handles: Vec<u32>| Pdu::ServiceSearchResponse {
            total: handles.len() as u16,
            handles,
            continuation: vec![],
        };
        assert_eq!(ask(&s, search(vec![uuid::AUDIO_SOURCE]), 672), found(vec![0x10001]));
        assert_eq!(ask(&s, search(vec![uuid::AUDIO_SINK]), 672), found(vec![]));
        let attributes = |handle, continuation| Pdu::ServiceAttributeRequest {
            handle,
            max_bytes: 100,
            ranges: vec![(0, 0)],
            continuation,
        };
        let part = vec![0x35, 8, 0x09, 0, 0, 0x0A, 0, 1, 0, 1];
        assert_eq!(
            ask(&s, attributes(0x10001, vec![]), 672),
            Pdu::ServiceAttributeResponse { part, continuation: vec![] }
        );
        assert_eq!(ask(&s, attributes(5, vec![]), 672), Pdu::ErrorResponse { code: 2 });
        assert_eq!(ask(&s, attributes(0x10001, vec![1]), 672), Pdu::ErrorResponse { code: 5 });
        assert_eq!(ask(&s, attributes(0x10001, vec![9, 9]), 672), Pdu::ErrorResponse { code: 5 });
    }

    #[test]
    fn broken_requests_get_an_error_or_nothing() {
        let s = server();
        assert_eq!(s.answer(&[2, 0, 7, 0, 9, 1], 672), Some(vec![1, 0, 7, 0, 2, 0, 3]));
        assert_eq!(s.answer(&[2, 0], 672), None);
        // A response is not answered
        assert_eq!(s.answer(&Pdu::ErrorResponse { code: 1 }.encode(1), 672), None);
    }
}
