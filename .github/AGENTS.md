# AGENTS.md - .github/

## Purpose

Pipeline CI dan template kolaborasi.

## Ownership

- `workflows/ci.yml` - fmt/clippy/test (ubuntu + macos + windows), release
  build (linux, macos, windows), Android APK + lint + unit test +
  ktlint/detekt + Paparazzi, fuzzing parser, Miri, audit dependensi, dan
  coverage/mutation testing yang hanya berjalan pada `workflow_dispatch`.
- `ISSUE_TEMPLATE/`, `pull_request_template.md`.

## Local Contracts

- Release hanya dipublikasikan dari tag `v*`; jangan mengubah syarat itu.
- Job `android` wajib membangun `libcosync_core.so` dan memverifikasi tanda
  tangan APK.
- Jangan menambah secrets baru tanpa kebutuhan; token/keystore adalah rahasia
  repo.
- CI tidak boleh mengunduh dependensi yang tidak dipakai target.

## Work Guidance

- Setelah struktur folder berubah, cek path di workflow
  (`android/...`, `scripts/package-macos.sh`, `engine/...`).
- Versi APK dihitung dari nama ref: tag `v0.3.9` -> versionCode 309.

## Verification

- `gh workflow run ci.yml --ref <branch>` lalu `gh run watch <id>`.

## Child DOX Index

Tidak ada child doc.
