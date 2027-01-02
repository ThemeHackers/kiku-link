//! Devices without Windows, for the tests of this crate and (feature `fake`)
//! of the programs that use it.

use std::cell::RefCell;

use crate::windows_devices::applied;
use crate::{Applied, Device, Devices, Error, State, Status};

/// Devices in a list, with a record of which ones were interrupted
#[derive(Default)]
pub struct Fake {
    pub devices: RefCell<Vec<Device>>,
    pub restarted: RefCell<Vec<String>>,
    pub reinstalled: RefCell<Vec<String>>,
    /// IDs another program takes just before we do
    pub taken: RefCell<Vec<String>>,
    /// Devices that only go with a restart of Windows
    pub in_use: Vec<String>,
    /// Devices that cannot be removed, and Windows' answer
    pub stuck: Vec<(String, &'static str)>,
    pub cleaned: RefCell<bool>,
    /// What each cable answers; one that is not here does not run
    pub statuses: RefCell<Vec<(u32, Status)>>,
}

impl Fake {
    fn change(&self, id: &str, f: impl FnOnce(&mut Device)) -> Result<(), Error> {
        f(self.devices.borrow_mut().iter_mut().find(|d| d.id == id).unwrap());
        Ok(())
    }
}

impl Devices for Fake {
    fn list(&self) -> Result<Vec<Device>, Error> {
        Ok(self.devices.borrow().clone())
    }

    fn status(&self, number: u32) -> Result<Status, Error> {
        let found = self.statuses.borrow().iter().find(|(n, _)| *n == number).map(|(_, status)| *status);
        found.ok_or_else(|| Error::Driver(format!("cable {number} is not running")))
    }

    fn create(&self, id: &str, name: &str) -> Result<Option<Applied>, Error> {
        let mut devices = self.devices.borrow_mut();
        if self.taken.borrow().iter().any(|t| t == id) || devices.iter().any(|d| d.id == id) {
            return Ok(None);
        }
        devices.push(Device { id: id.into(), name: Some(name.into()), state: State::Working, rate: None });
        Ok(Some(Applied::Now))
    }

    fn remove(&self, id: &str) -> Result<Applied, Error> {
        if let Some((_, why)) = self.stuck.iter().find(|(s, _)| s == id) {
            return Err(Error::Windows("removing the cable", (*why).into()));
        }
        self.devices.borrow_mut().retain(|d| d.id != id);
        Ok(applied(self.in_use.iter().any(|u| u == id)))
    }

    fn remove_leftovers(&self) -> Result<(), Error> {
        *self.cleaned.borrow_mut() = true;
        Ok(())
    }

    fn set_name(&self, id: &str, name: &str) -> Result<(), Error> {
        self.change(id, |d| d.name = Some(name.into()))
    }

    fn set_rate(&self, id: &str, rate: Option<u32>) -> Result<(), Error> {
        self.change(id, |d| d.rate = rate)
    }

    fn restart(&self, id: &str) -> Result<Applied, Error> {
        self.restarted.borrow_mut().push(id.into());
        Ok(Applied::Now)
    }

    fn reinstall(&self, id: &str) -> Result<Applied, Error> {
        self.reinstalled.borrow_mut().push(id.into());
        Ok(Applied::Now)
    }
}
