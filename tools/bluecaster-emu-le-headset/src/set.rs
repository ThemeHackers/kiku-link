//! A member of a coordinated set, as the two earbuds of a pair are: the
//! Coordinated Set Identification Service (CSIS 1.0).

use std::time::{SystemTime, UNIX_EPOCH};

use bluecaster_emu_host::gatt_server::{Characteristic, Service, property};
use bluecaster_emu_host::{Host, data, private_address, set_key_for};

const IDENTIFICATION: u16 = 0x1846;
const KEY: u16 = 0x2B84;
const SIZE: u16 = 0x2B85;
const LOCK: u16 = 0x2B86;
const RANK: u16 = 0x2B87;

const SET_IDENTIFIER: u8 = 0x2E;
/// The key of all sets, as it is sent: the lowest byte first
const SET_KEY: [u8; 16] = 0xA2D0_B0E0_C515_0001_A2D0_B0E0_C515_0002_u128.to_be_bytes();

/// ... and the one after [`Change::Key`]
const NEW_SET_KEY: [u8; 16] = 0xA2D0_B0E0_C515_0003_A2D0_B0E0_C515_0004_u128.to_be_bytes();

const UNLOCKED: u8 = 1;
const LOCKED: u8 = 2;

/// Of the service (5.4)
mod error {
    pub const LOCK_DENIED: u8 = 0x80;
    pub const RELEASE_NOT_ALLOWED: u8 = 0x81;
    pub const INVALID_VALUE: u8 = 0x82;
    pub const ALREADY_GRANTED: u8 = 0x84;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    /// The key is only good for those who are paired with it
    pub encrypted: bool,
    pub size: u8,
    pub rank: u8,
    /// It says in its advertisements that it is one of a set
    pub shown: bool,
    pub lock: Option<Lock>,
    /// It tells of another rank, which the service leaves out as a rule
    pub tells_rank: bool,
    /// Its set has the second key now
    pub new_key: bool,
}

impl Member {
    /// The key of its set, the lowest byte first
    fn key(&self) -> [u8; 16] {
        if self.new_key { NEW_SET_KEY } else { SET_KEY }
    }
}

/// What the member tells of its set while it is connected
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Size(u8),
    Rank(u8),
    /// The set has another key
    Key,
    /// The same, but the first who asks for it gets nothing
    LateKey,
    /// Not a key: it is too short
    BrokenKey,
    /// A key, but the one it is asked for stays the same
    WrongKey,
}

impl Change {
    pub fn parse(text: &str) -> Result<Change, String> {
        let number = |n: &str| n.parse().map_err(|_| format!("{text}: not a number it takes"));
        match text.split_once(':') {
            Some(("size", n)) => Ok(Change::Size(number(n)?)),
            Some(("rank", n)) => Ok(Change::Rank(number(n)?)),
            None if text == "key" => Ok(Change::Key),
            None if text == "late-key" => Ok(Change::LateKey),
            None if text == "broken-key" => Ok(Change::BrokenKey),
            None if text == "wrong-key" => Ok(Change::WrongKey),
            _ => Err(format!("{text}: expected size:N, rank:N, key, late-key, broken-key or wrong-key")),
        }
    }
}

/// Only one client at a time may change the set
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Lock {
    /// How many requests are denied, as if another client had it
    pub denied: u32,
    /// The link of the client that has it
    holder: Option<u16>,
}

impl Lock {
    pub fn denying(denied: u32) -> Lock {
        Lock { denied, holder: None }
    }

