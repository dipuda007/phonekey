//! Key naming: one lowercase string per physical key or mouse button (port of `phonekey/keys.py` and of
//! `key_name()` in `phonekey/nativeinput.py`).
//!
//! Keyboard keys use pygame's names ("w", "space", "left shift", "`", ...). Mouse inputs use the names
//! below. Profiles store these strings, so every name here is spelled exactly as pygame spells it.
//!
//! The Python app got key names from pygame (SDL2) and from the raw input thread; the Rust app has no
//! pygame, so the same names come from Windows key codes:
//!
//! - [`name_from_raw`]: a raw input keyboard event (the native input thread), `nativeinput.key_name`.
//! - [`name_from_window_key`]: a `WM_KEYDOWN` / `WM_SYSKEYDOWN` message of the window, giving the name
//!   `pygame.key.name(event.key).lower()` gave for the same key press.
//! - [`from_mouse_button`]: a pygame mouse button number; [`from_native_button`]: a raw input button code.

use std::collections::HashSet;
use std::sync::LazyLock;

pub const MOUSE_LEFT: &str = "mouse left";
pub const MOUSE_RIGHT: &str = "mouse right";
pub const MOUSE_MIDDLE: &str = "mouse middle";
/// The two side buttons (X1, X2); Python spells them as plain literals.
pub const MOUSE_4: &str = "mouse 4";
pub const MOUSE_5: &str = "mouse 5";
pub const WHEEL_UP: &str = "wheel up";
pub const WHEEL_DOWN: &str = "wheel down";

/// The name of a mouse button as pygame 2 numbers it: 1 left, 2 middle, 3 right, and the side buttons
/// (X1/X2) as 6 and 7; 4 and 5 are legacy wheel events and have no name.
pub fn mouse_button_name(button: i32) -> Option<&'static str> {
    match button {
        1 => Some(MOUSE_LEFT),
        2 => Some(MOUSE_MIDDLE),
        3 => Some(MOUSE_RIGHT),
        6 => Some(MOUSE_4),
        7 => Some(MOUSE_5),
        _ => None,
    }
}

/// `keys.from_mouse_button`: [`mouse_button_name`] as a `String`.
pub fn from_mouse_button(button: i32) -> Option<String> {
    mouse_button_name(button).map(str::to_string)
}

/// The names of the raw input thread's button codes (`nativeinput.BUTTON_NAMES`): 1 left, 2 right,
/// 3 middle, 4 and 5 the side buttons. (Not pygame's numbering: see [`from_mouse_button`].)
pub fn from_native_button(code: u16) -> Option<&'static str> {
    match code {
        1 => Some(MOUSE_LEFT),
        2 => Some(MOUSE_RIGHT),
        3 => Some(MOUSE_MIDDLE),
        4 => Some(MOUSE_4),
        5 => Some(MOUSE_5),
        _ => None,
    }
}

/// Short names for the UI (`keys._SHORT`).
const SHORT: [(&str, &str); 22] = [
    (MOUSE_LEFT, "LMB"),
    (MOUSE_RIGHT, "RMB"),
    (MOUSE_MIDDLE, "MMB"),
    (MOUSE_4, "M4"),
    (MOUSE_5, "M5"),
    (WHEEL_UP, "WHL\u{2191}"),
    (WHEEL_DOWN, "WHL\u{2193}"),
    ("space", "SPACE"),
    ("left shift", "LSHIFT"),
    ("right shift", "RSHIFT"),
    ("left ctrl", "LCTRL"),
    ("right ctrl", "RCTRL"),
    ("left alt", "LALT"),
    ("right alt", "RALT"),
    ("return", "ENTER"),
    ("escape", "ESC"),
    ("backspace", "BKSP"),
    ("caps lock", "CAPS"),
    ("up", "\u{2191}"),
    ("down", "\u{2193}"),
    ("left", "\u{2190}"),
    ("right", "\u{2192}"),
];

/// Android KeyEvent keycodes offered by the "Android key" control, in the order of the dropdown.
pub const ANDROID_KEYS: [(&str, i32); 12] = [
    ("BACK", 4),
    ("HOME", 3),
    ("APP_SWITCH", 187),
    ("MENU", 82),
    ("VOLUME_UP", 24),
    ("VOLUME_DOWN", 25),
    ("ENTER", 66),
    ("ESCAPE", 111),
    ("TAB", 61),
    ("SPACE", 62),
    ("DEL", 67),
    ("MEDIA_PLAY_PAUSE", 85),
];

/// The keycode of an Android key name (`ANDROID_KEYS[name]`).
pub fn android_key(name: &str) -> Option<i32> {
    ANDROID_KEYS.iter().find(|(n, _)| *n == name).map(|(_, code)| *code)
}

/// "left ctrl + 1": press 1 while holding left ctrl.
pub const COMBO_SEP: &str = " + ";
/// Ctrl, Shift and Alt on either side count as the same key in combos (`keys._SIDED`).
const SIDED: [(&str, &str); 3] =
    [("right ctrl", "left ctrl"), ("right shift", "left shift"), ("right alt", "left alt")];
pub const MODIFIERS: [&str; 6] = ["left ctrl", "right ctrl", "left shift", "right shift", "left alt", "right alt"];

/// Is `name` one of [`MODIFIERS`]?
pub fn is_modifier(name: &str) -> bool {
    MODIFIERS.contains(&name)
}

/// "first + second".
pub fn combo(first: &str, second: &str) -> String {
    format!("{first}{COMBO_SEP}{second}")
}

/// ("left ctrl", "1") for "left ctrl + 1"; None for a single key (or no name).
pub fn split_combo<'a>(name: impl Into<Option<&'a str>>) -> Option<(&'a str, &'a str)> {
    let name = name.into()?;
    if name.is_empty() {
        return None;
    }
    name.split_once(COMBO_SEP)
}

fn unsided(name: &str) -> &str {
    SIDED.iter().find(|(sided, _)| *sided == name).map_or(name, |(_, left)| left)
}

/// Ctrl, Shift and Alt on either side count as the same key in combos.
pub fn same_key(a: &str, b: &str) -> bool {
    unsided(a) == unsided(b)
}

/// A short label for the UI: "--" for no key, "LMB", "SPACE", "CTRL+1", other names in capitals.
pub fn short<'a>(name: impl Into<Option<&'a str>>) -> String {
    let Some(name) = name.into().filter(|n| !n.is_empty()) else { return "--".to_string() };
    if let Some((first, second)) = split_combo(name) {
        return [first, second]
            .iter()
            .map(|k| short(*k).replace("LCTRL", "CTRL").replace("LSHIFT", "SHIFT").replace("LALT", "ALT"))
            .collect::<Vec<_>>()
            .join("+");
    }
    match SHORT.iter().find(|(n, _)| *n == name) {
        Some((_, label)) => (*label).to_string(),
        None => name.to_uppercase(),
    }
}

// ---- key names from Windows key codes ---------------------------------------------------------

const LETTERS: [&str; 26] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w",
    "x", "y", "z",
];
const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const KEYPAD_DIGITS: [&str; 10] = ["[0]", "[1]", "[2]", "[3]", "[4]", "[5]", "[6]", "[7]", "[8]", "[9]"];
const F_KEYS: [&str; 24] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13", "f14", "f15", "f16", "f17",
    "f18", "f19", "f20", "f21", "f22", "f23", "f24",
];

