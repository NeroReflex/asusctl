//! # D-Bus interface proxy for: `com.system76.PowerDaemon`
//!
//! Only the graphics-switching methods are bound here. The daemon is provided
//! by the `system76-power` package (Pop!_OS and derivatives) and lives on the
//! system bus, not behind `asusd`.
use zbus::proxy;

#[proxy(
    interface = "com.system76.PowerDaemon",
    default_service = "com.system76.PowerDaemon",
    default_path = "/com/system76/PowerDaemon"
)]
pub trait System76Power {
    /// Current graphics mode: `integrated`, `hybrid`, `compute` or `nvidia`.
    fn get_graphics(&self) -> zbus::Result<String>;

    /// Select a graphics mode. Takes effect after a reboot.
    fn set_graphics(&self, vendor: &str) -> zbus::Result<()>;

    /// Whether this machine has a switchable (hybrid) GPU setup.
    fn get_switchable(&self) -> zbus::Result<bool>;
}
