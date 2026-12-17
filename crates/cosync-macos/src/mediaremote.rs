//! Playback commands for the system media session.
//!
//! macOS keeps one "now playing" session, fed by Music, Spotify, VLC or a
//! YouTube tab in a browser, and routes playback commands to whichever app
//! owns it. The framework behind that is private, so it is loaded at runtime:
//! the app keeps working (falling back to synthetic media keys) if it ever
//! disappears.
//!
//! Unlike synthetic media keys, sending the command through this framework
//! needs no Accessibility permission.

use std::ffi::c_void;
use std::sync::OnceLock;

/// `Boolean MRMediaRemoteSendCommand(MRMediaRemoteCommand, NSDictionary *)`.
type SendCommand = unsafe extern "C" fn(u32, *const c_void) -> bool;

/// The command numbers of `MRMediaRemoteCommand`.
pub const TOGGLE_PLAY_PAUSE: u32 = 2;
/// Stop playback.
pub const STOP: u32 = 3;
/// Skip to the next track.
pub const NEXT_TRACK: u32 = 4;
/// Go back to the previous track.
pub const PREVIOUS_TRACK: u32 = 5;

struct Api {
    send_command: SendCommand,
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();

    API.get_or_init(|| {
        // SAFETY: the path is a constant NUL terminated string, and the
        // handle is deliberately kept open for the whole process.
        let handle = unsafe {
            libc::dlopen(
                c"/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote".as_ptr(),
                libc::RTLD_LAZY,
            )
        };
        if handle.is_null() {
            return None;
        }

        // SAFETY: the symbol name is NUL terminated and the handle is valid.
        let symbol = unsafe { libc::dlsym(handle, c"MRMediaRemoteSendCommand".as_ptr()) };
        if symbol.is_null() {
            return None;
        }

        // SAFETY: the symbol has the documented signature
        // `Boolean MRMediaRemoteSendCommand(MRMediaRemoteCommand, NSDictionary *)`.
        let send_command: SendCommand = unsafe { std::mem::transmute(symbol) };

        Some(Api { send_command })
    })
    .as_ref()
}

/// Sends a playback command to the active media session.
///
/// Returns `false` when MediaRemote is not available or the command was not
/// accepted, so the caller can fall back to synthetic media keys.
pub fn send(command: u32) -> bool {
    let Some(api) = api() else {
        return false;
    };

    // SAFETY: `command` is one of the enum values above and the options
    // argument is optional, so a null pointer is valid.
    unsafe { (api.send_command)(command, std::ptr::null()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_numbers_match_the_private_header() {
        // These values are the MRMediaRemoteCommand enum; a wrong one would
        // send a different action than the user asked for.
        assert_eq!(TOGGLE_PLAY_PAUSE, 2);
        assert_eq!(STOP, 3);
        assert_eq!(NEXT_TRACK, 4);
        assert_eq!(PREVIOUS_TRACK, 5);
    }
}