/// Letters, digits and punctuation by virtual key, as the US layout names them.
fn printable_vk_name(vk: u16) -> Option<&'static str> {
    Some(match vk {
        0x30..=0x39 => DIGITS[usize::from(vk - 0x30)],
        0x41..=0x5A => LETTERS[usize::from(vk - 0x41)],
        0xBA => ";",
        0xBB => "=",
        0xBC => ",",
        0xBD => "-",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC => "\\",
        0xDD => "]",
        0xDE => "'",
        _ => return None,
    })
}

/// Windows virtual keys -> PhoneKey key names (pygame's names): `nativeinput._VK`.
fn raw_vk_name(vk: u16) -> Option<&'static str> {
    if let Some(n) = printable_vk_name(vk) {
        return Some(n);
    }
    Some(match vk {
        0x08 => "backspace",
        0x09 => "tab",
        0x0D => "return",
        0x13 => "pause",
        0x14 => "caps lock",
        0x1B => "escape",
        0x20 => "space",
        0x21 => "page up",
        0x22 => "page down",
        0x23 => "end",
        0x24 => "home",
        0x25 => "left",
        0x26 => "up",
        0x27 => "right",
        0x28 => "down",
        0x2D => "insert",
        0x2E => "delete",
        0x60..=0x69 => KEYPAD_DIGITS[usize::from(vk - 0x60)],
        0x6A => "[*]",
        0x6B => "[+]",
        0x6D => "[-]",
        0x6E => "[.]",
        0x6F => "[/]",
        0x70..=0x7B => F_KEYS[usize::from(vk - 0x70)],
        _ => return None,
    })
}

/// PhoneKey key name for a raw keyboard event (`nativeinput.key_name`): `flags` is the make code, plus
/// 0x8000 for an E0-extended key. Left and right Shift, Ctrl and Alt are told apart; the keypad Enter is
/// "enter" (the main one is "return"). None for keys PhoneKey has no name for.
pub fn name_from_raw(vk: u16, flags: u16) -> Option<String> {
    let extended = flags & 0x8000 != 0;
    let make = flags & 0x7FFF;
    let name = match vk {
        0x10 | 0xA0 | 0xA1 => {
            if make == 0x36 || vk == 0xA1 { "right shift" } else { "left shift" }
        }
        0x11 | 0xA2 | 0xA3 => {
            if extended || vk == 0xA3 { "right ctrl" } else { "left ctrl" }
        }
        0x12 | 0xA4 | 0xA5 => {
            if extended || vk == 0xA5 { "right alt" } else { "left alt" }
        }
        0x0D if extended => "enter", // keypad enter
        _ => raw_vk_name(vk)?,
    };
    Some(name.to_string())
}

static NATIVE_KEY_NAMES: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    let mut set: HashSet<&'static str> = (0u16..=255).filter_map(raw_vk_name).collect();
    set.extend(["left shift", "right shift", "left ctrl", "right ctrl", "left alt", "right alt", "enter"]);
    set
});

/// Is `name` one the raw input thread can report (`name in nativeinput.NATIVE_KEY_NAMES`)? The app lets
/// the native thread handle those keys and the window handle the rest.
pub fn is_native_key_name(name: &str) -> bool {
    NATIVE_KEY_NAMES.contains(name)
}

/// `nativeinput.NATIVE_KEY_NAMES`, sorted.
pub fn native_key_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = NATIVE_KEY_NAMES.iter().copied().collect();
    names.sort_unstable();
    names
}

/// SDL2's key names by scan code (bits 16-23 of a key message's lParam) for keys without the extended
/// flag: SDL2's `windows_scancode_table` as `pygame.key.name` spells it, lowercase. The keypad keys sit
/// where the navigation keys are: SDL tells the two apart by the extended flag, not by NumLock. "" is a
/// scan code pygame has no name for. (Generated from SDL 2.32.10 / pygame-ce 2.5.8 itself, see the
/// `window_keys_get_the_names_pygame_gives` test; F16-F19 are named although pygame has no name for them.)
const SCAN_NAMES: [&str; 128] = [
    "", "escape", "1", "2", "3", "4", "5", "6",
    "7", "8", "9", "0", "-", "=", "backspace", "tab",
    "q", "w", "e", "r", "t", "y", "u", "i",
    "o", "p", "[", "]", "return", "left ctrl", "a", "s",
    "d", "f", "g", "h", "j", "k", "l", ";",
    "'", "`", "left shift", "\\", "z", "x", "c", "v",
    "b", "n", "m", ",", ".", "/", "right shift", "[*]",
    "left alt", "space", "caps lock", "f1", "f2", "f3", "f4", "f5",
    "f6", "f7", "f8", "f9", "f10", "numlock", "scroll lock", "[7]",
    "[8]", "[9]", "[-]", "[4]", "[5]", "[6]", "[+]", "[1]",
    "[2]", "[3]", "[0]", "[.]", "", "", "\\", "f11",
    "f12", "break", "", "left meta", "right meta", "", "", "",
    "", "", "", "", "f13", "f14", "f15", "f16",
    "f17", "f18", "f19", "", "", "", "", "",
    "", "", "", "", "", "", "", "",
    "", "", "", "", "", "", "", "",
];

/// The same table for keys with the extended flag (E0 prefix): the right Ctrl and Alt, the navigation
/// keys ("home", "up", ...), the keypad Enter and Divide, Print Screen, the Windows keys.
const SCAN_NAMES_EXT: [&str; 128] = [
    "", "escape", "1", "2", "3", "4", "5", "6",
    "7", "8", "9", "0", "-", "=", "backspace", "tab",
    "q", "w", "e", "r", "t", "y", "u", "i",
    "o", "p", "[", "]", "enter", "right ctrl", "a", "s",
    "d", "f", "g", "h", "j", "k", "l", ";",
    "'", "`", "left shift", "\\", "z", "x", "c", "v",
    "b", "n", "m", ",", ".", "[/]", "right shift", "print screen",
    "right alt", "space", "[+]", "f1", "f2", "f3", "f4", "f5",
    "f6", "f7", "f8", "f9", "f10", "numlock", "scroll lock", "home",
    "up", "page up", "[-]", "left", "[5]", "right", "[+]", "end",
    "down", "page down", "insert", "delete", "", "", "\\", "f11",
    "f12", "break", "", "left meta", "right meta", "", "", "",
    "", "", "", "", "f13", "f14", "f15", "f16",
    "f17", "f18", "f19", "", "", "", "", "",
    "", "", "", "", "", "", "", "",
    "", "", "", "", "", "", "", "",
];

