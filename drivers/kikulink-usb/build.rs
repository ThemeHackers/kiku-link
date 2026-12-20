//! Links the driver against the WDK (needs the WDK installed; see README.md)

fn main() -> Result<(), wdk_build::ConfigError> {
    // UNVERIFIED: the entry point of the wdk-build version used; older
    // versions call `wdk_build::Config::from_env_auto()?.configure_binary_build()`.
    wdk_build::configure_wdk_binary_build()
}
