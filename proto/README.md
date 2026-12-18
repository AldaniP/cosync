# Protocol documents

* [`SPEC.md`](SPEC.md) – the normative wire protocol: frame format, body
  encoding, handshake, pairing and trust, plugin packet catalogue, transports
  and security properties.

The golden vectors that pin the format live with the code:
`engine/cosync-core/tests/wire_vectors.rs`. If the implementation and the
specification disagree, the implementation is wrong.

For a guided tour instead of the normative text, read
[`../docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md).
