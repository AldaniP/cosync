# The `cosync` command line

`cosync` is the headless CoSync node and the administrative CLI. It is built
from `engine/cosync-daemon` and runs on macOS and Linux.

```
cosync <COMMAND> [OPTIONS]
```

With no arguments it prints its usage.

## Environment

| Variable | Effect |
|---|---|
| `COSYNC_LOG` | Log level: `trace`, `debug`, `info` (default), `warn`, `error`, `off` |
| `COSYNC_DATA_DIR` | Overrides the data directory (identity, trust store, IPC socket) |
| `COSYNC_DOWNLOAD_DIR` | Overrides where received files are stored |
| `HOSTNAME` | Fallback device name when the system host name cannot be read |

The defaults are documented in
[`PLATFORMS.md`](PLATFORMS.md#where-cosync-keeps-its-data).

## Commands

| Command | Purpose |
|---|---|
| `cosync version` | Print the CoSync and protocol versions |
| `cosync protocol` | Print protocol constants and the packet type table |
| `cosync id` | Print this device's identifier (creating the identity on first use) |
| `cosync paths` | Print the data directory, identity file and trust store paths |
| `cosync trust list` | List the paired devices |
| `cosync trust remove <DEVICE>` | Forget a device (unpair) |
| `cosync run [OPTIONS]` | Run the headless node |
| `cosync send <DEVICE> <FILE>` | Send a file to a peer through a running node |
| `cosync pair [CODE] [OPTIONS]` | Pair over the relay with a shared code |
| `cosync frame encode <TYPE> [key=value ...]` | Encode a wire frame |
| `cosync frame decode <HEX>` | Decode a wire frame |
| `cosync help` | Print usage |

`-h`/`--help` is the same as `help`, and `-V`/`--version` the same as
`version`.

## `cosync run`

```sh
cosync run [--name NAME] [--port PORT] [--accept-first] \
           [--clipboard FILE] [--download-dir DIR] [--no-lan]
```

| Option | Default | Meaning |
|---|---|---|
| `--name NAME` | host name | The name other devices see |
| `--port PORT` | `0` (a free port) | TCP port to listen on |
| `--accept-first` | off | Accept a new peer without asking for confirmation |
| `--clipboard FILE` | none | Use a file as the clipboard (the headless node has no system clipboard) |
| `--download-dir DIR` | `~/Downloads/cosystem` | Where received files are stored (`--downloads` is an alias) |
| `--no-lan` | off | Do not use the local network; reach peers through the relay |

The node registers the share plugin always, and the clipboard plugin only
when `--clipboard` is given. While it runs it owns `cosync.sock` in the data
directory, which is what `cosync send` talks to.

Example:

```sh
cosync run --name "Home server" --port 47000 \
  --clipboard /tmp/cosync-clipboard.txt \
  --download-dir ~/Downloads/cosystem
```

## `cosync send`

> Unix only: the daemon IPC socket does not exist on Windows, so the Windows
> tray app sends files from its menu instead.

```sh
cosync send <DEVICE_ID> <FILE_PATH>
```

Sends a file to a connected peer through the node that is running in the same
data directory. It fails when no node is running or the peer is not connected.

```sh
cosync id                       # on the other machine
cosync send ou6xgpft5zog... photo.jpg
```

## `cosync pair`

```sh
cosync pair [CODE] [--yes] [--timeout SECONDS] [--name NAME]
```

Pairs two devices over the relay, so they do not need to share a network.

* Without `CODE`, a 16-character code (displayed as `abcd-efgh-ijkl-mnop`) is
  generated and shown. Type it on the other device.
* With `CODE`, the device joins the rendezvous that code belongs to.
* `--yes` accepts without an interactive prompt.
* `--timeout` is the number of seconds to wait for the peer (default `120`).
* `--name` is the device name advertised during pairing (default: host name).

Both devices display the same six-digit code after the exchange; confirm it on
both sides to pin the keys.

## `cosync trust`

```sh
cosync trust list
cosync trust remove <DEVICE_ID>
```

`list` prints one line per pinned device: identifier, device type, name and how
long ago it was paired. `remove` deletes the pin, so the device has to pair
again on its next connection.

## `cosync frame`

```sh
cosync frame encode <TYPE> [key=value ...]
cosync frame decode <HEX>
```

A small wire-format inspector. `TYPE` is a packet type name (`HELLO`,
`IDENTITY`, `PAIR`, `DATA`, `ACK`, `PING`, `CLOSE`, `STREAM`) or a number
(`4` or `0x04`). Every `key=value` pair is inserted into the CBOR body as a
string.

```sh
cosync frame encode DATA t=cosync.clipboard.set text=hello
cosync frame decode 4353593101...
```

`decode` prints the type, version, flags, body length and the decoded map
entries. If the body is not a CBOR map it prints the raw hex instead.

## `cosync protocol`

Prints the frame constants and every packet type:

```
CoSync wire protocol

  magic           CSY1
  header          12 bytes
  version         1
  max frame body  131072 bytes
  body encoding   CBOR map (native byte strings, no base64)

packet types:
  0x01  HELLO
  ...
  0x08  STREAM
```

## Exit status

`0` on success, `1` on error. Errors are printed to stderr as `error: ...`;
logs go to stderr as well, so stdout stays machine-readable.
