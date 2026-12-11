//! PhoneKey system helpers: one PhoneKey at a time (`instance`), the PC's and the phone's health (`health`,
//! `sysmon`), power plans and CPU meters (`syspower`), and small Windows utilities.

#![allow(clippy::collapsible_if, clippy::type_complexity, clippy::too_many_arguments, clippy::if_same_then_else)]

pub mod games;
pub mod health;
pub mod instance;
pub mod syspower;
pub mod sysmon;
pub mod util;
pub mod winutil;
