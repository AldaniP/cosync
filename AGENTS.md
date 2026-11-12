# AGENTS.md — Panduan Konteks & Aturan Proyek CoSync untuk AI Agents

Dokumen ini adalah sumber kebenaran (*single source of truth*) bagi semua AI coding agent (Claude Code, Antigravity, Cursor, Codex, GitHub Copilot, dll.) yang bekerja di repositori `/Users/mac/Documents/Project/cosystem`.

Baca dokumen ini dan `PLAN.md` sebelum menulis kode, menambah dependensi, atau membuat perubahan arsitektur.

---

## 1. Gambaran Umum Proyek (Project Overview)

**CoSync** adalah aplikasi sinkronisasi perangkat lintas jaringan (**macOS** Intel `x86_64` & **Android** `arm64-v8a`) berbasis **Rust** untuk:
1. **Sinkronisasi Clipboard 2 Arah** (`cosync.clipboard.*`)
2. **Berbagi File, URL, dan Teks** (`cosync.share.*`)
3. **Mirroring & Balas Notifikasi** (`cosync.notification.*`)

### Prinsip Utama Arsitektur:
- **Bahasa Utama:** **Rust** (Edition 2021, async runtime `tokio`).
- **Transport-Ladder (Otomatis Prefer LAN):**
  1. Jika peer terdeteksi di jaringan lokal (UDP broadcast `:17416` / mDNS / Last-Known IP cache) → gunakan **koneksi TCP langsung** (`base_cost = 0`).
  2. Jika tidak berada di jaringan lokal (atau Wi-Fi terputus) → otomatis *failover* ke **jalur WAN E2E** melalui broker MQTT publik (`TLS :8883`) dengan *Derived Blinded Mailbox* (`HMAC(K_pair, "wan-box" || date_epoch)`), tanpa memerlukan server milik sendiri.
- **Ultra-Ringan (Tanpa Tauri / Tanpa WebView / Tanpa Node.js):**
  - **Core (`cosync-core`):** Pure Rust library yang UI-agnostic.
  - **CLI/Daemon (`cosync-daemon`):** Binary headless untuk CLI/server.
  - **macOS (`cosync-macos`):** Native Menu Bar Daemon murni di Rust (`tray-icon` + `muda` + `tao` + `rfd` + `objc2`). **Jangan** menambahkan Tauri, Electron, atau frontend web (`node_modules`).
  - **Android (`android/`):** Thin Kotlin Shell (`ForegroundService`, `NotificationListenerService`, `TileService`, `Share Intent`) yang memanggil `libcosync_core.so` (`cdylib`) melalui **JNI**.
- **Lisensi & Kepatuhan Clean-Room:**
  - Lisensi proyek: **MIT OR Apache-2.0**.
  - Folder `_analysis/` berisi artefak riset KDE Connect (berlisensi GPL). **DILARANG KERAS** menyalin kode C++/Java/Kotlin dari `_analysis/` ke dalam kode sumber CoSync, dan **jangan pernah** melakukan `git add` pada `_analysis/`.

---

## 2. Batasan Kritis Lingkungan (Critical Constraints)

> ⚠️ **PERHATIAN UTAMA — BATASAN DISK (Sisa Ruang Bebas Sangat Ketat ~1.9 – 2.8 GiB):**
> Mesin pengembangan ini adalah macOS 13.7.8 (`x86_64`) dengan sisa ruang disk yang sangat ketat (hanya tersisa ~1.9 – 2.8 GiB dari total 113 GiB). Setiap AI agent **WAJIB** mematuhi aturan anggaran disk berikut agar tidak memicu kehabisan ruang disk (*disk full*):

### 2.1 Anggaran Ruang Disk (Disk Budget)
- **`target/` (Debug Build):** **≤ 400 MB** (wajib non-incremental).
- **`~/.cargo/registry/`:** **≤ 400 MB** (hanya dependensi host `x86_64-apple-darwin`).
- **`~/.rustup/`:** **≤ 550 MB** (profil minimal + stable host toolchain saja).
- **Milestone M5 (Android Build):** **0 MB lokal** — Build Android (NDK arm64-v8a, SDK, Gradle) dialihkan sepenuhnya ke **GitHub Actions CI** (`.github/workflows/ci.yml`). **DILARANG KERAS** mengunduh Android NDK (~1.3 GB) dan Android SDK (~800 MB) ke mesin lokal ini karena akan langsung menghabiskan sisa disk!

### 2.2 Aturan Konfigurasi Wajib
1. **File `.cargo/config.toml` Wajib Ada:**
   Mematikan incremental compilation secara global demi menghemat ~336+ MB ruang disk:
   ```toml
   [build]
   incremental = false

   [env]
   CARGO_INCREMENTAL = "0"

   [alias]
   fetch-host = "fetch --target x86_64-apple-darwin"
   ```
