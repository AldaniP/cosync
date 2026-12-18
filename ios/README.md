# iOS

No iOS front end exists yet. The engine (`engine/cosync-core`) is portable
Rust and can be built as a static library for iOS; the platform glue
(Xcode project, Swift shell, JNI-free FFI surface) is missing.

When one is added, put it here, for example:

```
ios/
  CoSync/              # Xcode project / Swift shell
  README.md
```

Guidelines:

- Keep it a thin shell: the protocol, crypto, transports and plugins live in
  `engine/cosync-core`. No protocol logic belongs here.
- The engine's `ffi` module is JNI specific today; an iOS shell needs its own
  C ABI (or UniFFI) surface in `engine/cosync-core`.
- Background limits on iOS (no persistent clipboard access, restricted
  background execution) will shape which plugins can work there.
- Add the Xcode project to the CI once it exists.
