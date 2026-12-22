# AGENTS.md - windows/

## Purpose

Aplikasi tray native Windows (`cosync-windows`) di Rust dengan API Win32
(`windows-sys`). Menyediakan sinkronisasi clipboard, share (file/teks/URL),
ping, notifikasi lokal, dan pairing tanpa WebView atau toolkit GUI berat.

## Ownership

- `cosync-windows/Cargo.toml` - package binary `cosync-windows`, dependensi
  Win32 khusus `cfg(windows)`.
- `cosync-windows/src/main.rs` - event loop tray di main thread, node di
  thread terpisah, routing `NodeEvent` dan `Action`.
- `cosync-windows/src/tray.rs` - ikon tray, menu popup, balloon notification,
  antrean tugas UI (`WM_APP`).
- `cosync-windows/src/clipboard.rs` - `ClipboardAccess` berbasis clipboard
  Win32 (`CF_UNICODETEXT`).
- `cosync-windows/src/dialogs.rs` - dialog input, konfirmasi, file picker.
- `cosync-windows/src/pairing.rs` - pairing lewat relay memakai API pairing
  `cosync-core`.
- `cosync-windows/src/state.rs` - enum `Action` dari menu ke node.
- `cosync-windows/src/winutil.rs` - helper UTF-16.
- `README.md` - panduan singkat build dan pemakaian.

## Local Contracts

- Shell tipis: protokol, kripto, transport, pairing, trust store, dan plugin
  hanya dari `engine/cosync-core`. Jangan tambahkan logika protokol di sini.
- Hanya API Win32 dari `windows-sys`; tanpa Tauri/Electron/tray-icon/muda.
  Fitur `windows-sys` dibatasi pada yang benar-benar dipakai.
- Main thread khusus UI Win32 (message loop, dialog modal). Pekerjaan node
  berjalan di thread lain; dialog dari node lewat `tray::on_ui`.
- Semua `unsafe` diberi komentar `SAFETY` dan dibungkus fungsi kecil.
- Data jaringan/input eksternal tidak pernah dipercaya; jangan `unwrap()` /
  `expect()` pada jalur tersebut.
- Plugin yang didaftarkan untuk MVP: clipboard, share, notification, ping.
- Log ditulis ke `%LOCALAPPDATA%\cosync\CoSync.log` (level via `COSYNC_LOG`).

## Work Guidance

- Saat ini tray-only. Rencana menambah window Win32 normal (tetap memakai
  `windows-sys`, tray dipertahankan, dibuka dari menu tray/double-click)
  tercatat di `README.md` bagian "Planned: normal application window".
- Item menu baru: tambah varian `Action`, entri di `tray::show_menu`, dan
  cabang di `handle_action` (`main.rs`).
- Perubahan platform core (path, lock, IPC) tetap di `cosync-core` /
  `cosync-daemon` dan dijaga `cfg(unix)` / `cfg(windows)`.
- `cargo check/test` untuk crate ini hanya bermakna di Windows; target non-
  Windows hanya mengompilasi stub `main`.
- Jangan menambah dialog modal yang dipanggil langsung dari UI thread tanpa
  lewat `tray::on_ui`.

## Verification

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- Smoke test lokal: jalankan `target/debug/cosync-windows.exe`, pastikan
  proses hidup dan `CoSync.log` mencatat node mendengarkan.

## Child DOX Index

Tidak ada child doc.
