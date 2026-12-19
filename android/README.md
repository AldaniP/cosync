# CoSync for Android

A thin Kotlin shell around `libcosync_core.so`. The protocol, cryptography,
transports and plugins are all in the Rust core; the Kotlin side owns the
Android lifecycle (foreground service, notifications, clipboard, share
intents, media sessions, device admin) and talks to the core through JNI.

## Requirements

| Tool | Version |
|---|---|
| Android SDK | 34 (compile/target), minSdk 26 |
| Android NDK | r27c |
| Gradle | 8.7 |
| Java | 17 |
| ABI | arm64-v8a only |

## Building

The Rust library has to exist first, in `app/src/main/jniLibs/arm64-v8a/`:

```sh
# from the repository root
rustup target add aarch64-linux-android
cargo install cargo-ndk --locked
mkdir -p android/app/src/main/jniLibs
cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs \
  build --release -p cosync-core --features jni

# then the Kotlin side
cd android
gradle assembleRelease \
  -PcosyncVersionCode=309 -PcosyncVersionName=0.3.9
```

The APK lands in `app/build/outputs/apk/release/`. Release signing comes from
`COSYNC_KEYSTORE_PATH`, `COSYNC_KEYSTORE_PASSWORD`, `COSYNC_KEY_ALIAS` and
`COSYNC_KEY_PASSWORD`; without them the build falls back to the debug key.

CI does all of this on every push (`.github/workflows/ci.yml`), which is the
supported way to build the APK on a small machine.

## Components

| Class | Android component | Role |
|---|---|---|
| `CoSyncService` | Foreground service (`connectedDevice`) | Owns the native node, clipboard polling, ring, media sessions |
| `CoSyncNotificationListener` | Notification listener | Mirrors notifications, sends replies, feeds media sessions |
| `ClipboardTileService` | Quick Settings tile | Sends the clipboard with one tap |
| `ShareReceiverActivity` | `ACTION_SEND` activity | Receives shared text, URLs and files |
| `MainActivity` | Launcher activity | Devices, pairing, touchpad, share box, updates |
| `CoSyncDeviceAdmin` | Device administrator receiver | Allows a paired device to lock the screen |
| `CoSyncStatus` | In-process state holder | What the UI and service share |
| `CoSyncNative` | JNI declarations | One `external fun` per Rust entry point |
| `UpdateManager` | Helper object | Checks GitHub Releases, downloads and installs APK updates |

## Permissions

Declared in `AndroidManifest.xml` and requested at runtime where possible:

* `INTERNET`, `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`,
  `CHANGE_WIFI_MULTICAST_STATE` – LAN discovery and the relay.
* `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_CONNECTED_DEVICE`,
  `POST_NOTIFICATIONS` – keeping the node alive.
* `REQUEST_INSTALL_PACKAGES` – in-app updates.
* `WRITE_EXTERNAL_STORAGE` (maxSdkVersion 28) – saving to Downloads on
  Android 9 and older; newer versions use `MediaStore`.

Notification access and device administrator are Android settings the user
enables, not runtime permissions the app can grant itself.

## JNI surface

`CoSyncNative` mirrors `engine/cosync-core/src/ffi/mod.rs`:

`nativeInit`, `nativeGetDeviceId`, `nativePollEvent`, pairing
(`nativeGeneratePairCode`, `nativeStartPairing`, `nativeConfirmPairingCode`,
`nativeConfirmPairing`, `nativeRejectPairing`, `nativeForgetDevice`),
clipboard and sharing (`nativeSendClipboard`, `nativeSendFile`,
`nativeSendText`, `nativeGetClipboardText`), notifications
(`nativePostNotification`, `nativeDismissNotification`,
`nativeSendNotificationReply`), media (`nativeSendMediaInfo`,
`nativeSendMediaCommand`), input (`nativeSendInputMove`,
`nativeSendInputClick`, `nativeSendInputScroll`, `nativeSendInputText`),
`nativeSendBattery`, `nativeSendPing` and `nativeShutdown`.

Events travel back as `|`-delimited strings from `nativePollEvent`; the format
is documented in `CoSyncNative.kt`. Fields that can contain `|` (notification
ids, titles, text, device names) are hex encoded.

## Storage

The service sets `COSYNC_DATA_DIR` to the app's private files directory before
the core starts. Received files are copied into the public
`Downloads/cosystem` folder through `MediaStore`.

## House rules

* Do not reimplement protocol logic in Kotlin. Add it to `cosync-core` and
  expose it through `ffi/mod.rs`.
* Keep the shell thin: lifecycle, permissions and UI only.
* Every native method needs a matching declaration and a safe fallback when
  the library returns an error.

See [`../docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md) and
[`../proto/SPEC.md`](../proto/SPEC.md).
