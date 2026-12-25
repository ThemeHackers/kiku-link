//! An item of this application in the menu bar, beside the clock, with a
//! menu of its own.
//!
//! AppKit's own way of doing it: the item has its menu all the time, so the
//! keyboard and VoiceOver open it as a click does. All of it belongs to the
//! main thread, whose run loop the application runs.

use std::panic::{AssertUnwindSafe, catch_unwind};

use objc2::rc::Retained;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBitmapImageRep, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSObject, NSSize, NSString};

use crate::Error;

/// A line of the menu
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// Does something when chosen
    Action,
    /// Only says something
    Text,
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
    rows: Vec<Retained<NSMenuItem>>,
    /// The rows only point to it
    _target: Retained<Target>,
}

impl StatusItem {
    /// `chosen` gets the place in `rows` of the action chosen, on the main
    /// thread. The rows have no text until [`StatusItem::set_text`].
    pub fn new(image: &Image, rows: &[Row], chosen: impl Fn(usize) + 'static) -> Result<StatusItem, Error> {
        let mtm = MainThreadMarker::new().ok_or(Error { call: "MainThreadMarker::new", code: 0 })?;
        let image = template(image)?;
        let target = Target::new(mtm, Box::new(chosen));
        let menu = NSMenu::new(mtm);
        let rows: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let item = match row {
                    Row::Separator => NSMenuItem::separatorItem(mtm),
                    // Without an action the menu shows it as not available
                    Row::Text | Row::Action => NSMenuItem::new(mtm),
                };
                if *row == Row::Action {
                    item.setTag(i as isize);
                    // SAFETY: `target` has the method `chosen:`, which takes
                    // the menu item that sends it. The item does not keep its
                    // target alive: the StatusItem does, and its drop takes
                    // the menu away first.
                    unsafe {
                        item.setTarget(Some(&target));
                        item.setAction(Some(sel!(chosen:)));
                    }
                }
                menu.addItem(&item);
                item
            })
            .collect();
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let item = StatusItem { item, rows, _target: target };
        // On an error the drop takes the item away
        let button = item.item.button(mtm).ok_or(Error { call: "NSStatusItem.button", code: 0 })?;
        button.setImage(Some(&image));
        item.item.setMenu(Some(&menu));
        Ok(item)
    }

    /// The text of the row at `row`, also while the menu is open
    pub fn set_text(&self, row: usize, text: &str) {
        if let Some(item) = self.rows.get(row) {
            item.setTitle(&NSString::from_str(text));
        }
    }
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        self.item.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
        for row in &self.rows {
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

// The item itself needs the main thread of an application: ui_smoke.py
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_thread_gets_an_error() {
        let made = std::thread::spawn(|| {
            StatusItem::new(&Image { pngs: &[], size: 18., name: "" }, &[Row::Action], |_| {}).err()
        });
        assert_eq!(made.join().unwrap(), Some(Error { call: "MainThreadMarker::new", code: 0 }));
    }

    #[test]
    fn an_image_that_is_none_is_an_error() {
        assert!(template(&Image { pngs: &[b"no png"], size: 18., name: "" }).is_err());
    }
}
