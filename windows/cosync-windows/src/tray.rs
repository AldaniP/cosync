//! The Win32 tray icon, its popup menu, and the UI thread task queue.
//!
//! The node runs on a background thread with its own Tokio runtime. Anything
//! that must touch Win32 UI synchronously (dialogs, the file picker) is posted
//! to the UI thread through [`on_ui`], which runs the closure inside the
//! message loop below.

use std::collections::VecDeque;
use std::ptr;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use cosync_core::node::DeviceEntry;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadCursorW, LoadIconW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, UnregisterClassW, HMENU, IDC_ARROW, IDI_APPLICATION, MF_GRAYED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSEXW,
};

use super::state::Action;
use super::winutil::{copy_wide, wide};

/// Identifier of the single tray icon owned by the process.
const TRAY_ID: u32 = 1;
/// Callback message sent by the shell for clicks on the tray icon.
const WM_APP_TRAY: u32 = WM_APP + 1;
/// Message used to wake the UI thread so it drains the task queue.
const WM_APP_TASK: u32 = WM_APP + 2;

type UiTask = Box<dyn FnOnce() + Send + 'static>;

/// What a menu entry does when clicked.
enum Entry {
    Action(Action),
    Quit,
}

struct Ui {
    hwnd: AtomicIsize,
    tasks: Mutex<VecDeque<UiTask>>,
    devices: Mutex<Vec<DeviceEntry>>,
    pending: Mutex<Vec<(String, String)>>,
    status: Mutex<String>,
    actions: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Action>>>,
    notifications: Mutex<()>,
}

static UI: OnceLock<Ui> = OnceLock::new();
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn ui() -> &'static Ui {
    UI.get_or_init(|| Ui {
        hwnd: AtomicIsize::new(0),
        tasks: Mutex::new(VecDeque::new()),
        devices: Mutex::new(Vec::new()),
        pending: Mutex::new(Vec::new()),
        status: Mutex::new(String::new()),
        actions: Mutex::new(None),
        notifications: Mutex::new(()),
    })
}

fn current_hwnd() -> HWND {
    ui().hwnd.load(Ordering::Relaxed) as HWND
}

/// The hidden window that owns the tray icon and dialogs.
pub fn owner() -> HWND {
    current_hwnd()
}

/// Runs the tray on the current (main) thread until the user exits.
///
/// The tray icon is installed before the message loop starts, so the node
/// thread can already post notifications while it is starting up.
pub fn run(actions: tokio::sync::mpsc::UnboundedSender<Action>) -> anyhow::Result<()> {
    let ui = ui();
    if let Ok(mut slot) = ui.actions.lock() {
        *slot = Some(actions);
    }

    // SAFETY: Win32 registration calls are made on the main thread; every
    // string lives until the call returns.
    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    let class_name = wide("CoSyncTrayWindow");
    let window_title = wide("CoSync");

    let icon = unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION) };
    let cursor = unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) };
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: icon,
        hCursor: cursor,
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: icon,
    };

    // SAFETY: registering a window class is safe from the thread that will
    // create the window.
    let registered = unsafe { RegisterClassExW(&class) };
    if registered == 0 {
        anyhow::bail!("could not register the tray window class");
    }

    // SAFETY: the class is registered and all pointers are valid for the call.
    // The window is never shown; it only receives tray and task messages.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        // SAFETY: unregistering the class registered above.
        unsafe { UnregisterClassW(class_name.as_ptr(), instance) };
        anyhow::bail!("could not create the tray window");
    }
    ui.hwnd.store(hwnd as isize, Ordering::Relaxed);

    // SAFETY: pure registration call; the string lives for the call.
    let taskbar_created = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
    TASKBAR_CREATED.store(taskbar_created, Ordering::Relaxed);

    // SAFETY: the window is valid on this thread.
    unsafe { add_icon(hwnd) };

    let mut message: MSG = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: a standard Win32 message loop on the thread that owns the
        // window. GetMessage returns 0 on WM_QUIT and -1 on error.
        let result = unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) };
        if result <= 0 {
            break;
        }
        // SAFETY: `message` was filled in by GetMessageW above.
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    // SAFETY: cleanup on the UI thread after the loop has ended.
    unsafe {
        remove_icon(hwnd);
        UnregisterClassW(class_name.as_ptr(), instance);
    }
    ui.hwnd.store(0, Ordering::Relaxed);
    Ok(())
}

