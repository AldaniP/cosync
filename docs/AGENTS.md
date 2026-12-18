# AGENTS.md - docs/

## Purpose

Dokumentasi proyek untuk manusia dan kolaborator: arsitektur, build, CLI,
platform, dan rilis.

## Ownership

- `ARCHITECTURE.md`, `BUILDING.md`, `CLI.md`, `PLATFORMS.md`, `RELEASING.md`,
  `README.md`.

## Local Contracts

- Ikuti struktur repo saat ini: `engine/`, `android/`, `macos/`, `windows/`,
  `ios/`, `proto/`.
- Jangan menduplikasi spesifikasi protokol; rujuk `proto/SPEC.md`.
- Setiap perintah yang didokumentasikan harus benar-benar bisa dijalankan
  (uji bila murah).

## Work Guidance

- Perbarui doc terkait dalam commit yang sama dengan perubahan kode/struktur.
- `docs/` berbahasa Inggris (berbeda dari AGENTS.md yang berbahasa Indonesia).

## Verification

- Jalankan perintah yang didokumentasikan, atau `bash -n` untuk skrip.

## Child DOX Index

Tidak ada child doc.
