# Windows

`cosync-windows` is the native Windows tray app. It lives in the
notification area (no main window) and exposes pairing, clipboard sync, file,
text and URL sharing, ping, and local balloon notifications for incoming
events.

It is a thin shell over `engine/cosync-core`, built directly on Win32 through
`windows-sys`: the tray icon and popup menu, the system clipboard, native
dialogs and the file picker are all plain Win32 calls. There is no Tauri,
Electron, WebView or heavy UI toolkit.

## Build

Requirements: Rust stable and the Visual Studio C++ Build Tools (MSVC
linker). From the repository root:

```powershell
cargo build -p cosync-windows
cargo test -p cosync-windows
```

The binary is `target\debug\cosync-windows.exe` (or `target\release\`).

## Usage

Launch `cosync-windows.exe`. It writes its identity, trust store and log to
`%LOCALAPPDATA%\cosync` (`COSYNC_DATA_DIR` overrides the directory). Received
files land in `%USERPROFILE%\Downloads\cosystem`.

Open the tray menu to:

- **Show pairing code** / **Pair with code...** - pair with another CoSync
  device over the relay using the 16-character code and six-digit SAS.
- Confirm or reject incoming pairing requests.
- Per paired device: **Send Clipboard**, **Send File...**, **Send Text...**,
  **Send URL...**, **Send Ping**, **Forget Device**.
- **Exit CoSync**.

Incoming clipboard values are written to the Windows clipboard, incoming
files to the downloads folder, and incoming notifications, pings, share
events and pairing requests appear as tray balloon notifications. The log is
at `%LOCALAPPDATA%\cosync\CoSync.log`; set `COSYNC_LOG=debug` for more detail.

## Planned: normal application window (not implemented yet)

The app is currently tray-only. A normal native Win32 window should be added
later while keeping the tray icon and the existing hidden message window:

- Use `windows-sys` directly (no Tauri, Electron, WebView or GUI toolkit).
- Open the window from a tray menu item ("Open CoSync") and/or by
  double-clicking the tray icon.
- Show the device list with connection status, pairing controls (show code,
  pair with code, confirm/reject pending requests) and the send actions
  (clipboard, file, text, URL, ping, forget).
- Keep balloon notifications for background events.
- Create and run the window on the UI thread next to the existing tray message
  loop, and drive the node through the existing `Action` channel / shared UI
  state. Modal dialogs must still go through `tray::on_ui`.

## Layout

```
windows/
  AGENTS.md             # local contracts
  README.md
  cosync-windows/
    Cargo.toml
    src/main.rs         # tray thread + node thread, actions and events
    src/tray.rs         # tray icon, popup menu, notifications, UI queue
    src/clipboard.rs    # Win32 clipboard for the clipboard plugin
    src/dialogs.rs      # input/confirm dialogs and file picker
    src/pairing.rs      # pairing over the relay
    src/state.rs        # Action enum
    src/winutil.rs      # UTF-16 helpers
```

Guidelines: keep the shell thin; protocol, crypto, transports, pairing and
plugins belong in `engine/cosync-core`. iOS support will arrive as a separate
shell; do not change the wire format without updating `proto/SPEC.md` and the
golden vectors.