2. **Konfigurasi `Cargo.toml` Wajib Hemat Disk:**
   Profil root `Cargo.toml` harus selalu mempertahankan optimasi ukuran tanpa debuginfo:
   ```toml
   [profile.dev]
   debug = 0
   strip = "debuginfo"

   [profile.dev.package."*"]
   opt-level = "s"
   debug = false

   [profile.release]
   opt-level = "z"
   lto = true
   codegen-units = 1
   panic = "abort"
   strip = true
   ```
3. **Pencegahan Pengunduhan Crate Multi-Platform (`cargo fetch`):**
   - Jalankan `cargo fetch --target x86_64-apple-darwin` (atau `cargo fetch-host` / `make fetch`).
   - Jangan menjalankan `cargo fetch` tanpa target filter, karena Cargo akan mengunduh ratusan megabyte crate Windows (`windows-sys`, dll.) dan crate `aws-lc-sys` ke `~/.cargo/registry/src/`.
4. **Minimal Dependency & Feature Footprint:**
   - **JANGAN** mengaktifkan `tokio = { features = ["full"] }`. Hanya aktifkan: `["rt", "rt-multi-thread", "net", "time", "sync", "macros", "fs", "io-util"]`.
   - Di `cosync-macos`, gunakan fitur minimal `objc2-app-kit` (tanpa `NSFont`) dan `objc2-foundation` (hanya `NSString`, `NSTimer`).
   - `cosync-core` dikonfigurasi `crate-type = ["lib", "cdylib"]` agar bisa dikompilasi menjadi `libcosync_core.so` oleh CI untuk Android.
5. **Jangan Buat Banyak Target Directory:**
   - Gunakan satu `target/` di root workspace. Jangan membuat sub-workspace terpisah yang menduplikasi build cache.

---

## 3. Struktur Direktori Workspace

```text
cosystem/
├── AGENTS.md                     # Panduan untuk AI Agents (file ini)
├── PLAN.md                       # Spesifikasi arsitektur, protokol, & milestone lengkap
├── Cargo.toml                    # Root Cargo workspace
├── crates/
│   ├── cosync-core/              # Pure Rust library (UI-agnostic)
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── protocol/         # Frame codec ("CSY1"), CBOR map, PacketType, STREAM chunking
│   │   │   ├── crypto/           # Ed25519 + X25519 identity, HELLO handshake, ChaCha20-Poly1305, SAS 6-digit
│   │   │   ├── transport/        # Transport trait, LAN (UDP broadcast + TCP), WAN (MQTT E2E), LinkSelector
│   │   │   ├── device/           # Device state, PairState, TrustStore (pinning)
│   │   │   ├── plugin/           # Plugin trait & implementasi: clipboard, share, notification
│   │   │   ├── store/            # Penyimpanan konfigurasi & pinned keys (mode 0600)
│   │   │   └── ffi/              # JNI bindings untuk Android (feature-gated)
│   │   └── tests/                # Integration test 2 instance (in-memory & localhost TCP)
│   ├── cosync-daemon/            # CLI headless & background daemon (`cosync`)
│   └── cosync-macos/             # macOS Menu Bar app (`tray-icon`, `muda`, `objc2-*`, `rfd`)
├── android/                      # Thin Kotlin shell (Service, Tile, NotificationListener) + Gradle
├── proto/                        # Dokumentasi spesifikasi protokol & vektor uji
└── _analysis/                    # [JANGAN DI-COMMIT] Referensi analisis clean-room
```

---

## 4. Spesifikasi Teknis Inti (Wajib Diikuti Saat Implementasi)

### 4.1 Wire Frame & Serialisasi (`cosync-core::protocol`)
- Header 12-byte: `magic: "CSY1" (4B)` | `ver: u8 (1)` | `type: u8` | `flags: u16 BE` | `len: u32 BE` | diikuti `body` sepanjang `len`.
- Batasi ukuran frame maksimum (`MAX_FRAME_LEN = 128 KiB`) sebelum alokasi memori untuk mencegah serangan DoS OOM.
- Body dikodekan dengan **CBOR** (`ciborium` atau `minicbor`).
- **Penting:** Untuk data biner di dalam CBOR (seperti public key, nonce, signature, atau potongan file), gunakan **native CBOR byte string (`bstr` / `serde_bytes`)**, **BUKAN** Base64.

