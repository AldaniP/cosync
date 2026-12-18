# AGENTS.md - proto/

## Purpose

Spesifikasi protokol yang normatif (`SPEC.md`) dan vektor uji wire.

## Ownership

- `SPEC.md` - format frame, tipe paket, body CBOR, aturan kripto.
- `README.md` - cara membaca vektor.

## Local Contracts

- `SPEC.md` adalah sumber kebenaran wire format: perubahan kode yang mengubah
  wire wajib memperbarui file ini.
- Setiap contoh/vektor harus cocok dengan
  `engine/cosync-core/tests/wire_vectors.rs`.
- Dokumentasikan perilaku, bukan detail implementasi.

## Work Guidance

- Tambah contoh hex byte-per-byte untuk frame baru.
- Sebut nama field CBOR persis seperti di kode.

## Verification

- `cargo test -p cosync-core --test wire_vectors`

## Child DOX Index

Tidak ada child doc.
