//! The standard Windows "Open" and "Save as" dialogs (port of phonekey/winfile.py).

use windows_sys::Win32::System::Com::CoInitializeEx;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

use crate::sys::{int_to_hwnd, wide};

const MAX_PATH_CHARS: usize = 32768;

/// `[("Profiles", "*.json *.txt")]` -> `"Profiles\0*.json;*.txt\0\0"` (the dialog's filter format).
pub fn filter_string(filetypes: &[(&str, &str)]) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (label, patterns) in filetypes {
        parts.push((*label).to_string());
        parts.push(patterns.split_whitespace().collect::<Vec<_>>().join(";"));
    }
    parts.join("\0") + "\0\0"
}

fn init_com() {
    // COINIT_APARTMENTTHREADED; fine if already done
    unsafe { CoInitializeEx(std::ptr::null(), 0x2) };
}

/// The dialog's answer: the text up to the first NUL, None when it is empty.
fn answer(buf: &[u16]) -> Option<String> {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]);
    if s.is_empty() { None } else { Some(s) }
}

/// Show the Open dialog (modal to `owner`, a window handle). Returns the chosen path, or None if
/// cancelled.
pub fn ask_open_file(owner: Option<isize>, title: &str, initial_dir: &str, filetypes: &[(&str, &str)]) -> Option<String> {
    run_dialog(owner, title, initial_dir, "", filetypes, "", false)
}

/// Show the Save as dialog (modal to `owner`). `default_name` fills the name box; `default_ext`
/// (without the dot, may be empty) is added when the user types none. Asks before overwriting.
/// Returns the chosen path, or None if cancelled.
pub fn ask_save_file(
    owner: Option<isize>,
    title: &str,
    initial_dir: &str,
    default_name: &str,
    filetypes: &[(&str, &str)],
    default_ext: &str,
) -> Option<String> {
    run_dialog(owner, title, initial_dir, default_name, filetypes, default_ext, true)
}

fn run_dialog(
    owner: Option<isize>,
    title: &str,
    initial_dir: &str,
    default_name: &str,
    filetypes: &[(&str, &str)],
    default_ext: &str,
    save: bool,
) -> Option<String> {
    init_com();
    let mut buf = vec![0u16; MAX_PATH_CHARS];
    for (d, s) in buf.iter_mut().zip(default_name.encode_utf16().take(MAX_PATH_CHARS - 1)) {
        *d = s;
    }
    // the filter keeps its NUL separators: it is a UTF-16 buffer, not a C string
    let flt: Vec<u16> = filter_string(filetypes).encode_utf16().collect();
    let (title_w, dir_w, ext_w) = (wide(title), wide(initial_dir), wide(default_ext));
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = owner.map(int_to_hwnd).unwrap_or(std::ptr::null_mut());
    ofn.lpstrFilter = flt.as_ptr();
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = MAX_PATH_CHARS as u32;
    ofn.lpstrInitialDir = dir_w.as_ptr();
    ofn.lpstrTitle = title_w.as_ptr();
    if save {
        ofn.Flags = OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
        if !default_ext.is_empty() {
            ofn.lpstrDefExt = ext_w.as_ptr();
        }
    } else {
        ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    }
    let ok = unsafe { if save { GetSaveFileNameW(&mut ofn) } else { GetOpenFileNameW(&mut ofn) } };
    if ok != 0 { answer(&buf) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_format() {
        assert_eq!(
            filter_string(&[("Profiles", "*.json *.txt"), ("All files", "*.*")]),
            "Profiles\0*.json;*.txt\0All files\0*.*\0\0"
        );
        assert_eq!(filter_string(&[]), "\0\0");
    }

    #[test]
    fn answer_stops_at_the_first_nul() {
        let mut b = vec![0u16; 16];
        for (d, s) in b.iter_mut().zip("C:\\a b.json".encode_utf16()) {
            *d = s;
        }
        assert_eq!(answer(&b), Some("C:\\a b.json".to_string()));
        assert_eq!(answer(&[0, 0]), None);
    }

    #[test]
    fn dialog_struct_is_the_right_size() {
        // 64-bit OPENFILENAMEW is 152 bytes; a wrong size makes the dialog fail at once
        assert_eq!(std::mem::size_of::<OPENFILENAMEW>(), 152);
    }
}
