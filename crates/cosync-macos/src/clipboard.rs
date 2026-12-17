//! The macOS clipboard.
//!
//! `NSPasteboard` is the only way to reach the system clipboard, and it is
//! reached directly through AppKit instead of shelling out to `pbcopy`.
//!
//! The clipboard is polled rather than observed: macOS has no notification
//! for "the clipboard changed", but `changeCount` is a cheap integer that
//! changes every time the contents do.

use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;

use cosync_core::plugin::clipboard::ClipboardAccess;
use cosync_core::transport::error::Result;

/// The system clipboard.
///
/// AppKit documents `NSPasteboard` as safe to use from any thread, but the
/// generated bindings do not carry that guarantee, so it is stated here.
pub struct MacClipboard {
    pasteboard: Retained<NSPasteboard>,
}

// SAFETY: NSPasteboard is documented as thread safe.
unsafe impl Send for MacClipboard {}
// SAFETY: NSPasteboard is documented as thread safe.
unsafe impl Sync for MacClipboard {}

impl std::fmt::Debug for MacClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacClipboard").finish_non_exhaustive()
    }
}

impl MacClipboard {
    /// Opens the general pasteboard.
    #[must_use]
    pub fn general() -> Self {
        Self {
            pasteboard: NSPasteboard::generalPasteboard(),
        }
    }
}

impl ClipboardAccess for MacClipboard {
    fn change_token(&self) -> Option<u64> {
        Some(self.pasteboard.changeCount() as u64)
    }

    fn read(&self) -> Option<String> {
        // The pasteboard types are foreign statics, so reading them is unsafe.
        let text = unsafe { self.pasteboard.stringForType(NSPasteboardTypeString) }?;
        Some(text.to_string())
    }

    fn write(&self, text: &str) -> Result<()> {
        self.pasteboard.clearContents();

        let string = NSString::from_str(text);
        let written = unsafe {
            self.pasteboard
                .setString_forType(&string, NSPasteboardTypeString)
        };

        // The pasteboard can refuse the write; reporting `Ok` would make the
        // caller believe the text is there while the clipboard is empty.
        if !written {
            return Err(cosync_core::transport::error::TransportError::Unexpected(
                "the pasteboard refused the text".to_owned(),
            ));
        }

        Ok(())
    }
}
