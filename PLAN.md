# CoSync — Sinkronisasi Perangkat Lintas Jaringan (Rust)

> **Catatan historis.** Dokumen ini adalah rencana desain awal dan disimpan
> sebagai arsip. Dokumentasi terkini ada di [`README.md`](README.md),
> [`docs/`](docs/README.md) dan [`proto/SPEC.md`](proto/SPEC.md). Beberapa
> detail berubah saat implementasi: topik relay kini
> `HMAC-SHA256(K_pair, "cosync-v1/wan-box" || device_id || hour)` (berganti
> tiap jam), kode pairing 16 karakter Base32, chunk file 32 KiB, folder
> unduhan `Downloads/cosystem`, dan UI macOS memakai AppKit langsung.

> Aplikasi desktop (macOS) + mobile (Android) berbasis Rust untuk sinkronisasi
> clipboard, share file/URL/teks, dan notifikasi.
>
> Arsitektur **transport-ladder**: saat peer terdeteksi di jaringan lokal →
> koneksi TCP direct (cepat, tanpa pihak ketiga); saat tidak → tetap jalan lewat
> jalur WAN terenkripsi E2E. Tidak ada server milik sendiri yang harus dioperasikan.

- **Status:** Historis (rencana awal; implementasi saat ini mengikuti `proto/SPEC.md`)
- **Workspace:** `/Users/mac/Documents/Project/cosystem`
- **Lisensi proyek:** MIT / Apache-2.0 (clean-room, bukan turunan GPL KDE Connect)

---

## A. Ringkasan

| Aspek | Nilai |
|---|---|
| Bahasa | Rust (edition 2021), async runtime `tokio` |
| Target utama | macOS 13.7.8 (Intel x86_64), Android (arm64-v8a) |
| Model jaringan | LAN-first (deteksi otomatis), fallback WAN E2E via signaling |
| Server sendiri | **Tidak ada** — memakai public broker hanya sebagai signaling/relay ciphertext |
| GUI / Shell | **macOS Menu Bar Daemon** (`tray-icon` + `tao`, ~0 MB WebView idle) · **Android Kotlin Shell + JNI** (`cosync-core.so`) |
| Headless | CLI daemon terpisah (server/NAS/CLI user) |
| Fitur v1 | Clipboard 2 arah · Share file/URL/teks · Notifikasi (terima & balas) |

---

## B. Temuan Analisis → Implikasi Desain

Analisis dilakukan dengan **REA** (`inspect_artifact`, `inspect_android_package`,
`search_android_classes`, `inspect_android_class`, `inspect-android-method`)
terhadap APK `org.kde.kdeconnect_tp` 1.37.2 (F-Droid) dengan provider JADX 0.7.1,
dikombinasikan dengan pembacaan source C++ `kde/kdeconnect-kde`.

| Temuan | Implikasi ke CoSync |
|---|---|
| `LanLinkProvider` = UDP broadcast `:1716` + mDNS `_kdeconnect._udp.local` + TCP `1716-1764` + TLS | Pola discovery yang proven; polanya diadopsi, port & tipe paket diganti |
| Identity packet: `deviceId, deviceName, deviceType, protocolVersion, incomingCapabilities[], outgoingCapabilities[]` | Konsep **capability negotiation** dipertahankan (plugin mati/hidup sesuai kemampuan peer) |
| `kdeconnect.pair` + toleransi skew jam ±1800 dtk | Pairing wajib punya toleransi jam (HP sering salah waktu) |
| Transfer file = **koneksi TCP terpisah** + `payloadSize` + `payloadTransferInfo.port` | Dioptimalkan: **Chunked inline frame (`STREAM`)** lewat sesi terenkripsi yang sudah ada → tidak perlu buka port baru (firewall-friendly) & kompatibel untuk LAN maupun WAN relay/P2P |
| `TrustedNetworkHelper` (KDE 1.37): SSID-based trusted network → device **belum paired** boleh konek di Wi-Fi tepercaya | Diadopsi secara aman: di LAN tepercaya tidak me-bypass pairing (mencegah serangan Wi-Fi publik `/24`), melainkan **auto-prompt pairing instan** atau verifikasi 1-klik dengan *pinning* permanen |
| Permission `ACCESS_LOCAL_NETWORK` (Android 17 / SDK 37) | Build Android wajib menangani permission ini untuk UDP broadcast |
| Multiplexer Bluetooth (`185f3df4-…`, header 19 byte, READ/WRITE flow control) | Referensi desain channel; **di luar scope v1** |
| Lisensi KDE Connect = GPL-2.0-only OR GPL-3.0-only OR KDE-Accepted-GPL | **Clean-room**: tidak menyalin kode C++/Java mereka. Protokol sendiri → lisensi MIT/Apache aman |
| Protokol KDE Connect **tidak punya jalur WAN sama sekali** | Ruang kosong yang diisi CoSync: E2E + transport ladder |

### Ringkasan aset analisis

Berkas analisis ada di `_analysis/` (scratch, tidak ikut ke repo):

```
_analysis/
├── kdeconnect-kde/          # clone source kde/kdeconnect-kde (depth 1)
├── kdeconnect_13702.apk     # APK Android 1.37.2 dari F-Droid
├── jadx-headless-mcp-0.7.1-all.jar
└── rea_out/                # hasil Evidence REA (class + method inventories)
```

---

## C. Keputusan Desain Utama

