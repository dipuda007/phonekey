//! PhoneKey Windows layer: the pygame/SDL replacement (window, canvas, fonts) plus raw input,
//! scrcpy mirror embedding and the file dialog.

pub mod canvas;
pub mod dpi;
pub mod mirror;
pub mod rawinput;
pub mod window;
pub mod winfile;
mod sys;
