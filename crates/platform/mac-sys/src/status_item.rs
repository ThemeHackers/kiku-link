//! An item of this application in the menu bar, beside the clock, with a
//! menu of its own.
//!
//! AppKit's own way of doing it: the item has its menu all the time, so the
//! keyboard and VoiceOver open it as a click does. All of it belongs to the
//! main thread, whose run loop the application runs.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBitmapImageRep, NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuItem, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSSize, NSString};

use crate::Error;

/// A line of the menu
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row<'a> {
    /// Does something when chosen, unless it is not `enabled`
    Action {
        text: &'a str,
        /// With a check mark, which VoiceOver says too
        checked: bool,
        enabled: bool,
    },
    /// Only says something
    Text(&'a str),
    Separator,
}

/// The item's image, one colour with alpha: the system draws it black or
/// white, as the menu bar needs it
pub struct Image<'a> {
    /// The same image as PNG for each resolution of a screen
    pub pngs: &'a [&'a [u8]],
    /// Its width and height in points
    pub size: f64,
    /// What VoiceOver says for it
    pub name: &'a str,
}

/// An item in the menu bar until it is dropped. Bound to the main thread
/// (not `Send`).
pub struct StatusItem {
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    rows: RefCell<Vec<Retained<NSMenuItem>>>,
    /// The rows only point to it
    target: Retained<Target>,
}

impl StatusItem {
    /// `chosen` gets the place of the row chosen, among the rows of the last
    /// [`StatusItem::set_rows`], on the main thread. The menu is empty until
    /// then.
    pub fn new(image: &Image, chosen: impl Fn(usize) + 'static) -> Result<StatusItem, Error> {
        let mtm = MainThreadMarker::new().ok_or(Error { call: "MainThreadMarker::new", code: 0 })?;
        let image = template(image)?;
        let target = Target::new(mtm, Box::new(chosen));
        let menu = NSMenu::new(mtm);
        // The rows say themselves whether they can be chosen
        menu.setAutoenablesItems(false);
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let item = StatusItem { item, menu, rows: RefCell::default(), target };
        // On an error the drop takes the item away
        let button = item.item.button(mtm).ok_or(Error { call: "NSStatusItem.button", code: 0 })?;
        button.setImage(Some(&image));
        item.item.setMenu(Some(&item.menu));
        Ok(item)
    }

    /// The menu's rows from now on, also while the menu is open. Rows of the
    /// same kinds as before keep their items, so that an open menu keeps the
    /// row the user is on.
    ///
    /// Not run on a Mac yet.
    pub fn set_rows(&self, rows: &[Row]) {
        let mut items = self.rows.borrow_mut();
        let same = items.len() == rows.len()
            && items.iter().zip(rows).all(|(item, row)| item.isSeparatorItem() == (*row == Row::Separator));
        if !same {
            self.menu.removeAllItems();
            for item in items.drain(..) {
                // SAFETY: no target is a valid one
                unsafe { item.setTarget(None) };
            }
            let mtm = self.menu.mtm();
            for (i, row) in rows.iter().enumerate() {
                let item = if *row == Row::Separator { NSMenuItem::separatorItem(mtm) } else { NSMenuItem::new(mtm) };
                item.setTag(i as isize);
                self.menu.addItem(&item);
                items.push(item);
            }
        }
        for (item, row) in items.iter().zip(rows) {
            match *row {
                Row::Action { text, checked, enabled } => self.fill(item, text, checked, enabled),
                Row::Text(text) => self.fill(item, text, false, false),
                Row::Separator => {}
            }
        }
    }

    fn fill(&self, item: &NSMenuItem, text: &str, checked: bool, enabled: bool) {
        item.setTitle(&NSString::from_str(text));
        item.setState(if checked { NSControlStateValueOn } else { NSControlStateValueOff });
        item.setEnabled(enabled);
        // SAFETY: `target` has the method `chosen:`, which takes the menu
        // item that sends it. The item does not keep its target alive: the
        // StatusItem does, and takes it from the item before it goes.
        unsafe {
            item.setTarget(enabled.then_some(&*self.target));
            item.setAction(enabled.then_some(sel!(chosen:)));
        }
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        self.item.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
        for row in self.rows.get_mut() {
            // SAFETY: no target is a valid one. Something else may still
            // keep a row, and its target goes now.
            unsafe { row.setTarget(None) };
        }
    }
}

fn template(image: &Image) -> Result<Retained<NSImage>, Error> {
    let size = NSSize::new(image.size, image.size);
    let made = NSImage::initWithSize(NSImage::alloc(), size);
    for png in image.pngs {
        let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(png))
            .ok_or(Error { call: "NSBitmapImageRep.imageRepWithData", code: 0 })?;
        // In points: the system takes the one with the screen's pixels
        rep.setSize(size);
        made.addRepresentation(&rep);
    }
    made.setTemplate(true);
    made.setAccessibilityDescription(Some(&NSString::from_str(image.name)));
    Ok(made)
}

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and Target has no Drop
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Box<dyn Fn(usize)>]
    struct Target;

    impl Target {
        // SAFETY: the signature of an action, which only menu items send here
        #[unsafe(method(chosen:))]
        fn chosen(&self, sender: &NSMenuItem) {
            let row = sender.tag() as usize;
            // A panic must not unwind into AppKit. Its hook has reported it.
            let _ = catch_unwind(AssertUnwindSafe(|| self.ivars()(row)));
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker, chosen: Box<dyn Fn(usize)>) -> Retained<Target> {
        let this = Target::alloc(mtm).set_ivars(chosen);
        // SAFETY: NSObject's init takes nothing and returns the object
        unsafe { msg_send![super(this), init] }
    }
}

// The item itself needs the main thread of an application, so the suite
// "window" of bluecaster-emu-test tests it
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_thread_gets_an_error() {
        let made = std::thread::spawn(|| StatusItem::new(&Image { pngs: &[], size: 18., name: "" }, |_| {}).err());
        assert_eq!(made.join().unwrap(), Some(Error { call: "MainThreadMarker::new", code: 0 }));
    }

    #[test]
    fn an_image_that_is_none_is_an_error() {
        assert!(template(&Image { pngs: &[b"no png"], size: 18., name: "" }).is_err());
    }
}
