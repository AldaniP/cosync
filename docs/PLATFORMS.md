# Platforms and usage

CoSync runs in four shapes:

| Shape | Platform | Entry point |
|---|---|---|
| Menu bar app | macOS 11+ | `CoSync.app` (`cosync-macos`) |
| Tray app | Windows 10/11 x86_64 | `cosync-windows.exe` |
| Phone app | Android 8.0+ (arm64-v8a) | `cosync-release.apk` |
| Headless node | macOS, Linux, Windows | `cosync` (`cosync-daemon`) |

All of them speak the same protocol and can pair with each other.

## Installing

### macOS

1. Download `cosync-macos.zip` from
   [GitHub Releases](https://github.com/AldaniP/cosync/releases).
2. Unpack it and drag `CoSync.app` into `/Applications`.
3. The app is ad-hoc signed, not notarised. On first launch macOS may refuse
   it: right click → **Open**, or run
   `xattr -dr com.apple.quarantine /Applications/CoSync.app`.
4. CoSync appears in the menu bar, not in the Dock (`LSUIElement`).

The release bundle is built for Intel (x86_64). Building from source on
Apple Silicon produces a native arm64 binary.

### Android

1. Download `cosync-release.apk` from the same release page.
2. Open it and allow installing from your file manager when Android asks.
3. Start the app. A persistent notification keeps the sync service alive.

The APK is built for arm64-v8a only. It runs on essentially every phone made
since 2018; emulators with another ABI cannot install it.

### Windows

1. Download `cosync-windows.exe` from the release page.
2. Run it. It lives in the notification area (tray) and has no main window.
3. Right-click or left-click the tray icon to open the menu.

The Windows build needs the Microsoft Visual C++ runtime, which is already
present on up-to-date Windows 10/11 installations.

### From source

See [`BUILDING.md`](BUILDING.md). The Android app is normally built in CI.

## First run and pairing

1. Open the app on both devices (or start `cosync run` on one of them).
2. On one device choose **Show Pairing Code** / **Pair with Code**, or use the
   code prompt in the other app.
3. Enter the same 16-character code on the other device.
4. Both screens show the same six-digit code. Compare them and confirm.

The devices do not have to be on the same network: the rendezvous goes through
the relay, and the code is the only thing carried between them. After
confirmation, each device pins the other's keys, and every later connection
is automatic, on LAN or WAN.

**Forget a device** from the macOS device submenu, the Windows device
submenu, the Android device list, or `cosync trust remove <DEVICE_ID>`. It
has to pair again afterwards.

## Features

### Clipboard

Copy on either device and it appears on the other. Plain text only. A short
anti-loop guard keeps a received value from being sent straight back.

On Android the clipboard is also sent from the Quick Settings tile and from
the app's **Send clipboard** button. The macOS and Windows device submenus
have **Send Clipboard**.

### Share

Send files, text or URLs:

* macOS: device submenu → **Send File...**, **Send Text...**, **Send URL...**.
* Windows: device submenu → **Send File...**, **Send Text...**, **Send URL...**.
* Android: the share box in the app, the system share sheet
  (`ACTION_SEND`), or the file picker.
* Headless: `cosync send <DEVICE> <FILE>` on Unix while `cosync run` is active.

Files are streamed in chunks over the existing session, flow-controlled, and
verified with SHA-256 before they are moved into place. Incoming files land in
`Downloads/cosystem` on all platforms. Received text and URLs are copied to
the Windows clipboard and shown as a tray notification.

### Notifications

Android notifications are mirrored to the Mac. Enable **Notification
access** for CoSync in Android settings when you first want mirroring; the
Android system setting is the authority, the app cannot grant it itself. The
Mac can also post a notification to Android, and a reply typed on the phone
comes back to the Mac. On Windows, mirrored notifications and pings appear as
tray balloon notifications; the Windows tray app does not post notifications
to other devices yet.

### Media control

The menu shows what plays on the other device and offers play/pause, next and
previous. Browser players are detected through the system media session. On
macOS, controlling a player that does not expose a media session may need the
Accessibility permission.

### Remote input

The Android app turns the phone into a touchpad and keyboard for the Mac:
pointer moves, clicks, scrolling and typed text. The Mac injects the events
with CoreGraphics, which requires **Accessibility** (System Settings →
Privacy & Security → Accessibility). Without it macOS silently drops the
events, so the app asks once.

### Battery, ping, ring, lock

* **Battery** – the phone reports its charge every minute; the Mac shows it in
  the device submenu.
* **Ping** – a visible ping on the other device.
* **Ring** – makes the phone ring; stop it from the phone notification or from
  the Mac.
* **Lock** – locks the phone from the Mac. Android needs the CoSync device
  administrator for this; it is offered the first time a lock is requested.
  A Mac that receives a lock request only shows a notification.

## Where CoSync keeps its data

| Item | macOS | Windows | Android | Linux |
|---|---|---|---|---|
| Identity and trust store | `~/Library/Application Support/cosync` | `%LOCALAPPDATA%\cosync` | app-private storage | `~/.local/share/cosync` |
| Received files | `~/Downloads/cosystem` | `%USERPROFILE%\Downloads\cosystem` | `Downloads/cosystem` | `~/Downloads/cosystem` |

`COSYNC_DATA_DIR` and `COSYNC_DOWNLOAD_DIR` override the locations. The
identity file is `identity.key` (mode `0600` on Unix; under the user's
profile ACL on Windows), the pins live in `trust.store`, and the Windows tray
app writes its log to `CoSync.log` in the data directory.

To reset a device completely, quit CoSync and delete the data directory. You
lose the identity and all pairings; other devices will see a new device.

## Updates

* **macOS** – **Check for Updates...** in the menu downloads the latest release,
  verifies its SHA-256, replaces the app bundle and relaunches.
* **Android** – the app can check for a new APK, download it and hand it to the
  system installer (the `REQUEST_INSTALL_PACKAGES` permission). Android asks
  for confirmation, and may ask you to allow installs from this app once.
* **Windows** – no in-app updater yet; quit the tray app, replace the `.exe`
  with the new release and start it again. The identity and pairings in
  `%LOCALAPPDATA%\cosync` are kept.

The macOS and Android updaters read GitHub Releases: the Android one targets
`AldaniP/cosync`, the macOS one uses the repository in `Cargo.toml`
(`COSYNC_UPDATE_REPO` overrides it for testing).

Updates only install over the old app when the signing key is unchanged. For
Android that means the release key must stay the same forever; see
[`RELEASING.md`](RELEASING.md#android-signing).

## Troubleshooting

**The devices do not find each other on the LAN.** Some networks (guest Wi-Fi,
hotels, corporate VLANs) isolate clients from each other. CoSync falls back to
the relay automatically; if the relay is blocked too, pair while both devices
are on the same LAN.

**Pairing works but transfers stall.** Check that outbound TLS on port 8883 is
allowed when you are not on the same LAN. On the LAN, check the macOS firewall
prompt (or Windows Defender Firewall) for incoming connections.

**The pairing code does not match.** Do not confirm. One of the devices is not
the one you think it is, or something is intercepting the exchange. Reject and
try again.

**Remote input or media keys do nothing on macOS.** Grant Accessibility.

**No notifications arrive on the Mac.** Enable notification access for CoSync
on Android and allow CoSync notifications on macOS.

**A demo or a second instance behaves strangely.** Quit the menu bar app
first: two CoSync instances on one machine share the discovery port and the
data directory unless `COSYNC_DATA_DIR` is set.

**Android update refuses to install.** It was signed with a different key.
Uninstall the old app once, or install an APK signed with the same key.

## Privacy

CoSync has no backend and no account. On the WAN path, the public MQTT broker
can observe the timing and size of traffic and the blinded topic names, which
rotate hourly. It cannot read content or identify the devices. On a LAN, the
devices talk directly.

The macOS updater and Android updater contact GitHub Releases over HTTPS.
