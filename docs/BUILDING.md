# Building and testing

## Requirements

| Tool | Version | Needed for |
|---|---|---|
| Rust (stable) | 1.85 or newer | Everything |
| Cargo | bundled with Rust | Everything |
| Xcode command line tools | current | `codesign`, `ditto`, `PlistBuddy` on macOS |
| Visual Studio Build Tools | 2022, C++ workload | MSVC linker for the Windows tray app and Windows tests |
| Android SDK + NDK | SDK 34, NDK r27c, Java 17, Gradle 8.7 | The APK; CI only on small machines |

`rust-toolchain.toml` pins the stable channel with the minimal profile plus
`rustfmt` and `clippy`, so `rustup` installs exactly what the project needs.

## Disk budget

The development machine for this project has very little free disk, so the
build is frugal by design:

* `.cargo/config.toml` disables incremental compilation.
* The root `Cargo.toml` sets `debug = 0`, size-optimised dependencies and
  `lto` in release.
* `make fetch` fetches dependencies **for the target configured in
  `.cargo/config.toml`**. A plain `cargo fetch` downloads crates for other
  platforms too.

Keep `target/` under a few hundred megabytes, and do not build Android locally
unless you have gigabytes to spare. `make sizes` reports the current binary
size, build cache size and free disk.

## Common commands

```sh
make fetch        # host-only dependency download
make build        # debug build of the workspace
make release      # optimised build
make test         # cargo test --workspace
make lint         # clippy --workspace --all-targets -- -D warnings
make fmt          # format
make fmt-check    # check formatting
make check        # fmt-check + lint + test (what CI runs)
make package-macos# CoSync.app bundle with ad-hoc signing
make download-apk # fetch the latest Android APK from a CI run
make sizes        # binary sizes, build cache and free disk
make clean        # remove target/
```

`make help` prints the same list with one-line descriptions.

## Cargo features

`cosync-core` has one feature:

| Feature | Effect |
|---|---|
| `jni` (off by default) | Builds the JNI bridge and the `cdylib` consumed by Android |

The crate always produces `lib` and `cdylib`; on a normal desktop build the
JNI module is simply not compiled.

```sh
cargo build -p cosync-core --features jni   # only for Android
```

## Android APK

The APK is arm64-v8a, minSdk 26, targetSdk 34. Building it needs the Android
SDK, the NDK (about 1.3 GB) and Gradle, which is why the project builds it in CI
instead of on the development machine. The CI steps are the reference:

```sh
# 1. Rust side: libcosync_core.so for arm64-v8a
rustup target add aarch64-linux-android
cargo install cargo-ndk --locked
mkdir -p android/app/src/main/jniLibs
cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs \
  build --release -p cosync-core --features jni

# 2. Kotlin side
cd android
gradle assembleRelease \
  -PcosyncVersionCode=309 -PcosyncVersionName=0.3.9
```

Signing is taken from the environment; see
[`RELEASING.md`](RELEASING.md#android-signing). Without a release key the APK
is signed with the debug key: fine for testing, but it cannot replace an
installed release.

## macOS app bundle

```sh
make package-macos
open target/bundle/CoSync.app
```

`scripts/package-macos.sh` builds `cosync-macos` in release mode, assembles
`CoSync.app` (binary, `Info.plist`, icon), stamps the workspace version into
the plist and applies an ad-hoc signature with `entitlements.plist`. Because
the app is ad-hoc signed, Gatekeeper may refuse the first launch after a
download: right-click the app and choose **Open**, or remove the quarantine
attribute yourself.

The icon is generated from `scripts/make-icons.py` into
`macos/Resources/AppIcon.icns`; the bundle script only copies it.

## Windows executable

On Windows with the Visual Studio C++ Build Tools installed:

```powershell
cargo build -p cosync-windows --release
.\target\release\cosync-windows.exe
```

The result is a single `cosync-windows.exe` in the notification area. The
crate builds as a stub on other platforms, so the workspace still compiles
everywhere. CI runs the workspace tests on `windows-latest` and publishes
`cosync-windows.exe` with tagged releases.

## Demos

The demos run two real nodes on one machine and print what happens. Quit the
CoSync menu bar app first: it joins the same session and takes part in the
exchange.

| Command | What it proves |
|---|---|
| `make demo` | Two nodes discover each other on the LAN, pair, and pass a clipboard value in both directions |
| `make wan-demo` | The same pair, restarted with the local network off, still talks through the relay |
| `make share-demo` | A file transfer completes and the SHA-256 matches |
| `make pair-demo` | Two devices that never met pair over the relay with a shared code |
| `make management-demo` | Received files land in `~/Downloads/cosystem`; a forgotten device has to pair again |
| `make restart-demo` | A relay link recovers when one side restarts |
| `sh scripts/relay-file-demo.sh` | Pair over the relay, then send a file with no shared network |

The scripts are plain POSIX shell and are also a good starting point for a
bug report: each one prints the commands it runs and the output it checks.

## Troubleshooting

**The build is slow or the disk is full.** Check `make sizes`. Remove stale
builds with `cargo clean -p <crate>` rather than deleting `target/` wholesale,
and make sure incremental compilation is still off in `.cargo/config.toml`.

**`cargo fetch` downloaded gigabytes.** It fetched every target. Use
`make fetch` (or `cargo fetch --target <your-host-triple>`).

**Clippy fails in CI but not locally.** The workspace denies warnings:
`cargo clippy --workspace --all-targets -- -D warnings` is the exact command.

**The demo cannot pair because another device answers.** Quit the CoSync menu
bar app; both it and the demo nodes listen on the same discovery port.

**Android build fails on this machine.** It is not supposed to run here. Push
a branch and let CI build it, or run it on a machine with the SDK and NDK
installed.

**The macOS app will not launch after download.** It is ad-hoc signed. Right
click → **Open**, or `xattr -dr com.apple.quarantine /Applications/CoSync.app`.

**Media keys or remote input do nothing.** Grant the app **Accessibility** in
System Settings → Privacy & Security → Accessibility. The app asks the first
time it needs it.
