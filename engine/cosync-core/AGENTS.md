# AGENTS.md - engine/cosync-core/

## Purpose

Library inti CoSync (`crate-type = ["lib", "cdylib"]`): protokol, kripto,
transport, device state, plugin, penyimpanan, dan FFI JNI.

## Ownership

- `protocol/` - frame `CSY1` (header 12 byte, body CBOR, `MAX_FRAME_LEN`
  128 KiB), `Body`, `Packet`, `PacketType`.
- `crypto/` - identitas Ed25519/X25519 dari satu seed, handshake LAN/WAN,
  SAS, sesi AEAD ChaCha20-Poly1305 (kunci per arah, counter nonce, reorder
  window).
- `transport/` - discovery UDP + TCP LAN, MQTT WAN dengan topik berotasi,
  `frame_io`, `LinkSelector`.
- `device/` - `TrustStore` (pin key) dan tipe perangkat.
- `plugin/` - trait `Plugin` dan 9 plugin (clipboard, share, notification,
  media, remoteinput, findmyphone, lock, battery, ping).
- `store/` - identitas dan data `0600`, `flock` saat update.
- `ffi/` - entry point JNI untuk Android (feature `jni`).
- `tests/` - handshake, LAN TCP, golden wire vectors.

## Local Contracts

- Nilai biner (key, nonce, signature, chunk) selalu CBOR byte string native,
  tidak pernah Base64.
- Wire format tidak diubah tanpa `proto/SPEC.md` + golden vectors.
- `ffi/` adalah satu-satunya tempat `unsafe` untuk JNI; fungsi JNI tidak boleh
  panic melintasi batas FFI.
- Rahasia disimpan lewat `store/secure.rs` (mode `0600`, tulis atomik).
- Satu plugin = satu modul; capability diumumkan lewat `capabilities_in/out`.

## Work Guidance

- Test unit di modul `#[cfg(test)]`; test lintas-instance di `tests/`.
- Properti acak (round-trip, parser tidak panic, urutan sesi) ada di
  `tests/properties.rs` dengan `proptest`.
- Parser baru di jalur jaringan sebaiknya menambah target fuzzing di `fuzz/`
  (`decode_frame`, `decode_body`, `parse_hello` sebagai contoh).
- Setelah mengubah `ffi/mod.rs`, perbarui
  `android/app/src/main/java/com/cosync/android/CoSyncNative.kt`.
- Field bebas di event string FFI (`|`-delimited) harus hex-encoded.

## Verification

- `cargo test -p cosync-core`
- `cargo clippy -p cosync-core --features jni --all-targets -- -D warnings`
- `cd fuzz && cargo fuzz run decode_frame` (butuh nightly; CI menjalankannya
  dengan batas waktu)

## Child DOX Index

Tidak ada child doc: modul di bawah `src/` dijelaskan di `src/lib.rs` dan file
modulnya.
