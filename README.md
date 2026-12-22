# CoSync

Cross-network device sync for macOS, Android and Windows: **clipboard**,
**file and text sharing**, **notifications**, **media control** and **remote
input**.

```
macOS (menu bar)  <----  E2E encrypted session  ---->  Android (Kotlin shell)
Windows (tray)    <----         via LAN TCP or WAN relay        (and iOS soon)
```

CoSync keeps working when the two devices are not on the same network. It
prefers a direct TCP link on the local network and falls back to a public MQTT
relay, without ever letting the relay read the traffic.

## Features

| Feature | Direction | What it does |
|---|---|---|
| Clipboard | both ways | Plain-text clipboard sync with anti-loop guards |
| Share | both ways | Files (chunked, SHA-256 verified), text snippets and URLs |
| Notifications | Android → macOS; Mac → Android | Mirror Android notifications on the Mac; post from the Mac and reply from the phone |
| Media control | both ways | See what plays on the other device and play/pause/skip |
| Remote input | phone → Mac | Use the phone as a touchpad and keyboard for the Mac |
| Battery | phone → Mac | The phone reports its charge every minute |
| Ping | both ways | Send a visible ping to the other device |
| Find my phone | Mac → phone | Ring the phone; either side can stop it |
| Lock | Mac → phone | Lock the phone (it needs device admin); the Mac is only notified |

Received files land in `Downloads/cosystem` on both platforms.

Platforms: macOS 11+ (menu bar app), Android 8.0+ arm64-v8a (Kotlin shell),
Windows 10/11 x86_64 (native Win32 tray app), and a headless `cosync` daemon
that runs on macOS, Linux and Windows.

The 0.3.x line implements every feature in the table; the wire protocol is
version 1. See [`CHANGELOG.md`](CHANGELOG.md) for the release history.

## How it works

* **Rust core, no web view.** `cosync-core` holds the protocol,
  cryptography, transports and plugins. The macOS app is a native menu bar
  process drawn with AppKit; the Windows app is a native tray app built
  directly on Win32; the Android app is a thin Kotlin shell around the same
  core compiled as a `cdylib` and called over JNI. There is no Electron,
  Tauri, Node.js or WebView anywhere.
* **LAN first, never LAN only.** Peers find each other by UDP broadcast on
  port `17416` (plus a last-known-address cache), then talk over direct TCP.
  When the local network is gone, the same session continues over the relay.
* **End-to-end encrypted.** Every session is mutually authenticated
  (Ed25519 + X25519) and sealed with ChaCha20-Poly1305. The relay only sees
  sealed frames on a blinded, hourly-rotating topic.
* **No server to operate.** The WAN path uses public MQTT brokers for routing
  only; there is no CoSync backend to deploy or maintain.
* **Pair once, trust forever.** Devices are verified once with a six-digit
  code and their keys are pinned. Later connections, on LAN or WAN, are
  automatic.

The full design is in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md); the wire
format is normative in [`proto/SPEC.md`](proto/SPEC.md).

## Getting started

### Prebuilt releases

Download the latest release from
[GitHub Releases](https://github.com/AldaniP/cosync/releases):

* **macOS** - `cosync-macos.zip`, unpack it and move `CoSync.app` to
  `/Applications`. The app is ad-hoc signed, so the first launch may need
  *right click → Open*.
* **Android** - `cosync-release.apk` (arm64-v8a, Android 8.0+). Allow
  installing apps from your file manager when asked.
* **Windows** - `cosync-windows.exe` (x86_64). Run it; it lives in the
  notification area with no main window.

Pair the two devices with the code shown by either app, then use them.

### From source

```sh
make fetch      # dependencies for the host only (keeps the cache small)
make release    # optimised binaries
make check      # fmt + clippy + tests, exactly what CI runs
```

The Android APK is built in CI, because the SDK and NDK do not fit on a small
development machine. See [`docs/BUILDING.md`](docs/BUILDING.md) for the full
instructions, including the macOS bundle and release signing.

### Headless

```sh
cargo run -p cosync-daemon -- run --name my-mac
cargo run -p cosync-daemon -- --help
```

## Documentation

| Document | What it covers |
|---|---|
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | Crates, modules, runtime model, data flows |
| [`docs/BUILDING.md`](docs/BUILDING.md) | Prerequisites, build targets, packaging, troubleshooting |
| [`docs/CLI.md`](docs/CLI.md) | The `cosync` command line in full |
| [`docs/PLATFORMS.md`](docs/PLATFORMS.md) | macOS, Android, Windows and headless setup, permissions, updates |
| [`docs/RELEASING.md`](docs/RELEASING.md) | Versioning, CI release pipeline, signing |
| [`proto/SPEC.md`](proto/SPEC.md) | Normative wire protocol specification |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | How to build, test and submit a change |
| [`SECURITY.md`](SECURITY.md) | Threat model, reporting a vulnerability |
| [`CHANGELOG.md`](CHANGELOG.md) | Release history |
| [`AGENTS.md`](AGENTS.md) | Engineering rules for AI coding agents |
| [`PLAN.md`](PLAN.md) | The original design plan (historical, Indonesian) |

## Development

The workspace is deliberately frugal: no debug info, size-optimised
dependencies and LTO in release. `make sizes` reports the current binary and
build-cache sizes.

```sh
make help       # list every target
make test       # cargo test --workspace
make lint       # clippy with -D warnings
make fmt        # rustfmt
```

Demos that exercise the real transports live in `scripts/` and are described
in [`docs/BUILDING.md`](docs/BUILDING.md#demos). They are also the fastest way
to see LAN discovery, relay failover, file sharing and remote pairing in
action.

## Security

CoSync treats every byte from a socket as untrusted: no unwrap on network
paths, bounded frame sizes before allocation, pinned peer keys, and a
per-direction nonce counter that never repeats.

If you find a vulnerability, please follow [`SECURITY.md`](SECURITY.md)
instead of opening a public issue.

## Licence

`MIT OR Apache-2.0`.

This is an independent implementation. It was written clean-room: no code,
asset or text from KDE Connect is present in this repository. The
`_analysis/` directory holds GPL-licensed research material; it is never
committed or shipped.
