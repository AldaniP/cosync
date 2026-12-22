# Architecture

This document describes how CoSync is put together: the crates, the runtime
model, the lifecycle of a session and the boundaries between the Rust core and
the two platform shells. The wire format itself is specified in
[`proto/SPEC.md`](../proto/SPEC.md).

## 1. The shape of the system

```
┌────────────────────┐   ┌────────────────────┐   ┌────────────────────┐
│  macOS menu bar    │   │  Android shell     │   │  headless daemon   │
│  cosync-macos      │   │  android/ + JNI    │   │  cosync (CLI)      │
│  AppKit, objc2     │   │  Kotlin services   │   │  terminal I/O      │
└─────────┬──────────┘   └─────────┬──────────┘   └─────────┬──────────┘
          │                        │                        │
          └────────────────────────┼────────────────────────┘
                                   │
                    ┌──────────────▼──────────────┐
                    │        cosync-core         │
                    │  protocol · crypto ·       │
                    │  transport · device ·      │
                    │  plugin · store · ffi      │
                    └──────────────┬──────────────┘
                                   │
              ┌────────────────────┴────────────────────┐
              │                                         │
     LAN: UDP 17416 + TCP                   WAN: MQTT over TLS 8883
     (direct, preferred)                    (public brokers, E2E sealed)
```

Everything that speaks the protocol lives in `cosync-core`. The platform
crates never encode a frame, derive a key or decide whether a peer is trusted;
they display state, collect local events (clipboard, notifications, input) and
perform platform actions. That split is what lets the same protocol run in a
menu bar app, a Windows tray app, an Android service and a CLI on three
operating systems.

## 2. Workspace layout

| Path | Crate / content | Responsibility |
|---|---|---|
| `engine/cosync-core` | library (`lib` + `cdylib`) | Protocol, crypto, transports, device state, plugins, storage, JNI |
| `engine/cosync-daemon` | binary `cosync` | Headless node, CLI, pairing, file send over IPC (Unix) |
| `macos` | binary `cosync-macos` | Native menu bar app for macOS |
| `windows/cosync-windows` | binary `cosync-windows` | Native Win32 tray app for Windows |
| `android/` | Gradle project | Kotlin shell around `libcosync_core.so` |
| `proto/SPEC.md` | document | Normative wire protocol |
| `scripts/` | shell | Packaging and end-to-end demos |
| `docs/` | documents | Architecture, building, CLI, platforms, releases |
| `_analysis/` | local only | Clean-room research material, never committed |

The workspace pins one Rust toolchain (`rust-toolchain.toml`) and one shared
`target/` directory. Disk-frugal profiles live in the root `Cargo.toml`; see
[`BUILDING.md`](BUILDING.md).

## 3. The core modules

| Module | Responsibility |
|---|---|
| `protocol` | `CSY1` frame codec, flags, packet types, canonical CBOR bodies |
| `crypto` | Identity, X25519/Ed25519 handshake, HKDF key schedule, ChaCha20-Poly1305 session, SAS |
| `transport` | `Transport` trait, link states and cost, LAN discovery/TCP, WAN MQTT session |
| `device` | Device types, peers, pairing state, pinned trust store |
| `plugin` | `Plugin` trait, registry and the nine feature plugins |
| `store` | Data paths, identity file, atomic `0600` secret writes |
| `ffi` | JNI surface consumed by the Android shell |
| `node` | The actor that owns a running session |
| `pairing` | Code-based rendezvous for pairing without a shared network |

### Protocol

A frame is a 12-byte header (`"CSY1"`, version, packet type, flags, big-endian
body length) followed by a CBOR map. Bodies use native CBOR byte strings for
keys, nonces, signatures and file chunks, never Base64. Decoding checks the
declared length against `MAX_FRAME_LEN` (128 KiB) before allocating, and every
unknown type or reserved flag bit is a hard error.

### Crypto

One 32-byte master seed derives an Ed25519 signing key and an X25519 agreement
key through HKDF-SHA256. A session performs a two-round exchange:

1. `HELLO` carries the static and ephemeral public keys plus a random nonce.
2. `IDENTITY` carries the Ed25519 signature over the ordered transcript, plus
   the display name, the device type and the capability lists.

Both sides derive `k_c2s`, `k_s2c` and `k_files` from the ephemeral secret, the
static agreement and the transcript. Frames are sealed with ChaCha20-Poly1305
using a per-direction nonce (direction label + monotonic counter). The peer's
static keys are pinned after pairing; a mismatch aborts the session.

### Transport

`transport::link` models a link as `(scope, rtt, last_seen)` and ranks it with

```
cost = base_cost(scope) + rtt_ms / 20 + staleness_penalty
base_cost: Local = 0, Internet = 500
```