/// Virtual keys that SDL names by the key code, whatever the scan code says (it does this for the keys
/// whose scan codes the keyboards disagree about: Pause, NumLock, the media and browser keys ...).
/// `Some(None)`: SDL has a key for it but pygame no name ("volume up", "browser search" ...).
fn vk_override(vk: u16) -> Option<Option<&'static str>> {
    Some(match vk {
        0x08 => Some("backspace"),
        0x13 => Some("break"), // pygame calls the Pause key "break" (the raw input path says "pause")
        0x14 => Some("caps lock"),
        0x1F => Some("alt gr"), // VK_MODECHANGE
        0x2F => Some("help"),
        0x7C..=0x87 => Some(F_KEYS[usize::from(vk - 0x7C) + 12]), // F13 .. F24
        0x90 => Some("numlock"),
        0x92 => Some("equals"), // VK_OEM_NEC_EQUAL: the "=" of a keypad
        0xA6 => Some("ac back"), // VK_BROWSER_BACK
        0xE2 => Some("\\"), // the 102nd key of an ISO keyboard
        0xF6 => Some("sys req"),
        0xFE => Some("clear"),
        // VK_SELECT, VK_EXECUTE, browser, volume, media and launch keys, VK_PROCESSKEY, VK_CRSEL, VK_EXSEL
        0x29 | 0x2B | 0xA7..=0xB7 | 0xE5 | 0xF7 | 0xF8 => None,
        _ => return None,
    })
}

fn window_key_name(vk: u16, scan: u16, extended: bool) -> Option<&'static str> {
    let extended = extended || scan & 0x100 != 0;
    let scan = usize::from(scan & 0xFF);
    // Letters, digits and punctuation go by their virtual key (as in the raw input path), so a layout
    // with the letters elsewhere names them like the raw input thread does.
    if let Some(name) = printable_vk_name(vk) {
        return Some(name);
    }
    if let Some(named) = vk_override(vk) {
        return named;
    }
    let table = if extended { &SCAN_NAMES_EXT } else { &SCAN_NAMES };
    if let Some(name) = table.get(scan).copied().filter(|n| !n.is_empty()) {
        return Some(name);
    }
    // No (known) scan code, e.g. a key sent by another program: go by the virtual key.
    match vk {
        0x10 | 0xA0 => Some("left shift"),
        0xA1 => Some("right shift"),
        0x11 | 0xA2 => Some("left ctrl"),
        0xA3 => Some("right ctrl"),
        0x12 | 0xA4 => Some("left alt"),
        0xA5 => Some("right alt"),
        0x5B => Some("left meta"),
        0x5C => Some("right meta"),
        0x0D if extended => Some("enter"),
        _ => raw_vk_name(vk),
    }
}

