//! Inquiry, and being found (7.1.1, 7.1.2).

use std::collections::BTreeSet;

use super::{Controller, Timer};
use crate::codes::{error, event};
use crate::commands as cmd;
use crate::message::{Envelope, InquiryAnswer, Outgoing};
use crate::wire::{Params, Reader};
use crate::{BdAddr, Message, Time};

/// A device is heard after a while, and again and again after that
const FIRST_ROUND: Time = Time::from_secs(1);
const ROUNDS: Time = Time::from_secs(2);
/// The unit of the inquiry's length
const LENGTH_UNIT: Time = Time::from_millis(1280);
/// The receive level of every answer, in dBm
const RSSI: i8 = -55;

pub struct Inquiry {
    id: u64,
    access_code: u32,
    /// It ends after so many devices; 0: only at its time
    limit: usize,
    found: BTreeSet<BdAddr>,
}

impl Controller {
    pub(super) fn inquiry_command(&mut self, opcode: u16, mut r: Reader<'_>) -> Option<()> {
        if opcode == cmd::INQUIRY_CANCEL {
            let status = if self.inquiry.take().is_some() { error::SUCCESS } else { error::COMMAND_DISALLOWED };
            self.complete(opcode, Params::new().u8(status));
            return Some(());
        }
        let (access_code, length, limit) = (r.u24()?, r.u8()?, r.u8()?);
        if !(1..=0x30).contains(&length) {
            return None;
        }
        if self.inquiry.is_some() {
            self.status(opcode, error::COMMAND_DISALLOWED);
            return Some(());
        }
        self.status(opcode, error::SUCCESS);
        let id = self.next_count();
        self.inquiry = Some(Inquiry { id, access_code, limit: limit.into(), found: BTreeSet::new() });
        self.start_timer(FIRST_ROUND, Timer::InquiryRound(id));
        self.start_timer(LENGTH_UNIT * u32::from(length), Timer::InquiryEnd(id));
        Some(())
    }

    fn running_inquiry(&self, id: u64) -> Option<&Inquiry> {
        self.inquiry.as_ref().filter(|i| i.id == id)
    }

    pub(super) fn inquiry_round(&mut self, id: u64) {
        let Some(inquiry) = self.running_inquiry(id) else { return };
        let message = Message::Inquiry { access_code: inquiry.access_code };
        self.outgoing.push_back(Outgoing::Send(Envelope { from: self.config.address, to: None, message }));
        self.start_timer(ROUNDS, Timer::InquiryRound(id));
    }

    pub(super) fn inquiry_end(&mut self, id: u64) {
        if self.running_inquiry(id).is_some() {
            self.inquiry = None;
            self.event(event::INQUIRY_COMPLETE, Params::new().u8(error::SUCCESS));
        }
    }

    pub(super) fn on_inquiry_message(&mut self, from: BdAddr, access_code: u32) {
        if self.settings.inquiry_scan() && self.settings.hears_access_code(access_code) {
            let answer = InquiryAnswer {
                class_of_device: self.settings.class_of_device(),
                extended: self.settings.extended_inquiry_response().to_vec(),
            };
            self.send(from, Message::InquiryAnswer(answer));
        }
    }

    pub(super) fn on_inquiry_answer(&mut self, from: BdAddr, answer: &InquiryAnswer) {
        let Some(inquiry) = &mut self.inquiry else { return };
        inquiry.found.insert(from);
        let (id, full) = (inquiry.id, inquiry.limit != 0 && inquiry.found.len() >= inquiry.limit);
        // One device; page scan repetition mode R1
        let begin = Params::new().u8(1).addr(from).u8(1);
        let (class, clock) = (answer.class_of_device, 0x1234);
        match self.settings.inquiry_mode() {
            0 => self.event(event::INQUIRY_RESULT, begin.u16(0).u24(class).u16(clock)),
            1 => self.event(event::INQUIRY_RESULT_WITH_RSSI, begin.u8(0).u24(class).u16(clock).u8(RSSI as u8)),
            _ => {
                let params = begin.u8(0).u24(class).u16(clock).u8(RSSI as u8).padded(&answer.extended, 240);
                self.event(event::EXTENDED_INQUIRY_RESULT, params);
            }
        }
        if full {
            self.inquiry_end(id);
        }
    }
}
