//! The menu bar item and its menu.
//!
//! The item lives in the system menu bar and opens a small menu with the
//! devices that are currently reachable. AppKit is only safe to touch from
//! the main thread, so the background thread that runs the node never builds
//! a menu: it hands the state over, and a timer on the main thread rebuilds
//! the menu when the state changed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::MainThreadOnly;
use objc2::{define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuItem,
    NSSquareStatusItemLength, NSStatusBar, NSStatusItem,
};
use objc2_foundation::{MainThreadMarker, NSSize, NSString, NSTimer};

use cosync_core::node::DeviceEntry;

/// What the user asked for by clicking a menu item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Send the clipboard to a device.
    CopyTo(String),
    /// Send a file to a device.
    SendFileTo(String),
    /// Confirm pairing with a device.
    ConfirmPairing(String),
    /// Reject pairing with a device.
    RejectPairing(String),
    /// Remove a device, so it has to be paired again.
    ForgetDevice(String),
    /// Ask a device to make a sound.
    RingDevice(String),
    /// Send a ping to a device.
    PingDevice(String),
    /// Send a media command to a device.
    MediaCommand {
        /// The device to control.
        device_id: String,
        /// `play`, `pause`, `next`, `previous` or `stop`.
        command: &'static str,
    },
    /// Ask a device to lock its screen.
    LockDevice(String),
    /// Stop the ring that was asked for.
    StopRinging,
    /// Send a notification with some text to a device.
    SendNotification(String),
    /// Check for application updates.
    CheckForUpdates,
    /// Pair with a device by typing a code.
    PairWithCode,
    /// Pair with a device by showing it a code.
    ShowPairingCode,
    /// Leave the application.
    Quit,
}

/// The tag of the menu item that quits.
const QUIT_TAG: isize = -1;
/// The tag of the menu item that checks for updates.
const UPDATE_TAG: isize = -2;
/// The tag of the menu item that pairs with a code.
const PAIR_TAG: isize = -3;
/// The tag of the menu item that shows a code.
const PAIR_SHOW_TAG: isize = -4;
/// The tag of the menu item that stops a ring.
const STOP_RING_TAG: isize = -6;

/// The first tag of the per-device items. Each device gets ten numbers.
const DEVICE_TAG_BASE: isize = 10000;
/// The offset of "send clipboard" inside a device's range.
const DEVICE_COPY: isize = 0;
/// The offset of "send file" inside a device's range.
const DEVICE_FILE: isize = 1;
/// The offset of "forget device" inside a device's range.
const DEVICE_FORGET: isize = 2;
/// The offset of "ring device" inside a device's range.
const DEVICE_RING: isize = 3;
/// The offset of "ping device" inside a device's range.
const DEVICE_PING: isize = 4;
/// The offset of "lock device" inside a device's range.
const DEVICE_LOCK: isize = 5;
/// The offset of "play/pause" inside a device's range.
const DEVICE_PLAY_PAUSE: isize = 7;
/// The offset of "next track" inside a device's range.
const DEVICE_NEXT: isize = 8;
/// The offset of "previous track" inside a device's range.
const DEVICE_PREVIOUS: isize = 9;
/// The offset of "send notification" inside a device's range.
const DEVICE_NOTIFY: isize = 6;

/// Set when the user asked the application to stop.
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// The state the menu shows.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MenuState {
    /// The devices that are connected or were paired.
    pub devices: Vec<DeviceEntry>,
    /// The last battery each device reported: (device id, label).
    pub batteries: Vec<(String, String)>,
    /// What each device is playing: (device id, label).
    pub media: Vec<(String, String)>,
    /// Pending pairing requests: (device_id, code).
    pub pending_pairings: Vec<(String, String)>,
    /// The device whose clipboard is shown in the menu title, if any.
    pub status: String,
}

