//! Everything that talks to Windows and is not the snip itself: the monitors, the Pictures folder, the global hotkey,
//! "start with Windows", the single-instance pipe, rustyfiles' HyperIsland door.

#[cfg(windows)]
pub mod activator;
#[cfg_attr(target_os = "linux", path = "../linux/autostart.rs")]
pub mod autostart;
#[cfg_attr(target_os = "linux", path = "../linux/dialog.rs")]
pub mod dialog;
#[cfg(windows)]
pub mod island;
#[cfg_attr(target_os = "linux", path = "../linux/known.rs")]
pub mod known;
pub mod monitors;
pub mod ocr;
pub mod pdf;
#[cfg_attr(target_os = "linux", path = "../linux/registry.rs")]
pub mod registry;
#[cfg_attr(target_os = "linux", path = "../linux/single.rs")]
pub mod single;
pub mod sound;
#[cfg_attr(target_os = "linux", path = "../linux/toast.rs")]
pub mod toast;
#[cfg_attr(target_os = "linux", path = "../linux/hotkey_host.rs")]
pub mod hotkey_host;