The node always prefers a healthy local link and keeps the relay warm as a
standby. LAN discovery is a UDP broadcast (`:17416`) carrying the device id, a
fingerprint, the TCP port and a nonce; the socket sets `SO_REUSEADDR` and
`SO_REUSEPORT` so two instances on one machine both receive the broadcast.

### WAN relay

The relay handshake cannot reuse the LAN one, because a relay that saw both
ephemeral keys could derive the session key. Instead both devices already know
`K_pair = X25519(own_static_private, peer_static_public)` from pairing, and the
ephemeral key travels sealed under a key derived from it. Each device has its
own topic, derived as

```
cosync/v1/box/<hex(HMAC-SHA256(K_pair, "cosync-v1/wan-box" || device_id || hour))[0..16]>
```

so the broker never sees a device name and cannot correlate a pair across
hours. Duplicate copies (multi-broker fan-out) are dropped by fingerprint
before they can advance a receive counter.

Pairing without a shared network uses a separate rendezvous:
`cosync/v1/pair/<hex(HKDF-SHA256(salt="cosync-v1", ikm=secret, info="pair-topic")[0..16])>`,
where the secret comes from the 16-character Base32 code the user carries
between devices.

### Device and trust

`TrustStore` maps a device id to its pinned Ed25519 and X25519 public keys. A
peer is in one of three practical states: unknown (pairing prompt), paired but
away, or paired and connected. A pin mismatch is fatal, never an automatic
re-pair.

### Plugins

A plugin declares the packet types it can receive and send. The registry
intersects those with the peer's lists from `IDENTITY`, so a feature is only
offered when both sides can take part. Plugins receive a `PluginContext` with
the peer id and a `PluginSender` back into the node; they never touch a socket.

The plugins in this workspace are:

`clipboard`, `share`, `notification`, `media`, `remoteinput`, `battery`,
`ping`, `findmyphone`, `lock`.

The daemon registers the file-backed clipboard (when `--clipboard` is given)
and share. The macOS app and the Android shell register all nine.

### Store

| Item | Path |
|---|---|
| Data directory | `~/Library/Application Support/cosync` (macOS), `~/.local/share/cosync` (other), `COSYNC_DATA_DIR` overrides (the Android shell points it at its private storage) |
| Identity seed | `identity.key`, mode `0600` |
| Pinned peers | `trust.store` |
| Daemon IPC | `cosync.sock` and `cosync.lock` in the data directory |
| Received files | `~/Downloads/cosystem`, `COSYNC_DOWNLOAD_DIR` overrides |

Secrets are written to a temporary file, synced, and renamed into place with
mode `0600`, so a crash never leaves a half-written key.

## 4. Runtime model

`Node` is an actor. Starting a node spawns one main-loop task; the handle talks
to it over an unbounded command channel, and events come back over a second
channel. There is no shared mutable session state across tasks.

```
Node handle ──commands──► main loop ──events──► UI / CLI
     ▲                       │
     │                       ├── LAN listener + discovery
     └── PluginSender ◄──────┤
                             ├── per-connection reader tasks
                             └── WAN session task (MQTT event loop)
```

The main loop owns links, WAN sessions, the trust store and pending handshakes.
Long operations (reading a socket, MQTT polling) run in their own tasks and
report back as internal messages. A semaphore caps concurrent handshakes at
32, so a flood of connection attempts cannot exhaust memory.

Timers in the loop:

| Timer | Value | Purpose |
|---|---|---|
| Announce interval | 3 s | UDP discovery broadcasts |
| Keepalive ping | 5 s | Detect a dead link |
| Silent after | 25 s | Drop a peer that stopped answering |
| Event poll | 400 ms | Platform and plugin polling |
| WAN `HELLO` retry | 3 s | Rendezvous retransmission |
| Direct-connect fallback | 4 s | The waiting side opens the link if none arrived |
| Pending handshake | 120 s | Drop half-open connections |

## 5. Session lifecycle

```
discovery / last known address
          │
          ▼
   TCP accept / connect ──► HELLO ──► IDENTITY (signed)
          │                                │
          │                    ┌───────────┴───────────┐
          │                    ▼                       ▼
          │              key is pinned            key is new
          │                    │                       │
          │                    ▼                       ▼
          │             session established      show SAS / prompt
          │                                        user confirms
          │                                            │
          │                                      pin keys, session
          ▼                                            │
    DATA / STREAM / PING / ACK ◄─────────────────────────┘
          │
          ▼
    CLOSE, timeout or link error
```

A reconnect always runs a fresh handshake with new ephemeral keys. There is no
session resumption, deliberately: a fresh handshake is cheap and removes a
whole class of state-machine bugs.

## 6. Platform integration

### macOS (`cosync-macos`)

A single AppKit process with `NSStatusItem` / `NSMenu`, running as an
accessory app (no Dock icon). Modules:

* `clipboard` – polls `NSPasteboard.changeCount()` and applies remote values.
* `menu` – builds the menu from `MenuState`: devices, pairing requests,
  clipboard/file send, ring, ping, media, lock, battery, update and quit.