/// The name pygame (SDL2) gave a key press, for a `WM_KEYDOWN` / `WM_SYSKEYDOWN` message: `vk` is wParam,
/// `scan` the scan code (bits 16-23 of lParam) and `extended` bit 24 of lParam. The same key names as
/// [`name_from_raw`] except where pygame differs: Left and right Ctrl/Shift/Alt, the keypad keys ("[1]",
/// "[+]", "enter"), "return", "escape", "backspace", "delete", "up"/"down"/"left"/"right", "page up", F1-F24,
/// "break" for the Pause key, "numlock", "print screen", "left meta"/"right meta" for the Windows keys.
/// Keypad digits are "[1]" etc. whether NumLock is on or not (SDL goes by the scan code). None for keys
/// pygame has no name for (the menu key, media keys ...).
pub fn name_from_window_key(vk: u16, scan: u16, extended: bool) -> Option<String> {
    window_key_name(vk, scan, extended).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (vk, scan code, extended, name): what SDL2/pygame names real key presses, measured by posting
    /// WM_KEYDOWN messages to a pygame window and reading `pygame.key.name(event.key).lower()`.
    /// "" is a key pygame has no name for. (F16 to F24 are the exception: pygame has no name for them, PhoneKey calls them f16 to f24.)
    const SDL_TRUTH: &[(u16, u16, bool, &str)] = &[
        (0x1b, 0x01, false, "escape"),
        (0x31, 0x02, false, "1"),
        (0x32, 0x03, false, "2"),
        (0x33, 0x04, false, "3"),
        (0x34, 0x05, false, "4"),
        (0x35, 0x06, false, "5"),
        (0x36, 0x07, false, "6"),
        (0x37, 0x08, false, "7"),
        (0x38, 0x09, false, "8"),
        (0x39, 0x0a, false, "9"),
        (0x30, 0x0b, false, "0"),
        (0xbd, 0x0c, false, "-"),
        (0xbb, 0x0d, false, "="),
        (0x08, 0x0e, false, "backspace"),
        (0x09, 0x0f, false, "tab"),
        (0x51, 0x10, false, "q"),
        (0x57, 0x11, false, "w"),
        (0x45, 0x12, false, "e"),
        (0x52, 0x13, false, "r"),
        (0x54, 0x14, false, "t"),
        (0x59, 0x15, false, "y"),
        (0x55, 0x16, false, "u"),
        (0x49, 0x17, false, "i"),
        (0x4f, 0x18, false, "o"),
        (0x50, 0x19, false, "p"),
        (0xdb, 0x1a, false, "["),
        (0xdd, 0x1b, false, "]"),
        (0x0d, 0x1c, false, "return"),
        (0x11, 0x1d, false, "left ctrl"),
        (0x41, 0x1e, false, "a"),
        (0x53, 0x1f, false, "s"),
        (0x44, 0x20, false, "d"),
        (0x46, 0x21, false, "f"),
        (0x47, 0x22, false, "g"),
        (0x48, 0x23, false, "h"),
        (0x4a, 0x24, false, "j"),
        (0x4b, 0x25, false, "k"),
        (0x4c, 0x26, false, "l"),
        (0xba, 0x27, false, ";"),
        (0xde, 0x28, false, "'"),
        (0xc0, 0x29, false, "`"),
        (0x10, 0x2a, false, "left shift"),
        (0xdc, 0x2b, false, "\\"),
        (0x5a, 0x2c, false, "z"),
        (0x58, 0x2d, false, "x"),
        (0x43, 0x2e, false, "c"),
        (0x56, 0x2f, false, "v"),
        (0x42, 0x30, false, "b"),
        (0x4e, 0x31, false, "n"),
        (0x4d, 0x32, false, "m"),
        (0xbc, 0x33, false, ","),
        (0xbe, 0x34, false, "."),
        (0xbf, 0x35, false, "/"),
        (0x10, 0x36, false, "right shift"),
        (0x6a, 0x37, false, "[*]"),
        (0x12, 0x38, false, "left alt"),
        (0x20, 0x39, false, "space"),
        (0x14, 0x3a, false, "caps lock"),
        (0x70, 0x3b, false, "f1"),
        (0x71, 0x3c, false, "f2"),
        (0x72, 0x3d, false, "f3"),
        (0x73, 0x3e, false, "f4"),
        (0x74, 0x3f, false, "f5"),
        (0x75, 0x40, false, "f6"),
        (0x76, 0x41, false, "f7"),
        (0x77, 0x42, false, "f8"),
        (0x78, 0x43, false, "f9"),
        (0x79, 0x44, false, "f10"),
        (0x90, 0x45, false, "numlock"),
        (0x91, 0x46, false, "scroll lock"),
        (0x24, 0x47, false, "[7]"),
        (0x26, 0x48, false, "[8]"),
        (0x21, 0x49, false, "[9]"),
        (0x6d, 0x4a, false, "[-]"),
        (0x25, 0x4b, false, "[4]"),
        (0x0c, 0x4c, false, "[5]"),
        (0x27, 0x4d, false, "[6]"),
        (0x6b, 0x4e, false, "[+]"),
        (0x23, 0x4f, false, "[1]"),
        (0x28, 0x50, false, "[2]"),
        (0x22, 0x51, false, "[3]"),
        (0x2d, 0x52, false, "[0]"),
        (0x2e, 0x53, false, "[.]"),
        (0x2c, 0x54, false, ""),
        (0xe2, 0x56, false, "\\"),
        (0x7a, 0x57, false, "f11"),
        (0x7b, 0x58, false, "f12"),
        (0x67, 0x47, false, "[7]"),
        (0x68, 0x48, false, "[8]"),
        (0x69, 0x49, false, "[9]"),
        (0x64, 0x4b, false, "[4]"),
        (0x65, 0x4c, false, "[5]"),
        (0x66, 0x4d, false, "[6]"),
        (0x61, 0x4f, false, "[1]"),
        (0x62, 0x50, false, "[2]"),
        (0x63, 0x51, false, "[3]"),
        (0x60, 0x52, false, "[0]"),
        (0x6e, 0x53, false, "[.]"),
        (0x0d, 0x1c, true, "enter"),
        (0x11, 0x1d, true, "right ctrl"),
        (0x6f, 0x35, true, "[/]"),
        (0x2c, 0x37, true, "print screen"),
        (0x12, 0x38, true, "right alt"),
        (0x90, 0x45, true, "numlock"),
        (0x03, 0x46, true, "scroll lock"),
        (0x24, 0x47, true, "home"),
        (0x26, 0x48, true, "up"),
        (0x21, 0x49, true, "page up"),
        (0x25, 0x4b, true, "left"),
        (0x27, 0x4d, true, "right"),
        (0x23, 0x4f, true, "end"),
        (0x28, 0x50, true, "down"),
        (0x22, 0x51, true, "page down"),
        (0x2d, 0x52, true, "insert"),
        (0x2e, 0x53, true, "delete"),
        (0x5b, 0x5b, true, "left meta"),
        (0x5c, 0x5c, true, "right meta"),
        (0x5d, 0x5d, true, ""),
        (0x10, 0x2a, true, "left shift"),
        (0x10, 0x36, true, "right shift"),
        (0x13, 0x45, false, "break"),
        (0x7c, 0x64, false, "f13"),
        (0x7d, 0x65, false, "f14"),
        (0x7e, 0x66, false, "f15"),
        (0x7f, 0x67, false, "f16"),
        (0x80, 0x68, false, "f17"),
        (0x81, 0x69, false, "f18"),
        (0x82, 0x6a, false, "f19"),
        (0x83, 0x6b, false, "f20"),
        (0x84, 0x6c, false, "f21"),
        (0x85, 0x6d, false, "f22"),
        (0x86, 0x6e, false, "f23"),
        (0x87, 0x76, false, "f24"),
        (0xa6, 0x6a, true, "ac back"),
        (0xa7, 0x69, true, ""),
        (0xa8, 0x67, true, ""),
        (0xa9, 0x68, true, ""),
        (0xaa, 0x65, true, ""),
        (0xab, 0x66, true, ""),
        (0xac, 0x32, true, ""),
        (0xad, 0x20, true, ""),
        (0xae, 0x2e, true, ""),
        (0xaf, 0x30, true, ""),
        (0xb0, 0x19, true, ""),
        (0xb1, 0x10, true, ""),
        (0xb2, 0x24, true, ""),
        (0xb3, 0x22, true, ""),
        (0xb4, 0x6c, true, ""),
        (0xb5, 0x6d, true, ""),
        (0xb6, 0x6b, true, ""),
        (0xb7, 0x21, true, ""),
    ];

    /// (vk, flags, name) for every raw input key event Python's nativeinput.key_name names (all others are None).
    const RAW_TRUTH: &[(u16, u16, &str)] = &[
        (0x08, 0x0000, "backspace"),
        (0x09, 0x0000, "tab"),
        (0x0d, 0x0000, "return"),
        (0x10, 0x0000, "left shift"),
        (0x11, 0x0000, "left ctrl"),
        (0x12, 0x0000, "left alt"),
        (0x13, 0x0000, "pause"),
        (0x14, 0x0000, "caps lock"),
        (0x1b, 0x0000, "escape"),
        (0x20, 0x0000, "space"),
        (0x21, 0x0000, "page up"),
        (0x22, 0x0000, "page down"),
        (0x23, 0x0000, "end"),
        (0x24, 0x0000, "home"),
        (0x25, 0x0000, "left"),
        (0x26, 0x0000, "up"),
        (0x27, 0x0000, "right"),
        (0x28, 0x0000, "down"),
        (0x2d, 0x0000, "insert"),
        (0x2e, 0x0000, "delete"),
        (0x30, 0x0000, "0"),
        (0x31, 0x0000, "1"),
        (0x32, 0x0000, "2"),
        (0x33, 0x0000, "3"),
        (0x34, 0x0000, "4"),
        (0x35, 0x0000, "5"),
        (0x36, 0x0000, "6"),
        (0x37, 0x0000, "7"),
        (0x38, 0x0000, "8"),
        (0x39, 0x0000, "9"),
        (0x41, 0x0000, "a"),
        (0x42, 0x0000, "b"),
        (0x43, 0x0000, "c"),
        (0x44, 0x0000, "d"),
        (0x45, 0x0000, "e"),
        (0x46, 0x0000, "f"),
        (0x47, 0x0000, "g"),
        (0x48, 0x0000, "h"),
        (0x49, 0x0000, "i"),
        (0x4a, 0x0000, "j"),
        (0x4b, 0x0000, "k"),
        (0x4c, 0x0000, "l"),
        (0x4d, 0x0000, "m"),
        (0x4e, 0x0000, "n"),
        (0x4f, 0x0000, "o"),
        (0x50, 0x0000, "p"),
        (0x51, 0x0000, "q"),
        (0x52, 0x0000, "r"),
        (0x53, 0x0000, "s"),
        (0x54, 0x0000, "t"),
        (0x55, 0x0000, "u"),
        (0x56, 0x0000, "v"),
        (0x57, 0x0000, "w"),
        (0x58, 0x0000, "x"),
        (0x59, 0x0000, "y"),
        (0x5a, 0x0000, "z"),
        (0x60, 0x0000, "[0]"),
        (0x61, 0x0000, "[1]"),
        (0x62, 0x0000, "[2]"),
        (0x63, 0x0000, "[3]"),
        (0x64, 0x0000, "[4]"),
        (0x65, 0x0000, "[5]"),
        (0x66, 0x0000, "[6]"),
        (0x67, 0x0000, "[7]"),
        (0x68, 0x0000, "[8]"),
        (0x69, 0x0000, "[9]"),
        (0x6a, 0x0000, "[*]"),
        (0x6b, 0x0000, "[+]"),
        (0x6d, 0x0000, "[-]"),
        (0x6e, 0x0000, "[.]"),
        (0x6f, 0x0000, "[/]"),
        (0x70, 0x0000, "f1"),
        (0x71, 0x0000, "f2"),
        (0x72, 0x0000, "f3"),
        (0x73, 0x0000, "f4"),
        (0x74, 0x0000, "f5"),
        (0x75, 0x0000, "f6"),
        (0x76, 0x0000, "f7"),
        (0x77, 0x0000, "f8"),
        (0x78, 0x0000, "f9"),
        (0x79, 0x0000, "f10"),
        (0x7a, 0x0000, "f11"),
        (0x7b, 0x0000, "f12"),
        (0xa0, 0x0000, "left shift"),
        (0xa1, 0x0000, "right shift"),
        (0xa2, 0x0000, "left ctrl"),
        (0xa3, 0x0000, "right ctrl"),
        (0xa4, 0x0000, "left alt"),
        (0xa5, 0x0000, "right alt"),
        (0xba, 0x0000, ";"),
        (0xbb, 0x0000, "="),
        (0xbc, 0x0000, ","),
        (0xbd, 0x0000, "-"),
        (0xbe, 0x0000, "."),
        (0xbf, 0x0000, "/"),
        (0xc0, 0x0000, "`"),
        (0xdb, 0x0000, "["),
        (0xdc, 0x0000, "\\"),
        (0xdd, 0x0000, "]"),
        (0xde, 0x0000, "'"),
        (0x08, 0x8000, "backspace"),
        (0x09, 0x8000, "tab"),
        (0x0d, 0x8000, "enter"),
        (0x10, 0x8000, "left shift"),
        (0x11, 0x8000, "right ctrl"),
        (0x12, 0x8000, "right alt"),
        (0x13, 0x8000, "pause"),
        (0x14, 0x8000, "caps lock"),
        (0x1b, 0x8000, "escape"),
        (0x20, 0x8000, "space"),
        (0x21, 0x8000, "page up"),
        (0x22, 0x8000, "page down"),
        (0x23, 0x8000, "end"),
        (0x24, 0x8000, "home"),
        (0x25, 0x8000, "left"),
        (0x26, 0x8000, "up"),
        (0x27, 0x8000, "right"),
        (0x28, 0x8000, "down"),
        (0x2d, 0x8000, "insert"),
        (0x2e, 0x8000, "delete"),
        (0x30, 0x8000, "0"),
        (0x31, 0x8000, "1"),
        (0x32, 0x8000, "2"),
        (0x33, 0x8000, "3"),
        (0x34, 0x8000, "4"),
        (0x35, 0x8000, "5"),
        (0x36, 0x8000, "6"),
        (0x37, 0x8000, "7"),
        (0x38, 0x8000, "8"),
        (0x39, 0x8000, "9"),
        (0x41, 0x8000, "a"),
        (0x42, 0x8000, "b"),
        (0x43, 0x8000, "c"),
        (0x44, 0x8000, "d"),
        (0x45, 0x8000, "e"),
        (0x46, 0x8000, "f"),
        (0x47, 0x8000, "g"),
        (0x48, 0x8000, "h"),
        (0x49, 0x8000, "i"),
        (0x4a, 0x8000, "j"),
        (0x4b, 0x8000, "k"),
        (0x4c, 0x8000, "l"),
        (0x4d, 0x8000, "m"),
        (0x4e, 0x8000, "n"),
        (0x4f, 0x8000, "o"),
        (0x50, 0x8000, "p"),
        (0x51, 0x8000, "q"),
        (0x52, 0x8000, "r"),
        (0x53, 0x8000, "s"),
        (0x54, 0x8000, "t"),
        (0x55, 0x8000, "u"),
        (0x56, 0x8000, "v"),
        (0x57, 0x8000, "w"),
        (0x58, 0x8000, "x"),
        (0x59, 0x8000, "y"),
        (0x5a, 0x8000, "z"),
        (0x60, 0x8000, "[0]"),
        (0x61, 0x8000, "[1]"),
        (0x62, 0x8000, "[2]"),
        (0x63, 0x8000, "[3]"),
        (0x64, 0x8000, "[4]"),
        (0x65, 0x8000, "[5]"),
        (0x66, 0x8000, "[6]"),
        (0x67, 0x8000, "[7]"),
        (0x68, 0x8000, "[8]"),
        (0x69, 0x8000, "[9]"),
        (0x6a, 0x8000, "[*]"),
        (0x6b, 0x8000, "[+]"),
        (0x6d, 0x8000, "[-]"),
        (0x6e, 0x8000, "[.]"),
        (0x6f, 0x8000, "[/]"),
        (0x70, 0x8000, "f1"),
        (0x71, 0x8000, "f2"),
        (0x72, 0x8000, "f3"),
        (0x73, 0x8000, "f4"),
        (0x74, 0x8000, "f5"),
        (0x75, 0x8000, "f6"),
        (0x76, 0x8000, "f7"),
        (0x77, 0x8000, "f8"),
        (0x78, 0x8000, "f9"),
        (0x79, 0x8000, "f10"),
        (0x7a, 0x8000, "f11"),
        (0x7b, 0x8000, "f12"),
        (0xa0, 0x8000, "left shift"),
        (0xa1, 0x8000, "right shift"),
        (0xa2, 0x8000, "right ctrl"),
        (0xa3, 0x8000, "right ctrl"),
        (0xa4, 0x8000, "right alt"),
        (0xa5, 0x8000, "right alt"),
        (0xba, 0x8000, ";"),
        (0xbb, 0x8000, "="),
        (0xbc, 0x8000, ","),
        (0xbd, 0x8000, "-"),
        (0xbe, 0x8000, "."),
        (0xbf, 0x8000, "/"),
        (0xc0, 0x8000, "`"),
        (0xdb, 0x8000, "["),
        (0xdc, 0x8000, "\\"),
        (0xdd, 0x8000, "]"),
        (0xde, 0x8000, "'"),
        (0x08, 0x0036, "backspace"),
        (0x09, 0x0036, "tab"),
        (0x0d, 0x0036, "return"),
        (0x10, 0x0036, "right shift"),
        (0x11, 0x0036, "left ctrl"),
        (0x12, 0x0036, "left alt"),
        (0x13, 0x0036, "pause"),
        (0x14, 0x0036, "caps lock"),
        (0x1b, 0x0036, "escape"),
        (0x20, 0x0036, "space"),
        (0x21, 0x0036, "page up"),
        (0x22, 0x0036, "page down"),
        (0x23, 0x0036, "end"),
        (0x24, 0x0036, "home"),
        (0x25, 0x0036, "left"),
        (0x26, 0x0036, "up"),
        (0x27, 0x0036, "right"),
        (0x28, 0x0036, "down"),
        (0x2d, 0x0036, "insert"),
        (0x2e, 0x0036, "delete"),
        (0x30, 0x0036, "0"),
        (0x31, 0x0036, "1"),
        (0x32, 0x0036, "2"),
        (0x33, 0x0036, "3"),
        (0x34, 0x0036, "4"),
        (0x35, 0x0036, "5"),
        (0x36, 0x0036, "6"),
        (0x37, 0x0036, "7"),
        (0x38, 0x0036, "8"),
        (0x39, 0x0036, "9"),
        (0x41, 0x0036, "a"),
        (0x42, 0x0036, "b"),
        (0x43, 0x0036, "c"),
        (0x44, 0x0036, "d"),
        (0x45, 0x0036, "e"),
        (0x46, 0x0036, "f"),
        (0x47, 0x0036, "g"),
        (0x48, 0x0036, "h"),
        (0x49, 0x0036, "i"),
        (0x4a, 0x0036, "j"),
        (0x4b, 0x0036, "k"),
        (0x4c, 0x0036, "l"),
        (0x4d, 0x0036, "m"),
        (0x4e, 0x0036, "n"),
        (0x4f, 0x0036, "o"),
        (0x50, 0x0036, "p"),
        (0x51, 0x0036, "q"),
        (0x52, 0x0036, "r"),
        (0x53, 0x0036, "s"),
        (0x54, 0x0036, "t"),
        (0x55, 0x0036, "u"),
        (0x56, 0x0036, "v"),
        (0x57, 0x0036, "w"),
        (0x58, 0x0036, "x"),
        (0x59, 0x0036, "y"),
        (0x5a, 0x0036, "z"),
        (0x60, 0x0036, "[0]"),
        (0x61, 0x0036, "[1]"),
        (0x62, 0x0036, "[2]"),
        (0x63, 0x0036, "[3]"),
        (0x64, 0x0036, "[4]"),
        (0x65, 0x0036, "[5]"),
        (0x66, 0x0036, "[6]"),
        (0x67, 0x0036, "[7]"),
        (0x68, 0x0036, "[8]"),
        (0x69, 0x0036, "[9]"),
        (0x6a, 0x0036, "[*]"),
        (0x6b, 0x0036, "[+]"),
        (0x6d, 0x0036, "[-]"),
        (0x6e, 0x0036, "[.]"),
        (0x6f, 0x0036, "[/]"),
        (0x70, 0x0036, "f1"),
        (0x71, 0x0036, "f2"),
        (0x72, 0x0036, "f3"),
        (0x73, 0x0036, "f4"),
        (0x74, 0x0036, "f5"),
        (0x75, 0x0036, "f6"),
        (0x76, 0x0036, "f7"),
        (0x77, 0x0036, "f8"),
        (0x78, 0x0036, "f9"),
        (0x79, 0x0036, "f10"),
        (0x7a, 0x0036, "f11"),
        (0x7b, 0x0036, "f12"),
        (0xa0, 0x0036, "right shift"),
        (0xa1, 0x0036, "right shift"),
        (0xa2, 0x0036, "left ctrl"),
        (0xa3, 0x0036, "right ctrl"),
        (0xa4, 0x0036, "left alt"),
        (0xa5, 0x0036, "right alt"),
        (0xba, 0x0036, ";"),
        (0xbb, 0x0036, "="),
        (0xbc, 0x0036, ","),
        (0xbd, 0x0036, "-"),
        (0xbe, 0x0036, "."),
        (0xbf, 0x0036, "/"),
        (0xc0, 0x0036, "`"),
        (0xdb, 0x0036, "["),
        (0xdc, 0x0036, "\\"),
        (0xdd, 0x0036, "]"),
        (0xde, 0x0036, "'"),
        (0x08, 0x8036, "backspace"),
        (0x09, 0x8036, "tab"),
        (0x0d, 0x8036, "enter"),
        (0x10, 0x8036, "right shift"),
        (0x11, 0x8036, "right ctrl"),
        (0x12, 0x8036, "right alt"),
        (0x13, 0x8036, "pause"),
        (0x14, 0x8036, "caps lock"),
        (0x1b, 0x8036, "escape"),
        (0x20, 0x8036, "space"),
        (0x21, 0x8036, "page up"),
        (0x22, 0x8036, "page down"),
        (0x23, 0x8036, "end"),
        (0x24, 0x8036, "home"),
        (0x25, 0x8036, "left"),
        (0x26, 0x8036, "up"),
        (0x27, 0x8036, "right"),
        (0x28, 0x8036, "down"),
        (0x2d, 0x8036, "insert"),
        (0x2e, 0x8036, "delete"),
        (0x30, 0x8036, "0"),
        (0x31, 0x8036, "1"),
        (0x32, 0x8036, "2"),
        (0x33, 0x8036, "3"),
        (0x34, 0x8036, "4"),
        (0x35, 0x8036, "5"),
        (0x36, 0x8036, "6"),
        (0x37, 0x8036, "7"),
        (0x38, 0x8036, "8"),
        (0x39, 0x8036, "9"),
        (0x41, 0x8036, "a"),
        (0x42, 0x8036, "b"),
        (0x43, 0x8036, "c"),
        (0x44, 0x8036, "d"),
        (0x45, 0x8036, "e"),
        (0x46, 0x8036, "f"),
        (0x47, 0x8036, "g"),
        (0x48, 0x8036, "h"),
        (0x49, 0x8036, "i"),
        (0x4a, 0x8036, "j"),
        (0x4b, 0x8036, "k"),
        (0x4c, 0x8036, "l"),
        (0x4d, 0x8036, "m"),
        (0x4e, 0x8036, "n"),
        (0x4f, 0x8036, "o"),
        (0x50, 0x8036, "p"),
        (0x51, 0x8036, "q"),
        (0x52, 0x8036, "r"),
        (0x53, 0x8036, "s"),
        (0x54, 0x8036, "t"),
        (0x55, 0x8036, "u"),
        (0x56, 0x8036, "v"),
        (0x57, 0x8036, "w"),
        (0x58, 0x8036, "x"),
        (0x59, 0x8036, "y"),
        (0x5a, 0x8036, "z"),
        (0x60, 0x8036, "[0]"),
        (0x61, 0x8036, "[1]"),
        (0x62, 0x8036, "[2]"),
        (0x63, 0x8036, "[3]"),
        (0x64, 0x8036, "[4]"),
        (0x65, 0x8036, "[5]"),
        (0x66, 0x8036, "[6]"),
        (0x67, 0x8036, "[7]"),
        (0x68, 0x8036, "[8]"),
        (0x69, 0x8036, "[9]"),
        (0x6a, 0x8036, "[*]"),
        (0x6b, 0x8036, "[+]"),
        (0x6d, 0x8036, "[-]"),
        (0x6e, 0x8036, "[.]"),
        (0x6f, 0x8036, "[/]"),
        (0x70, 0x8036, "f1"),
        (0x71, 0x8036, "f2"),
        (0x72, 0x8036, "f3"),
        (0x73, 0x8036, "f4"),
        (0x74, 0x8036, "f5"),
        (0x75, 0x8036, "f6"),
        (0x76, 0x8036, "f7"),
        (0x77, 0x8036, "f8"),
        (0x78, 0x8036, "f9"),
        (0x79, 0x8036, "f10"),
        (0x7a, 0x8036, "f11"),
        (0x7b, 0x8036, "f12"),
        (0xa0, 0x8036, "right shift"),
        (0xa1, 0x8036, "right shift"),
        (0xa2, 0x8036, "right ctrl"),
        (0xa3, 0x8036, "right ctrl"),
        (0xa4, 0x8036, "right alt"),
        (0xa5, 0x8036, "right alt"),
        (0xba, 0x8036, ";"),
        (0xbb, 0x8036, "="),
        (0xbc, 0x8036, ","),
        (0xbd, 0x8036, "-"),
        (0xbe, 0x8036, "."),
        (0xbf, 0x8036, "/"),
        (0xc0, 0x8036, "`"),
        (0xdb, 0x8036, "["),
        (0xdc, 0x8036, "\\"),
        (0xdd, 0x8036, "]"),
        (0xde, 0x8036, "'"),
    ];
    const RAW_FLAG_VALUES: [u16; 4] = [0x0, 0x8000, 0x36, 0x8036];

    const NATIVE_NAMES: &[&str] = &[
        "'",
        ",",
        "-",
        ".",
        "/",
        "0",
        "1",
        "2",
        "3",
        "4",
        "5",
        "6",
        "7",
        "8",
        "9",
        ";",
        "=",
        "[",
        "[*]",
        "[+]",
        "[-]",
        "[.]",
        "[/]",
        "[0]",
        "[1]",
        "[2]",
        "[3]",
        "[4]",
        "[5]",
        "[6]",
        "[7]",
        "[8]",
        "[9]",
        "\\",
        "]",
        "`",
        "a",
        "b",
        "backspace",
        "c",
        "caps lock",
        "d",
        "delete",
        "down",
        "e",
        "end",
        "enter",
        "escape",
        "f",
        "f1",
        "f10",
        "f11",
        "f12",
        "f2",
        "f3",
        "f4",
        "f5",
        "f6",
        "f7",
        "f8",
        "f9",
        "g",
        "h",
        "home",
        "i",
        "insert",
        "j",
        "k",
        "l",
        "left",
        "left alt",
        "left ctrl",
        "left shift",
        "m",
        "n",
        "o",
        "p",
        "page down",
        "page up",
        "pause",
        "q",
        "r",
        "return",
        "right",
        "right alt",
        "right ctrl",
        "right shift",
        "s",
        "space",
        "t",
        "tab",
        "u",
        "up",
        "v",
        "w",
        "x",
        "y",
        "z",
    ];

    // keys.short() of a spread of names, from Python
    const SHORTS: &[(&str, &str)] = &[
        ("space", "SPACE"),
        ("left shift", "LSHIFT"),
        ("right ctrl", "RCTRL"),
        ("left alt", "LALT"),
        ("return", "ENTER"),
        ("escape", "ESC"),
        ("backspace", "BKSP"),
        ("caps lock", "CAPS"),
        ("up", "↑"),
        ("down", "↓"),
        ("left", "←"),
        ("right", "→"),
        ("mouse left", "LMB"),
        ("mouse right", "RMB"),
        ("mouse middle", "MMB"),
        ("mouse 4", "M4"),
        ("mouse 5", "M5"),
        ("wheel up", "WHL↑"),
        ("wheel down", "WHL↓"),
        ("w", "W"),
        ("f6", "F6"),
        ("[1]", "[1]"),
        ("tab", "TAB"),
        ("left ctrl + 1", "CTRL+1"),
        ("right ctrl + 1", "RCTRL+1"),
        ("left shift + mouse 4", "SHIFT+M4"),
        ("left alt + space", "ALT+SPACE"),
        ("l + 1", "L+1"),
        ("x + wheel up", "X+WHL↑"),
        ("[+]", "[+]"),
        ("enter", "ENTER"),
        ("page up", "PAGE UP"),
        ("", "--"),
        ("a + b + c", "A+B+C"),
        ("<none>", "--"),
    ];

    // ---- tests/test_combos.py ----

    #[test]
    fn short_names() {
        assert_eq!(short(combo("left ctrl", "1").as_str()), "CTRL+1");
        assert_eq!(short(combo("l", "1").as_str()), "L+1");
        assert_eq!(split_combo("left ctrl + 1"), Some(("left ctrl", "1")));
        assert_eq!(split_combo("[+]"), None);
    }

    #[test]
    fn short_matches_python() {
        for (name, want) in SHORTS {
            if *name == "<none>" {
                assert_eq!(short(None), *want);
            } else {
                assert_eq!(short(*name), *want, "short({name:?})");
            }
        }
    }

    #[test]
    fn split_combo_cuts_at_the_first_separator_only() {
        assert_eq!(split_combo("a + b + c"), Some(("a", "b + c")));
        assert_eq!(split_combo("left ctrl + +"), Some(("left ctrl", "+")));
        assert_eq!(split_combo(""), None);
        assert_eq!(split_combo(None), None);
        assert_eq!(split_combo("left ctrl+1"), None);
    }

    #[test]
    fn sided_modifiers_are_the_same_key() {
        assert!(same_key("left ctrl", "right ctrl"));
        assert!(same_key("right shift", "left shift"));
        assert!(same_key("right alt", "left alt"));
        assert!(same_key("w", "w"));
        assert!(!same_key("left ctrl", "left alt"));
        assert!(!same_key("left shift", "w"));
        assert!(!same_key("right ctrl", "right alt"));
        assert!(is_modifier("right alt"));
        assert!(!is_modifier("w"));
        assert_eq!(MODIFIERS.len(), 6);
    }

    #[test]
    fn mouse_buttons_use_pygame_numbers() {
        assert_eq!(from_mouse_button(1).as_deref(), Some("mouse left"));
        assert_eq!(from_mouse_button(2).as_deref(), Some("mouse middle"));
        assert_eq!(from_mouse_button(3).as_deref(), Some("mouse right"));
        assert_eq!(from_mouse_button(4), None); // legacy wheel
        assert_eq!(from_mouse_button(5), None);
        assert_eq!(from_mouse_button(6).as_deref(), Some("mouse 4"));
        assert_eq!(from_mouse_button(7).as_deref(), Some("mouse 5"));
        assert_eq!(from_mouse_button(0), None);
        // the raw input thread numbers them differently (nativeinput.BUTTON_NAMES)
        assert_eq!(from_native_button(1), Some("mouse left"));
        assert_eq!(from_native_button(2), Some("mouse right"));
        assert_eq!(from_native_button(3), Some("mouse middle"));
        assert_eq!(from_native_button(4), Some("mouse 4"));
        assert_eq!(from_native_button(5), Some("mouse 5"));
        assert_eq!(from_native_button(6), None);
        assert_eq!((WHEEL_UP, WHEEL_DOWN), ("wheel up", "wheel down"));
    }

    #[test]
    fn android_keys() {
        assert_eq!(android_key("BACK"), Some(4));
        assert_eq!(android_key("MEDIA_PLAY_PAUSE"), Some(85));
        assert_eq!(android_key("APP_SWITCH"), Some(187));
        assert_eq!(android_key("NOPE"), None);
        assert_eq!(ANDROID_KEYS[0].0, "BACK"); // the order is the dropdown's
        assert_eq!(ANDROID_KEYS.len(), 12);
    }

    // ---- name_from_raw ----

    #[test]
    fn raw_names_match_python_key_name() {
        let lookup = |vk: u16, flags: u16| RAW_TRUTH.iter().find(|(v, f, _)| *v == vk && *f == flags).map(|(_, _, n)| *n);
        let mut named = 0;
        for flags in RAW_FLAG_VALUES {
            for vk in 0u16..=255 {
                let got = name_from_raw(vk, flags);
                assert_eq!(got.as_deref(), lookup(vk, flags), "name_from_raw({vk:#04x}, {flags:#06x})");
                named += usize::from(got.is_some());
            }
        }
        assert_eq!(named, RAW_TRUTH.len());
    }

    #[test]
    fn raw_modifiers_and_keypad_enter() {
        assert_eq!(name_from_raw(0xA0, 0x2A).as_deref(), Some("left shift"));
        assert_eq!(name_from_raw(0x10, 0x36).as_deref(), Some("right shift"));
        assert_eq!(name_from_raw(0xA1, 0x2A).as_deref(), Some("right shift"));
        assert_eq!(name_from_raw(0xA2, 0x1D).as_deref(), Some("left ctrl"));
        assert_eq!(name_from_raw(0x11, 0x801D).as_deref(), Some("right ctrl"));
        assert_eq!(name_from_raw(0xA3, 0x1D).as_deref(), Some("right ctrl"));
        assert_eq!(name_from_raw(0x12, 0x38).as_deref(), Some("left alt"));
        assert_eq!(name_from_raw(0x12, 0x8038).as_deref(), Some("right alt"));
        assert_eq!(name_from_raw(0xA5, 0x38).as_deref(), Some("right alt"));
        assert_eq!(name_from_raw(0x0D, 0x1C).as_deref(), Some("return"));
        assert_eq!(name_from_raw(0x0D, 0x801C).as_deref(), Some("enter"));
        assert_eq!(name_from_raw(0x57, 0x11).as_deref(), Some("w"));
        assert_eq!(name_from_raw(0x70, 0x3B).as_deref(), Some("f1"));
        assert_eq!(name_from_raw(0x7C, 0x64), None); // F13: only the window path names it
        assert_eq!(name_from_raw(0x5B, 0x8000 | 0x5B), None); // the Windows key is not a PhoneKey key
    }

    #[test]
    fn native_key_names_match_python() {
        assert_eq!(native_key_names(), NATIVE_NAMES.to_vec());
        for name in NATIVE_NAMES {
            assert!(is_native_key_name(name), "{name}");
        }
        assert!(!is_native_key_name("f13"));
        assert!(!is_native_key_name("left meta"));
        assert!(!is_native_key_name("mouse left"));
    }

    // ---- name_from_window_key ----

    #[test]
    fn window_keys_get_the_names_pygame_gives() {
        for &(vk, scan, extended, want) in SDL_TRUTH {
            let got = name_from_window_key(vk, scan, extended);
            let want = if want.is_empty() { None } else { Some(want) };
            assert_eq!(got.as_deref(), want, "vk {vk:#04x} scan {scan:#04x} extended {extended}");
        }
    }

    #[test]
    fn window_key_samples() {
        let n = |vk, scan, ext| name_from_window_key(vk, scan, ext);
        // left / right split, as pygame
        assert_eq!(n(0x10, 0x2A, false).as_deref(), Some("left shift"));
        assert_eq!(n(0x10, 0x36, false).as_deref(), Some("right shift"));
        assert_eq!(n(0x11, 0x1D, false).as_deref(), Some("left ctrl"));
        assert_eq!(n(0x11, 0x1D, true).as_deref(), Some("right ctrl"));
        assert_eq!(n(0x12, 0x38, false).as_deref(), Some("left alt"));
        assert_eq!(n(0x12, 0x38, true).as_deref(), Some("right alt"));
        // keypad
        assert_eq!(n(0x61, 0x4F, false).as_deref(), Some("[1]")); // NumLock on
        assert_eq!(n(0x23, 0x4F, false).as_deref(), Some("[1]")); // NumLock off: End without the extended flag
        assert_eq!(n(0x23, 0x4F, true).as_deref(), Some("end")); // the navigation block's End
        assert_eq!(n(0x0D, 0x1C, true).as_deref(), Some("enter"));
        assert_eq!(n(0x0D, 0x1C, false).as_deref(), Some("return"));
        assert_eq!(n(0x6B, 0x4E, false).as_deref(), Some("[+]"));
        assert_eq!(n(0x6F, 0x35, true).as_deref(), Some("[/]"));
        // the rest
        assert_eq!(n(0x1B, 0x01, false).as_deref(), Some("escape"));
        assert_eq!(n(0x08, 0x0E, false).as_deref(), Some("backspace"));
        assert_eq!(n(0x2E, 0x53, true).as_deref(), Some("delete"));
        assert_eq!(n(0x26, 0x48, true).as_deref(), Some("up"));
        assert_eq!(n(0x28, 0x50, true).as_deref(), Some("down"));
        assert_eq!(n(0x25, 0x4B, true).as_deref(), Some("left"));
        assert_eq!(n(0x27, 0x4D, true).as_deref(), Some("right"));
        assert_eq!(n(0x75, 0x40, false).as_deref(), Some("f6"));
        assert_eq!(n(0x87, 0x76, false).as_deref(), Some("f24"));
        assert_eq!(n(0xC0, 0x29, false).as_deref(), Some("`"));
        assert_eq!(n(0x20, 0x39, false).as_deref(), Some("space"));
        assert_eq!(n(0x13, 0x45, false).as_deref(), Some("break"));
        assert_eq!(n(0x5D, 0x5D, true), None); // the menu key
        assert_eq!(n(0xAF, 0x30, true), None); // volume up
    }

    #[test]
    fn window_keys_by_virtual_key_alone_when_there_is_no_scan_code() {
        // a key sent by another program has scan code 0
        assert_eq!(name_from_window_key(0x57, 0, false).as_deref(), Some("w"));
        assert_eq!(name_from_window_key(0xA2, 0, false).as_deref(), Some("left ctrl"));
        assert_eq!(name_from_window_key(0xA3, 0, false).as_deref(), Some("right ctrl"));
        assert_eq!(name_from_window_key(0xA1, 0, false).as_deref(), Some("right shift"));
        assert_eq!(name_from_window_key(0x25, 0, false).as_deref(), Some("left"));
        assert_eq!(name_from_window_key(0x20, 0, false).as_deref(), Some("space"));
        assert_eq!(name_from_window_key(0x61, 0, false).as_deref(), Some("[1]"));
        assert_eq!(name_from_window_key(0x0D, 0, false).as_deref(), Some("return"));
        assert_eq!(name_from_window_key(0x0D, 0, true).as_deref(), Some("enter"));
        assert_eq!(name_from_window_key(0xFF, 0, false), None);
        // the extended flag may also come as bit 8 of the scan code
        assert_eq!(name_from_window_key(0x11, 0x11D, false).as_deref(), Some("right ctrl"));
    }

    #[test]
    fn letters_digits_and_punctuation_are_the_same_in_both_paths() {
        // what the raw input thread and the window call a key must agree, or a profile would bind one of them
        for vk in 0u16..=255 {
            if printable_vk_name(vk).is_some() {
                let raw = name_from_raw(vk, 0);
                let win = name_from_window_key(vk, 0x10, false); // any scan code: letters go by virtual key
                assert_eq!(raw, win, "vk {vk:#04x}");
            }
        }
    }

    #[test]
    fn every_name_the_windows_path_makes_is_lowercase_pygame_style() {
        for vk in 0u16..=255 {
            for scan in 0u16..=0x7F {
                for ext in [false, true] {
                    if let Some(name) = name_from_window_key(vk, scan, ext) {
                        assert!(!name.is_empty());
                        assert_eq!(name, name.to_lowercase(), "{name}");
                    }
                }
            }
        }
    }
}
