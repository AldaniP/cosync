//! The Windows clipboard, exposed to the core clipboard plugin.

use std::ptr;
use std::time::Duration;

use cosync_core::plugin::clipboard::ClipboardAccess;
use cosync_core::transport::error::{Result, TransportError};
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

/// The system clipboard, moving plain Unicode text.
#[derive(Debug, Default, Clone, Copy)]
pub struct WinClipboard;

impl WinClipboard {
    /// The format constant widened to the `u32` the API takes.
    const FORMAT: u32 = CF_UNICODETEXT as u32;

    /// Opens the clipboard, retrying while another application holds it.
    fn open() -> bool {
        for _ in 0..10 {
            // SAFETY: a null owner is allowed; the clipboard is a global
            // resource shared by all processes.
            if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

impl ClipboardAccess for WinClipboard {
    fn read(&self) -> Option<String> {
        // SAFETY: querying the format table needs no ownership of the clipboard.
        if unsafe { IsClipboardFormatAvailable(Self::FORMAT) } == 0 {
            return None;
        }
        if !Self::open() {
            return None;
        }

        let text = read_open_clipboard();

        // SAFETY: the clipboard was opened above and must be closed exactly once.
        unsafe { CloseClipboard() };
        text
    }

    fn write(&self, text: &str) -> Result<()> {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();

        if !Self::open() {
            return Err(TransportError::Unexpected(
                "the clipboard is busy".to_owned(),
            ));
        }

        let result = write_open_clipboard(&wide, bytes);

        // SAFETY: the clipboard was opened above and must be closed exactly once.
        unsafe { CloseClipboard() };
        result
    }

    fn change_token(&self) -> Option<u64> {
        // The sequence number is bumped by Windows on every clipboard change,
        // so polling it is much cheaper than reading the content.
        // SAFETY: no pointers are involved; the call always succeeds.
        Some(u64::from(unsafe { GetClipboardSequenceNumber() }))
    }
}

/// Reads `CF_UNICODETEXT` while the clipboard is open.
fn read_open_clipboard() -> Option<String> {
    // SAFETY: the clipboard is open on this thread.
    let handle = unsafe { GetClipboardData(WinClipboard::FORMAT) };
    if handle.is_null() {
        return None;
    }

    // SAFETY: `handle` is a valid global memory block owned by the clipboard.
    let pointer = unsafe { GlobalLock(handle) }.cast::<u16>();
    if pointer.is_null() {
        return None;
    }

    // The text is NUL-terminated. Bounding the scan by the actual block size
    // (and a hard cap) keeps a malformed clipboard from making us read past
    // the allocation.
    const MAX_UNITS: usize = 4 * 1024 * 1024;
    // SAFETY: `handle` is still locked and valid.
    let block_size = unsafe { GlobalSize(handle) };
    let limit = (block_size / std::mem::size_of::<u16>()).min(MAX_UNITS);
    let mut len = 0;
    while len < limit {
        // SAFETY: `len` is within the locked allocation.
        if unsafe { *pointer.add(len) } == 0 {
            break;
        }
        len += 1;
    }

    // SAFETY: the first `len` units are readable and were locked above.
    let slice = unsafe { std::slice::from_raw_parts(pointer, len) };
    let text = String::from_utf16_lossy(slice);

    // SAFETY: the lock was taken above on the same handle.
    unsafe { GlobalUnlock(handle) };
    Some(text)
}

/// Replaces the clipboard contents while the clipboard is open.
fn write_open_clipboard(wide: &[u16], bytes: usize) -> Result<()> {
    // SAFETY: the clipboard is open on this thread and empty it with NULL owner.
    unsafe { EmptyClipboard() };

    // SAFETY: a moveable global block is what `SetClipboardData` expects.
    let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) };
    if handle.is_null() {
        return Err(TransportError::Unexpected(
            "could not allocate clipboard memory".to_owned(),
        ));
    }

    // SAFETY: `handle` is a freshly allocated block of `bytes` bytes.
    let destination = unsafe { GlobalLock(handle) }.cast::<u16>();
    if destination.is_null() {
        // SAFETY: the block is still ours because `SetClipboardData` was not called.
        unsafe { GlobalFree(handle) };
        return Err(TransportError::Unexpected(
            "could not lock clipboard memory".to_owned(),
        ));
    }

    // SAFETY: the destination block holds `wide.len()` UTF-16 units.
    unsafe { ptr::copy_nonoverlapping(wide.as_ptr(), destination, wide.len()) };
    // SAFETY: matches the successful lock above.
    unsafe { GlobalUnlock(handle) };

    // SAFETY: the clipboard is open; on success the system owns the block.
    let stored = unsafe { SetClipboardData(WinClipboard::FORMAT, handle) };
    if stored.is_null() {
        // Ownership stays with us on failure.
        // SAFETY: the block was never handed to the system.
        unsafe { GlobalFree(handle) };
        return Err(TransportError::Unexpected(
            "could not put text on the clipboard".to_owned(),
        ));
    }

    Ok(())
}
