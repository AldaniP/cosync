# AGENTS.md — Panduan Konteks & Aturan Proyek CoSync untuk AI Agents

Dokumen ini adalah sumber kebenaran (*single source of truth*) bagi semua AI coding agent (Claude Code, Antigravity, Cursor, Codex, GitHub Copilot, dll.) yang bekerja di repositori `/Users/mac/Documents/Project/cosystem`.

Baca dokumen ini, `proto/SPEC.md` (spesifikasi protokol yang normatif) dan `docs/` sebelum menulis kode, menambah dependensi, atau membuat perubahan arsitektur. `PLAN.md` menyimpan rencana desain awal dan bersifat historis.

---

## 1. Gambaran Umum Proyek (Project Overview)

**CoSync** adalah aplikasi sinkronisasi perangkat lintas jaringan (**macOS** Intel `x86_64`, **Android** `arm64-v8a`, & **Windows** `x86_64`) berbasis **Rust** untuk:
1. **Sinkronisasi Clipboard 2 Arah** (`cosync.clipboard.*`)
2. **Berbagi File, URL, dan Teks** (`cosync.share.*`)
3. **Mirroring & Balas Notifikasi** (`cosync.notification.*`)

Plugin lain yang sudah ada: kontrol media (`cosync.media.*`), remote input
(`cosync.remoteinput`), baterai (`cosync.battery`), ping (`cosync.ping`),
find my phone (`cosync.findmyphone.request`) dan lock (`cosync.lock`).

### Prinsip Utama Arsitektur:
- **Bahasa Utama:** **Rust** (Edition 2021, async runtime `tokio`).
- **Transport-Ladder (Otomatis Prefer LAN):**
  1. Jika peer terdeteksi di jaringan lokal (UDP broadcast `:17416` / Last-Known IP cache) → gunakan **koneksi TCP langsung** (`base_cost = 0`).
  2. Jika tidak berada di jaringan lokal (atau Wi-Fi terputus) → otomatis *failover* ke **jalur WAN E2E** melalui broker MQTT publik (`TLS :8883`) dengan *Derived Blinded Mailbox* (`HMAC-SHA256(K_pair, "cosync-v1/wan-box" || device_id || hour)`, topik berganti setiap jam), tanpa memerlukan server milik sendiri.
- **Ultra-Ringan (Tanpa Tauri / Tanpa WebView / Tanpa Node.js):**
  - **Core (`cosync-core`):** Pure Rust library yang UI-agnostic.
  - **CLI/Daemon (`cosync-daemon`):** Binary headless untuk CLI/server.
  - **macOS (`cosync-macos`):** Native Menu Bar Daemon murni di Rust, digambar langsung dengan AppKit via `objc2` (`NSStatusBar` + `NSMenu`). **Jangan** menambahkan `tray-icon`/`muda` (menarik toolkit windowing besar), Tauri, Electron, atau frontend web (`node_modules`).
  - **Android (`android/`):** Thin Kotlin Shell (`ForegroundService`, `NotificationListenerService`, `TileService`, `Share Intent`, `DeviceAdmin`, updater in-app) yang memanggil `libcosync_core.so` (`cdylib`) melalui **JNI**.
  - **Windows (`windows/cosync-windows`):** Native tray app murni Rust dengan API Win32 via `windows-sys` (ikon tray + menu popup, clipboard, dialog, balloon notification). **Jangan** menambahkan `tray-icon`/`muda`, Tauri, Electron, atau WebView. Status saat ini: Windows–iPhone MVP (pairing, LAN/WAN, clipboard, share file/teks/URL, ping, notifikasi lokal).
- **Lisensi & Kepatuhan Clean-Room:**
  - Lisensi proyek: **MIT OR Apache-2.0**.
  - Folder `_analysis/` berisi artefak riset KDE Connect (berlisensi GPL). **DILARANG KERAS** menyalin kode C++/Java/Kotlin dari `_analysis/` ke dalam kode sumber CoSync, dan **jangan pernah** melakukan `git add` pada `_analysis/`.

---

## 2. Batasan Kritis Lingkungan (Critical Constraints)

