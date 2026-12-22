//! Links the driver against the WDK (needs the WDK installed; see README.md)

fn main() -> Result<(), wdk_build::ConfigError> {
    wdk_build::configure_wdk_binary_build()
}
