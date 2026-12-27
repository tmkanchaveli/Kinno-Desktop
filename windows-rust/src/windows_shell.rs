//! Windows lifetime helpers. Both live exclusively in the primary instance.
#[path = "windows_shell/crash.rs"]
mod crash;
#[path = "windows_shell/tray.rs"]
mod tray;

pub use crash::{dismiss, install, report};
pub use tray::Tray;