> ⚠️ **PERHATIAN UTAMA — BATASAN DISK (Sisa Ruang Bebas Sangat Ketat):**
> Mesin pengembangan ini adalah macOS 13.7.8 (`x86_64`) dengan sisa ruang disk yang sangat ketat (hanya beberapa GiB dari total 113 GiB; cek kondisi terkini dengan `make sizes`). Setiap AI agent **WAJIB** mematuhi aturan anggaran disk berikut agar tidak memicu kehabisan ruang disk (*disk full*):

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
├── PLAN.md                       # Rencana desain awal (historis)
├── README.md                     # Ikhtisar proyek & quick start
├── CHANGELOG.md                  # Riwayat rilis
├── CONTRIBUTING.md               # Alur kontribusi
├── SECURITY.md                   # Threat model & pelaporan kerentanan
├── Cargo.toml                    # Root Cargo workspace
├── docs/                         # Arsitektur, build, CLI, platform, rilis
├── engine/
│   ├── cosync-core/              # Pure Rust library (UI-agnostic)
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── node.rs           # Actor node: loop utama, link, event
│   │   │   ├── pairing.rs        # Pairing rendezvous berbasis kode
│   │   │   ├── protocol/         # Frame codec ("CSY1"), CBOR map, PacketType
│   │   │   ├── crypto/           # Ed25519 + X25519 identity, handshake, AEAD, SAS
│   │   │   ├── transport/        # LinkSelector, LAN (UDP + TCP), WAN (MQTT E2E)
│   │   │   ├── device/           # Device state, PairState, TrustStore (pinning)
│   │   │   ├── plugin/           # Plugin trait & 9 plugin fitur
│   │   │   ├── store/            # Konfigurasi & pinned keys (mode 0600)
│   │   │   └── ffi/              # JNI bindings untuk Android (feature-gated)
│   │   └── tests/               # Handshake, LAN TCP, golden wire vectors
│   └── cosync-daemon/            # CLI headless & background daemon (`cosync`)
├── android/                      # Thin Kotlin shell + Gradle (README di dalam)
├── macos/                        # macOS Menu Bar app (AppKit via objc2)
├── windows/                      # Native Win32 tray app (Rust + windows-sys)
├── ios/                          # Placeholder untuk front end iOS
├── proto/                        # Spesifikasi protokol & vektor uji (SPEC.md, README.md)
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
  - **Prefer LAN:** `LinkSelector` memilih LAN selama link sehat (`base_cost` lebih rendah); link WAN tetap hidup sebagai cadangan sehingga failover tidak perlu menunggu koneksi baru.
- **Transfer File (`STREAM` `0x08`):**
  - Gunakan *chunked inline streaming* (`DEFAULT_CHUNK_SIZE = 32 KiB`) dengan sliding-window `ACK` (`WINDOW_SIZE = 8`) di atas koneksi aktif, sehingga tidak gagal karena firewall dan tetap bekerja di jalur WAN.
  - Verifikasi SHA-256 atas seluruh file sebelum file dipindahkan dari lokasi sementara ke folder unduhan.
  - Jaga agar frame `DATA` (clipboard/notifikasi) dan `PING` tidak tertahan di belakang chunk `STREAM` yang besar (hindari *Head-of-Line blocking*).

### 4.4 Integrasi Platform
- **macOS (`cosync-macos`):**
  - Jalankan dengan `ActivationPolicy::Accessory` (hanya muncul di Menu Bar, tidak memenuhi Dock).
  - Clipboard menggunakan `NSPasteboard::generalPasteboard().changeCount()` (polling ringan tiap ~400 ms); anti-loop di core berbasis hash nilai terakhir yang dikirim/diterima, bukan jendela waktu.
  - Notifikasi menggunakan `UNUserNotificationCenter` dengan fallback otomatis ke `osascript` jika binary dijalankan tanpa bundle `.app` yang di-sign.
- **Android (`android/`):**
  - Terima clipboard di background via `ClipboardManager.setPrimaryClip`.
  - Kirim clipboard dari Android ke macOS via **Quick Settings `TileService`**, **Share Target (`ACTION_SEND`)**, dan **saat window mendapat fokus** (hindari memaksa user mengganti keyboard/IME utama).
  - Simpan file masuk ke `Downloads/cosystem/` via `MediaStore.Downloads` (tanpa meminta izin tulis penuh atau dialog SAF yang rumit).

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
   Milestone di atas adalah rencana awal. Fitur sesudahnya (media, remote
   input, lock, battery, ping, find my phone, updater) tercatat di
   `CHANGELOG.md`, dan spesifikasi protokolnya di `proto/SPEC.md`.

---

## 6. DOX (Hierarki AGENTS.md)

Repo ini memakai DOX: setiap `AGENTS.md` adalah kontrak kerja yang mengikat
untuk subtree-nya. Produk kerja, materi sumber, instruksi, catatan, aset, dan
dokumentasi tahan lama harus dapat dipahami dari `AGENTS.md` terdekat plus
seluruh parent di atasnya.

### Baca Sebelum Mengedit

