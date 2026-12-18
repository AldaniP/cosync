# cosync-daemon

The headless CoSync node and the `cosync` command line interface.

```sh
cargo run -p cosync-daemon -- --help
cargo run -p cosync-daemon -- run --name my-device
```

It is the same core as the GUI apps without a UI: it discovers peers on the
LAN, pairs, keeps sessions alive, prints events and serves a Unix socket so
`cosync send` can push a file to a running node. The clipboard is a file
(`--clipboard`), which also lets two instances on one machine have separate
clipboards.

| Verb | Purpose |
|---|---|
| `run` | Run the node |
| `pair` | Pair over the relay with a shared code |
| `send` | Send a file through a running node |
| `trust` | List or remove pinned devices |
| `id`, `paths`, `protocol`, `version` | Inspect the installation |
| `frame` | Encode or decode a wire frame |

The full reference is in [`../../docs/CLI.md`](../../docs/CLI.md).

## Licence

`MIT OR Apache-2.0`.