    /// Returns what happened, and the error for the client
    fn write(&mut self, link: u16, value: &[u8]) -> (&'static str, Result<(), u8>) {
        match value {
            [LOCKED] if self.denied > 0 => {
                self.denied -= 1;
                ("denied, another coordinator holds it", Err(error::LOCK_DENIED))
            }
            [LOCKED] if self.holder == Some(link) => ("already granted", Err(error::ALREADY_GRANTED)),
            [LOCKED] if self.holder.is_some() => ("denied", Err(error::LOCK_DENIED)),
            [LOCKED] => {
                self.holder = Some(link);
                ("locked by BlueCaster", Ok(()))
            }
            [UNLOCKED] if self.holder != Some(link) => ("release not allowed", Err(error::RELEASE_NOT_ALLOWED)),
            [UNLOCKED] => {
                self.holder = None;
                ("released by BlueCaster", Ok(()))
            }
            _ => ("invalid value", Err(error::INVALID_VALUE)),
        }
    }

    fn value(&self) -> u8 {
        if self.holder.is_some() { LOCKED } else { UNLOCKED }
    }
}

/// The time goes with it: the test puts what several devices say in order
fn lock_line(what: &str) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("CSIS lock at {}.{:06}: {what}", now.as_secs(), now.subsec_micros())
}

/// The service and what it knows
pub struct Set {
    member: Member,
    key: u16,
    size: u16,
    rank: u16,
    lock: Option<u16>,
    /// The link that is encrypted
    link: Option<u16>,
    /// The next one who asks for the key gets nothing
    late: bool,
}

impl Set {
    pub fn offer(host: &mut Host, member: Member) -> Set {
        const TOLD: u8 = property::READ | property::NOTIFY;
        let value = |uuid, properties, value| Characteristic {
            uuid,
            properties,
            protected: true,
            value,
            descriptors: Vec::new(),
        };
        let mut characteristics = vec![
            value(KEY, TOLD, [&[1], &member.key()[..]].concat()),
            value(SIZE, TOLD, vec![member.size]),
            value(RANK, if member.tells_rank { TOLD } else { property::READ }, vec![member.rank]),
        ];
        if let Some(lock) = member.lock {
            characteristics.push(value(LOCK, TOLD | property::WRITE, vec![lock.value()]));
        }
        let handles = host.add_service(Service { uuid: IDENTIFICATION, characteristics });
        let lock = handles.get(3).copied();
        lock.into_iter().for_each(|lock| host.ask_before_writing(lock));
        Set { member, key: handles[0], size: handles[1], rank: handles[2], lock, link: None, late: false }
    }

    /// The link has a key: the one of the set can be hidden with it
    pub fn encrypted(&mut self, host: &mut Host, link: u16) {
        self.link = Some(link);
        if self.member.encrypted {
            let value = self.key_value(host, self.member.key());
            host.store_value(self.key, &value);
        }
    }

    /// The value for a key: hidden with that of the link, if it is to be
    fn key_value(&self, host: &Host, key: [u8; 16]) -> Vec<u8> {
        match self.link.filter(|_| self.member.encrypted).and_then(|link| host.long_term_key(link)) {
            None => [&[1], &key[..]].concat(),
            Some(of_link) => {
                let mut hidden = set_key_for(&of_link, &highest_first(key));
                hidden.reverse();
                [&[0], &hidden[..]].concat()
            }
        }
    }