1. Baca root `AGENTS.md`.
2. Identifikasi setiap file/folder yang akan disentuh.
3. Telusuri dari root ke setiap target path.
4. Baca setiap `AGENTS.md` di sepanjang rute.
5. Bila parent `AGENTS.md` mencantumkan child `AGENTS.md` yang cakupannya
   memuat path itu, baca child tersebut dan lanjutkan dari sana.
6. Gunakan `AGENTS.md` terdekat sebagai kontrak lokal dan parent doc untuk
   aturan repo-wide.
7. Bila dokumen bertentangan, dokumen terdekat mengatur detail lokal, tetapi
   tidak ada child doc yang boleh melemahkan DOX.

Jangan mengandalkan ingatan. Baca ulang rantai DOX yang relevan di sesi ini
sebelum mengedit.

### Perbarui Setelah Mengedit

Setiap perubahan bermakna wajib melalui pass DOX sebelum tugas dinyatakan
selesai. Perbarui `AGENTS.md` pemilik terdekat bila perubahan menyentuh:

- tujuan, cakupan, kepemilikan, atau tanggung jawab
- struktur, kontrak, alur kerja, atau aturan operasional yang tahan lama
- input/output, izin, batasan, efek samping, atau artefak yang diwajibkan
- preferensi pengguna soal perilaku, komunikasi, proses, organisasi, kualitas
- pembuatan, penghapusan, pemindahan, rename, atau isi indeks `AGENTS.md`

Perbarui parent doc bila struktur/kepemilikan/alur kerja/indeks child di
tingkat parent berubah. Perbarui child doc bila perubahan parent mengubah
aturan lokal. Hapus teks basi atau kontradiktif segera. Edit kecil yang tidak
mengubah perilaku/kontrak boleh tidak mengubah doc, tetapi pass DOX tetap
dijalankan.

### Hierarki

- Root `AGENTS.md` adalah rel: instruksi proyek, preferensi global, aturan
  alur kerja tahan lama, dan Child DOX Index tingkat atas.
- Child `AGENTS.md` memegang instruksi domainnya sendiri dan Child DOX
  Index-nya sendiri.
- Setiap parent menjelaskan apa yang dicakup child langsungnya dan apa yang
  tetap dimiliki parent.
- Semakin dekat doc ke pekerjaan, semakin spesifik dan praktis isinya.

### Bentuk Child Doc

Urutan bagian default: Purpose, Ownership, Local Contracts, Work Guidance,
Verification, Child DOX Index. Child `AGENTS.md` dibuat ketika sebuah folder
menjadi batas yang tahan lama dengan tujuan/aturan/tanggung jawab/alur
kerja/materi/standar kualitasnya sendiri. Work Guidance harus mencerminkan
standar saat ini; Verification harus mencerminkan pengecekan yang benar-benar
ada.

### Gaya

- Ringkas, mutakhir, operasional.
- Dokumentasikan kontrak yang stabil, bukan catatan harian.
- Aturan broad di parent, detail konkret di child.
- Bullet langsung dengan nama eksplisit.
- Jangan menduplikasi aturan di banyak file kecuali tiap scope butuh versi
  lokal.
- Hapus catatan basi daripada menjelaskan sejarah.
- Pangkas pernyataan jelas, aturan berulang, detail salah tempat, dan
  peringatan untuk risiko yang sudah tidak ada.

### Closeout

1. Cek ulang path yang berubah terhadap rantai DOX.
2. Perbarui doc pemilik terdekat dan parent/child yang terdampak.
3. Segarkan setiap Child DOX Index yang terdampak.
4. Hapus teks basi atau kontradiktif.
5. Jalankan verifikasi yang ada bila relevan.
6. Laporkan doc yang sengaja tidak diubah dan alasannya.

### Child DOX Index

- `engine/AGENTS.md` - inti Rust (library + daemon), aturan UI-agnostic dan
  keamanan jaringan.
  - `engine/cosync-core/AGENTS.md` - kontrak protokol, kripto, transport,
    plugin, store, FFI.
  - `engine/cosync-daemon/AGENTS.md` - CLI/daemon headless dan IPC.
- `android/AGENTS.md` - shell Kotlin tipis, JNI, layanan Android, UI.
- `macos/AGENTS.md` - menu bar app AppKit via objc2.
- `windows/AGENTS.md` - tray app Win32 via windows-sys, aksi menu, clipboard,
  dialog, notifikasi balloon.
- `proto/AGENTS.md` - spesifikasi protokol normatif dan vektor uji.
- `docs/AGENTS.md` - dokumentasi proyek.
- `scripts/AGENTS.md` - skrip build/dev/demo.
- `.github/AGENTS.md` - CI, rilis, dan template kolaborasi.

`ios/` belum punya child DOX: masih placeholder tanpa kode (dijelaskan di
`README.md` di dalamnya).
