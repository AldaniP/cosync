# CoSync Wire Protocol Specification

**Protocol version:** 1
**Status:** Draft (M0). Sections marked *(planned)* are agreed in `PLAN.md` but
not yet implemented.

This document is normative. `crates/cosync-core/tests/wire_vectors.rs` contains
golden vectors derived from it; if the implementation and this document
disagree, the implementation is wrong.

---

## 1. Overview

```
┌──────────────────────────────────────────────────────────────┐
│ Session    ChaCha20-Poly1305 AEAD, per-direction key + nonce │
├──────────────────────────────────────────────────────────────┤
│ Frame     "CSY1" header + CBOR map body                      │
├──────────────────────────────────────────────────────────────┤
│ Transport  LAN TCP  ·  WAN MQTT relay (both E2E encrypted)   │
└──────────────────────────────────────────────────────────────┘
```

The frame layer is transport independent. The exact same bytes travel over a
direct TCP socket on the LAN and over an MQTT topic on the WAN. A relay is
therefore never more than a pipe: it cannot read, alter or replay a frame
without the session keys.

---

## 2. Frame format

### 2.1 Header (12 bytes)

| Offset | Size | Field | Description |
|---|---|---|---|
| 0 | 4 | `magic` | ASCII `CSY1` (`0x43 0x53 0x59 0x31`) |
| 4 | 1 | `ver` | Protocol version, currently `0x01` |
| 5 | 1 | `type` | Packet type, see §2.3 |
| 6 | 2 | `flags` | Bit flags, big endian, see §2.2 |
| 8 | 4 | `len` | Body length in bytes, big endian, `0 ..= 131072` |

### 2.2 Flags

| Bit | Name | Meaning |
|---|---|---|
| 0 | `COMPRESSED` | Body is compressed (scheme undefined, reserved) |
| 1 | `MORE` | More frames of the same logical message follow |
| 2 | `ACK_REQUIRED` | Sender expects an `ACK` frame |
| 3-15 | — | Reserved. **MUST** be zero. |

A receiver **MUST** reject a frame that sets a reserved flag bit, and
**MUST** reject a frame whose `type` byte is unknown. Both are hard errors:
silently ignoring them would let a peer and an implementation disagree about
the meaning of a message.

### 2.3 Packet types

| Value | Name | Direction | Purpose |
|---|---|---|---|
| `0x01` | `HELLO` | both | Session handshake, exchanged in both directions |
| `0x02` | `IDENTITY` | both | Device identity and capability advertisement |
| `0x03` | `PAIR` | both | Pairing request/response |
| `0x04` | `DATA` | both | Plugin payload |
| `0x05` | `ACK` | both | Acknowledgement and flow-control window |
| `0x06` | `PING` | both | Keepalive |
| `0x07` | `CLOSE` | both | Graceful shutdown |
| `0x08` | `STREAM` | both | File transfer chunk |

`HELLO`, `IDENTITY` and `PAIR` are *handshake* packets: they are sent in the
clear and are never accepted inside an established session.

### 2.4 Limits

| Limit | Value | Rationale |
|---|---|---|
| `MAX_FRAME_LEN` | 131072 (128 KiB) | Bounds the allocation an attacker can force per frame |
| Maximum unpaired sessions | 16 | Bounds memory if a peer floods us with connections |

A body larger than `MAX_FRAME_LEN` is **MUST** be rejected before any
allocation. File payloads are chunked into `STREAM` frames instead of being
sent as one oversized frame.

---

## 3. Body encoding

Bodies are CBOR maps (RFC 8949), encoded with the canonical length form.

* Map keys **MUST** be text strings.
* Binary values (public keys, nonces, signatures, file chunks) **MUST** use the
  native CBOR byte string (`bstr`, major type 2). Base64 text is forbidden:
  it costs 33 % more bytes and adds a decode step on the hot path.
* Map keys are sorted, so encoding is deterministic. This is required: the
  handshake transcript is hashed and both peers must produce identical bytes.

A `DATA` frame carries the plugin packet type in the field `t`:

```
DATA { "t": "cosync.clipboard.set", "text": "hello", ... }
```

---

## 4. Session handshake *(planned — M1)*

### 4.1 Identity

Each device owns one 32-byte master seed, stored with mode `0600`. From it,
HKDF-SHA256 derives:

* an `Ed25519` signing key pair (`signing`),
* an `X25519` key agreement key pair (`agreement`).

`device_id` is `base32-lowercase(SHA-256(ed25519_public_key))[0..32]`, i.e. 32
characters from `[a-z2-7]`.

### 4.2 The two round exchange