/// The shared state of the menu.
#[derive(Debug, Default)]
struct Shared {
    state: Mutex<MenuState>,
    /// The device IDs in the order they were displayed when the menu was rebuilt.
    displayed_peers: Mutex<Vec<String>>,
    /// The device IDs with pending pairing requests.
    displayed_pairings: Mutex<Vec<String>>,
    /// The signature of the state the menu was last built from.
    signature: Mutex<Option<String>>,
    /// The device that is ringing right now, if any.
    ringing: Mutex<Option<String>>,
    /// Whether the peer list changed since the last refresh.
    dirty: AtomicBool,
    /// Where the menu actions go.
    actions: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Action>>>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

// The menu that is currently installed.
//
// AppKit may only be used from the main thread, so the menu never leaves it.
// A thread local keeps the compiler happy without pretending the menu can be
// shared.
thread_local! {
    static MENU: std::cell::RefCell<Option<Retained<NSMenu>>> =
        const { std::cell::RefCell::new(None) };
}

fn shared() -> &'static Shared {
    SHARED.get_or_init(Shared::default)
}

/// Sets where the menu actions are delivered.
pub fn set_action_sender(sender: tokio::sync::mpsc::UnboundedSender<Action>) {
    if let Ok(mut actions) = shared().actions.lock() {
        *actions = Some(sender);
    }
}

/// Remembers which device is ringing, so the menu can offer to stop it.
pub fn set_ringing(device_id: Option<String>) {
    if let Ok(mut ringing) = shared().ringing.lock() {
        *ringing = device_id;
    }
    shared().dirty.store(true, Ordering::Relaxed);
}

/// The device that is ringing right now, if any.
#[must_use]
pub fn ringing() -> Option<String> {
    shared()
        .ringing
        .lock()
        .ok()
        .and_then(|ringing| ringing.clone())
}

/// Publishes the state the menu should show.
///
/// The menu is rebuilt on the main thread the next time the timer fires.
pub fn publish(state: MenuState) {
    if let Ok(mut current) = shared().state.lock() {
        if *current != state {
            *current = state;
            shared().dirty.store(true, Ordering::Relaxed);
        }
    }
}

/// The state the menu shows.
pub fn current() -> MenuState {
    shared()
        .state
        .lock()
        .map(|state| state.clone())
        .unwrap_or_default()
}

