//! Manages virtual audio cables. Every cable is a device of its own, so a
//! change to one never touches the audio of another, and there is no limit
//! on how many there are.
//!
//! [`Cables`] is all a program needs: the command-line tool uses it, and a
//! settings window can too. The list and the status need no special rights.
//! Everything else needs an elevated process ([`Error::NeedsAdmin`]).
//!
//! The driver package has to be in Windows' driver store already; installing
//! it is the installer's work, by the rules in [`package`].

#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod package;
pub mod private_device;
mod windows_devices;

use std::fmt;

use audio_driver_proto::cable::{self, InstanceId};
pub use audio_driver_proto::cable::{MAX_NAME, RATES};
pub use audio_driver_proto::{Format, HARDWARE_ID, Status, volume};

use windows_devices::WindowsDevices;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cable {
    /// Identifies the cable, from 1. Stays the same until it is removed.
    pub number: u32,
    pub name: String,
    pub state: State,
    /// The only sample rate the cable offers, in Hz; None for all [`RATES`]
    pub rate: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Working,
    /// Windows' problem code, as Device Manager shows it
    Problem(u32),
    /// Known to Windows, but not started
    Absent,
}

/// What a change led to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Applied {
    Now,
    /// Something still uses the cable: Windows has to restart first
    AfterRestart,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NoSuchCable(u32),
    /// Empty, too long, or with control characters
    BadName,
    /// Not one of [`RATES`]
    BadRate(u32),
    NeedsAdmin,
    /// Windows found no driver for the new cable
    NoDriver,
    Driver(String),
    /// What failed, and Windows' answer
    Windows(&'static str, String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoSuchCable(n) => write!(f, "there is no cable {n}"),
            Error::BadName => write!(f, "a name needs 1 to {MAX_NAME} characters, without control characters"),
            Error::BadRate(rate) => write!(f, "{rate} Hz is not possible; choose {}", rates()),
            Error::NeedsAdmin => f.write_str("this needs administrator rights"),
            Error::NoDriver => f.write_str("the driver for BlueCaster's virtual audio cables is not installed"),
            Error::Driver(why) => f.write_str(why),
            Error::Windows(what, why) => write!(f, "{what}: {why}"),
        }
    }
}

impl std::error::Error for Error {}

fn rates() -> String {
    RATES.map(|r| r.to_string()).join(", ")
}

/// The devices of the driver, as far as this crate needs them. Windows, or a
/// list in the tests.
pub trait Devices {
    fn list(&self) -> Result<Vec<Device>, Error>;
    /// Asks the driver what cable `number` does.
    fn status(&self, number: u32) -> Result<Status, Error>;
    /// Creates a device with this instance ID and installs the driver on it.
    /// None if the ID is taken.
    fn create(&self, id: &str, name: &str) -> Result<Option<Applied>, Error>;
    /// Removes the device, its private device and what Windows recorded about
    /// both
    fn remove(&self, id: &str) -> Result<Applied, Error>;
    /// Removes what Windows still recorded about private devices whose
    /// cables are gone
    fn remove_leftovers(&self) -> Result<(), Error>;
    fn set_name(&self, id: &str, name: &str) -> Result<(), Error>;
    fn set_rate(&self, id: &str, rate: Option<u32>) -> Result<(), Error>;
    /// Stops and starts one device, so that the driver reads its settings
    fn restart(&self, id: &str) -> Result<Applied, Error>;
    /// Installs the driver on one device again, so that Windows also asks
    /// which formats its ends have: it does so only for new endpoints, and
    /// a restart keeps the old ones
    fn reinstall(&self, id: &str) -> Result<Applied, Error>;
}

/// A device of the driver
#[derive(Debug, Clone)]
pub struct Device {
    pub id: String,
    pub name: Option<String>,
    pub state: State,
    pub rate: Option<u32>,
}

/// The cables of this PC
pub struct Cables<'a>(&'a dyn Devices);

impl Default for Cables<'_> {
    fn default() -> Self {
        Self(&WindowsDevices)
    }
}

impl<'a> Cables<'a> {
    /// The cables among other devices than this PC's: for tests
    pub fn new(devices: &'a dyn Devices) -> Self {
        Self(devices)
    }

