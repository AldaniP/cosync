# AGENTS.md - scripts/

## Purpose

Skrip pengembangan, build, dan demo.

## Ownership

- `package-macos.sh` - membangun bundle `CoSync.app` + ad-hoc codesign.
- `make-icons.py` - menghasilkan ikon Android/macOS.
- `download-apk.sh` - mengambil APK rilis.
- `*-demo.sh` - demo LAN/WAN/pairing/share/relay/restart/management.

## Local Contracts

- Dijalankan dari root repo; path dihitung dari lokasi skrip (`ROOT_DIR`).
- Jangan menghapus data pengguna diam-diam; demo hanya di direktori sementara.
- Path platform harus mengikuti struktur saat ini (`macos/`, `engine/`).

## Work Guidance

- Tulis artefak sementara ke `$TMPDIR` atau path yang diizinkan, bukan ke repo.
- Gunakan `set -euo pipefail` untuk skrip baru.

## Verification

- `bash -n scripts/*.sh`
- `./scripts/package-macos.sh` untuk perubahan packaging.

## Child DOX Index

Tidak ada child doc.