### 4.2 Kriptografi & Pairing (`cosync-core::crypto`)
- **Identitas:** 1 master seed 32-byte menurunkan keypair `Ed25519` (signing) dan `X25519` (key agreement) via HKDF. Disimpan dengan permission `0600`.
- **Handshake (`HELLO` ↔ `HELLO`):**
  - Kedua sisi bertukar ephemeral `X25519` + static `X25519` + tanda tangan `Ed25519` atas transcript `(HELLO_initiator || HELLO_responder)`.
  - Turunkan `k_c2s`, `k_s2c`, dan `k_files` menggunakan `HKDF-SHA256`.
  - Semua frame setelah `HELLO` dienkripsi dengan `ChaCha20-Poly1305` menggunakan monotonic 64-bit nonce counter per arah.
- **Trust & Pairing:**
  - **Jangan** menerapkan auto-trust buta berdasarkan subnet `/24` tanpa konfirmasi pada perangkat yang belum pernah di-pair.
  - Perangkat baru diverifikasi sekali dengan **6-digit SAS** (`HKDF(transcript, "cosync-verify")`) / konfirmasi 1-klik, lalu public key-nya di-*pin* permanen di `TrustStore`. Koneksi berikutnya (baik di LAN maupun WAN) berlangsung otomatis jika pin cocok.

### 4.3 Transport & Transfer File (`cosync-core::transport`)
- **Prioritas Link (`LinkSelector`):**
  - `cost(link) = base_cost(scope) + rtt_ms / 20 + staleness_penalty` (`Local = 0`, `Internet = 500`).
  - **Adaptive Standby:** Saat link LAN sehat, link WAN masuk ke mode *dormant/standby* (keepalive panjang atau on-demand saat LAN putus) untuk menghemat baterai Android.
- **Transfer File (`STREAM` `0x08`):**
  - Gunakan *chunked inline streaming* (≤ 64 KiB di LAN, ≤ 16 KiB di WAN) dengan sliding-window `ACK` di atas koneksi aktif, sehingga tidak gagal karena firewall dan tetap bekerja di jalur WAN.
  - Berikan prioritas antrean lebih tinggi untuk frame `DATA` (clipboard/notifikasi) dan `PING` di sela-sela pengiriman chunk `STREAM` agar tidak terjadi *Head-of-Line blocking*.

### 4.4 Integrasi Platform
- **macOS (`cosync-macos`):**
  - Jalankan dengan `ActivationPolicy::Accessory` (hanya muncul di Menu Bar, tidak memenuhi Dock).
  - Clipboard menggunakan `NSPasteboard::generalPasteboard().changeCount()` (polling ringan tiap ~400 ms + anti-loop hash TTL 2 detik).
  - Notifikasi menggunakan `UNUserNotificationCenter` dengan fallback otomatis ke `osascript` jika binary dijalankan tanpa bundle `.app` yang di-sign.
- **Android (`android/`):**
  - Terima clipboard di background via `ClipboardManager.setPrimaryClip`.
  - Kirim clipboard dari Android ke macOS via **Quick Settings `TileService`**, **Share Target (`ACTION_SEND`)**, dan **saat window mendapat fokus** (hindari memaksa user mengganti keyboard/IME utama).
  - Simpan file masuk ke `Downloads/CoSync/` via `MediaStore.Downloads` (tanpa meminta izin tulis penuh atau dialog SAF yang rumit).

---

## 5. Standar Kode & Alur Kerja (Coding & Verification Guidelines)

1. **Idiomatic & Safe Rust:**
   - Gunakan `thiserror` untuk error library di `cosync-core` dan `anyhow` hanya di level aplikasi/CLI (`cosync-daemon`, `cosync-macos`).
   - Dilarang menggunakan `.unwrap()` atau `.expect()` pada jalur jaringan/parsing paket eksternal (semua input jaringan dianggap tidak tepercaya).
   - Gunakan `unsafe` **hanya** bila mutlak diperlukan untuk FFI (`objc2` di macOS atau `jni` di Android), dan bungkus dalam abstraksi aman yang tipis.
2. **Verifikasi Sebelum Menyelesaikan Tugas:**
   Setiap kali selesai mengimplementasikan modul atau fitur, jalankan perintah berikut:
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
3. **Urutan Implementasi (Milestone):**
   Ikuti tahapan di `PLAN.md` secara berurutan:
   - **M0:** Setup workspace & protokol dasar.
   - **M1:** `cosync-core` (frame, crypto, LAN discovery/TCP) + `cosync-daemon` CLI.
   - **M2:** Plugin Clipboard + `cosync-macos` Menu Bar app.
   - **M3:** Plugin Share (chunked `STREAM` + SHA-256 verify).
   - **M4:** WAN Transport (MQTT E2E Blinded Mailbox + failover otomatis LAN ↔ WAN).
   - **M5:** Android app (Kotlin shell + JNI + Clipboard/Share).
   - **M6:** Plugin Notification (Android `NotificationListenerService` + Reply `RemoteInput` ↔ macOS).
   - **M7:** Packaging, code signing ad-hoc, & optimasi ukuran binary.
