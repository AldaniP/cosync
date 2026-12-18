# AGENTS.md - engine/

## Purpose

Inti CoSync yang UI-agnostic: satu library Rust (`cosync-core`) dan satu binary
headless (`cosync-daemon`). Semua platform memakai kode yang sama dari sini:
Android lewat JNI, macOS lewat library langsung, dan CLI/daemon untuk server.

## Ownership

- `cosync-core/` - protokol wire, kripto, transport LAN/WAN, pairing, node
  actor, trust store, plugin, penyimpanan, dan FFI JNI.
- `cosync-daemon/` - binary `cosync`: `run`, `pair`, `send`, `trust`, `id`,
  `paths`, `version`, `frame`.

## Local Contracts

- Tidak boleh ada dependensi GUI, Android SDK, atau windowing di subtree ini.
- Semua input jaringan dianggap tidak tepercaya: tanpa `unwrap()`/`expect()`
  pada jalur parsing/jaringan; batas ukuran divalidasi sebelum alokasi.
- Error library memakai `thiserror`; `anyhow` hanya di level binary/CLI.
- `unsafe` hanya untuk FFI (JNI), dibungkus abstraksi tipis dengan komentar
  `SAFETY`.
- Fitur `tokio` minimal (lihat root `Cargo.toml`); jangan
  `features = ["full"]`.

## Work Guidance

- Plugin baru: file di `cosync-core/src/plugin/`, daftarkan di
  `plugin/mod.rs`, lalu ekspos lewat `ffi/mod.rs` bila Android membutuhkannya -
  dan sinkronkan `android/app/src/main/java/com/cosync/android/CoSyncNative.kt`.
- Perubahan wire format wajib memperbarui `proto/SPEC.md` dan golden vectors
  `cosync-core/tests/wire_vectors.rs`.
- Perubahan FFI harus cocok dengan deklarasi `external fun` Kotlin di Android.

## Verification

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- `cargo clippy -p cosync-core --features jni --all-targets -- -D warnings`
  untuk perubahan FFI.

## Child DOX Index

- `cosync-core/AGENTS.md` - library inti.
- `cosync-daemon/AGENTS.md` - CLI dan daemon headless.