    /// All cables, by number
    pub fn list(&self) -> Result<Vec<Cable>, Error> {
        let mut cables: Vec<Cable> = self
            .0
            .list()?
            .into_iter()
            .filter_map(|d| {
                let number = cable::number(&d.id)?;
                let name = d.name.unwrap_or_else(|| default_name(number));
                Some(Cable { number, name, state: d.state, rate: d.rate })
            })
            .collect();
        cables.sort_by_key(|c| c.number);
        Ok(cables)
    }

    /// Adds a cable with the lowest free number. Without a name it is called
    /// after its number.
    pub fn add(&self, name: Option<&str>) -> Result<(Cable, Applied), Error> {
        let name = name.map(checked_name).transpose()?;
        let mut taken: Vec<u32> = self.list()?.iter().map(|c| c.number).collect();
        loop {
            let number = (1..).find(|n| !taken.contains(n)).expect("fewer cables than numbers");
            let name = name.map_or_else(|| default_name(number), str::to_owned);
            if let Some(applied) = self.0.create(&InstanceId(number).to_string(), &name)? {
                return Ok((Cable { number, name, state: State::Working, rate: None }, applied));
            }
            // Another program was faster
            taken.push(number);
        }
    }

    pub fn remove(&self, number: u32) -> Result<Applied, Error> {
        self.0.remove(&self.id(number)?)
    }

    /// Removes every device of the driver, also those that other tools
    /// created: for an uninstaller. A device that cannot be removed does not
    /// keep the others; the first error is returned at the end.
    pub fn remove_all(&self) -> Result<Applied, Error> {
        let (mut applied, mut result) = (Applied::Now, Ok(()));
        for device in self.0.list()? {
            match self.0.remove(&device.id) {
                Ok(Applied::Now) => {}
                Ok(Applied::AfterRestart) => applied = Applied::AfterRestart,
                Err(e) => result = result.and(Err(e)),
            }
        }
        // The leftovers include the private devices of cables that are still
        // there
        result?;
        // Devices that wait for the restart are still in use
        if applied == Applied::Now {
            self.0.remove_leftovers()?;
        }
        Ok(applied)
    }

    /// Interrupts the audio of this cable for a moment
    pub fn rename(&self, number: u32, name: &str) -> Result<Applied, Error> {
        let (name, id) = (checked_name(name)?, self.id(number)?);
        self.0.set_name(&id, name)?;
        self.0.restart(&id)
    }

    /// Limits both ends of a cable to one sample rate, or offers all of them
    /// again. Interrupts the audio of this cable for a moment. The cable gets
    /// new endpoints: apps in which it was chosen have to choose it again.
    pub fn set_rate(&self, number: u32, rate: Option<u32>) -> Result<Applied, Error> {
        if let Some(rate) = rate.filter(|&r| !cable::offers(r)) {
            return Err(Error::BadRate(rate));
        }
        let id = self.id(number)?;
        self.0.set_rate(&id, rate)?;
        self.0.reinstall(&id)
    }

    /// What plays, what records, and whether audio got lost. Needs no
    /// administrator rights.
    pub fn status(&self, number: u32) -> Result<Status, Error> {
        self.id(number)?;
        self.0.status(number)
    }

    fn id(&self, number: u32) -> Result<String, Error> {
        // As Windows spells it
        let found = self.0.list()?.into_iter().find(|d| cable::number(&d.id) == Some(number));
        found.map(|d| d.id).ok_or(Error::NoSuchCable(number))
    }
}

fn default_name(number: u32) -> String {
    format!("BlueCaster Cable {number}")
}

