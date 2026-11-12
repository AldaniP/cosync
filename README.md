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
| M1 | Core: crypto handshake, trust store, LAN discovery, CLI | in progress |
| M2 | Clipboard plugin + macOS menu bar app | |
| M3 | Share plugin (chunked stream + SHA-256) | |
| M4 | WAN transport (MQTT relay, LAN to WAN failover) | |
| M5 | Android shell (JNI, tile, share sheet) | |
| M6 | Notification plugin (mirror + reply) | |
| M7 | Packaging, ad-hoc signing, size budget | |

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
crates/cosync-core/     protocol, crypto, transport, device, plugin, store
crates/cosync-daemon/   headless CLI (`cosync`)
crates/cosync-macos/    native macOS menu bar app
proto/SPEC.md           normative wire protocol specification
```

## Licence

`MIT OR Apache-2.0`.

This is an independent implementation. It was written clean-room: no code,
asset or text from KDE Connect is present in this repository. See
[`AGENTS.md`](AGENTS.md) section 1.
