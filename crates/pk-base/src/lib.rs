//! pk-base: the shared foundation of PhoneKey (Rust port of the Python `phonekey` package).
//!
//! Everything here is plain data and small helpers with no window, no sockets and no game logic:
//!
//! - [`clock`]: the one time base (`now()` = QueryPerformanceCounter seconds, like `time.perf_counter()`).
//! - [`logging`]: the `log` backend that writes the same lines as Python's `phonekey.log`.
//! - [`paths`]: the project folder, profile folder, settings and log files, the embedded phone server jar.
//! - [`pyjson`]: a JSON writer that prints byte for byte what Python's `json.dump(.., indent=2)` prints.
//! - [`settings`] / [`profiles`]: settings.json and the profile files, as `serde_json` values.
//! - [`protocol`]: the binary wire protocol between the PC and the phone server (version 7).
//! - [`curves`]: the drag curve function type.
//! - [`keys`]: key and mouse button names (pygame's spelling), plus Windows key code to name tables.
//! - [`adb`]: a thin wrapper around the adb command-line tool.
//! - [`tuning`]: camera tuning constants shared with the mapper.

pub mod adb;
pub mod clock;
pub mod curves;
pub mod keys;
pub mod logging;
pub mod paths;
pub mod profiles;
pub mod protocol;
pub mod pyjson;
pub mod settings;
pub mod tuning;