/// Releases the action channel so the node thread can finish, and drops any
/// pending UI work.
pub fn shutdown() {
    let ui = ui();
    if let Ok(mut sender) = ui.actions.lock() {
        sender.take();
    }
    if let Ok(mut queue) = ui.tasks.lock() {
        queue.clear();
    }
}

/// Replaces the device list and pending pairing requests the menu shows.
pub fn set_devices(devices: Vec<DeviceEntry>, pending: Vec<(String, String)>) {
    let ui = ui();
    if let Ok(mut slot) = ui.devices.lock() {
        *slot = devices;
    }
    if let Ok(mut slot) = ui.pending.lock() {
        *slot = pending;
    }
}

/// Shows or clears the status line at the top of the menu (pairing code).
pub fn set_status(status: impl Into<String>) {
    if let Ok(mut slot) = ui().status.lock() {
        *slot = status.into();
    }
}

/// Shows a balloon notification on the tray icon.
///
/// This uses the built-in shell notification area, so it needs no WinRT
/// dependency and works on every supported Windows version.
pub fn notify(title: &str, body: &str) {
    let window = current_hwnd();
    if window.is_null() {
        return;
    }

    let ui = ui();
    let Ok(_guard) = ui.notifications.lock() else {
        return;
    };

    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = window;
    data.uID = TRAY_ID;
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_INFO;
    copy_wide(&mut data.szInfoTitle, title);
    copy_wide(&mut data.szInfo, body);

    // SAFETY: `data` is a fully initialised NOTIFYICONDATAW for the icon we added.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// Runs `work` on the UI thread and waits for its result.
///
/// Returns `None` before the UI thread is ready, after it has stopped, or if
/// the message could not be posted. Must not be called from the UI thread
/// itself, because it blocks waiting for that thread to run the closure.
pub fn on_ui<T, F>(work: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let ui = ui();
    let window = current_hwnd();
    if window.is_null() {
        return None;
    }

    let (sender, receiver) = std::sync::mpsc::sync_channel::<T>(1);
    let task: UiTask = Box::new(move || {
        let _ = sender.send(work());
    });

    if let Ok(mut queue) = ui.tasks.lock() {
        queue.push_back(task);
    } else {
        return None;
    }

    // SAFETY: posting a message to a window is thread-safe.
    let posted = unsafe { PostMessageW(window, WM_APP_TASK, 0, 0) };
    if posted == 0 {
        return None;
    }
    receiver.recv().ok()
}

fn run_tasks() {
    let mut batch: VecDeque<UiTask> = VecDeque::new();
    if let Ok(mut queue) = ui().tasks.lock() {
        std::mem::swap(&mut *queue, &mut batch);
    }
    while let Some(task) = batch.pop_front() {
        task();
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_APP_TRAY => {
            // Without NOTIFYICON_VERSION_4 the low word of lparam is the mouse
            // message. Left click opens the menu too: it is the only window
            // the app has.
            let event = (lparam as u32) & 0xFFFF;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP || event == WM_CONTEXTMENU {
                unsafe { show_menu(hwnd) };
            }
            0
        }
        WM_APP_TASK => {
            run_tasks();
            0
        }
        WM_CLOSE => {
            // SAFETY: the window belongs to this thread.
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            // SAFETY: the icon was added by this process.
            unsafe { remove_icon(hwnd) };
            // SAFETY: ends the message loop in `run`.
            unsafe { PostQuitMessage(0) };
            0
        }
        other => {
            let taskbar = TASKBAR_CREATED.load(Ordering::Relaxed);
            if taskbar != 0 && other == taskbar {
                // Explorer restarted and dropped every tray icon: add ours back.
                unsafe { add_icon(hwnd) };
                0
            } else {
                // SAFETY: default processing for every message we do not handle.
                unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
            }
        }
    }
}

/// Builds and shows the popup menu, then dispatches the chosen entry.
unsafe fn show_menu(hwnd: HWND) {
    let ui = ui();
    let devices = ui.devices.lock().map(|d| d.clone()).unwrap_or_default();
    let pending = ui.pending.lock().map(|p| p.clone()).unwrap_or_default();
    let status = ui.status.lock().map(|s| s.clone()).unwrap_or_default();

    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    // Command ids are 1-based indexes into `entries`; zero means "dismissed".
    let mut entries: Vec<Entry> = Vec::new();

    let header = if status.is_empty() {
        "CoSync - running".to_owned()
    } else {
        format!("CoSync - {status}")
    };
    add_disabled(menu, &header);
    add_separator(menu);
    add_action(
        menu,
        &mut entries,
        "Pair with code...",
        Entry::Action(Action::PairWithCode),
    );
    add_action(
        menu,
        &mut entries,
        "Show pairing code",
        Entry::Action(Action::ShowPairingCode),
    );

    if !pending.is_empty() {
        add_separator(menu);
        add_disabled(menu, "Pairing requests");
        for (device_id, code) in &pending {
            add_action(
                menu,
                &mut entries,
                &format!("Confirm {device_id} (code {code})"),
                Entry::Action(Action::ConfirmPairing(device_id.clone())),
            );
            add_action(
                menu,
                &mut entries,
                &format!("Reject {device_id}"),
                Entry::Action(Action::RejectPairing(device_id.clone())),
            );
        }
    }

    add_separator(menu);
    if devices.is_empty() {
        add_disabled(menu, "No paired devices yet");
    } else {
        for device in &devices {
            let state = if device.connected {
                "connected"
            } else {
                "offline"
            };
            let label = format!("{} - {state}", device.name);
            let submenu = CreatePopupMenu();
            if submenu.is_null() {
                continue;
            }
            let id = &device.device_id;
            add_action(
                submenu,
                &mut entries,
                "Send Clipboard",
                Entry::Action(Action::SendClipboard(id.clone())),
            );
            add_action(
                submenu,
                &mut entries,
                "Send File...",
                Entry::Action(Action::SendFile(id.clone())),
            );
            add_action(
                submenu,
                &mut entries,
                "Send Text...",
                Entry::Action(Action::SendText(id.clone())),
            );
            add_action(
                submenu,
                &mut entries,
                "Send URL...",
                Entry::Action(Action::SendUrl(id.clone())),
            );
            add_action(
                submenu,
                &mut entries,
                "Send Ping",
                Entry::Action(Action::SendPing(id.clone())),
            );
            add_separator(submenu);
            add_action(
                submenu,
                &mut entries,
                "Forget Device",
                Entry::Action(Action::ForgetDevice(id.clone())),
            );

            let label_w = wide(&label);
            AppendMenuW(menu, MF_POPUP, submenu as usize, label_w.as_ptr());
        }
    }

    add_separator(menu);
    add_action(menu, &mut entries, "Exit CoSync", Entry::Quit);

    let mut point = POINT { x: 0, y: 0 };
    GetCursorPos(&mut point);
    // The foreground call is what makes the menu close when the user clicks
    // somewhere else; the WM_NULL post afterwards is the documented workaround
    // for a menu that stays visible after the click.
    SetForegroundWindow(hwnd);
    let command = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
        point.x,
        point.y,
        0,
        hwnd,
        ptr::null(),
    ) as u32;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);

    if command == 0 {
        return;
    }
    let Some(entry) = entries.get((command - 1) as usize) else {
        return;
    };
    match entry {
        Entry::Action(action) => {
            let sender = ui
                .actions
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().cloned());
            if let Some(sender) = sender {
                let _ = sender.send(action.clone());
            }
        }
        Entry::Quit => {
            DestroyWindow(hwnd);
        }
    }
}

unsafe fn add_disabled(menu: HMENU, label: &str) {
    let label_w = wide(label);
    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, label_w.as_ptr());
}

unsafe fn add_separator(menu: HMENU) {
    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
}

unsafe fn add_action(menu: HMENU, entries: &mut Vec<Entry>, label: &str, entry: Entry) {
    entries.push(entry);
    let id = entries.len();
    let label_w = wide(label);
    AppendMenuW(menu, MF_STRING, id, label_w.as_ptr());
}

unsafe fn add_icon(hwnd: HWND) {
    let mut data: NOTIFYICONDATAW = std::mem::zeroed();
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ID;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_APP_TRAY;
    data.hIcon = LoadIconW(ptr::null_mut(), IDI_APPLICATION);
    copy_wide(&mut data.szTip, "CoSync");

    if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
        tracing::warn!("could not add the tray icon");
    }
}

unsafe fn remove_icon(hwnd: HWND) {
    let mut data: NOTIFYICONDATAW = std::mem::zeroed();
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = TRAY_ID;
    Shell_NotifyIconW(NIM_DELETE, &data);
}
