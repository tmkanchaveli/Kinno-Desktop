//! Windows lifetime helpers. Both live exclusively in the primary instance.
mod crash;
mod tray;

pub use crash::{dismiss, install, report};
pub use tray::Tray;
