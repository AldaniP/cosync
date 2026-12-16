# CoSync

Cross-network device sync for macOS and Android: **clipboard**, **file
sharing** and **notifications**, in both directions.

```
macOS (menu bar)  <---- E2E encrypted session ---->  Android (Kotlin shell)
                         via LAN TCP  or  WAN relay
```

* **Rust core** (`cosync-core`) - protocol, cryptography, transports, plugins.
  No GUI dependency, so the same code runs on the desktop, in the headless
  daemon and inside the Android JNI bridge.
* **No web view, no Node.js.** The macOS app is a native menu bar process
  (`tray-icon` + `muda`); the Android app is a thin Kotlin shell around the
  Rust core.
* **LAN first, but never LAN only.** When both devices share a network the
  session runs over a direct TCP connection. When they do not, the same
  session runs over an MQTT relay, still end-to-end encrypted, with the relay
  unable to read the traffic.
* **No server to operate.** The relay is a public broker used for routing
  only; the topic name is derived from a shared secret and rotates daily.

## Status

| Milestone | Scope | State |
|---|---|---|
| M0 | Workspace, wire format, protocol specification | done |
| M1 | Core: crypto handshake, trust store, LAN discovery, CLI | done |
| M2 | Clipboard plugin + macOS menu bar app | done |
| M3 | Share plugin (chunked stream + SHA-256) | done |
| M4 | WAN transport (MQTT relay, LAN to WAN failover) | done |
| M5 | Android shell (JNI, tile, share sheet) | done |
| M6 | Notification plugin (mirror + reply) | done |
| M7 | Packaging, ad-hoc signing, size budget, in-app updates | done |

Everything is implemented, and the release workflow builds the macOS bundle
and the Android APK for every `v*` tag. Received files are stored in
`Downloads/cosystem` on both platforms.

See [`PLAN.md`](PLAN.md) for the full design and [`AGENTS.md`](AGENTS.md) for
the engineering rules this repository follows.

## Protocol

The wire format is specified in [`proto/SPEC.md`](proto/SPEC.md) and pinned by
golden vectors in `crates/cosync-core/tests/wire_vectors.rs`.

```
 0        4      5      6        8                8+len
 +--------+-----+-----+--------+-----------------+---------+
 | "CSY1" | ver | type| flags  | len (u32 BE)    | body    |
 +--------+-----+-----+--------+-----------------+---------+
```

Bodies are CBOR maps. Binary values use native CBOR byte strings, never
Base64.

## Building

```sh
make check        # fmt + clippy + test, what CI runs
make release      # optimised binaries
make sizes        # binary size, build cache size, free disk
```

The build is deliberately frugal: no debug info, size-optimised dependencies
and `lto` in release. The CLI binary is well under 1 MB and the whole build
cache stays below 400 MB.

## Layout

```
crates/cosync-core/     protocol, crypto, transport, device, plugin, node
crates/cosync-daemon/   headless CLI (`cosync`)
crates/cosync-macos/    native macOS menu bar app
proto/SPEC.md           normative wire protocol specification
```

## A note on the macOS menu bar

`AGENTS.md` suggests `tray-icon` and `muda` for the menu bar. The app uses
AppKit directly instead (`NSStatusBar` and `NSMenu` through `objc2`).

`tray-icon` pulls in `muda`, which pulls in a whole windowing toolkit, and
with it the Linux and Windows bindings. That cost about 250 megabytes of build
cache on a machine that has very little free space, for an application that
draws one small icon. Drawing the item directly keeps the binary at 740
kilobytes and the dependency set at three crates.

## Trying it out

```sh
make demo              # two nodes on the local network
make wan-demo          # the same two nodes, with the local network switched off
make share-demo        # a file transfer, with SHA-256 verification
make pair-demo         # pairing over the relay with a 16 character code
make management-demo   # received files land in ~/Downloads/cosystem,
                       # and a forgotten device has to pair again
make restart-demo      # a relay link recovers when one side restarts
```

The demos that start nodes on this machine need the menu bar app to be closed
first, otherwise it joins the same session.

`make demo` starts two nodes on one machine, has them find each other, pair,
and pass a clipboard value across in both directions. The clipboard is a file,
so the two instances have separate clipboards.

`make wan-demo` pairs the two nodes over the local network first, then
restarts them with the local network switched off. They find each other
through a public MQTT broker, and the value still crosses encrypted. The
broker sees a topic name it cannot link to a device and a payload it cannot
read.

The apps on top of the same core:

- macOS: a menu bar app (`cosync-macos`). It lists every device that is
  connected or was paired before, with a submenu to send the clipboard or a
  file, or to forget the device.
- Android: a thin Kotlin shell around the same core (`android/`), with the
  device list, pairing by code in both directions, and share targets.

A device is paired once (on the same network, or with a code from anywhere),
and from then on it is recognised everywhere.

## Android signing

The APK is signed with a release key that is kept outside the repository:

* locally: `~/.cosync/release-signing/cosync-release.keystore` (with the
  passwords in `keystore.properties` next to it),
* in CI: the repository secrets `ANDROID_KEYSTORE_BASE64`,
  `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`.

The key has to stay the same, otherwise Android refuses to install an update
over the installed app and it has to be uninstalled first. **Back it up.**
Losing it means every installed copy has to be removed before a new one can
be installed.

A local build without the key falls back to the debug key, which is fine for
testing but cannot replace an installed APK.

## Licence

`MIT OR Apache-2.0`.

This is an independent implementation. It was written clean-room: no code,
asset or text from KDE Connect is present in this repository. See
[`AGENTS.md`](AGENTS.md) section 1.
