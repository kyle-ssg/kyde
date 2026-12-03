//! Small OS-integration utilities (no gpui): shell-command install, scratch paths, alerts.
#[cfg_attr(not(feature = "terminal"), allow(dead_code))]
pub(crate) mod alert;
pub(crate) mod clipboard;
#[cfg(target_os = "linux")]
pub(crate) mod desktop;
#[cfg(target_os = "macos")]
pub(crate) mod glass;
#[cfg(target_os = "linux")]
pub(crate) mod input_method;
#[cfg(unix)]
pub(crate) mod instance;
#[cfg(target_os = "linux")]
pub(crate) mod keyboard_layout;
#[cfg(all(feature = "terminal", target_os = "macos"))]
pub(crate) mod locale;
pub(crate) mod scratch;
#[cfg(target_os = "macos")]
pub(crate) mod segmented;
pub(crate) mod shellcmd;
#[cfg(target_os = "macos")]
pub(crate) mod system_colors;
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) mod terminal_app;
#[cfg(target_os = "linux")]
pub(crate) mod window_icon;
