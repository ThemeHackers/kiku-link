//! Notifications of this application, and the user's permission for them.
//!
//! macOS knows the application by its bundle: a program that is in none gets
//! no [`Center`], as asking for one would end it.
//!
//! Not run on a Mac yet.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSBundle, NSDictionary, NSError, NSObject, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions, UNNotificationRequest,
    UNNotificationResponse, UNNotificationSettings, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use crate::Error;

/// What the user said to this application's notifications
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Not asked yet ([`Center::ask`])
    NotAsked,
    Denied,
    Allowed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub text: String,
    /// Handed back when the user clicks it
    pub page: Option<String>,
}

/// In a notification's userInfo
const PAGE: &str = "page";

/// The application's notifications. The callbacks run on a thread of the
/// system's.
pub struct Center {
    center: Retained<UNUserNotificationCenter>,
    /// The center only points to it
    _delegate: Retained<Delegate>,
}

impl Center {
    /// `clicked` gets the page of the notification the user clicked, also of
    /// one that an earlier run of the application showed. None: this program
    /// is in no application bundle.
    pub fn new(clicked: impl Fn(Option<String>) + Send + Sync + 'static) -> Option<Center> {
        if !bundled() {
            return None;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let delegate = Delegate::new(Box::new(clicked));
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        Some(Center { center, _delegate: delegate })
    }

    /// Tells the permission as it is now. Asks the user nothing.
    pub fn permission(&self, told: impl Fn(Permission) + Send + Sync + 'static) {
        let block = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: the settings are valid during the call
            let permission = match unsafe { settings.as_ref() }.authorizationStatus() {
                UNAuthorizationStatus::NotDetermined => Permission::NotAsked,
                UNAuthorizationStatus::Denied => Permission::Denied,
                _ => Permission::Allowed,
            };
            guarded(|| told(permission));
        });
        self.center.getNotificationSettingsWithCompletionHandler(&block);
    }

    /// Asks the user for the permission; macOS shows the question once only.
    /// `answered` gets whether notifications may be shown.
    pub fn ask(&self, answered: impl Fn(bool) + Send + Sync + 'static) {
        let block = RcBlock::new(move |granted: Bool, _error: *mut NSError| guarded(|| answered(granted.as_bool())));
        self.center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &block);
    }

    /// Shows a notification; `done` gets what came of it
    pub fn show(&self, notification: &Notification, done: impl Fn(Result<(), Error>) + Send + Sync + 'static) {
        /// Two notifications with one identifier replace each other
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&notification.title));
        content.setBody(&NSString::from_str(&notification.text));
        if let Some(page) = &notification.page {
            let info = NSDictionary::from_slices(&[&*NSString::from_str(PAGE)], &[&*NSString::from_str(page)]);
            // SAFETY: strings are what a property list may hold, which the
            // dictionary has to be
            unsafe { content.setUserInfo(info.cast_unchecked()) };
        }
        let id = format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&id),
            &content,
            // At once
            None,
        );
        let block = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: null, or an error that is valid during the call
            let result = match unsafe { error.as_ref() } {
                None => Ok(()),
                Some(e) => Err(Error { call: "addNotificationRequest", code: e.code() as i32 }),
            };
            guarded(|| done(result));
        });
        self.center.addNotificationRequest_withCompletionHandler(&request, Some(&block));
    }
}

/// Whether this program is in an application bundle
fn bundled() -> bool {
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier().is_some() && bundle.bundlePath().to_string().ends_with(".app")
}

/// A panic must not unwind into the system's thread. Its hook has reported it.
fn guarded(call: impl FnOnce()) {
    let _ = catch_unwind(AssertUnwindSafe(call));
}

type Clicked = Box<dyn Fn(Option<String>) + Send + Sync>;

define_class!(
    // SAFETY: NSObject asks nothing of its subclasses, and Delegate has no
    // Drop. Its methods run on any thread, and what they use is Send + Sync
    #[unsafe(super(NSObject))]
    #[ivars = Clicked]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Asked while the application is the active one: shown all the same
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            answer: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            answer.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            // SAFETY: a constant of the system
            let click = unsafe { UNNotificationDefaultActionIdentifier };
            if response.actionIdentifier().isEqualToString(click) {
                let info = response.notification().request().content().userInfo();
                let page = info.objectForKey(&NSString::from_str(PAGE));
                let page = page.and_then(|p| p.downcast::<NSString>().ok()).map(|p| p.to_string());
                guarded(|| self.ivars()(page));
            }
            done.call(());
        }
    }
);

impl Delegate {
    fn new(clicked: Clicked) -> Retained<Delegate> {
        let this = Delegate::alloc().set_ivars(clicked);
        // SAFETY: NSObject's init takes nothing and returns the object
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As every program outside of BlueCaster.app
    #[test]
    fn a_program_without_a_bundle_has_no_notifications() {
        assert!(!bundled());
        assert!(Center::new(|_| {}).is_none());
    }
}
