//! pk-link: the connection to the phone (Rust port of `phonekey/link.py` and `phonekey/mock_device.py`).
//!
//! - [`link`]: [`DeviceLink`] finds the phone with adb, pushes and starts the phone server, keeps the
//!   socket alive (reconnect loop in a background thread) and buffers/sends touches, keys, the cursor ...
//!   The app reads what the phone says from [`DeviceLink::events`] ([`LinkEvent`]).
//! - [`mock_device`]: [`MockDevice`], an in-process fake phone (`--demo` and the tests).

pub mod link;
pub mod mock_device;

pub use link::{
    DeviceLink, DisplayInfo, EventQueue, LinkError, LinkEvent, REMOTE_JAR, SERVER_CLASS, State,
};
pub use mock_device::{DEMO_APP, MockDevice, MockState};
