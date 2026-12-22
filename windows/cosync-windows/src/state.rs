//! Messages between the tray UI and the node thread.

/// What the user asked for through the tray menu.
#[derive(Debug, Clone)]
pub enum Action {
    /// Send the current clipboard text to a device.
    SendClipboard(String),
    /// Pick a file and send it to a device.
    SendFile(String),
    /// Ask for a text snippet and send it to a device.
    SendText(String),
    /// Ask for a URL and send it to a device.
    SendUrl(String),
    /// Send a ping to a device.
    SendPing(String),
    /// Remove a paired device.
    ForgetDevice(String),
    /// Accept an incoming pairing request.
    ConfirmPairing(String),
    /// Decline an incoming pairing request.
    RejectPairing(String),
    /// Pair by typing a code shown on the other device.
    PairWithCode,
    /// Pair by showing a code for the other device to type.
    ShowPairingCode,
}