| Keputusan | Konsekuensi teknis |
|---|---|
| **Ecosystem tertutup** | Protokol & keying didesain ulang; tidak perlu kompatibilitas byte-per-byte. Namespace paket `cosync.*` (menghindari `kdeconnect.*`) |
| **Tanpa server milik sendiri, data tetap aman** | Kunci statis per-device + handshake E2E. Jalur WAN memakai public broker **hanya sebagai signaling**; frames yang lewat broker tetap terenkripsi E2E → broker hanya melihat routing metadata, bukan isi. Broker dapat diganti self-hosted kapan saja (1 baris config) |
| **macOS + Android, ultra-ringan** | **Tanpa Tauri/WebView permanen**: macOS jalan sebagai native Menu Bar Daemon (`tray-icon` + `tao`, RAM < 10 MB, binary ~4–6 MB); Android memakai Kotlin shell tipis + `cosync-core` via JNI/UniFFI (memudahkan `NotificationListenerService` & `ForegroundService` tanpa overhead WebView). Opsi Tauri hanya untuk dialog kompleks jika dibutuhkan di masa depan |
| **Clipboard 2 arah, Share, Notifikasi** | 3 plugin; masing-masing punya batasan platform yang harus ditangani (lihat §G) |

---

## D. Arsitektur

```
┌────────────────── cosync-macos (Rust Menu Bar) ──┐  ┌── cosync-android (Kotlin + JNI) ──┐
│  tray-icon + tao + native menu/dialogs (~5 MB)   │  │  Service/Tile/NotifListener + UI  │
└────────────────────────┬─────────────────────────┘  └─────────────────┬─────────────────┘
                         │ direct library call                          │ JNI / UniFFI
┌────────────────────────▼──────────────────────────────────────────────▼─────────────────┐
│                              cosync-core  (pure Rust lib)                               │
│                                                                                         │
│  protocol/   frame codec, Packet, PacketType, capabilities, versioning                  │
│  crypto/     device identity (Ed25519), session keys (X25519+HKDF+ChaCha20-Poly1305)     │
│  transport/  ┌─ lan/    UDP broadcast + mDNS + TCP direct                               │
│              ├─ wan/    MQTT E2E signaling/relay + opsional UDP hole-punch              │
│              └─ link.rs Transport trait, Endpoint, On-Demand LinkSelector               │
│  device/     Device, DeviceInfo, Link, PairState, TrustStore                            │
│  plugin/     Plugin trait + registry + capability negotiation                           │
│  store/      device registry, pinned pubkeys, settings (CBOR/JSON)                      │
└────────────────────────────────────────────┬────────────────────────────────────────────┘
                                             │
                                 ┌───────────▼────────────┐
                                 │  cosync-daemon (CLI)   │  ← headless, untuk server/NAS/CLI
                                 └────────────────────────┘
```

Pola **UI-agnostic core** (mengikuti KDE Connect: "UI-agnostic core library") —
`cosync-core` adalah murni library Rust tanpa ketergantungan GUI. Di macOS, aplikasi
berjalan sebagai Menu Bar daemon ringan tanpa perlu merender halaman web (menghemat
40–80 MB RAM idle `WKWebView` dan memangkas waktu build ratusan crate Tauri/Node.js).
Di Android, service background (`ForegroundService`, `NotificationListenerService`,
`TileService`) ditulis tipis di Kotlin dan memanggil `cosync-core` (`cdylib`) langsung.

---

## E. Protokol & Kriptografi

### E.1 Frame (transport-independent)

```
 0        4      5      6        8                8+len
 +--------+-----+-----+--------+-----------------+---------+
 | "CSY1" | ver | type| flags  | len (u32 BE)    | body    |
 +--------+-----+-----+--------+-----------------+---------+
   magic   u8    u8     u16        u32              len bytes
```

| Field | Keterangan |
|---|---|
| `magic` | `"CSY1"` — 4 byte, deteksi cepat & aman dari stream acak |
| `ver` | versi protokol (saat ini `1`) |
| `type` | jenis pesan (lihat tabel di bawah) |
| `flags` | bitmask: `COMPRESSED`, `MORE`, `ACK_REQUIRED` |
| `len` | panjang body dalam byte (u32 big-endian) |
| `body` | CBOR map (`ciborium` atau `minicbor`) — self-describing, compact, mendukung byte array (`bstr`) langsung tanpa overhead Base64 |

Tipe pesan:

| Nilai | Nama | Fungsi |
|---|---|---|
| `0x01` | `HELLO` | Handshake sesi |
| `0x02` | `IDENTITY` | Info device + capability |
| `0x03` | `PAIR` | Permintaan/respons pairing |
| `0x04` | `DATA` | Payload plugin (kontrol, teks, notifikasi) |
| `0x05` | `ACK` | Konfirmasi / flow-control window |
| `0x06` | `PING` | Keepalive |
| `0x07` | `CLOSE` | Tutup sesi |
| `0x08` | `STREAM` | Chunk transfer file terenkripsi (inline multiplexed) |

Payload file dikirim dalam potongan (`STREAM` chunks ≤ 64 KiB) dengan sliding-window
`ACK` di atas transport aktif, atau koneksi TCP paralel di LAN untuk file raksasa (§E.5).

### E.2 Identitas Device

- Saat pertama jalan: generate **1 master seed 32-byte** (CSPRNG OS), lalu turunkan
  **Ed25519** keypair (signing) dan **X25519** keypair (key agreement) via HKDF,
  simpan di `~/Library/Application Support/cosync/identity.key` (mode 0600, atau
  macOS Keychain / Android Keystore).
- `device_id` = `base32-lowercase(SHA-256(ed25519_pub))[0..32]` → 32 karakter,
  pola Similar KDE Connect (`^[a-zA-Z0-9_-]{32,38}$`).
- Body `IDENTITY` (dikodekan sebagai CBOR map, field biner memakai native CBOR `bstr` tanpa Base64):

```jsonc
{
  "device_id": "…32 chars…",
  "name": "MacBook",
  "device_type": "desktop",         // desktop | laptop | phone | tablet
  "signing_pub": h'...',            // 32 bytes raw CBOR bstr
  "x25519_pub":  h'...',            // 32 bytes raw CBOR bstr
  "caps_in":  ["cosync.clipboard.set", …],
  "caps_out": ["cosync.clipboard.set", …],
  "nonce": h'...'                   // 24 bytes raw CBOR bstr
}
```

