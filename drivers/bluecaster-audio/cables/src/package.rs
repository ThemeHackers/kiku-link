//! Who installs, updates and removes the driver package. Several products
//! bring the same package (BlueCaster, a standalone installer), and the last
//! one to go takes it along. The rules are in
//! docs/virtual-audio-driver-dev.md, "Two ways to install, one package".
//!
//! Decisions only: reading and writing the list of products, and changing
//! the driver store, is the installer's work.

/// What an installer does with the package it brings
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageStep {
    /// The driver is not there yet
    Add,
    /// The installed one is older. Every cable restarts and gets new
    /// endpoints.
    Update,
    /// The installed one is as new or newer: never back to an older one
    Keep,
}

/// `installed` is the package in the driver store, `brought` the
/// installer's. `V` is a package's `DriverVer`, ordered as Windows ranks
/// packages (`DriverVer` of the app's crate driver-info).
pub fn package_step<V: Ord>(installed: Option<V>, brought: V) -> PackageStep {
    match installed {
        None => PackageStep::Add,
        Some(installed) if brought > installed => PackageStep::Update,
        Some(_) => PackageStep::Keep,
    }
}

/// What is left to do after a product was taken off the list
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Uninstall {
    /// Another product still needs the driver: it stays, with all cables
    Keep,
    /// That was the last product: all cables go, with their leftover records
    /// ([`crate::Cables::remove_all`]), then the package
    RemoveAll,
}

/// The product was not on the list, and no other one is: the driver came
/// some other way, and the rules do not say whose it is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotListed;

/// The products that installed the driver, as the registry lists them
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledBy(Vec<String>);

impl InstalledBy {
    pub fn new(products: impl IntoIterator<Item = String>) -> Self {
        let mut list = Self::default();
        for product in products {
            list.install(&product);
        }
        list
    }

    pub fn products(&self) -> &[String] {
        &self.0
    }

    /// Adds a product. Installing one again, as an update does, changes
    /// nothing.
    pub fn install(&mut self, product: &str) {
        if !self.0.iter().any(|p| same(p, product)) {
            self.0.push(product.to_owned());
        }
    }

    /// Takes a product off the list and says what goes with it
    pub fn uninstall(&mut self, product: &str) -> Result<Uninstall, NotListed> {
        let before = self.0.len();
        self.0.retain(|p| !same(p, product));
        if !self.0.is_empty() {
            Ok(Uninstall::Keep)
        } else if before > 0 {
            Ok(Uninstall::RemoveAll)
        } else {
            Err(NotListed)
        }
    }
}

/// The registry does not tell upper from lower case in names
fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(products: &[&str]) -> InstalledBy {
        InstalledBy::new(products.iter().map(|p| p.to_string()))
    }

    #[test]
    fn only_a_newer_package_replaces_the_installed_one() {
        assert_eq!(package_step(None, 2), PackageStep::Add);
        assert_eq!(package_step(Some(1), 2), PackageStep::Update);
        assert_eq!(package_step(Some(2), 2), PackageStep::Keep);
        assert_eq!(package_step(Some(3), 2), PackageStep::Keep);
    }

    #[test]
    fn the_last_product_takes_the_driver_along() {
        for order in [["BlueCaster", "Cable"], ["Cable", "BlueCaster"]] {
            let mut by = InstalledBy::default();
            by.install("BlueCaster");
            by.install("Cable");
            assert_eq!(by.uninstall(order[0]), Ok(Uninstall::Keep));
            assert_eq!(by.products(), &order[1..]);
            assert_eq!(by.uninstall(order[1]), Ok(Uninstall::RemoveAll));
            assert!(by.products().is_empty());
        }
    }

    #[test]
    fn a_product_counts_once() {
        let mut by = list(&["BlueCaster", "bluecaster"]);
        by.install("BLUECASTER");
        assert_eq!(by.products(), ["BlueCaster"]);
        assert_eq!(by.uninstall("blueCaster"), Ok(Uninstall::RemoveAll));
    }

    #[test]
    fn a_product_that_is_not_listed() {
        // Another one is: the driver stays whoever goes
        let mut by = list(&["Cable"]);
        assert_eq!(by.uninstall("BlueCaster"), Ok(Uninstall::Keep));
        assert_eq!(by.products(), ["Cable"]);
        assert_eq!(list(&[]).uninstall("BlueCaster"), Err(NotListed));
    }
}
