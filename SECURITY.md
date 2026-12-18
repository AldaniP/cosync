# Security policy

## Supported versions

Security fixes land on the latest release. As of this writing that is the
`0.3.x` line; older releases are not maintained.

| Version | Supported |
|---|---|
| Latest `0.3.x` release | ✅ |
| Anything older | ❌ |

## Reporting a vulnerability

Please **do not open a public issue**.

Use GitHub's private vulnerability reporting on
[github.com/AldaniP/cosync](https://github.com/AldaniP/cosync/security/advisories/new)
(Security → Report a vulnerability). If that page is unavailable, contact the
maintainer through the repository profile without disclosing details in
public. Include:

* the version and platform (macOS app, Android APK, or `cosync` CLI),
* what an attacker can do and what they need for it,
* reproduction steps or a proof of concept,
* any suggested fix.

You will get an acknowledgement as soon as possible, and a decision about a
fix and a coordinated disclosure date. Reporters are credited in the release
notes unless they ask not to be.

## Scope

**In scope:** `cosync-core` (protocol, crypto, transports, pairing, trust
store, file handling), the macOS app, the Android shell and its JNI bridge,
the update checkers, the release artifacts and the CI configuration.

**Out of scope:** the `_analysis/` directory (research only, not shipped),
third-party MQTT brokers and GitHub as infrastructure, and devices whose
operating system or CoSync installation has already been compromised.

## Threat model

CoSync is designed to keep working when the network is hostile.

| Attacker | Capability | What CoSync does |
|---|---|---|
| Passive network observer | Reads all traffic | Session frames are sealed with ChaCha20-Poly1305 |
| Active network attacker | Can modify, drop, replay or inject frames | AEAD authentication, transcript-bound signatures, monotonic nonce counter |
| Malicious or curious relay / MQTT broker | Sees every topic and payload it carries | Blinded hourly topic, sealed payloads, no device identifiers |
| Stranger on the same LAN | Can connect and send discovery packets | No auto-trust by subnet; new peers need a user-confirmed six-digit code |
| Man in the middle during pairing | Can relay and alter messages | SAS is derived from the handshake material; both users must see the same digits |
| Malicious peer with a valid pair | Can send arbitrary packets | Per-plugin parsing, frame and handshake limits, file name sanitising, SHA-256 before a file is accepted |
| Replay of an old session | Has recorded frames | Fresh ephemeral keys and nonces per session; pinned static keys |

### What CoSync does not protect against

* **A compromised device.** Malware, a rooted phone, or anything with the user's
  session can read the clipboard and the keys.
* **Metadata analysis of the relay.** The broker sees timing, message sizes and
  rotating topic names. It cannot read content or link topics across hours,
  but traffic analysis remains possible.
* **Denial of service.** A flood can fill the 32 handshake slots or the broker.
  Rate limiting is planned, not implemented.
* **A malicious update channel.** Updates come from GitHub Releases over HTTPS
  and are checked against the published SHA-256, but a compromise of the
  repository and its releases would defeat both.
* **Physical access.** The identity is a file protected by the OS account, not
  by a hardware keystore or a passphrase.
* **Post-compromise security.** Sessions have forward secrecy (an old session
  stays secret if a static key leaks later), but a device compromise during a
  session exposes that session.

## Security design summary

| Property | Mechanism |
|---|---|
| Device identity | 32-byte master seed → HKDF → Ed25519 + X25519 key pairs |
| Mutual authentication | Ed25519 signature over the ordered handshake transcript |
| Key agreement | Ephemeral + static X25519, mixed with the transcript |
| Session encryption | ChaCha20-Poly1305, per-direction keys, direction-labelled 64-bit nonce counter |
| Forward secrecy | Fresh ephemeral X25519 per session |
| Trust | Static public keys pinned after a user-confirmed pairing; mismatch aborts |
| Pairing verification | Six-digit SAS derived from the transcript |
| WAN privacy | `HMAC-SHA256(K_pair, label ‖ device_id ‖ hour)` topic, sealed frames |
| Resource limits | 128 KiB frame cap before allocation, 32 concurrent handshakes, 120 s pending timeout |
| File integrity | SHA-256 over the whole file, checked before it leaves the temp directory |

The normative details are in [`proto/SPEC.md`](proto/SPEC.md); the module split
is in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

## Cryptography

CoSync uses established RustCrypto crates rather than hand-written primitives:
`ed25519-dalek`, `x25519-dalek`, `chacha20poly1305`, `sha2`, `hkdf` and `hmac`.
TLS to the MQTT brokers uses `rustls` with `ring` and the Mozilla root bundle.
Secrets are stored as files with mode `0600` (or in Android's app-private
storage), written atomically.

## Hardening tips for users

* Only pair with devices you hold in your hand, and always compare the
  six-digit code.
* Grant Accessibility and notification access only to apps you trust.
* Keep the release signing key backed up if you build the Android app
  yourself; see [`docs/RELEASING.md`](docs/RELEASING.md).
* Run the latest release; fixes only land there.