// The Objective-C object that receives the menu actions.
//
// The menu is driven by AppKit, which calls back into Objective-C. The class
// below is the bridge: it turns a click into an `Action` and pushes it into
// the channel the node reads.
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "CoSyncMenuTarget"]
    struct MenuTarget;

    unsafe impl NSObjectProtocol for MenuTarget {}

    impl MenuTarget {
        /// A menu item was clicked.
        #[unsafe(method(coSyncMenuAction:))]
        fn co_sync_menu_action(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };

            let action = if tag == QUIT_TAG {
                Action::Quit
            } else if tag == UPDATE_TAG {
                Action::CheckForUpdates
            } else if tag == PAIR_TAG {
                Action::PairWithCode
            } else if tag == PAIR_SHOW_TAG {
                Action::ShowPairingCode
            } else if tag == STOP_RING_TAG {
                Action::StopRinging
            } else if (DEVICE_TAG_BASE..DEVICE_TAG_BASE + 10000).contains(&tag) {
                let offset = tag - DEVICE_TAG_BASE;
                let index = offset / 10;
                let what = offset % 10;

                // The menu was built from a snapshot of the device list. The
                // live list can be re-ordered (a connect or disconnect sorts
                // it again) while the menu is open, so the click has to be
                // resolved against the snapshot it was displayed from.
                let devices = shared()
                    .displayed_peers
                    .lock()
                    .map(|peers| peers.clone())
                    .unwrap_or_default();
                let Some(device_id) = usize::try_from(index)
                    .ok()
                    .and_then(|index| devices.get(index))
                else {
                    return;
                };
                let device_id = device_id.clone();

                match what {
                    DEVICE_COPY => Action::CopyTo(device_id),
                    DEVICE_FILE => Action::SendFileTo(device_id),
                    DEVICE_FORGET => Action::ForgetDevice(device_id),
                    DEVICE_RING => Action::RingDevice(device_id),
                    DEVICE_PING => Action::PingDevice(device_id),
                    DEVICE_PLAY_PAUSE => Action::MediaCommand {
                        device_id,
                        command: "play",
                    },
                    DEVICE_NEXT => Action::MediaCommand {
                        device_id,
                        command: "next",
                    },
                    DEVICE_PREVIOUS => Action::MediaCommand {
                        device_id,
                        command: "previous",
                    },
                    DEVICE_LOCK => Action::LockDevice(device_id),
                    DEVICE_NOTIFY => Action::SendNotification(device_id),
                    _ => return,
                }
            } else if (3000..4000).contains(&tag) {
                let index = (tag - 3000) as usize;
                let pairings = shared()
                    .displayed_pairings
                    .lock()
                    .map(|p| p.clone())
                    .unwrap_or_default();
                match pairings.get(index) {
                    Some(device_id) => Action::RejectPairing(device_id.clone()),
                    None => return,
                }
            } else if (2000..3000).contains(&tag) {
                let index = (tag - 2000) as usize;
                let pairings = shared()
                    .displayed_pairings
                    .lock()
                    .map(|p| p.clone())
                    .unwrap_or_default();
                match pairings.get(index) {
                    Some(device_id) => Action::ConfirmPairing(device_id.clone()),
                    None => return,
                }
            } else if (1000..2000).contains(&tag) {
                let index = (tag - 1000) as usize;
                let peers = shared()
                    .displayed_peers
                    .lock()
                    .map(|p| p.clone())
                    .unwrap_or_default();
                match peers.get(index) {
                    Some(device_id) => Action::SendFileTo(device_id.clone()),
                    None => return,
                }
            } else if (0..1000).contains(&tag) {
                let index = tag as usize;
                let peers = shared()
                    .displayed_peers
                    .lock()
                    .map(|p| p.clone())
                    .unwrap_or_default();
                match peers.get(index) {
                    Some(device_id) => Action::CopyTo(device_id.clone()),
                    None => return,
                }
            } else {
                return;
            };

            if let Ok(actions) = shared().actions.lock() {
                if let Some(sender) = actions.as_ref() {
                    let _ = sender.send(action);
                }
            }
        }

        /// The timer asks the menu to catch up with the state.
        #[unsafe(method(coSyncRefresh:))]
        fn co_sync_refresh(&self, _sender: &AnyObject) {
            if quit_requested() {
                if let Some(mtm) = MainThreadMarker::new() {
                    terminate(mtm);
                }
                return;
            }

            rebuild();
        }
    }
);

thread_local! {
    static TARGET: std::cell::RefCell<Option<Retained<MenuTarget>>> =
        const { std::cell::RefCell::new(None) };
}

/// Returns the shared MenuTarget instance, creating it if needed.
///
/// AppKit keeps only an unretained weak reference to a menu item's target,
/// so the object has to be kept alive for the lifetime of the application.
fn shared_target(mtm: MainThreadMarker) -> Retained<MenuTarget> {
    TARGET.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if let Some(target) = borrow.as_ref() {
            target.clone()
        } else {
            let allocated = MenuTarget::alloc(mtm);
            let target: Retained<MenuTarget> = unsafe { msg_send![allocated, init] };
            *borrow = Some(target.clone());
            target
        }
    })
}

/// Builds the menu bar item and installs it.
///
/// # Panics
///
/// Panics when the app is not running on the main thread, which would be a
/// programming error rather than something a user can cause.
#[must_use]
pub fn install(mtm: MainThreadMarker) -> Retained<NSStatusItem> {
    let status_bar = NSStatusBar::systemStatusBar();
    let item = status_bar.statusItemWithLength(NSSquareStatusItemLength);

    if let Some(button) = item.button(mtm) {
        // The status bar shows the application icon, shrunk to fit the menu
        // bar. "NSApplicationIcon" is AppKit's name for the app icon
        // (`NSImageNameApplicationIcon`).
        let image = match NSImage::imageNamed(&NSString::from_str("NSApplicationIcon")) {
            Some(icon) => {
                icon.setSize(NSSize {
                    width: 18.0,
                    height: 18.0,
                });
                // The app icon is coloured; a template image would be
                // flattened to a monochrome silhouette.
                icon.setTemplate(false);
                Some(icon)
            }
            // Without an app icon (for example when run outside a signed
            // bundle) fall back to the symbol that was used before.
            None => NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str("link"),
                None,
            ),
        };
        if let Some(image) = image {
            button.setImage(Some(&image));
        }
    }

    let menu = NSMenu::new(mtm);
    item.setMenu(Some(&menu));

    MENU.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = Some(menu);
        }
    });

    rebuild();

    // The timer keeps the menu in step with the state the node publishes.
    let target = shared_target(mtm);
    unsafe {
        let timer = NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
            0.5,
            &target,
            Sel::register(c"coSyncRefresh:"),
            None,
            true,
        );
        // The timer has to be kept alive; the run loop holds a reference.
        std::mem::forget(timer);
    }

    item
}

