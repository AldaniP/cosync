# Changelog

All notable changes to CoSync are documented here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and the project adheres to [Semantic Versioning](https://semver.org/).

Releases before `0.3.0` are listed on
[GitHub Releases](https://github.com/AldaniP/cosync/releases).

## [Unreleased]

### Added

- Native Windows tray application (`windows/cosync-windows`, Win32 via
  `windows-sys`): pairing with code, clipboard sync, file/text/URL sharing,
  ping and local balloon notifications for incoming events. The thin shell
  reuses the shared engine and plugins with no Tauri, Electron or WebView.

### Changed

- `cosync-core` and `cosync-daemon` build and run on Windows: data directory
  under `%LOCALAPPDATA%\cosync`, exclusive file lock without `flock`, Windows
  host name and home directories, Unix-only daemon IPC gated behind
  `cfg(unix)`.
- CI tests the workspace on `windows-latest` and publishes
  `cosync-windows.exe` with tagged releases.

## [0.3.11] - 2026-12-19

### Added

- Automated bug hunting grew: Miri for undefined behaviour, Paparazzi
  screenshots of the five Android screens, and Robolectric tests for the
  share receiver.

### Changed

- CI uses Gradle 8.7, which the Paparazzi plugin requires.

## [0.3.10] - 2026-12-19

### Changed

- Documentation was restructured and completed: a rewritten README, an
  updated normative protocol specification that matches the 0.3.x
  implementation, and new architecture, building, CLI, platforms and release
  guides, plus contributing, security and changelog documents.
- The repository is organised by platform (`engine/`, `android/`, `macos/`,
  `windows/`, `ios/`) and the DOX `AGENTS.md` hierarchy is in use.

### Added

- Automated bug hunting: property tests, fuzz targets, a dependency audit,
  and on-demand coverage and mutation testing in CI; Android unit tests,
  ktlint and detekt.

### Fixed

- Android: the pairing request dialog closes by itself when the request
  expires on the node; the macOS menu drops it from the pending list too.

## [0.3.9] - 2026-12-17

### Changed

- Android: the app now uses the five screens of the Penpot design.

## [0.3.8] - 2026-12-17

### Added

- Media: playback commands are sent through the system media session when it
  is available.

### Fixed

- Media: browser players are detected, and the Accessibility permission is
  required for synthetic media keys.
- Media: browser scanning continues when Music errors or is paused.
- macOS: the media session module is only compiled on macOS.

## [0.3.7] - 2026-12-17

### Fixed

- Media: system media keys are sent, so browser players are controlled too.

## [0.3.6] - 2026-12-17

### Added

- UI: the Stitch design is applied to the Android shell and the macOS menu is
  tidied.

### Fixed

- Audit findings across core, macOS and Android.

## [0.3.5] - 2026-12-16

### Added

- Media: the Mac's player can be controlled from the phone.

## [0.3.4] - 2026-12-16

### Fixed

- macOS: the pointer is moved by warping it.

## [0.3.3] - 2026-12-16

### Added

- Remote input: platform handlers on both ends.

## [0.3.2] - 2026-12-16

### Added

- Core: media control and remote input plugins, and the app icon in the menu
  bar.
- Media: the phone's player can be controlled from the Mac menu.

### Fixed

- Android: active sessions are controllers already.

## [0.3.1] - 2026-12-16

### Changed

- Android: notifications use the CoSync mark.

## [0.3.0] - 2026-12-16

### Added

- Find my phone: the ring can be stopped from both ends.

### Fixed

- Restored the lock handler, and made `tracing-subscriber` optional.
- macOS: `objc2` is only a dependency on macOS, and the manifest was repaired
  after the move.

[Unreleased]: https://github.com/AldaniP/cosync/compare/v0.3.11...HEAD
[0.3.11]: https://github.com/AldaniP/cosync/compare/v0.3.10...v0.3.11
[0.3.10]: https://github.com/AldaniP/cosync/compare/v0.3.9...v0.3.10
[0.3.9]: https://github.com/AldaniP/cosync/compare/v0.3.8...v0.3.9
[0.3.8]: https://github.com/AldaniP/cosync/compare/v0.3.7...v0.3.8
[0.3.7]: https://github.com/AldaniP/cosync/compare/v0.3.6...v0.3.7
[0.3.6]: https://github.com/AldaniP/cosync/compare/v0.3.5...v0.3.6
[0.3.5]: https://github.com/AldaniP/cosync/compare/v0.3.4...v0.3.5
[0.3.4]: https://github.com/AldaniP/cosync/compare/v0.3.3...v0.3.4
[0.3.3]: https://github.com/AldaniP/cosync/compare/v0.3.2...v0.3.3
[0.3.2]: https://github.com/AldaniP/cosync/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/AldaniP/cosync/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/AldaniP/cosync/releases/tag/v0.3.0