### E.3 Handshake Sesi (E2E, forward secrecy, mutual auth)

Pola **X25519 Ephemeral-Static + Ed25519 Transcript Signature** (atau **Noise XX/IK**),
diimplementasikan bersih dengan crate Rust standar (`x25519-dalek`, `ed25519-dalek`,
`hkdf`, `chacha20poly1305`, ±250 LOC):

```
Initiator                                     Responder
  |---- HELLO {did, x_pub, eph_pub, sig_i} -->|
  |<--- HELLO {did, x_pub, eph_pub, sig_r} ---|
  |                                             |
  |   shared = X25519(eph_i, eph_r)             |  ← forward secrecy
  |   auth   = X25519(sk_i, x_pub_r)            |  ← otentikasi statis DH
  |           + X25519(x_pub_i, sk_r)           |
  |   verifikasi Ed25519 sig_i & sig_r atas     |  ← ikat identitas & cegah KCI
  |     transcript (HELLO_i || HELLO_r)         |
  |   HKDF-SHA256(shared || auth || transcript) |
  |     -> k_c2s, k_s2c, k_files                |
  |                                             |
  |==== ChaCha20-Poly1305, nonce counter =====>|
```

- **Kenapa simetris (`HELLO` ↔ `HELLO`) lebih baik dari Noise IK murni untuk discovery?**
  Saat pertama kali bertemu di LAN/WAN, Initiator belum tentu tahu `x_pub` Responder.
  Pertukaran `HELLO` dua arah yang ditandatangani `Ed25519` bekerja baik untuk *first-contact*
  (seperti Noise XX) maupun koneksi ulang (*pinned* di `TrustStore`), sekaligus tahan terhadap
  *Key Compromise Impersonation (KCI)*.
- Kunci stream file diturunkan terpisah (`k_files`) → chunk file punya nonce & konteks AEAD sendiri.
- **Mutual authentication** dijamin oleh pin `signing_pub` & `x25519_pub` di `TrustStore`.
- `protocol_version` di-bind ke transcript → anti-downgrade.

### E.4 Pairing & Trust

```
 belum paired                              sudah pinned
 ────────────                              ──────────
 HELLO  ────────►  kedua sisi hitung        HELLO ──► handshake langsung,
              ◄──── SAS 6 digit                     trust dicek dari TrustStore
        tampilkan kode di kedua device              (pin mismatch = TOLAK)
        user klik "Terima" (1-klik di LAN)
              └─► simpan pubkey peer ke TrustStore
```

- **Verifikasi kode (SAS)**: 6 digit dari `HKDF(transcript, "cosync-verify")`.
- **Keamanan LAN (Perbaikan atas TOFU buta `/24`)**: Menerima device apa pun di `/24`
  yang sama tanpa konfirmasi berbahaya saat user berada di Wi-Fi publik/kafe/kampus.
  Solusi yang lebih aman & tetap praktis:
  1. **Sekali Pair, Selamanya Otomatis**: Begitu kedua device di-pair sekali (1-klik
     konfirmasi kecocokan 6 digit), koneksi berikutnya di jaringan mana pun 100% otomatis
     tanpa tanya lagi karena kunci publik sudah di-*pin*.
  2. **Mode Fast-Pair LAN**: Di subnet lokal yang ditandai user sebagai "Rumah/Kantor",
     muncul pop-up 1-klik "Hubungkan dengan [Nama Device] (Kode: 123456)?" tanpa perlu
     mengetik kode manual.
- **Unpair** = hapus pin dari `TrustStore`.
- Batas: maksimal 16 sesi *unpaired* menggantung (mencegah memori habis akibat flooding).

### E.5 Transfer File (Chunked Multiplexed Stream + LAN Turbo)

Menggantikan desain lama yang *wajib* membuka port TCP baru (yang gagal jika port diblokir
firewall atau saat lewat jalur WAN relay):

```
Pengirim                                              Penerima
  |  DATA   {share.begin, id, name, size, sha256} ────► |
  |  STREAM {id, seq: 0, bytes (≤64 KiB)} ────────────► | (verifikasi AEAD per chunk)
  |  STREAM {id, seq: 1, bytes (≤64 KiB)} ────────────► |
  |  ◄────────────────────── ACK {id, ack_seq: 1, win}  | (sliding window 8 chunks)
  |  DATA   {share.done, id, sha256} ─────────────────► | (verifikasi SHA-256 penuh)
```

- **Universal (LAN & WAN)**: Karena lewat frame `STREAM` (tipe `0x08`) dengan ukuran
  chunk ≤ 64 KiB (LAN) atau ≤ 16 KiB (WAN MQTT), transfer file berjalan mulus baik di
  TCP langsung maupun di atas MQTT relay tanpa perlu membuka port baru di router/OS.
- **Tidak memblokir pesan kecil (No Head-of-Line Blocking)**: Karena tiap chunk maksimal
  64 KiB dan di-interleave dengan antrean prioritas tinggi (`DATA`/`PING` didahulukan
  oleh scheduler pengirim), clipboard & notifikasi tetap instan saat transfer file besar berjalan.
- **Opsional LAN Turbo**: Untuk file > 50 MB di LAN, dapat melakukan upgrade ke stream
  TCP kedua dengan token 128-bit jika port tidak diblokir firewall.

---

## F. Transport & Kebijakan "Prefer LAN Otomatis"

> Ini inti permintaan: **otomatis deteksi jika ada di jaringan lokal maka
> mengutamakan jaringan lokal; jika tidak berada di jaringan lokal tetap bisa
> digunakan.**

### F.1 Konsep: Endpoint & Scope

Setiap cara herointernal disimpan sebagai record:

