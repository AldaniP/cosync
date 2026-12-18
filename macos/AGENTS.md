# AGENTS.md - macos/

## Purpose

Aplikasi menu bar macOS native (`CoSync.app`) di Rust dengan AppKit via objc2.

## Ownership

- `src/main.rs` - event loop, pairing, notifikasi, media, updater, dialog.
- `src/menu.rs` - `NSStatusItem` + `NSMenu`, routing tag ke `Action`.
- `src/clipboard.rs` - akses `NSPasteboard`.
- `src/inject.rs` - CGEvent (pointer, teks, media key).
- `src/mediaremote.rs` - perintah sesi media sistem via MediaRemote.
- `src/updater.rs` - update dari GitHub Releases.
- `Info.plist`, `Resources/AppIcon.icns`, `entitlements.plist`.

## Local Contracts

- Tanpa `tray-icon`/`muda`/Tauri/Electron/web. Dependensi objc2 minimal
  (tanpa `NSFont`).
- AppKit hanya di main thread; pekerjaan lintas thread lewat antrean main.
- `unsafe` selalu dengan komentar `SAFETY`.
- Update hanya dieksekusi setelah checksum SHA-256 terverifikasi.
- Notifikasi memakai `UNUserNotificationCenter` bila berjalan dalam bundle,
  fallback `osascript` bila tidak.
- Data dari jaringan tidak pernah langsung masuk AppleScript: lewat argv.

## Work Guidance

- Item menu baru: konstanta tag + cabang di handler + entri di `Action`.
- Kontrol media: MediaRemote dulu, media key hanya fallback (butuh izin
  Accessibility).
- Setelah binary diganti, ad-hoc codesign diulang oleh
  `scripts/package-macos.sh`.

## Verification

- `cargo test -p cosync-macos`
- `./scripts/package-macos.sh`
- Izin Accessibility/Automation adalah izin pengguna dan tidak bisa
  diverifikasi otomatis.

## Child DOX Index

Tidak ada child doc.