The exchange takes two rounds. It has to: a signature must cover the peer's
ephemeral key, and the peer's ephemeral key cannot be inside the frame that
carries the signature without becoming circular.

**Round one - `HELLO`:**

```
HELLO {
  device_id:  text,       // base32(sha256(ed25519_public_key))[0..32]
  ed_pub:     bstr(32),   // Ed25519 public key, verifies the signature
  x_pub:      bstr(32),   // static X25519 public key
  eph_pub:    bstr(32),   // ephemeral X25519 public key
  nonce:      bstr(24),   // random, binds the session
}
```

**Round two - `IDENTITY`:**

```
IDENTITY {
  device_id:  text,
  signature:  bstr(64),   // Ed25519 over the transcript
  name:       text,
  device_type: text,
  caps_in:    [text],
  caps_out:   [text],
}
```

### 4.3 The transcript

```
transcript = HELLO_a || HELLO_b
```

where the two hellos are ordered by `device_id`, ascending, and each is its
canonical CBOR encoding. Both peers compute the same bytes without having to
agree on a role beforehand; the device with the smaller identifier is the
client.

The signature covers the whole transcript, which contains both ephemeral
public keys and both nonces. A signature therefore cannot be replayed into a
different session, and substituting one side's hello invalidates the other
side's signature.

`device_id` **MUST** equal `base32(sha256(ed_pub))[0..32]`. A peer that
claims an identifier it cannot derive from the key it presents is rejected.

### 4.4 Key derivation

```
shared = X25519(ephemeral_private, peer_ephemeral_public)
auth   = X25519(static_private,  peer_static_public)

ikm    = shared || auth || transcript
prk    = HKDF-SHA256(salt = "cosync-v1", ikm = ikm)
k_c2s  = HKDF-Expand(prk, "client-to-server", 32)
k_s2c  = HKDF-Expand(prk, "server-to-client", 32)
k_files= HKDF-Expand(prk, "file-transfer",     32)
```

`shared` gives forward secrecy: a session key stays secret even if the static
key is stolen later. `auth` proves the peer owns the static key it claims; the
transcript alone would only bind *public* keys.

A shared secret of all zeroes is rejected. A peer that supplies a low order
point could otherwise force the ephemeral agreement to zero and destroy the
forward secrecy of the session.

### 4.5 Encryption

After the handshake, every frame is sealed with ChaCha20-Poly1305:

* key: `k_c2s` for the client's outbound direction, `k_s2c` for the other
* nonce: 12 bytes, a 4 byte direction label (`"c2s\0"` or `"s2c\0"`) followed
  by a 64 bit big endian counter
* associated data: the 12 byte frame header, so the type and length cannot be
  tampered with

The counter starts at zero for every session and **MUST** never be reused.
The receive counter advances even when a frame fails to decrypt, so the two
sides stay in step and a forged frame cannot be replayed.

### 4.6 Reconnection

A reconnect re-runs the full handshake with fresh ephemeral keys. There is no
session resumption: a fresh handshake is cheap and removes a whole class of
state machine bugs.

---

## 5. Pairing and trust *(planned — M1)*

### 5.1 Principles

* **No blind auto-trust.** A subnet match alone is never sufficient to trust a
  device. Wi-Fi in a cafe, an airport or a university is a shared `/24` full of
  strangers.
* **Verify once, trust forever.** After the first successful pairing the peer's
  static public keys are pinned. Every later connection — LAN or WAN — is
  authenticated automatically against the pin.
* **A pin mismatch is fatal.** If the peer presents a different static key than
  the one pinned, the session is aborted and the user is warned. This is the
  signal for a man-in-the-middle.

### 5.2 Short authentication string (SAS)

Both sides derive the same 6-digit code from the handshake transcript:

```
sas = HKDF-SHA256(ikm = transcript, salt = "cosync-verify", info = "sas")
      first 8 bytes, big endian, modulo 1_000_000, zero padded to 6 digits
```

The code is displayed on both devices. The user confirms on both sides. The
confirmation pins the peer's `signing_pub` and `x_pub` in the `TrustStore`.

### 5.3 Fast-pair on a trusted network

A user can mark a subnet as *trusted* (for example "Home" or "Office"). Within
that subnet the pairing prompt appears immediately with the code pre-filled,
and a single click completes it. This is a UX shortcut, not a security bypass:
the pin is still created, and it is still verified on every later connection.

### 5.4 Pair states

```
NotPaired ──request──► Requested ──accept──► Paired
    ▲                     │
    └──peer requests──────┘
```