/// Rebuilds the menu from the current state.
///
/// Must run on the main thread.
fn rebuild() {
    let mtm = match MainThreadMarker::new() {
        Some(mtm) => mtm,
        None => return,
    };

    let state = current();
    let signature = signature_of(&state);

    {
        let Ok(mut last) = shared().signature.lock() else {
            return;
        };
        if last.as_deref() == Some(signature.as_str())
            && !shared().dirty.swap(false, Ordering::Relaxed)
        {
            return;
        }
        *last = Some(signature);
    }

    let Some(menu) = MENU.with(|slot| slot.try_borrow().ok().and_then(|s| s.clone())) else {
        return;
    };

    menu.removeAllItems();

    if let Ok(mut displayed) = shared().displayed_peers.lock() {
        *displayed = state
            .devices
            .iter()
            .map(|device| device.device_id.clone())
            .collect();
    }
    if let Ok(mut pairings) = shared().displayed_pairings.lock() {
        *pairings = state
            .pending_pairings
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
    }

    let connected = state
        .devices
        .iter()
        .filter(|device| device.connected)
        .count();
    let title = if state.status.is_empty() {
        format!(
            "CoSync · {connected} device{} connected",
            if connected == 1 { "" } else { "s" }
        )
    } else {
        format!("CoSync · {}", state.status)
    };
    menu.addItem(&disabled_item(mtm, &title));

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    if !state.pending_pairings.is_empty() {
        menu.addItem(&disabled_item(mtm, "PAIRING REQUESTS"));
        for (index, (device_id, code)) in state.pending_pairings.iter().enumerate() {
            // Char based: a device id is ASCII today, but a byte slice
            // would panic if that ever changed.
            let short_id: String = device_id.chars().take(8).collect();
            let desc = format!("Pairing with {short_id} · code {code}");
            menu.addItem(&disabled_item(mtm, &desc));
            let accept_title = format!("  Confirm Pairing ({code})");
            menu.addItem(&action_item(mtm, &accept_title, 2000 + index as isize));
            let reject_title = "  Reject Pairing".to_owned();
            menu.addItem(&action_item(mtm, &reject_title, 3000 + index as isize));
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }

    if state.devices.is_empty() {
        menu.addItem(&disabled_item(mtm, "No devices yet"));
    } else {
        menu.addItem(&disabled_item(mtm, "DEVICES"));

        for (index, device) in state.devices.iter().enumerate() {
            let base = DEVICE_TAG_BASE + index as isize * 10;

            let marker = if device.connected {
                "\u{25cf}"
            } else {
                "\u{25cb}"
            };
            let detail = if device.connected {
                "connected"
            } else if device.paired {
                "not connected"
            } else {
                "unpaired"
            };

            let title = format!("{marker} {} ({detail})", device.name);
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(&title),
                    None,
                    &NSString::from_str(""),
                )
            };

            let submenu = NSMenu::new(mtm);

            if device.connected {
                submenu.addItem(&action_item(mtm, "Send Clipboard", base + DEVICE_COPY));
                submenu.addItem(&action_item(mtm, "Send File...", base + DEVICE_FILE));
                submenu.addItem(&action_item(mtm, "Ring Device", base + DEVICE_RING));
                submenu.addItem(&action_item(mtm, "Ping Device", base + DEVICE_PING));
                submenu.addItem(&action_item(mtm, "Play/Pause", base + DEVICE_PLAY_PAUSE));
                submenu.addItem(&action_item(mtm, "Next Track", base + DEVICE_NEXT));
                submenu.addItem(&action_item(mtm, "Previous Track", base + DEVICE_PREVIOUS));

                if let Some((_, label)) = state.media.iter().find(|(id, _)| id == &device.device_id)
                {
                    submenu.addItem(&disabled_item(mtm, &format!("♪ {label}")));
                }
                submenu.addItem(&action_item(mtm, "Lock Device", base + DEVICE_LOCK));
                submenu.addItem(&action_item(
                    mtm,
                    "Send Notification...",
                    base + DEVICE_NOTIFY,
                ));

                if let Some((_, label)) = state
                    .batteries
                    .iter()
                    .find(|(id, _)| id == &device.device_id)
                {
                    submenu.addItem(&disabled_item(mtm, &format!("Battery: {label}")));
                }

                submenu.addItem(&NSMenuItem::separatorItem(mtm));
            }

            submenu.addItem(&action_item(
                mtm,
                "Forget Device (pair again)",
                base + DEVICE_FORGET,
            ));

            item.setSubmenu(Some(&submenu));
            menu.addItem(&item);
        }
    }

    menu.addItem(&NSMenuItem::separatorItem(mtm));

    if let Some(device_id) = ringing() {
        let name = state
            .devices
            .iter()
            .find(|device| device.device_id == device_id)
            .map(|device| device.name.clone())
            .unwrap_or_else(|| device_id.chars().take(8).collect());
        menu.addItem(&action_item(
            mtm,
            &format!("Stop Ringing ({name})"),
            STOP_RING_TAG,
        ));
    }

    menu.addItem(&action_item(mtm, "Show Pairing Code...", PAIR_SHOW_TAG));
    menu.addItem(&action_item(mtm, "Pair with Code...", PAIR_TAG));
    menu.addItem(&action_item(mtm, "Check for Updates...", UPDATE_TAG));
    menu.addItem(&disabled_item(
        mtm,
        &format!("CoSync v{}", env!("CARGO_PKG_VERSION")),
    ));
    menu.addItem(&action_item(mtm, "Quit CoSync", QUIT_TAG));
}

