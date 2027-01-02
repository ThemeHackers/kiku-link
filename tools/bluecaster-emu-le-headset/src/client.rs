//! The headphones as a client of a service of BlueCaster, such as the one for
//! its media players: a list of steps, each of which is told in lines with
//! plain hexadecimal values. What they mean is for the test to say.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use bluecaster_emu_host::client::{Found, Gatt, GattError};
use bluecaster_emu_host::gatt_server::property;
use bluecaster_emu_host::runtime::Runtime;

use crate::headset::Headset;

/// For one step
const TIMEOUT: Duration = Duration::from_secs(10);
const GATT_SERVICE: u16 = 0x1801;
const SERVER_FEATURES: u16 = 0x2B3A;

#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    service: u16,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Sleep(Duration),
    /// Compare the server's Database Hash with its attributes, and read its
    /// features
    Hash,
    /// Read all values that can be read
    ReadAll,
    Read(u16),
    /// Ask for the notifications of all values. The one named comes last
    Subscribe(Option<u16>),
    Write(u16, Vec<u8>),
    /// Write, and wait for the notification of the same value. With or without
    /// a response
    Ask(u16, Vec<u8>, bool),
    /// Wait for a notification
    Await(u16),
    /// Read the start of a long value, ask for something that changes it, and
    /// read on
    Race(u16, u16, Vec<u8>),
}

pub fn bytes(text: &str) -> Result<Vec<u8>, String> {
    let digits = text.as_bytes().chunks(2).map(|d| {
        let digits = std::str::from_utf8(d).ok().filter(|d| d.len() == 2)?;
        u8::from_str_radix(digits, 16).ok()
    });
    digits.collect::<Option<_>>().ok_or_else(|| format!("{text}: expected pairs of hexadecimal digits"))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl Script {
    /// `SERVICE/STEP,STEP`, a step with its parameters after colons
    pub fn parse(text: &str) -> Result<Script, String> {
        let uuid = |text: &str| u16::from_str_radix(text, 16).map_err(|_| format!("{text}: not a UUID of 16 bits"));
        let step = |text: &str| -> Result<Step, String> {
            Ok(match text.split(':').collect::<Vec<_>>()[..] {
                ["sleep", seconds] => Step::Sleep(crate::seconds(seconds)?),
                ["hash"] => Step::Hash,
                ["read"] => Step::ReadAll,
                ["read", value] => Step::Read(uuid(value)?),
                ["subscribe"] => Step::Subscribe(None),
                ["subscribe", last] => Step::Subscribe(Some(uuid(last)?)),
                ["write", value, data] => Step::Write(uuid(value)?, bytes(data)?),
                ["ask", value, data] => Step::Ask(uuid(value)?, bytes(data)?, true),
                ["tell", value, data] => Step::Ask(uuid(value)?, bytes(data)?, false),
                ["await", value] => Step::Await(uuid(value)?),
                ["race", value, asked, data] => Step::Race(uuid(value)?, uuid(asked)?, bytes(data)?),
                _ => return Err(format!("{text}: not a step")),
            })
        };
        let (service, steps) = text.split_once('/').ok_or("expected SERVICE/STEP,STEP")?;
        Ok(Script { service: uuid(service)?, steps: steps.split(',').map(step).collect::<Result<_, _>>()? })
    }

    /// Runs all steps on an encrypted link. `say` gets the lines.
    pub fn run(&self, runtime: &Runtime<Headset>, link: u16, say: &dyn Fn(&str)) {
        let result = Client { runtime, link, say, values: BTreeMap::new() }.run(self);
        say(&result.map_or_else(|why| format!("failed: {why}"), |()| "done".into()));
    }
}

struct Client<'a> {
    runtime: &'a Runtime<Headset>,
    link: u16,
    say: &'a dyn Fn(&str),
    /// By UUID
    values: BTreeMap<u16, Found>,
}

/// An error of the server is a result, too
fn answered<T>(result: Result<T, GattError>) -> Result<Result<T, String>, String> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(GattError::Refused(code)) => Ok(Err(format!("error {code:02x}"))),
        Err(e) => Err(e.to_string()),
    }
}

