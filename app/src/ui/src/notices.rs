//! The core's notifications on macOS, apart from the system's calls
//! (os/macos/notifications.rs), so that the tests run on every system: when
//! the user is asked for the permission, and what is shown.

use ipc::Notification;

/// What the user said to notifications (mac_sys::notifications::Permission)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    NotAsked,
    Denied,
    Allowed,
}

/// What to do now
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Nothing,
    /// Ask the user for the permission
    Ask,
    Show(Vec<Notification>),
}

/// The notifications that wait to hear whether they may be shown
#[derive(Default)]
pub struct Due {
    waiting: Vec<Notification>,
    /// The user was asked and has not answered yet
    asking: bool,
}

/// More are not kept while the user has not answered
const MOST_WAITING: usize = 5;

impl Due {
    /// A notification is due. What the permission is comes next
    /// ([`Due::told`]): the user may have changed it in System Settings.
    pub fn add(&mut self, n: Notification) {
        if self.waiting.len() == MOST_WAITING {
            self.waiting.remove(0);
        }
        self.waiting.push(headed(n));
    }

    /// The permission as it is now. The user is asked only when there is
    /// something to show.
    pub fn told(&mut self, permission: Permission) -> Step {
        match permission {
            Permission::NotAsked if self.waiting.is_empty() || self.asking => Step::Nothing,
            Permission::NotAsked => {
                self.asking = true;
                Step::Ask
            }
            Permission::Denied => {
                self.waiting.clear();
                Step::Nothing
            }
            Permission::Allowed if self.waiting.is_empty() => Step::Nothing,
            Permission::Allowed => Step::Show(std::mem::take(&mut self.waiting)),
        }
    }

    /// The user answered, or the system refused to ask
    pub fn answered(&mut self, allowed: bool) -> Step {
        self.asking = false;
        self.told(if allowed { Permission::Allowed } else { Permission::Denied })
    }
}

/// Windows heads a notification without a title with the application's name.
/// macOS shows the title in bold and leaves out one without any text there,
/// so the text becomes the title.
fn headed(n: Notification) -> Notification {
    if n.title.is_empty() { Notification { title: n.text, text: String::new(), ..n } } else { n }
}

/// The page a click opens: a web page only, else the window comes to the
/// front
pub fn page(url: Option<&str>) -> Option<&str> {
    url.filter(|u| u.starts_with("https://"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(text: &str) -> Notification {
        Notification { title: "Headphones".into(), text: text.into(), url: None }
    }

    #[test]
    fn the_user_is_asked_once_and_only_when_something_is_due() {
        let mut due = Due::default();
        assert_eq!(due.told(Permission::NotAsked), Step::Nothing);
        due.add(notice("a"));
        assert_eq!(due.told(Permission::NotAsked), Step::Ask);
        due.add(notice("b"));
        assert_eq!(due.told(Permission::NotAsked), Step::Nothing);
        assert_eq!(due.answered(true), Step::Show(vec![notice("a"), notice("b")]));
        assert_eq!(due.told(Permission::Allowed), Step::Nothing);
    }

    #[test]
    fn a_no_drops_what_waited() {
        let mut due = Due::default();
        due.add(notice("a"));
        assert_eq!(due.told(Permission::NotAsked), Step::Ask);
        assert_eq!(due.answered(false), Step::Nothing);
        // Allowed in System Settings later: the old one does not come back
        assert_eq!(due.told(Permission::Allowed), Step::Nothing);
        due.add(notice("b"));
        assert_eq!(due.told(Permission::Denied), Step::Nothing);
        due.add(notice("c"));
        assert_eq!(due.told(Permission::Allowed), Step::Show(vec![notice("c")]));
    }

    #[test]
    fn only_the_newest_wait_for_the_answer() {
        let mut due = Due::default();
        for i in 0..=MOST_WAITING {
            due.add(notice(&i.to_string()));
        }
        let Step::Show(shown) = due.told(Permission::Allowed) else { panic!() };
        assert_eq!(shown.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["1", "2", "3", "4", "5"]);
    }

    #[test]
    fn a_text_alone_is_the_title() {
        let mut due = Due::default();
        due.add(Notification { title: String::new(), text: "Battery low".into(), url: None });
        let shown = Notification { title: "Battery low".into(), ..Default::default() };
        assert_eq!(due.told(Permission::Allowed), Step::Show(vec![shown]));
    }

    #[test]
    fn a_click_opens_web_pages_only() {
        assert_eq!(page(Some("https://example.com/")), Some("https://example.com/"));
        for other in [Some("file:///Applications"), Some("http://example.com/"), None] {
            assert_eq!(page(other), None);
        }
    }
}
