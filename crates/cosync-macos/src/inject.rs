//! Injecting input events on macOS.
//!
//! The remote input plugin carries pointer and key events from another
//! device; this module turns them into real ones with CoreGraphics.
//!
//! Posting events needs the **Accessibility** permission. Without it macOS
//! silently ignores everything, so the caller is told when it is missing and
//! the settings pane is opened once.

use std::ffi::c_void;

/// A point in the global display coordinate space.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

type CGEventRef = *mut c_void;
type CGEventSourceRef = *const c_void;

const HID_EVENT_TAP: u32 = 0;
const MOUSE_MOVED: u32 = 5;
const LEFT_MOUSE_DOWN: u32 = 1;
const LEFT_MOUSE_UP: u32 = 2;
const RIGHT_MOUSE_DOWN: u32 = 3;
const RIGHT_MOUSE_UP: u32 = 4;
const MOUSE_BUTTON_LEFT: u32 = 0;
const MOUSE_BUTTON_RIGHT: u32 = 1;
const SCROLL_UNIT_LINE: u32 = 1;

unsafe extern "C" {
    fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    fn CGEventCreateMouseEvent(
        source: CGEventSourceRef,
        mouse_type: u32,
        position: CGPoint,
        button: u32,
    ) -> CGEventRef;
    fn CGEventCreateScrollWheelEvent2(
        source: CGEventSourceRef,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> CGEventRef;
    fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: u16,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const u16,
    );
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGWarpMouseCursorPosition(new_cursor_position: CGPoint) -> i32;
    fn CFRelease(cf: *const c_void);
    fn AXIsProcessTrusted() -> bool;
}

/// Whether macOS lets this app post events.
#[must_use]
pub fn is_trusted() -> bool {
    // SAFETY: a plain query with no arguments.
    unsafe { AXIsProcessTrusted() }
}

/// Asks the user for the Accessibility permission.
///
/// The system shows no prompt for a plain binary, so the settings pane is
/// opened where the app can be switched on.
pub fn request_permission() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

/// The current pointer position.
fn location() -> CGPoint {
    // SAFETY: a null source is allowed, and the event is released right after.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return CGPoint::default();
        }
        let point = CGEventGetLocation(event);
        CFRelease(event.cast());
        point
    }
}

/// Moves the pointer by a delta.
pub fn move_pointer(dx: f64, dy: f64) {
    let current = location();
    let target = CGPoint {
        x: current.x + dx,
        y: current.y + dy,
    };

    // SAFETY: the event is created, posted and released here. Warping moves
    // the cursor itself, and the event tells the applications about it.
    unsafe {
        // Warping is what actually moves the cursor; the event below only
        // tells the applications about it.
        if CGWarpMouseCursorPosition(target) != 0 {
            return;
        }

        let event =
            CGEventCreateMouseEvent(std::ptr::null(), MOUSE_MOVED, target, MOUSE_BUTTON_LEFT);
        if !event.is_null() {
            CGEventPost(HID_EVENT_TAP, event);
            CFRelease(event.cast());
        }
    }
}

/// Clicks a button: 0 is left, 1 is right.
pub fn click(button: u8) {
    let current = location();
    let (down, up, which) = if button == 1 {
        (RIGHT_MOUSE_DOWN, RIGHT_MOUSE_UP, MOUSE_BUTTON_RIGHT)
    } else {
        (LEFT_MOUSE_DOWN, LEFT_MOUSE_UP, MOUSE_BUTTON_LEFT)
    };

    // SAFETY: both events are created, posted and released here.
    unsafe {
        for event_type in [down, up] {
            let event = CGEventCreateMouseEvent(std::ptr::null(), event_type, current, which);
            if !event.is_null() {
                CGEventPost(HID_EVENT_TAP, event);
                CFRelease(event.cast());
            }
        }
    }
}

/// Scrolls by a number of lines.
pub fn scroll(dx: f64, dy: f64) {
    // SAFETY: the event is created, posted and released here.
    unsafe {
        let event = CGEventCreateScrollWheelEvent2(
            std::ptr::null(),
            SCROLL_UNIT_LINE,
            2,
            dy as i32,
            dx as i32,
            0,
        );
        if !event.is_null() {
            CGEventPost(HID_EVENT_TAP, event);
            CFRelease(event.cast());
        }
    }
}

/// Types text, as if it came from the keyboard.
pub fn type_text(text: &str) {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    if utf16.is_empty() {
        return;
    }

    // SAFETY: a key-down event with no key code, whose payload is the text.
    // The event is released here and the string outlives the call.
    unsafe {
        let event = CGEventCreateKeyboardEvent(std::ptr::null(), 0, true);
        if event.is_null() {
            return;
        }
        CGEventKeyboardSetUnicodeString(event, utf16.len(), utf16.as_ptr());
        CGEventPost(HID_EVENT_TAP, event);
        CFRelease(event.cast());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_constants_match_the_core_graphics_headers() {
        // These numbers come from CGEventTypes.h; a typo would send the wrong
        // event, so they are pinned.
        assert_eq!(LEFT_MOUSE_DOWN, 1);
        assert_eq!(LEFT_MOUSE_UP, 2);
        assert_eq!(RIGHT_MOUSE_DOWN, 3);
        assert_eq!(RIGHT_MOUSE_UP, 4);
        assert_eq!(MOUSE_MOVED, 5);
        assert_eq!(HID_EVENT_TAP, 0);
    }

    #[test]
    fn moving_the_pointer_moves_it() {
        // Posting events needs the Accessibility permission. When the test
        // process does not have it, the move is silently ignored, so the
        // check is skipped instead of failing for the wrong reason.
        if !is_trusted() {
            eprintln!("skipped: the Accessibility permission is not granted");
            return;
        }

        let before = location();
        move_pointer(40.0, 40.0);
        let after = location();

        // Put it back where it was.
        move_pointer(before.x - after.x, before.y - after.y);

        assert!(
            (after.x - before.x).abs() >= 1.0 || (after.y - before.y).abs() >= 1.0,
            "the pointer did not move: {before:?} -> {after:?}"
        );
    }

    #[test]
    fn reading_the_pointer_does_not_crash() {
        // It works without the Accessibility permission: reading is allowed.
        let point = location();
        assert!(point.x.is_finite());
        assert!(point.y.is_finite());
    }
}