impl Client<'_> {
    fn gatt(&self) -> Gatt<'_, Headset> {
        Gatt { runtime: self.runtime, link: self.link, deadline: Instant::now() + TIMEOUT }
    }

    fn value(&self, uuid: u16) -> Result<&Found, String> {
        self.values.get(&uuid).ok_or_else(|| format!("no characteristic {uuid:04x}"))
    }

    fn run(mut self, script: &Script) -> Result<(), String> {
        let wrong = |e: GattError| e.to_string();
        let mut steps = script.steps.as_slice();
        // The services may still be on their way
        while let [Step::Sleep(time), rest @ ..] = steps {
            std::thread::sleep(*time);
            steps = rest;
        }
        let service = self.gatt().find_service(script.service).map_err(wrong)?;
        let service = service.ok_or_else(|| format!("no service {:04x}", script.service))?;
        let found = self.gatt().characteristics(service).map_err(wrong)?;
        (self.say)(&format!("MTU {}", self.runtime.with(|_, host| host.att_mtu(self.link))));
        for value in found {
            if let Some(uuid) = value.uuid {
                (self.say)(&format!("found {uuid:04x} with properties {:02x}", value.properties));
                self.values.insert(uuid, value);
            }
        }
        let names = self.values.iter().map(|(uuid, found)| (found.handle, *uuid)).collect();
        self.runtime.with(|headset, _| headset.told.names = names);
        steps.iter().try_for_each(|step| self.step(step))
    }

    /// Server Supported Features, which phones read as they check what they
    /// know of a server
    fn server_features(&self) -> Result<(), String> {
        let wrong = |e: GattError| e.to_string();
        let Some(service) = self.gatt().find_service(GATT_SERVICE).map_err(wrong)? else { return Ok(()) };
        let found = self.gatt().characteristics(service).map_err(wrong)?;
        if let Some(features) = found.iter().find(|c| c.uuid == Some(SERVER_FEATURES)) {
            let value = answered(self.gatt().read(features.handle))?;
            (self.say)(&format!("read {SERVER_FEATURES:04x} -> {}", value.map_or_else(|e| e, |v| hex(&v))));
        }
        Ok(())
    }

    fn read(&self, uuid: u16) -> Result<(), String> {
        let value = answered(self.gatt().read(self.value(uuid)?.handle))?;
        (self.say)(&format!("read {uuid:04x} -> {}", value.map_or_else(|e| e, |value| hex(&value))));
        Ok(())
    }

    fn step(&self, step: &Step) -> Result<(), String> {
        let with = |bit: u8| self.values.iter().filter(move |(_, v)| v.properties & bit != 0).map(|(uuid, _)| *uuid);
        match step {
            Step::Sleep(time) => std::thread::sleep(*time),
            Step::Hash => {
                let (given, made) = self.gatt().database_hashes().map_err(|e| e.to_string())?;
                let given = given.map_or("none".into(), |hash| hex(&hash));
                (self.say)(&format!("database hash {given}, computed {}", hex(&made)));
                self.server_features()?;
            }
            Step::ReadAll => with(property::READ).try_for_each(|uuid| self.read(uuid))?,
            Step::Read(uuid) => self.read(*uuid)?,
            Step::Subscribe(last) => {
                let others = with(property::NOTIFY).filter(|uuid| Some(*uuid) != *last);
                for uuid in others.chain(*last) {
                    self.gatt().subscribe(self.value(uuid)?).map_err(|e| format!("subscribing to {uuid:04x}: {e}"))?;
                }
                (self.say)("subscribed");
            }
            Step::Write(uuid, value) => {
                let result = answered(self.gatt().write(self.value(*uuid)?.handle, value))?;
                let result = result.map_or_else(|e| e, |()| "done".into());
                (self.say)(&format!("wrote {uuid:04x} {} -> {result}", hex(value)));
            }
            Step::Ask(uuid, value, response) => self.ask(*uuid, value, *response)?,
            Step::Await(uuid) => {
                let value = self.next(*uuid)?.ok_or_else(|| format!("no notification of {uuid:04x}"))?;
                (self.say)(&format!("awaited {uuid:04x} -> {}", hex(&value)));
            }
            Step::Race(uuid, asked, value) => {
                let handle = self.value(*uuid)?.handle;
                let start = self.gatt().read_start(handle).map_err(|e| e.to_string())?.len();
                if start + 1 < self.runtime.with(|_, host| host.att_mtu(self.link)) {
                    return Err(format!("{uuid:04x} is no long value: {start} bytes"));
                }
                self.ask(*asked, value, true)?;
                let rest = answered(self.gatt().read_from(handle, start as u16))?;
                let rest = rest.map_or_else(|e| e, |rest| format!("{} bytes", rest.len()));
                (self.say)(&format!("read on {uuid:04x} -> {rest}"));
            }
        }
        Ok(())
    }

    fn ask(&self, uuid: u16, value: &[u8], response: bool) -> Result<(), String> {
        let handle = self.value(uuid)?.handle;
        self.runtime.with(|headset, _| headset.told.values.retain(|(told, _)| *told != uuid));
        let result = if response { answered(self.gatt().write(handle, value))? } else { Ok(()) };
        if !response {
            self.gatt().write_command(handle, value);
        }
        let answer = match result {
            Err(error) => error,
            Ok(()) => self.next(uuid)?.map_or("nothing".into(), |answer| hex(&answer)),
        };
        (self.say)(&format!("asked {uuid:04x} {} -> {answer}", hex(value)));
        Ok(())
    }

    fn next(&self, uuid: u16) -> Result<Option<Vec<u8>>, String> {
        let next = self.runtime.wait_until(TIMEOUT, |headset, _| {
            let values = &mut headset.told.values;
            values.iter().position(|(told, _)| *told == uuid).and_then(|at| values.remove(at))
        });
        match self.runtime.lost() {
            Some(why) if next.is_none() => Err(why),
            _ => Ok(next.map(|(_, value)| value)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_read() {
        let script = Script::parse("1849/sleep:0.5,read,subscribe:2bbd,tell:2ba4:01,race:2b97:2ba4:31").unwrap();
        let expected = [
            Step::Sleep(Duration::from_millis(500)),
            Step::ReadAll,
            Step::Subscribe(Some(0x2BBD)),
            Step::Ask(0x2BA4, vec![1], false),
            Step::Race(0x2B97, 0x2BA4, vec![0x31]),
        ];
        assert_eq!((script.service, &script.steps[..]), (0x1849, &expected[..]));
        for wrong in ["1849", "1849/", "media/read", "1849/write:2ba4", "1849/write:2ba4:1", "1849/ask:2ba4:x1"] {
            assert!(Script::parse(wrong).is_err(), "{wrong}");
        }
        assert_eq!(hex(&bytes("00ff7a").unwrap()), "00ff7a");
    }
}
