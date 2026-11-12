//! `cosync-macos` - native macOS menu bar app.
//!
//! Milestone M0 placeholder. The real application (M2) runs as an accessory
//! process: `ActivationPolicy::Accessory` so it lives in the menu bar without
//! taking a Dock slot, a `tray-icon` for the status item and a `muda` menu
//! for the actions.
//!
//! Keeping the menu bar app as a separate crate - rather than a feature of
//! the daemon - is what lets `cosync-daemon` stay headless and usable on a
//! machine without a graphical session.

fn main() {
    println!(
        "cosync-macos {} (menu bar app lands in M2)",
        env!("CARGO_PKG_VERSION")
    );
}