* `kdeconnect`-style unpair requests are not used; `CLOSE` ends a session,
  `TrustStore` deletion unpairs.
* A pairing request that is not answered within 30 seconds times out.

---

## 6. Plugin packets *(planned — M2/M3/M6)*

All plugin packets are `DATA` frames. The field `t` carries the plugin packet
type, and the remaining fields carry the payload.

| Plugin packet type | Direction | Fields |
|---|---|---|
| `cosync.clipboard.set` | both | `text`, optional `files` |
| `cosync.share.begin` | both | `id`, `kind` (`file`/`url`/`text`), `name`, `size`, `mime`, `sha256` |
| `cosync.share.done` | both | `id`, `ok`, optional `error` |
| `cosync.notification.post` | both | `id`, `app_id`, `app_name`, `title`, `text`, optional `icon`, `actions`, `replyable` |
| `cosync.notification.action` | both | `id`, `action_id` |
| `cosync.notification.reply` | both | `id`, `text` |

### 6.1 Capability negotiation

Each side advertises two lists in its `IDENTITY` frame:

* `caps_in` — plugin packet types it can receive,
* `caps_out` — plugin packet types it can send.

A plugin is active on a peer when `caps_out ∩ peer.caps_in` is non-empty **or**
`caps_in ∩ peer.caps_out` is non-empty.

The lists are part of the handshake, so a peer that cannot use a feature
never has it offered. The clipboard plugin, for example, only sends to peers
that advertised `cosync.clipboard.set` in their `caps_in`.

---

## 7. File transfer *(planned — M3)*

Files are chunked into `STREAM` frames on the **existing** session. No second
TCP connection and no new listening port is opened, which means the transfer
works unchanged through the WAN relay and is not affected by a firewall.

```
DATA    { t: "cosync.share.begin", id, kind, name, size, mime, sha256 }
STREAM  { id, seq, bytes }          x N
ACK     { id, ack_seq, window }
DATA    { t: "cosync.share.done", id, ok }
```

* Chunk size: 64 KiB on a LAN link, 16 KiB on the WAN relay.
* `window` is the number of chunks the receiver is willing to accept; the
  sender must not exceed it.
* `sha256` is verified by the receiver over the whole file before the file is
  announced as complete.
* `DATA` and `PING` frames are prioritised over `STREAM` frames in the send
  queue, so clipboard and notification traffic is not blocked behind a large
  file transfer (no head-of-line blocking).

---

## 8. Transports

### 8.1 LAN *(M1)*

| Mechanism | Detail |
|---|---|
| Discovery | UDP broadcast on port `17416`, payload `{device_id, fingerprint, tcp_port, nonce}` |
| Link | Direct TCP to the peer's port, then the session handshake |
| Reconnect | Last known LAN address is probed in parallel with discovery, which keeps reconnects under 50 ms |

Two details matter for correctness:

* The discovery socket uses `SO_REUSEADDR` **and** `SO_REUSEPORT`. Without
  `SO_REUSEPORT`, a broadcast datagram only reaches one of the sockets bound
  to the port, so a second instance on the same machine would never see the
  first one.
* Exactly one link is kept per peer. The device with the lexicographically
  smaller identifier opens the connection; the other one waits. If no
  connection arrives within a few seconds, the waiting device opens it
  itself. Opening both at once would produce two links, two handshakes and
  two pairing codes for one peer, and the user would have to confirm the
  right one.

### 8.2 WAN *(M4)*

The peer is reached through a public MQTT broker over TLS. The broker is a
pipe, not a participant: it never learns the contents of a message.

| Aspect | Choice |
|---|---|
| Brokers | `broker.emqx.io` and `broker.hivemq.com`, both on port 8883. `test.mosquitto.org` is **refused**: it hands a wildcard subscription to every anonymous client, so a stranger could watch every topic that passes through it |
| Topic | `cosync/v1/box/` + `hex(HMAC-SHA256(K_pair, "cosync-v1/wan-box" \|\| device_id \|\| hour)[0..16])` |
| Rotation | The topic changes every hour |
| Direction | Each device publishes on the topic that carries **its own** identifier and subscribes to the topic that carries the **peer's** |
| Payload | Sealed frames, so the broker sees only ciphertext |
| Reliability | QoS 1 |

#### The shared secret

`K_pair = X25519(own_static_private, peer_static_public)`. Both devices derive
it from the keys they pinned when they were paired, so neither has to send it
and the broker never sees it. It is the root of everything on the WAN path:
the topic comes from it, and the hello is sealed with it.

#### The handshake

The LAN handshake cannot be reused here. It exchanges the ephemeral public
keys in the clear, and a relay that sees both of them can compute the session
key itself, which would end the end to end encryption.