```rust
struct Endpoint {
    transport: TransportId,   // Lan | Wan | Manual
    addr: SocketAddr,
    scope: Scope,            // Local | Internet
    rtt_ms: Option<u32>,
    last_seen: Instant,
}
```

Device record menyimpan **banyak link simultan**, bukan satu. Kunci desainnya:
tidak perlu deteksi biner "LAN atau bukan" — cukup **punya beberapa jalur**,
lalu pilih yang terbaik.

### F.2 LinkSelector (Kebijakan Prioritas & Hemat Baterai)

```
cost(link) = base_cost(link.scope) + rtt_ms(link) / 20 + staleness_penalty(link)
base_cost: Local = 0     Internet = 500
```

- **Local selalu menang** selama sehat → inilah "mengutamakan jaringan lokal".
- **Adaptive / On-Demand Standby (Hemat Baterai Android)**:
  - Daripada mengirim heartbeat 15 detik terus-menerus di *semua* link secara bersamaan
    (yang membuat radio seluler/Wi-Fi HP tidak pernah tidur / *Doze mode*), saat **link LAN
    aktif dan sehat**:
    - Link LAN memakai TCP keepalive ringan (`60s / 10s / 3`) dan hanya mengirim `PING`
      aplikasi saat ada trafik yang akan dikirim atau saat *idle* > 60 detik.
    - Link WAN masuk ke mode **dormant/standby** (keepalive MQTT dilonggarkan ke `120–300 detik`
      atau hanya disambungkan seketika saat link LAN terputus / jaringan berubah via callback OS).
  - Saat link LAN mati (Wi-Fi HP mati / pindah jaringan) → OS network listener mendeteksi
    perubahan dalam hitungan milidetik dan `LinkSelector` langsung mengaktifkan/memakai jalur WAN.
- Prioritas dapat dikonfigurasi user (mis. "hanya LAN, jangan pakai internet").

### F.3 Deteksi Peer di Jaringan Lokal

Tiga jalur, pasif & paralel:

1. **UDP broadcast + Multicast** — port `17416` (dipilih agar tidak bentrok dengan 1716
   KDE Connect), broadcast ke `255.255.255.255` + broadcast address per-interface + grup
   multicast lokal. Isi paket: `{device_id, pubkey_fp, tcp_port, nonce}`.
   - **Penting untuk hemat resource**: UDP broadcast cukup untuk 95% kasus di jaringan rumah/hotspot.
     Karena crate `mdns-sd` murni bisa cukup cerewet di background, kita menerapkan **Lightweight
     UDP-first discovery** (atau memakai mDNS sistem bawaan OS: `NsdManager` di Android / Bonjour
     di macOS, atau `mdns-sd` yang hanya aktif saat layar menyala / jaringan baru).
2. **mDNS** — service `_cosync._udp.local`, TXT records `id`, `name`, `proto=1`.
3. **Manual + Last-Known Endpoint Cache** — menyimpan IP:port LAN terakhir yang sukses; saat
   jaringan menyala kembali, langsung mencoba TCP *direct connect* ke IP terakhir secara paralel
   sambil menunggu broadcast (membuat rekoneksi < 50 ms).

> **Catatan penting:** mDNS & broadcast hanya berjalan di link-local. Bila kedua
> device berada di subnet berbeda (mis. jaringan perusahaan), keduanya **tidak**
> akan saling menemukan — jalur WAN (§F.4) yang menutup celah ini.

### F.4 Jalur WAN Tanpa Server Milik Sendiri

```
┌──────────┐        TLS 8883            ┌───────────────────┐
│ Device A │◄══════════════════════════►│ Public MQTT broker│
└──────────┘   signaling + relay frames  │  (TLS)            │
┌──────────┐        TLS 8883            │  hanya routing    │
│ Device B │◄══════════════════════════►└───────────────────┘
└──────────┘
```

**Prinsip: broker hanya tahu *topic hash* acak, bukan siapa bicara dengan siapa atau apa isinya.**

| Komponen | Detail |
|---|---|
| Transport WAN | Public MQTT over TLS: `broker.emqx.io:8883` / `broker.hivemq.com:8883`. Crate `rumqttc` (async, TLS via `rustls` + `aws-lc-rs`/`ring`) |
| Topik Buta (*Derived Blinded Mailbox*) | **Tanpa HPKE tambahan**: Setelah kedua device *paired*, keduanya punya shared key statis `K_pair = X25519(sk_A, pk_B)`. Topik relay diturunkan secara deterministik: `cosync/v1/box/<hex(BLAKE3_atau_HMAC(K_pair, "wan-box" || date_epoch))[0..32]>`. Broker publik sama sekali **tidak tahu** `device_id` pengirim maupun penerima, dan topik berganti otomatis setiap hari! |
| Topik Pairing Awal (Opsional WAN Pair) | `cosync/v1/pair/<6-digit-rendezvous-code>` (ephemeral, hanya dipakai 60 detik saat pairing jarak jauh) |
| Data path | Frame di-encrypt E2E dengan `ChaCha20-Poly1305` (`k_c2s`/`k_s2c`) **sebelum** masuk topik MQTT → broker hanya melihat ciphertext biner |
| Mode Utama WAN | **MQTT E2E Relay langsung** untuk clipboard, teks, notifikasi, dan file kecil/menengah (chunk ≤ 16 KiB). Ini **menghapus keharusan STUN + UDP hole punching di tahap awal**, karena CGNAT operator seluler Indonesia hampir selalu *Symmetric NAT* yang menggagalkan UDP hole punching tanpa server TURN |
| Upgrade P2P (Opsional) | Lightweight STUN binding request (~40 LOC UDP murni tanpa crate `stun`/`webrtc` berat) hanya dieksekusi saat hendak mengirim file besar (> 10 MB) lewat WAN |
| Konfigurabel | `broker_url` di settings → kapan saja user punya broker/server sendiri, ganti 1 baris config |

### F.5 Urutan Prioritas

