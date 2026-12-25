//! What every program that talks to the service must agree on, from the
//! messages alone: whether it is a test instance, and which versions of the
//! app and the service work together. What Windows says of the service, and
//! whether a pipe is the service's, is crate service-trust's.

use std::cmp::Ordering;

/// Whether this process is a test instance (BLUECASTER_INSTANCE): it talks
/// to a core of its own, never to the real service
pub fn test_instance() -> bool {
    !crate::instance_suffix().is_empty()
}

// ---- The version rule ----------------------------------------------------

/// The reject reason when the service is older than the app: the service
/// needs an update (the administrator prompt of `--service-setup update`)
pub const SERVICE_NEEDS_UPDATE: &str = "ipc.service_needs_update";
/// The reject reason when the app is older than the service: the app needs
/// an update (or the service a matching version)
pub const APP_OLDER_THAN_SERVICE: &str = "ipc.app_older_than_service";

/// The version in a hello name ("bluecaster-ui/3.0.3" -> "3.0.3")
pub fn client_version(client: &str) -> Option<&str> {
    client.split_once('/').map(|(_, v)| v).filter(|v| !v.is_empty())
}

/// SemVer precedence of two versions ("3.0.3", "3.0.0-beta.4",
/// "3.0.0-beta.4.alpha.1"): numbers numerically, a pre-release before its
/// release, pre-release fields one by one (numeric below alphanumeric, a
/// longer list above its prefix: beta.4.alpha.1 comes after beta.4, as
/// the project numbers its alphas). Build metadata (+...) is ignored. None
/// when either is not a version.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    fn parse(v: &str) -> Option<([u64; 3], Vec<&str>)> {
        let v = v.trim().split('+').next()?;
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, p.split('.').collect::<Vec<_>>()),
            None => (v, Vec::new()),
        };
        let mut nums = [0u64; 3];
        let mut parts = core.split('.');
        for n in &mut nums {
            *n = parts.next()?.parse().ok()?;
        }
        if parts.next().is_some() || pre.iter().any(|p| p.is_empty()) {
            return None;
        }
        Some((nums, pre))
    }
    let (an, ap) = parse(a)?;
    let (bn, bp) = parse(b)?;
    let by_core = an.cmp(&bn);
    if by_core != Ordering::Equal {
        return Some(by_core);
    }
    Some(match (ap.is_empty(), bp.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in ap.iter().zip(&bp) {
                let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if o != Ordering::Equal {
                    return Some(o);
                }
            }
            ap.len().cmp(&bp.len())
        }
    })
}

/// The service's answer to a UI of `app` version: None when it is the
/// service's own version, else the reject reason. Anything but the same
/// version is refused; a version that cannot be compared counts as an
/// older app.
pub fn version_reject(service: &str, app: &str) -> Option<&'static str> {
    if service == app {
        return None;
    }
    match compare_versions(service, app) {
        Some(Ordering::Equal) => None,
        Some(Ordering::Less) => Some(SERVICE_NEEDS_UPDATE),
        Some(Ordering::Greater) | None => Some(APP_OLDER_THAN_SERVICE),
    }
}

/// Whether a reject reason is one of the version rule's, and which
pub fn version_reject_code(reason: &str) -> Option<&'static str> {
    [SERVICE_NEEDS_UPDATE, APP_OLDER_THAN_SERVICE].into_iter().find(|c| reason == *c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_the_project_numbers_them() {
        use Ordering::*;
        let c = |a, b| compare_versions(a, b);
        assert_eq!(c("3.0.3", "3.0.3"), Some(Equal));
        assert_eq!(c("3.0.3", "3.0.10"), Some(Less));
        assert_eq!(c("3.1.0", "3.0.10"), Some(Greater));
        assert_eq!(c("3.0.0-beta.4", "3.0.0"), Some(Less));
        assert_eq!(c("3.0.0-beta.10", "3.0.0-beta.9"), Some(Greater));
        // Alphas come after their beta
        assert_eq!(c("3.0.0-beta.4.alpha.1", "3.0.0-beta.4"), Some(Greater));
        assert_eq!(c("3.0.0-beta.4.alpha.1", "3.0.0-beta.5"), Some(Less));
        assert_eq!(c("3.0.0-alpha", "3.0.0-beta"), Some(Less));
        assert_eq!(c("3.0.0-1", "3.0.0-alpha"), Some(Less));
        assert_eq!(c("3.0.3+abc", "3.0.3"), Some(Equal));
        assert_eq!(c("test", "3.0.3"), None);
        assert_eq!(c("3.0", "3.0.3"), None);
        assert_eq!(c("3.0.3.1", "3.0.3"), None);
        assert_eq!(c("3.0.0-", "3.0.0"), None);
    }

    #[test]
    fn only_the_same_version_is_admitted() {
        assert_eq!(version_reject("3.0.3", "3.0.3"), None);
        assert_eq!(version_reject("3.0.3", "3.0.4"), Some(SERVICE_NEEDS_UPDATE));
        assert_eq!(version_reject("3.0.3", "3.0.2"), Some(APP_OLDER_THAN_SERVICE));
        assert_eq!(version_reject("3.0.0-beta.4", "3.0.0-beta.4.alpha.1"), Some(SERVICE_NEEDS_UPDATE));
        assert_eq!(version_reject("3.0.3", "test"), Some(APP_OLDER_THAN_SERVICE));
        assert_eq!(version_reject_code(SERVICE_NEEDS_UPDATE), Some(SERVICE_NEEDS_UPDATE));
        assert_eq!(version_reject_code(APP_OLDER_THAN_SERVICE), Some(APP_OLDER_THAN_SERVICE));
        assert_eq!(version_reject_code("expected hello"), None);
        assert_eq!(client_version("bluecaster-ui/3.0.3"), Some("3.0.3"));
        assert_eq!(client_version("bluecaster-ui/"), None);
        assert_eq!(client_version("encodeck"), None);
    }
}
