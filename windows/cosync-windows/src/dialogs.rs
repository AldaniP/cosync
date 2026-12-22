//! Native modal dialogs: text input, confirmations, and the file picker.
//!
//! Every function here must run on the UI thread, because Win32 dialogs are
//! owned by the thread that created them. Callers on the node thread go
//! through [`super::tray::on_ui`], which posts the work to the message loop.

use std::path::PathBuf;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DialogBoxIndirectParamW, EndDialog, GetDlgItem, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowTextW, MessageBoxW, SetWindowLongPtrW, GWLP_USERDATA, IDCANCEL, IDOK, IDYES,
    MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, WM_CLOSE, WM_COMMAND, WM_INITDIALOG,
};

use super::tray;
use super::winutil::wide;

/// Dialog control id of the text field.
const EDIT_ID: i32 = 101;
/// Dialog result of the OK button.
const RESULT_OK: isize = IDOK as isize;

/// Asks for one line of text.
///
/// Returns `None` when the user cancels or leaves the field empty.
pub fn ask_text(title: &str, prompt: &str, default: &str, password: bool) -> Option<String> {
    let title = title.to_owned();
    let prompt = prompt.to_owned();
    let default = default.to_owned();
    tray::on_ui(move || {
        // SAFETY: the dialog template is a valid in-memory DLGTEMPLATE and the
        // call runs on the UI thread.
        unsafe { show_input(&title, &prompt, &default, password) }
    })
    .flatten()
}

/// Asks the user whether the pairing code on both screens matches.
pub fn confirm_pairing(name: &str, sas: &str) -> bool {
    ask_yes_no(
        "CoSync Pairing",
        &format!("Pair with {name}?\n\nThe code on both screens must match: {sas}"),
    )
}

/// Asks the user to confirm forgetting a device.
pub fn confirm_forget(name: &str) -> bool {
    ask_yes_no(
        "CoSync",
        &format!("Forget {name}?\n\nIt has to be paired again before it can connect."),
    )
}

/// Asks a yes/no question with a modal message box.
fn ask_yes_no(title: &str, text: &str) -> bool {
    let title = wide(title);
    let text = wide(text);
    tray::on_ui(move || {
        // SAFETY: both strings are null-terminated and live for the call.
        let answer = unsafe {
            MessageBoxW(
                tray::owner(),
                text.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
            )
        };
        answer == IDYES
    })
    .unwrap_or(false)
}

/// Opens the standard file picker.
pub fn pick_file(title: &str) -> Option<PathBuf> {
    let title = title.to_owned();
    tray::on_ui(move || {
        // SAFETY: the dialog structures are fully initialised below and live
        // for the duration of the call on the UI thread.
        unsafe { show_open_file(&title) }
    })
    .flatten()
}

/// Shows the in-memory input dialog. Must run on the UI thread.
unsafe fn show_input(title: &str, prompt: &str, default: &str, password: bool) -> Option<String> {
    let template = build_template(title, prompt, default, password);
    let mut result: Option<String> = None;
    let result_ptr: *mut Option<String> = &mut result;

    let instance = GetModuleHandleW(ptr::null());

    let outcome = DialogBoxIndirectParamW(
        instance,
        template.as_ptr().cast(),
        tray::owner(),
        Some(input_dialog_proc),
        result_ptr as isize,
    );

    if outcome == RESULT_OK {
        result
    } else {
        None
    }
}

/// The dialog procedure for the text input dialog.
unsafe extern "system" fn input_dialog_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            // `lparam` carries the pointer to the caller's result slot.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam);
            1
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as i32;
            if id == IDOK {
                let edit = GetDlgItem(hwnd, EDIT_ID);
                let length = GetWindowTextLengthW(edit).max(0) as usize;
                let mut buffer = vec![0u16; length + 1];
                let written = GetWindowTextW(edit, buffer.as_mut_ptr(), buffer.len() as i32);
                buffer.truncate(written.max(0) as usize);
                let text = String::from_utf16_lossy(&buffer);
                let text = text.trim().to_owned();
                if text.is_empty() {
                    // Nothing typed yet: keep the dialog open.
                    return 1;
                }

                let slot = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Option<String>;
                if !slot.is_null() {
                    *slot = Some(text);
                }
                EndDialog(hwnd, RESULT_OK);
                1
            } else if id == IDCANCEL {
                EndDialog(hwnd, IDCANCEL as isize);
                1
            } else {
                0
            }
        }
        WM_CLOSE => {
            EndDialog(hwnd, IDCANCEL as isize);
            1
        }
        _ => 0,
    }
}