/// A summary of the state, used to notice a change.
fn signature_of(state: &MenuState) -> String {
    let mut signature = state.status.clone();
    for (id, code) in &state.pending_pairings {
        signature.push_str("\npair:");
        signature.push_str(id);
        signature.push(':');
        signature.push_str(code);
    }
    for device in &state.devices {
        signature.push('\n');
        signature.push_str(&device.device_id);
        signature.push('|');
        signature.push_str(&device.name);
        signature.push('|');
        signature.push_str(if device.connected { "up" } else { "down" });
    }
    for (device_id, label) in &state.batteries {
        signature.push('\n');
        signature.push_str(device_id);
        signature.push('@');
        signature.push_str(label);
    }
    for (device_id, label) in &state.media {
        signature.push('\n');
        signature.push_str(device_id);
        signature.push('#');
        signature.push_str(label);
    }
    signature
}

/// A menu item that cannot be clicked.
fn disabled_item(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            None,
            &NSString::from_str(""),
        )
    };
    item.setEnabled(false);
    item
}

/// A menu item that sends an action.
fn action_item(mtm: MainThreadMarker, title: &str, tag: isize) -> Retained<NSMenuItem> {
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(Sel::register(c"coSyncMenuAction:")),
            &NSString::from_str(""),
        )
    };
    item.setTag(tag);

    let target = shared_target(mtm);
    unsafe {
        item.setTarget(Some(&*target));
    }

    item
}

/// Makes the application a menu bar accessory: no Dock icon, no window.
pub fn set_accessory_policy(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
}

/// Asks the application to stop.
///
/// The request comes from the node thread, but AppKit may only be used from
/// the main thread, so the request is remembered and the timer that already
/// refreshes the menu carries it out.
pub fn request_quit() {
    QUIT_REQUESTED.store(true, Ordering::Relaxed);
}

/// Whether the application was asked to stop.
fn quit_requested() -> bool {
    QUIT_REQUESTED.swap(false, Ordering::Relaxed)
}

/// Stops the application.
fn terminate(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    unsafe {
        let _: () = msg_send![&*app, terminate: &*NSString::from_str("")];
    }
}