```
1. LAN direct TCP        ← selalu dicoba pertama (via Last-Known IP cache + UDP broadcast/mDNS)
2. WAN MQTT E2E Relay    ← selalu tersedia & instan untuk teks/clipboard/notifikasi/file kecil
3. WAN direct UDP/TCP    ← upgrade otomatis untuk transfer file besar jika NAT mengizinkan
```

---

## G. Fitur v1 (3 Plugin)

```rust
trait Plugin: Send + Sync {
    fn id(&self) -> &'static str;
    fn supported(&self) -> &[PacketType];  // bisa menerima
    fn outgoing(&self)  -> &[PacketType];  // bisa mengirim
    async fn on_packet(&self, ctx: &Ctx, p: &Packet) -> Result<()>;
}
```

Capability negotiation saat `IDENTITY`: plugin aktif bila
`caps_out ∩ peer.caps_in ≠ ∅` **atau** `caps_in ∩ peer.caps_out ≠ ∅`.

### G.1 Clipboard Dua Arah — `cosync.clipboard.set`

| Item | Detail |
|---|---|
| Payload | `{mime, text?, files?[]}` — text utama; file URL sebagai mode lanjutan |
| macOS | `NSPasteboard` via FFI crate `objc2-app-kit` (tanpa helper binary). Polling sangat ringan pada `changeCount()` (integer check tiap 400 ms hanya memakan ~0.01% CPU) untuk mendeteksi perubahan clipboard lokal |
| Android | **macOS → Android (Terima)**: `ClipboardManager.setPrimaryClip` bekerja **100% di background** tanpa batasan di semua versi Android. <br>**Android → macOS (Kirim)**: Karena Android 10+ memblokir pembacaan clipboard background, daripada memaksa user mengganti keyboard utama dengan IME (yang UX-nya buruk), sediakan **3 jalur ergonomis**: <br>1. **Quick Settings Tile + Share Target ("Kirim ke CoSync")** — 1 tap dari panel atas atau menu *Share/Copy*. <br>2. **Auto-sync saat App/Overlay fokus** (`onWindowFocusChanged`). <br>3. **Opsional `AccessibilityService` minimal / Read-Logs** untuk user yang menginginkan auto-sync 100% pasif di background tanpa mengganggu keyboard |
| Anti-loop | Hash nilai terakhir (`SHA-256` / `xxh3`) + TTL 2 detik per arah → A↔B tidak saling memantulkan |
| Konflik | Last-write-wins, dengan monotonic counter & originator id |

### G.2 Share File / URL / Teks — `cosync.share.*`

| Item | Detail |
|---|---|
| `share.begin` | `{id, kind: file\|url\|text, name, size, mime, sha256}` |
| `STREAM` (`0x08`) | Chunk biner terenkripsi (≤ 64 KiB di LAN, ≤ 16 KiB di WAN) dengan sliding-window `ACK` (§E.5) |
| `share.done` | `{id, ok, error?}` |
| macOS kirim | Native file dialog (`rfd`), CLI `cosync send <file>`, atau pilih dari Menu Bar |
| macOS terima | Langsung simpan ke `~/Downloads/CoSync/` (dengan penomoran otomatis jika nama kembar) + notifikasi klik-untuk-buka di Finder |
| Android kirim | `ACTION_SEND` & `ACTION_SEND_MULTIPLE` intent (muncul langsung di Share Sheet Android) |
| Android terima | Simpan ke `Downloads/CoSync/` via `MediaStore.Downloads` (Android 10+ **tidak butuh permission storage** maupun prompt SAF yang rumit!) |
| Multi-file | Berurutan/multiplexed via `id` transfer, progress bar di notifikasi/menu bar |

### G.3 Notifikasi (Terima & Balas) — `cosync.notification.*`

| Item | Detail |
|---|---|
| `notification.post` | `{app_id, app_name, title, text, icon?, actions[], replyable, id}` |
| `notification.action` | `{id, action_id}` → dikirim ke peer |
| `notification.reply` | `{id, text}` |
| Android → macOS | `NotificationListenerService` (izin "Akses notifikasi") + simpan `PendingIntent` & `RemoteInput` di memori untuk mengeksekusi balasan dari macOS |
| macOS → Android | `UNUserNotificationCenter` (jika dibundel sebagai `.app` dengan ad-hoc signature) + fallback `osascript` / native alert |
| Balas | Bila notifikasi sumber punya **RemoteInput** (WhatsApp, Telegram, SMS, dll.) → reply langsung dikirim ke `RemoteInput` asli di Android |

---

## H. Detail per-Platform (Pendekatan Ultra-Ringan)

### H.1 macOS (13.7.8, Intel x86_64) — Native Menu Bar Daemon

Menggantikan Tauri + Node.js + Vite dengan **Pure Rust Menu Bar App**:

| Aspek | Keputusan |
|---|---|
| Arsitektur UI | **Tanpa WebView**: `tray-icon` + `muda` (menu bar native macOS) + `tao`/`winit` event loop (`ActivationPolicy::Accessory` agar tidak memenuhi Dock). Footprint RAM idle **< 8 MB** (dibanding 50–100 MB dengan `WKWebView`), binary **~4–6 MB**, dan **tidak butuh Node.js/Vite sama sekali** |
| Clipboard | `objc2-app-kit` (`NSPasteboard::generalPasteboard().changeCount()`) |
| Notifikasi | `objc2-user-notifications` (`UNUserNotificationCenter`) + fallback `osascript` |
| File dialog | `rfd` crate (memanggil `NSOpenPanel` / `NSSavePanel` native macOS secara langsung) |
| Autostart | LaunchAgent plist di `~/Library/LaunchAgents/com.cosync.daemon.plist` |
| Network | `if-addrs` (sangat ringan, tanpa dependency berat) |
| Code signing | Ad-hoc sign (`codesign -s - --entitlements ...`) pada struktur `.app` minimal yang dibuat oleh script `xtask` |
| Arsitektur | Ship **x86_64 only** (Mac ini Intel) → kompilasi cepat, binary kecil |