/// Builds the binary dialog template for the text input dialog.
///
/// The template is the same variable-length encoding the resource compiler
/// emits: a `DLGTEMPLATE` header followed by the menu, class and title
/// fields, then each control starting on a DWORD boundary.
fn build_template(title: &str, prompt: &str, default: &str, password: bool) -> Vec<u8> {
    const WS_POPUP: u32 = 0x8000_0000;
    const WS_CAPTION: u32 = 0x00C0_0000;
    const WS_SYSMENU: u32 = 0x0008_0000;
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_TABSTOP: u32 = 0x0001_0000;
    const WS_BORDER: u32 = 0x0080_0000;
    const DS_MODALFRAME: u32 = 0x0000_0080;
    const DS_CENTER: u32 = 0x0000_0800;
    const ES_AUTOHSCROLL: u32 = 0x0000_0080;
    const ES_PASSWORD: u32 = 0x0000_0020;
    const BS_PUSHBUTTON: u32 = 0x0000_0000;
    const BS_DEFPUSHBUTTON: u32 = 0x0000_0001;

    let mut buf: Vec<u8> = Vec::with_capacity(512);

    // DLGTEMPLATE header.
    push_u32(
        &mut buf,
        DS_MODALFRAME | DS_CENTER | WS_POPUP | WS_CAPTION | WS_SYSMENU,
    );
    push_u32(&mut buf, 0); // extended style
    push_u16(&mut buf, 4); // number of controls
    push_i16(&mut buf, 0); // x
    push_i16(&mut buf, 0); // y
    push_i16(&mut buf, 280); // cx in dialog units
    push_i16(&mut buf, 116); // cy
    push_u16(&mut buf, 0); // no menu
    push_u16(&mut buf, 0); // default dialog class
    push_utf16z(&mut buf, title);

    // Prompt label.
    push_item_header(
        &mut buf, WS_CHILD, // SS_LEFT is zero and wraps long lines
        0, 12, 10, 256, 38, 0xFFFF,
    );
    push_class_atom(&mut buf, 0x0082);
    push_utf16z(&mut buf, prompt);
    push_u16(&mut buf, 0); // no creation data

    // Text field.
    let edit_style =
        WS_CHILD | WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL | if password { ES_PASSWORD } else { 0 };
    push_item_header(&mut buf, edit_style, 0, 12, 54, 256, 14, EDIT_ID as u16);
    push_class_atom(&mut buf, 0x0081);
    push_utf16z(&mut buf, default);
    push_u16(&mut buf, 0);

    // OK button (the default, so Enter confirms).
    push_item_header(
        &mut buf,
        WS_CHILD | WS_TABSTOP | BS_DEFPUSHBUTTON,
        0,
        156,
        82,
        52,
        14,
        IDOK as u16,
    );
    push_class_atom(&mut buf, 0x0080);
    push_utf16z(&mut buf, "OK");
    push_u16(&mut buf, 0);

    // Cancel button.
    push_item_header(
        &mut buf,
        WS_CHILD | WS_TABSTOP | BS_PUSHBUTTON,
        0,
        216,
        82,
        52,
        14,
        IDCANCEL as u16,
    );
    push_class_atom(&mut buf, 0x0080);
    push_utf16z(&mut buf, "Cancel");
    push_u16(&mut buf, 0);

    align4(&mut buf);
    buf
}

fn align4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn push_u16(buf: &mut Vec<u8>, value: u16) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn push_i16(buf: &mut Vec<u8>, value: i16) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, value: u32) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn push_utf16z(buf: &mut Vec<u8>, text: &str) {
    for unit in text.encode_utf16() {
        push_u16(buf, unit);
    }
    push_u16(buf, 0);
}

fn push_class_atom(buf: &mut Vec<u8>, atom: u16) {
    push_u16(buf, 0xFFFF);
    push_u16(buf, atom);
}

#[allow(clippy::too_many_arguments)]
fn push_item_header(
    buf: &mut Vec<u8>,
    style: u32,
    ex_style: u32,
    x: i16,
    y: i16,
    cx: i16,
    cy: i16,
    id: u16,
) {
    align4(buf);
    push_u32(buf, style);
    push_u32(buf, ex_style);
    push_i16(buf, x);
    push_i16(buf, y);
    push_i16(buf, cx);
    push_i16(buf, cy);
    push_u16(buf, id);
}

/// Shows the common file open dialog. Must run on the UI thread.
unsafe fn show_open_file(title: &str) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32 * 1024];
    let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    let title_w = wide(title);

    let mut dialog: OPENFILENAMEW = std::mem::zeroed();
    dialog.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    dialog.hwndOwner = tray::owner();
    dialog.lpstrFilter = filter.as_ptr();
    dialog.lpstrFile = buffer.as_mut_ptr();
    dialog.nMaxFile = buffer.len() as u32;
    dialog.lpstrTitle = title_w.as_ptr();
    dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR;

    if GetOpenFileNameW(&mut dialog) == 0 {
        return None;
    }

    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buffer[..end])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_input_dialog_template_is_well_formed() {
        let template = build_template("Title", "Prompt", "default", false);

        assert_eq!(template.len() % 4, 0, "the template must be DWORD aligned");
        // DLGTEMPLATE: style, exstyle, cdit, x, y, cx, cy.
        let control_count = u16::from_le_bytes([template[8], template[9]]);
        assert_eq!(control_count, 4, "label, edit, OK and Cancel");
        assert!(template.len() > 18);
    }
}
