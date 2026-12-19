# AGENTS.md - android/

## Purpose

Shell Kotlin tipis di atas `libcosync_core.so` (JNI): foreground service,
Quick Settings tile, share target, notification listener, device admin,
updater, dan UI.

## Ownership

- `app/src/main/java/com/cosync/android/CoSyncService.kt` - service, event
  loop, dan pengisi state UI.
- `MainActivity.kt` - UI 5 layar (desain Penpot: Beranda, Kirim, Remote,
  Notifikasi, Perangkat & Plugin).
- `CoSyncNative.kt` - deklarasi `external fun`, harus sama dengan
  `engine/cosync-core/src/ffi/mod.rs`.
- `CoSyncStatus.kt` - state UI (perangkat, notifikasi, riwayat).
- `CoSyncNotificationListener.kt`, `ClipboardTileService.kt`,
  `ShareReceiverActivity.kt`, `UpdateManager.kt`, `CoSyncDeviceAdmin.kt`.
- `app/src/main/res/` - layout dan resource (tema gelap desain).

## Local Contracts

- Tidak ada logika protokol: semuanya lewat JNI ke engine.
- Komponen exported harus dilindungi permission sistem; PendingIntent selalu
  `FLAG_IMMUTABLE`.
- File share disalin ke cache dengan nama aman; file masuk ke
  `Downloads/cosystem` via MediaStore (`IS_PENDING`).
- Event string FFI `TIPE|field|...` diparse di `CoSyncService.handleEvent`;
  field bebas harus hex-encoded di Rust atau dipisah dari kanan.
- Jangan menyimpan rahasia di SharedPreferences; `allowBackup="false"`.
- Aksi yang membutuhkan node harus lewat service (`CoSyncService.*`) agar
  menunggu `ensureNodeStarted()`, jangan memanggil JNI langsung dari activity.

## Work Guidance

- Semua ID view dipakai dari Kotlin: cek duplikat saat mengubah layout.
- Ikuti desain Penpot: palet gelap (`#0a0b0d`, `#13151a`, `#222630`, aksen
  `#00e5a0`), 5 layar + bottom nav.
- Label UI berbahasa Indonesia seperti desain.

## Verification

- Build APK dan analisis diverifikasi CI (`.github/workflows/ci.yml`, job
  `android`): `gradle assembleRelease`, `gradle lintRelease`,
  `gradle testDebugUnitTest`, lalu ktlint + detekt (baseline di
  `android/detekt-baseline.xml`).
- Unit test JVM untuk logika tanpa Android ada di
  `app/src/test/java/com/cosync/android/` (JUnit; Robolectric belum perlu
  selama tidak ada panggilan framework Android).
- Screenshot kelima layar dirender di JVM oleh Paparazzi
  (`ScreenshotTest.kt`, ikut `testDebugUnitTest`); hasilnya di
  `app/build/reports/paparazzi/images`.
- `adb install -r` ke perangkat setelah APK rilis tersedia.

## Child DOX Index

Tidak ada child doc: `android/README.md` menjelaskan detail build.