fn checked_name(name: &str) -> Result<&str, Error> {
    let name = name.trim();
    let fits = (1..=MAX_NAME).contains(&name.encode_utf16().count());
    if fits && !name.chars().any(char::is_control) { Ok(name) } else { Err(Error::BadName) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;

    fn names(cables: &Cables) -> Vec<(u32, String)> {
        cables.list().unwrap().into_iter().map(|c| (c.number, c.name)).collect()
    }

    #[test]
    fn as_many_cables_as_anyone_wants() {
        let fake = Fake::default();
        let cables = Cables::new(&fake);
        for n in 1..=300 {
            assert_eq!(cables.add(None).unwrap().0.number, n);
        }
        assert_eq!(cables.list().unwrap().len(), 300);
    }

    #[test]
    fn a_change_touches_one_cable_only() {
        let fake = Fake::default();
        let cables = Cables::new(&fake);
        for name in [None, Some("Stream"), Some(" Music ")] {
            let _ = cables.add(name).unwrap();
        }
        assert_eq!(cables.rename(2, "Chat"), Ok(Applied::Now));
        assert_eq!(cables.set_rate(3, Some(96_000)), Ok(Applied::Now));
        assert_eq!(*fake.restarted.borrow(), [r"ROOT\BLUECASTERAUDIO\0002"]);
        // A restart would leave the endpoints with a rate the cable does not have
        assert_eq!(*fake.reinstalled.borrow(), [r"ROOT\BLUECASTERAUDIO\0003"]);
        assert_eq!(cables.remove(2), Ok(Applied::Now));
        assert_eq!(names(&cables), [(1, "BlueCaster Cable 1".into()), (3, "Music".into())]);
        assert_eq!(cables.list().unwrap()[1].rate, Some(96_000));
        // The free number is used again, the others stay
        assert_eq!(cables.add(None).unwrap().0.number, 2);
        assert_eq!(names(&cables)[2].0, 3);
    }

    #[test]
    fn a_number_somebody_else_takes_is_skipped() {
        let fake = Fake::default();
        fake.taken.borrow_mut().extend([InstanceId(1).to_string(), InstanceId(2).to_string()]);
        assert_eq!(Cables::new(&fake).add(None).unwrap().0.number, 3);
    }

    #[test]
    fn wrong_values_change_nothing() {
        let fake = Fake::default();
        let cables = Cables::new(&fake);
        let _ = cables.add(None).unwrap();
        let long = "x".repeat(MAX_NAME + 1);
        for name in ["", "  ", "a\nb", &long] {
            assert_eq!(cables.add(Some(name)).unwrap_err(), Error::BadName);
            assert_eq!(cables.rename(1, name), Err(Error::BadName));
        }
        assert_eq!(cables.set_rate(1, Some(22_050)), Err(Error::BadRate(22_050)));
        assert_eq!(cables.rename(7, "x"), Err(Error::NoSuchCable(7)));
        assert_eq!(cables.remove(7), Err(Error::NoSuchCable(7)));
        assert!(fake.restarted.borrow().is_empty() && fake.reinstalled.borrow().is_empty());
        assert_eq!(cables.list().unwrap().len(), 1);
    }

    /// A device of the WDK's devcon is no cable with a number, but an
    /// uninstaller has to find it
    #[test]
    fn devices_of_other_tools() {
        let fake = Fake::default();
        let id = r"ROOT\MEDIA\0000".to_owned();
        fake.devices.borrow_mut().push(Device { id, name: None, state: State::Working, rate: None });
        let cables = Cables::new(&fake);
        let _ = cables.add(None).unwrap();
        assert_eq!(cables.list().unwrap().len(), 1);
        assert_eq!(cables.remove_all(), Ok(Applied::Now));
        assert!(fake.devices.borrow().is_empty());
        assert!(*fake.cleaned.borrow());
    }

    #[test]
    fn a_cable_in_use_waits_for_the_restart() {
        let fake = Fake { in_use: vec![InstanceId(1).to_string()], ..Default::default() };
        let cables = Cables::new(&fake);
        for _ in 0..2 {
            let _ = cables.add(None).unwrap();
        }
        // The first one's answer survives the second one's
        assert_eq!(cables.remove_all(), Ok(Applied::AfterRestart));
        assert!(!*fake.cleaned.borrow());
    }

    #[test]
    fn a_cable_that_stays_does_not_keep_the_others() {
        let fake = Fake {
            in_use: vec![InstanceId(1).to_string()],
            stuck: vec![(InstanceId(2).to_string(), "first"), (InstanceId(4).to_string(), "second")],
            ..Default::default()
        };
        let cables = Cables::new(&fake);
        for _ in 0..5 {
            let _ = cables.add(None).unwrap();
        }
        assert_eq!(cables.remove_all(), Err(Error::Windows("removing the cable", "first".into())));
        assert_eq!(cables.list().unwrap().iter().map(|c| c.number).collect::<Vec<_>>(), [2, 4]);
        // The private devices of the two are still in use
        assert!(!*fake.cleaned.borrow());
    }
}