So the relay handshake works the other way round. Both devices already know
`K_pair`, so the ephemeral key is exchanged **sealed under `K_pair`**:

```
HELLO {
  salt:        bstr(16),   // random, makes the hello unique
  sealed:      bstr(...),  // ChaCha20-Poly1305 under a key from K_pair
}

sealed = {
  sender_id:   32 bytes,
  ephemeral:   32 bytes,   // X25519 public key
  timestamp:   u64,        // unix seconds, +/- 30 minutes
  caps_in:     [text],     // the plugin packet types the sender receives
  caps_out:    [text],     // and the ones it sends
}
```

* The relay cannot read the ephemeral key, so it cannot compute the session
  key and cannot read the traffic.
* The relay cannot forge a hello, because it does not know `K_pair`.
* The relay cannot compute the pairing code, because that also comes from
  `K_pair`.
* The ephemeral key still contributes to the session keys, so the session keeps
  forward secrecy: stealing `K_pair` later does not reveal an old session.

The session keys are then derived as usual, with `K_pair` and the ephemeral
agreement mixed in.

#### One topic per direction

A broker delivers a published message to every subscriber of the topic,
including the publisher. If both devices shared one topic, each would receive
its own frames, and the frame counter would run ahead on the wrong side, so
every real frame would fail to decrypt. Giving each device its own topic
removes the echo entirely.

The same thing happens across brokers: a message is published to every broker,
so the peer receives one copy per broker. The copies are identical, and the
second one would move the receive counter past the frame that follows it.
Copies are therefore spotted by their fingerprint and dropped.

#### The ladder

```
1. LAN direct TCP        <- always tried first
2. WAN relay             <- the peer is still reachable without a local network
```

Both links are kept warm at the same time, so the switch does not have to wait
for a connection to be set up. The local link always wins while it is healthy.

### 8.3 Pairing without a shared network *(M4)*

The relay needs `K_pair`, and `K_pair` only exists after pairing. To pair two
devices that have never met, and that share no network, they rendezvous on a
topic derived from a code the user carries over by hand.

```
code       16 characters of Base32 = 80 bits, grouped abcd-efgh-ijkl-mnop
secret     HKDF(code, "pair-code-secret")
topic      "cosync/v1/pair/" + hex(HKDF(secret, "pair-topic")[0..16])
```

Why 80 bits: any anonymous client may subscribe to a topic it can name, so
the code is the only thing protecting the rendezvous. Six digits would be
guessed in a million tries; sixteen Base32 characters are out of reach.

The exchange reuses the `HELLO` of the relay handshake, sealed with the code
secret, followed by an `IDENTITY` message inside the session:

```
A --- HELLO (sealed with the code secret) ---> B
A <-- HELLO (sealed with the code secret) ---- B
     both derive the session keys and a six digit code
A --- IDENTITY (sealed) ----------------------> B
A <-- IDENTITY (sealed) ---------------------- B
     the user compares the six digits and confirms
```

The six digits come from the transcript, so a man in the middle who knows the
code still cannot make both screens show the same digits. Confirming pins the
peer's public keys, and from then on the normal relay path is used.

The topic is shared by both devices, so each receives its own messages back
from the broker. Those echoes are recognised and dropped: an echo can never be
opened, and a failed attempt would consume a receive counter the peer's next
frame needs.

### 8.4 Link selection *(M4)*

```
cost(link) = base_cost(scope) + rtt_ms / 20 + staleness_penalty
base_cost: Local = 0     Internet = 500
```

A LAN link always wins while it is healthy. When it dies, the WAN link is
promoted automatically. The WAN link stays warm but idle, so the failover takes
effect without a connection setup delay.

---

## 9. Security summary

| Property | Mechanism |
|---|---|
| Confidentiality | ChaCha20-Poly1305 session keys, never sent in the clear |
| Integrity | AEAD tag over the header and body |
| Forward secrecy | Ephemeral X25519 per session |
| Peer authentication | Ed25519 signature over the handshake transcript, plus static key pinning |
| MITM detection | Pin mismatch aborts the session |
| Replay protection | Random 24-byte nonce per session, transcript-bound signatures |
| Downgrade protection | `ver` is bound into the transcript and checked |
| Relay privacy | Blinded, daily-rotating MQTT topic; the broker sees ciphertext only |
| Resource limits | Frame size cap, unpaired session cap, rate limiting *(planned)* |

---

## 10. Version history

| Version | Change |
|---|---|
| 1 | Initial frame format, CBOR bodies, plugin packet catalogue |