### H.2 Android — Thin Kotlin Shell + Rust `cdylib` (`cosync-core`)

Menggantikan Tauri Mobile (yang berat di disk dan kurang cocok untuk background service Android) dengan **Kotlin Native Service tipis + JNI**:

| Aspek | Keputusan |
|---|---|
| Kenapa bukan Tauri di Android? | Fitur inti CoSync di Android semuanya adalah **OS Background Services** (`NotificationListenerService`, `ForegroundService`, `TileService`, `Intent Share Receiver`). Tauri dirancang untuk membungkus `WebView` di dalam `Activity`, sehingga kita tetap harus menulis Kotlin untuk semua service tersebut. Dengan membuang Tauri/WebView dan memakai Kotlin tipis + Jetpack Compose/XML sederhana + `libcosync_core.so` via JNI, APK turun menjadi **~3–5 MB** dan konsumsi RAM background jauh lebih hemat |
| Build | `cargo-ndk` membangun `libcosync_core.so` (`arm64-v8a` only), dibungkus oleh project Gradle Android minimal |
| Clipboard | `ClipboardManager` (terima di background) + Quick Settings `TileService` & Share Sheet (kirim 1-tap) + opsional `AccessibilityService` |
| Notifikasi & Background | `ForegroundService` (`connectedDevice` type) + `POST_NOTIFICATIONS` |
| Mirroring notifikasi | `NotificationListenerService` di Kotlin → meneruskan event ke Rust via JNI `onNotificationPosted(...)` |
| Share | Intent filter `ACTION_SEND` (kirim) + `MediaStore.Downloads` (terima langsung ke folder Downloads tanpa SAF picker) |
| Discovery LAN | UDP broadcast + `ConnectivityManager.NetworkCallback` (deteksi instan saat Wi-Fi tersambung/putus) |

---

## I. Budget Storage & Optimasi Disk (Kritis: Sisa Disk 5.1 GiB)

> ⚠️ **Disk tersedia saat perencanaan: 5.1 GiB** (113 GiB total, APFS container).
> Ini alasan utama kita **menghindari Tauri + Node_modules + full Android SDK lokal**.

### Perbandingan Kebutuhan Disk: Rencana Lama vs Rencana Baru (Dioptimalkan)

| Komponen | Rencana Lama (Tauri + Full NDK) | Rencana Baru (Pure Rust + Thin Native) | Penghematan |
|---|---|---|---|
| `rustup` (`--profile minimal`) | ~350 MB | ~350 MB | — |
| `node_modules` + Vite + Tauri crates | ~600 MB | **0 MB (Tidak dipakai)** | **Hemat ~600 MB** |
| Folder `target/` (build artifacts) | ~1.5–2.5 GB (Tauri + WebKit bindings) | **~350–500 MB** (`LTO` + minimal crates) | **Hemat ~1.5 GB** |
| Android NDK + SDK + Gradle lokal | ~2.8 GB | **0 MB lokal** (jika build APK via GitHub Actions) atau **~1.4 GB** (Single-ABI NDK) | **Hemat 1.4–2.8 GB** |
| **Total Disk Terpakai di Mac** | **~5.2+ GB (GAGAL / DISK PENUH)** | **~850 MB (macOS) / ~2.2 GB (+Android lokal)** | **Aman di 5.1 GB!** |
| **Ukuran Binary macOS (`.app`)** | ~12–18 MB | **~4–6 MB** | 3× lebih ringan |
| **Ukuran APK Android** | ~10–14 MB | **~3–5 MB** | 3× lebih ringan |

### Strategi Eksekusi Hemat Disk:
1. **Gunakan `CARGO_TARGET_DIR` tunggal** di workspace dan aktifkan `split-debuginfo = "unpacked"` atau `debug = 0` untuk dependency di `Cargo.toml` (`[profile.dev.package."*"] opt-level = "s" debug = false`), yang memangkas ukuran folder `target/debug` hingga **70%** (dari ~1.5 GB menjadi ~300 MB)!
2. **Kerjakan M0–M4 di macOS terlebih dahulu** (hanya butuh ~850 MB disk total).
3. **Untuk Android (M5–M6)**: Build APK dapat dilakukan otomatis via **GitHub Actions CI** (0 byte SDK/NDK di Mac lokal) atau mengunduh `commandlinetools` + NDK 1 ABI (`arm64-v8a` saja, menghapus folder `x86`, `x86_64`, `arm` di dalam NDK tepat setelah ekstrak).

---

## J. Struktur Repo & Tooling

```
cosystem/
├── Cargo.toml                    # workspace (dengan profil dev hemat disk)
├── crates/
│   ├── cosync-core/              # pure Rust lib (protocol, crypto, transport, plugins)
│   │   ├── src/{protocol,crypto,transport,device,plugin,store,ffi}/
│   │   └── tests/                # integration test 2 instance di memory/localhost
│   ├── cosync-daemon/            # CLI headless & daemon (cosync send, cosync pair, dll.)
│   └── cosync-macos/             # macOS Menu Bar app (tray-icon + muda + rfd)
├── android/                      # Thin Kotlin shell (Service, Tile, NotificationListener) + JNI
├── proto/                        # spec protokol (.md) + CBOR schema
└── .github/workflows/            # CI build macOS (x86_64) & Android APK (arm64-v8a)
```

**Tooling Ringan:** `cargo test` (bawaan, tanpa install binary tambahan yang makan disk),
`cargo clippy -D warnings`, dan script shell/Makefile sederhana (menggantikan crate `xtask`
& `just` agar tidak menambah kompilasi binary ekstra).

**Dependency budget (Dioptimalkan & Dipangkas)**:

