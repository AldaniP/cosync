# cosync-macos

The CoSync menu bar app for macOS, built with AppKit through `objc2`.

```sh
cargo run -p cosync-macos
make package-macos      # CoSync.app bundle, ad-hoc signed
```

The app runs as an accessory process: it has no Dock icon and lives in the
menu bar (`LSUIElement`). The menu lists paired and connected devices with
actions for clipboard, files, ring, ping, media, lock and battery, plus
pairing, updates and quit.

## Modules

| Module | Responsibility |
|---|---|
| `main` | Event loop, node setup, plugin wiring |
| `menu` | `NSStatusItem` and the menu |
| `clipboard` | `NSPasteboard` polling and applying |
| `inject` | CoreGraphics pointer/keyboard injection (needs Accessibility) |
| `mediaremote` | System media session commands, with a synthetic-key fallback |
| `updater` | GitHub Releases check, SHA-256 check, bundle replacement |

## Permissions

* **Accessibility** – remote input and synthetic media keys. The app asks the
  first time it needs it.
* **Notifications** – allowed by the user when macOS asks.

## Build

Requires macOS with the Xcode command line tools (`codesign`, `ditto`,
`PlistBuddy`). The bundle script stamps the workspace version into
`Info.plist` and signs the app ad hoc.

See [`../../docs/PLATFORMS.md`](../../docs/PLATFORMS.md#macos) and
[`../../docs/BUILDING.md`](../../docs/BUILDING.md).

## Licence

`MIT OR Apache-2.0`.
