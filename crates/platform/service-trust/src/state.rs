//! What is known of the service, as data (every operating system)

/// What the service control manager says of [`ipc::access::SERVICE_NAME`] (read-only
/// queries, win_sys::service_query)
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceRecord {
    NotInstalled,
    /// Installed, but its configuration or state may not be read
    Unreadable,
    Installed {
        /// The configured command line
        command_line: String,
        /// Its process while it runs
        pid: Option<u32>,
    },
}

/// What an unelevated program can know about the service add-on
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    Installed {
        /// The service folder's core's version ("3.0.3", "3.0.0-beta.4");
        /// empty when it cannot be read
        version: String,
        running: bool,
        /// The registered program is exactly the service folder's core
        trusted_path: bool,
    },
}