| Crate | Fungsi | Catatan Optimasi |
|---|---|---|
| `tokio` | async runtime | Hanya aktifkan feature `rt`, `net`, `time`, `sync`, `macros`, `fs` (bukan `full`) |
| `rustls` | TLS (MQTT WAN) | Murni Rust, tanpa ketergantungan OpenSSL |
| `ciborium` (atau `minicbor`) | CBOR codec | Mendukung byte array (`serde_bytes`) tanpa overhead Base64 |
| `x25519-dalek` + `ed25519-dalek` | Kriptografi kunci publik | Berbagi backend `curve25519-dalek` yang sama (hemat ukuran binary) |
| `hkdf` + `sha2` + `chacha20poly1305` | KDF, Hash, AEAD | Standar RustCrypto, sangat kecil & cepat |
| `rumqttc` | MQTT async client | Untuk signaling & E2E relay WAN |
| `if-addrs` + `socket2` | Jaringan & UDP broadcast/multicast | Sangat ringan (< 50 KB) untuk LAN discovery |
| `tray-icon` + `muda` + `tao` | macOS Menu Bar UI | Menggantikan raksasa `tauri` (~200 sub-crates dipangkas!) |
| `rfd` | Native File Dialog macOS | Langsung memanggil `NSOpenPanel` |
| `objc2`, `objc2-app-kit`, `objc2-user-notifications` | macOS Clipboard & Notifikasi | FFI langsung ke Cocoa/AppKit |
| `jni` | Binding Android (`cdylib`) | Jembatan langsung `cosync-core` ↔ Kotlin |
| `thiserror` + `tracing` | Error & logging | Ringan dan terstruktur |

*(Dihapus dari daftar wajib: `tauri`, `stun` crate berat, `mdns-sd` dapat dijadikan opsional karena UDP broadcast + directed subnet probe sudah menangani LAN discovery dengan jauh lebih sedikit thread).*

---

## K. Milestone

| # | Deliverable | Validasi |
|---|---|---|
| **M0** | Toolchain minimal (`--profile minimal`), workspace dengan profil Cargo hemat disk (`debug = false` untuk deps), spec protokol | `cargo check` hijau, pemakaian disk `target/` < 400 MB |
| **M1** | `cosync-core` + `cosync-daemon`: frame codec CBOR, handshake E2E (`HELLO` + SAS 6 digit), TrustStore, LAN UDP broadcast discovery + TCP link | 2 proses di localhost: otomatis saling temukan, pair, dan kirim `PING` |
| **M2** | Plugin `clipboard` + `cosync-macos` (Menu Bar icon + native menu + LaunchAgent) | Copy di instance A langsung masuk ke clipboard macOS / instance B |
| **M3** | Plugin `share` (teks/URL/file via chunked `STREAM` frame + sliding-window `ACK`) | Transfer file 100 MB lewat `cosync send` & Menu Bar + verifikasi SHA-256 |
| **M4** | WAN transport: MQTT E2E relay dengan *Derived Blinded Mailbox* + `LinkSelector` otomatis (LAN → WAN failover) | Matikan discovery LAN → trafik otomatis lewat WAN E2E; nyalakan LAN → kembali ke TCP lokal |
| **M5** | Android app (`android/` Kotlin shell + JNI `libcosync_core.so`): ForegroundService, Quick Settings Tile, Share Sheet, MediaStore Downloads | Clipboard & share file/teks dua arah antara macOS ↔ Android (LAN & WAN) |
| **M6** | Plugin `notification`: Android `NotificationListenerService` → macOS Notification + fitur **Balas (Reply)** via `RemoteInput` | Notifikasi WhatsApp/Telegram di HP muncul di Mac dan bisa dibalas langsung dari Mac |
| **M7** | Polish: packaging `.app` bundle macOS (`codesign -s -`), optimasi ukuran binary (`strip`, `lto = true`), dokumentasi penggunaan | Binary macOS < 6 MB, APK Android < 5 MB, RAM macOS < 10 MB |

---

## L. Risiko & Mitigasi

| Risiko | Dampak | Mitigasi |
|---|---|---|
| **Disk 5.1 GB** | Build gagal karena `target/` bengkak | Profil `[profile.dev] debug = 0` (hemat 70% disk), **tanpa Tauri/Node_modules**, build Android via CI atau NDK single-ABI |
| Clipboard Android 10+ di background | Tidak bisa baca clipboard pasif dari background | Terima clipboard dari Mac tetap 100% jalan di background; untuk kirim dari HP ke Mac gunakan **Quick Settings Tile (1-tap)** + **Share Sheet** + auto-sync saat app dibuka (jauh lebih ramah pengguna dibanding memaksa ganti keyboard/IME) |
| Baterai Android boros karena keepalive | HP cepat panas / dimatikan OS | **Adaptive Standby**: saat LAN terhubung, WAN masuk mode *dormant*; saat layar HP mati dan tidak ada aktivitas, interval keepalive dilonggarkan & mengandalkan `NetworkCallback` OS |
| macOS UN notification tanpa signing | Notifikasi tidak muncul | Bundel ke struktur `.app` minimal + ad-hoc sign (`codesign -s -`) + fallback `osascript` otomatis |
| CGNAT / Symmetric NAT di jaringan seluler | UDP hole punching gagal | Jalur utama WAN langsung memakai **MQTT E2E Chunked Relay** yang selalu tembus firewall/NAT tanpa perlu server TURN |
| Public MQTT broker mati / rate-limit | WAN terputus sementara | Daftar multi-broker (`emqx`, `hivemq`, `mosquitto`) dengan auto-failover + dukungan 1-baris config ke broker pribadi |
| Metadata bocor di broker publik | Broker tahu device mana saling berkomunikasi | **Derived Blinded Mailbox**: nama topik di-hash dengan `HMAC(K_pair, tanggal)` sehingga tampak acak & berganti setiap hari (tanpa perlu kompleksitas HPKE) |