* `mediaremote` – sends playback commands through the system media session
  (private framework, loaded at runtime with a synthetic-key fallback).
* `inject` – posts pointer/keyboard events for remote input through
  CoreGraphics; requires the Accessibility permission.
* `updater` – checks GitHub Releases, verifies the published SHA-256, swaps
  the app bundle and relaunches.

Notifications use `UNUserNotificationCenter`, with an `osascript` fallback
when the binary runs outside a signed bundle.

### Windows (`windows/cosync-windows`)

A native Win32 process: a hidden window on the main thread owns a tray icon
and popup menu (`Shell_NotifyIconW` + `TrackPopupMenu`), and the node runs on
a background thread with its own Tokio runtime. Actions go from the menu to
the node over a channel; dialogs and the file picker are posted back to the
UI thread through a `WM_APP` task queue. The shell uses `windows-sys` only.

MVP plugins registered in the Windows shell: clipboard (Win32
`CF_UNICODETEXT` + `GetClipboardSequenceNumber`), share, notification and
ping. Incoming events appear as tray balloon notifications; incoming text and
URLs are copied to the clipboard; files land in `Downloads\cosystem`.

### Android (`android/`)

A thin Kotlin shell; all protocol work happens in `libcosync_core.so` through
`CoSyncNative`.

| Component | Role |
|---|---|
| `CoSyncService` | Foreground service that owns the native node |
| `CoSyncNotificationListener` | Mirrors notifications, relays replies, reads media sessions |
| `ClipboardTileService` | Quick Settings tile that sends the clipboard |
| `ShareReceiverActivity` | `ACTION_SEND` target for text, URLs and files |
| `MainActivity` | Device list, pairing, touchpad, share box, updates |
| `CoSyncDeviceAdmin` | Device administrator used for remote lock |
| `UpdateManager` | Downloads and installs APK updates from GitHub Releases |

The JNI surface covers node start/stop, pairing, clipboard, file/text send,
notification post/dismiss/reply, media info/commands, battery, ping and
remote-input events.

### Headless daemon (`cosync-daemon`)

The same node without a UI. The clipboard is a file (two instances on one
machine then have separate clipboards), events are printed to the terminal,
and a Unix socket lets `cosync send <device> <file>` reach a running node.

## 7. Security boundaries

| Boundary | Rule |
|---|---|
| Socket → decoder | Every length is checked against the frame cap before allocation; unknown types and flags are rejected |
| Relay → session | The relay is untrusted; frames are sealed and the topic is blinded |
| Unknown peer → trust store | Never auto-trusted by subnet; keys are pinned only after user confirmation |
| Plugin → platform | Plugins produce packets and events; the platform shell decides what to do with them |
| File transfer → disk | Names are sanitised, data goes to a temporary file, and SHA-256 is verified before the move |

The full threat model and reporting process are in [`SECURITY.md`](../SECURITY.md).

## 8. Testing strategy

* **Unit tests** live next to the code and cover the frame codec, crypto
  transcript, topic derivation, link costs, plugin parsing and file names.
* **Integration tests** (`engine/cosync-core/tests/`) cover a full handshake,
  a real localhost TCP link, and the golden wire vectors that pin the format.
* **End-to-end demos** (`scripts/`) run two real nodes: LAN pairing, relay
  failover, file sharing with checksum verification, remote pairing,
  management (forget a device) and relay restart recovery.
* **CI** runs `fmt`, `clippy -D warnings` and the test suite on Linux, macOS
  and Windows, builds the macOS bundle, the Windows executable and the
  Android APK, and publishes a release on every `v*` tag.

See [`BUILDING.md`](BUILDING.md) for the commands and [`CONTRIBUTING.md`](../CONTRIBUTING.md)
for the review expectations.

## 9. Design decisions

* **No web view.** The UI is native on every platform. This keeps the binary
  small, the memory use low and the dependency tree short.
* **AppKit/Win32 instead of `tray-icon`/`muda`.** The latter drags in a
  windowing toolkit and the Linux/Windows bindings: hundreds of megabytes of
  build cache for one icon. Drawing `NSStatusItem` directly costs a few
  hundred lines; the Windows tray uses the handful of Win32 calls it needs
  through `windows-sys`.
* **Public brokers, no backend.** There is no CoSync server to operate. The
  brokers route sealed frames on blinded topics; a user who wants their own
  broker can point the build at it.
* **CBOR bodies.** Self-describing, compact, and with native byte strings, so
  binary keys never pay a Base64 tax.
* **One master seed.** Ed25519 and X25519 keys come from the same seed via
  HKDF, so there is one secret to back up, not two.
* **Clean-room.** The implementation is independent. `_analysis/` is
  reference-only, is not committed, and no code from it enters the workspace.