    /// Returns what happened
    pub fn change(&mut self, host: &mut Host, change: Change) -> &'static str {
        match change {
            Change::Size(size) => {
                self.member.size = size;
                host.set_value(self.size, &[size]);
                "CSIS size changed"
            }
            Change::Rank(rank) => {
                self.member.rank = rank;
                host.set_value(self.rank, &[rank]);
                "CSIS rank changed"
            }
            Change::Key => {
                self.member.new_key = true;
                let value = self.key_value(host, NEW_SET_KEY);
                host.set_value(self.key, &value);
                "CSIS SIRK changed"
            }
            Change::LateKey => {
                self.member.new_key = true;
                let value = self.key_value(host, NEW_SET_KEY);
                self.link.into_iter().for_each(|link| host.notify(link, self.key, &value));
                host.store_value(self.key, &[]);
                self.late = true;
                "CSIS SIRK changed, but not to be read yet"
            }
            Change::BrokenKey | Change::WrongKey => {
                let value = self.key_value(host, NEW_SET_KEY);
                let length = if change == Change::BrokenKey { 10 } else { value.len() };
                if let Some(link) = self.link {
                    host.notify(link, self.key, &value[..length]);
                }
                "CSIS SIRK told, not changed"
            }
        }
    }

    /// What there is to say if this was the key
    pub fn read(&mut self, host: &mut Host, handle: u16) -> Option<String> {
        if handle == self.key && std::mem::take(&mut self.late) {
            let value = self.key_value(host, self.member.key());
            host.store_value(self.key, &value);
            return Some("CSIS SIRK read, but it was empty".into());
        }
        let kind = if self.member.encrypted { "encrypted" } else { "plaintext" };
        (handle == self.key).then(|| format!("CSIS SIRK read ({kind})"))
    }

    /// Returns None if the write is not for the set
    pub fn write(&mut self, host: &mut Host, link: u16, handle: u16, value: &[u8]) -> Option<String> {
        let lock = self.member.lock.as_mut().filter(|_| self.lock == Some(handle))?;
        let (what, result) = lock.write(link, value);
        host.answer_write(link, handle, result);
        host.store_value(handle, &[lock.value()]);
        Some(lock_line(what))
    }

    pub fn disconnected(&mut self, host: &mut Host, link: u16) -> Option<String> {
        self.link.take_if(|of| *of == link);
        let lock = self.member.lock.as_mut()?;
        lock.holder.take_if(|holder| *holder == link)?;
        host.store_value(self.lock?, &[lock.value()]);
        Some(lock_line("released, its holder disconnected"))
    }
}

fn highest_first(mut key: [u8; 16]) -> [u8; 16] {
    key.reverse();
    key
}

/// The field of the advertisement by which a member is found (4.8): made as
/// private addresses are
pub fn identifier(member: &Member) -> Vec<u8> {
    data::field(SET_IDENTIFIER, &private_address(&highest_first(member.key())).to_wire())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_client_has_the_lock() {
        let mut lock = Lock::denying(1);
        for (link, value, result, after) in [
            (1, LOCKED, Err(error::LOCK_DENIED), UNLOCKED),
            (1, UNLOCKED, Err(error::RELEASE_NOT_ALLOWED), UNLOCKED),
            (1, LOCKED, Ok(()), LOCKED),
            (1, LOCKED, Err(error::ALREADY_GRANTED), LOCKED),
            (2, LOCKED, Err(error::LOCK_DENIED), LOCKED),
            (2, UNLOCKED, Err(error::RELEASE_NOT_ALLOWED), LOCKED),
            (1, 3, Err(error::INVALID_VALUE), LOCKED),
            (1, UNLOCKED, Ok(()), UNLOCKED),
        ] {
            assert_eq!((lock.write(link, &[value]).1, lock.value()), (result, after), "{link} {value}");
        }
    }

    #[test]
    fn members_are_known_by_the_key() {
        let member =
            Member { encrypted: false, size: 2, rank: 1, shown: true, lock: None, tells_rank: false, new_key: false };
        let shown = identifier(&member);
        assert_eq!((shown.len(), shown[0], shown[1]), (8, 7, SET_IDENTIFIER));
        assert_eq!(shown[7] >> 6, 1, "as in a private address");
        assert_ne!(shown, identifier(&member));
    }

    #[test]
    fn changes_are_read() {
        let of = |text| Change::parse(text).ok();
        assert_eq!((of("size:3"), of("rank:0")), (Some(Change::Size(3)), Some(Change::Rank(0))));
        assert_eq!([of("key"), of("late-key")], [Some(Change::Key), Some(Change::LateKey)]);
        assert_eq!([of("broken-key"), of("wrong-key")], [Some(Change::BrokenKey), Some(Change::WrongKey)]);
        assert_eq!([of("size"), of("size:256"), of("key:1"), of("")], [None; 4]);
    }
}