---

## M. Prasyarat

| Kebutuhan | Status | Aksi |
|---|---|---|
| Rust toolchain | ❌ belum ada | `rustup-init -y --profile minimal --default-toolchain stable` (~350 MB) |
| Xcode CLT | ❓ | cek `xcode-select -p` (dibutuhkan untuk linker `cc` & SDK macOS) |
| macOS 13.7.8 (Intel) | ✅ ada | Target utama `x86_64-apple-darwin` |
| Java 23 | ✅ ada | Hanya dipakai nanti saat M5 jika build Android dilakukan lokal |
| Node 22 | ✅ ada | **Tidak lagi dibutuhkan** (karena kita memakai Pure Rust Menu Bar tanpa frontend web) |
| Rust target Android (Nanti di M5) | ❌ | `rustup target add aarch64-linux-android` |
| Android SDK + NDK (Nanti di M5) | ❌ | Opsional lokal (bisa via GitHub Actions CI agar hemat 2+ GB disk) |

---

## N. Keputusan Arsitektur (Telah Dioptimalkan)

| # | Aspek | Keputusan Optimal yang Dipilih | Alasan Utama |
|---|---|---|---|
| 1 | **GUI / Shell macOS** | **Pure Rust Menu Bar Daemon** (`tray-icon` + `muda` + `rfd`) menggantikan Tauri v2 | Hemat ~600 MB disk build, binary 3× lebih kecil (~5 MB vs ~18 MB), RAM idle < 8 MB (tanpa proses `WKWebView`), tidak butuh frontend JS/HTML |
| 2 | **Arsitektur Android** | **Thin Kotlin Shell + Rust JNI (`cdylib`)** menggantikan Tauri Mobile | Semua fitur Android (`NotificationListener`, `ForegroundService`, `TileService`, `Share Intent`) adalah layanan background OS yang tidak butuh WebView |
| 3 | **Transfer File** | **Chunked Multiplexed `STREAM` Frame** (sliding-window `ACK`) di atas koneksi aktif | Tidak perlu buka port TCP baru (anti-blokir firewall), otomatis bekerja di LAN maupun di atas WAN MQTT Relay, dan tidak memblokir paket clipboard/notifikasi |
| 4 | **WAN & Privasi** | **MQTT E2E Relay + Derived Blinded Topic (`HMAC(K_pair, date)`)** | Tembus Symmetric NAT seluler tanpa server TURN, dan menyembunyikan identitas pengirim/penerima dari broker publik **tanpa** butuh crate HPKE tambahan |
| 5 | **Clipboard Android** | **Quick Settings Tile + Share Sheet + Focus Sync** (menggantikan paksaan custom IME) | User tidak suka mengganti keyboard utama mereka hanya demi clipboard sync; Tile 1-tap & Share Sheet jauh lebih bersih dan stabil |
| 6 | **Kriptografi & Trust** | **Simetris `HELLO` (X25519 + Ed25519 Signature) + Pinning Permanen** (tanpa TOFU buta `/24`) | Aman di Wi-Fi publik/kafe; cukup 1-klik konfirmasi saat pertama kali kenal, selanjutnya 100% otomatis selamanya |

---

## O. Catatan Kepatuhan Lisensi

Analisis di atas memakai KDE Connect sebagai **referensi arsitektur** (protokol &
ide), bukan basis kode. Karena CoSync memakai protokol sendiri dan ditulis
clean-room, lisensinya dapat **MIT / Apache-2.0** tanpa kewajiban GPL.

Tidak ada kode, aset, atau teks dari `kde/kdeconnect-kde` maupun
`kde/kdeconnect-android` yang disalin ke dalam repo ini. APK Android hanya
digunakan sebagai **benda analisis** di `_analysis/`.

---

## P. Lampiran: Daftar Tipe Paket Protokol KDE Connect (referensi)

Dikumpulkan dari `grep -rhn "define PACKET_TYPE"` pada `kdeconnect-kde` — dipakai
sebagai **referensi cakupan fitur**, bukan ditiru:

```
kdeconnect.identity                          kdeconnect.pair
kdeconnect.ping                              kdeconnect.battery
kdeconnect.clipboard                         kdeconnect.clipboard.connect
kdeconnect.clipboard.file                    kdeconnect.notification
kdeconnect.notification.action               kdeconnect.notification.reply
kdeconnect.notification.request              kdeconnect.share.request
kdeconnect.share.request.update              kdeconnect.runcommand
kdeconnect.runcommand.request                kdeconnect.runcommand.output
kdeconnect.mousepad.request                  kdeconnect.mousepad.echo
kdeconnect.mousepad.keyboardstate            kdeconnect.mpris
kdeconnect.mpris.request                     kdeconnect.presenter
kdeconnect.lock                              kdeconnect.lock.request
kdeconnect.findmyphone.request               kdeconnect.sftp.request
kdeconnect.telephony                         kdeconnect.telephony.request_mute
kdeconnect.sms.messages                      kdeconnect.sms.request
kdeconnect.sms.request_attachment            kdeconnect.sms.request_conversation
kdeconnect.sms.request_conversations         kdeconnect.sms.attachment_file
kdeconnect.contacts.request_all_uids_timestamps
kdeconnect.contacts.request_vcards_by_uid    kdeconnect.contacts.response_vcards
kdeconnect.systemvolume                      kdeconnect.systemvolume.request
kdeconnect.connectivity_report               kdeconnect.digitizer
kdeconnect.digitizer.session                 kdeconnect.virtualmonitor
kdeconnect.virtualmonitor.request            kdeconnect.shareinputdevices
kdeconnect.shareinputdevices.request
```

Paket yang **tidak** ada di KDE Connect dan menjadi nilai tambah CoSync:
`_relay`, `_candidate`, `_verify`, `_trust_network`.
