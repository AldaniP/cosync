# cosync-core

The UI-agnostic core of CoSync: wire protocol, cryptography, transports,
device trust, plugins and the JNI bridge for Android.

Nothing in this crate may depend on a windowing system, an Android SDK or a
command line. The same code runs inside the macOS menu bar app, the headless
daemon and the Android shell.

## Modules

| Module | Responsibility |
|---|---|
| `protocol` | `CSY1` frame codec, CBOR bodies, packet types |
| `crypto` | Identity, session handshake, AEAD keys, SAS |
| `transport` | Link selection, LAN discovery/TCP, WAN MQTT relay |
| `device` | Device types, peers, pairing state, pinned trust store |
| `plugin` | Plugin trait and the feature plugins |
| `store` | Data paths and atomic `0600` secret storage |
| `ffi` | JNI surface (feature `jni`) |
| `node` | The actor that owns a running session |
| `pairing` | Code-based rendezvous pairing |

## Features

| Feature | Effect |
|---|---|
| `jni` | Compiles the JNI bridge and pulls in `jni`; used for the Android `cdylib` |

The crate builds as both `lib` and `cdylib`:

```sh
cargo build -p cosync-core
cargo build -p cosync-core --features jni
cargo doc -p cosync-core --open
```

## Example

```rust,no_run
use cosync_core::node::{Node, NodeConfig};
use cosync_core::device::DeviceType;

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let mut node = Node::builder(NodeConfig {
    name: "my-device".into(),
    device_type: DeviceType::Desktop,
    ..NodeConfig::default()
})
.start()
.await?;

let peers = node.peers();
println!("{} peer(s)", peers.len());
node.shutdown()?;
# Ok(())
# }
```

The wire format is specified in [`../../proto/SPEC.md`](../../proto/SPEC.md);
the architecture is described in
[`../../docs/ARCHITECTURE.md`](../../docs/ARCHITECTURE.md).

## Licence

`MIT OR Apache-2.0`.
