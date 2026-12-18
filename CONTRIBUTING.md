# Contributing to CoSync

Thanks for taking the time to change something. This guide covers the
practical steps; the design lives in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
and the wire format in [`proto/SPEC.md`](proto/SPEC.md).

By participating you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).

## Ground rules

* **Clean-room.** `_analysis/` contains GPL research material. Never copy code,
  text or assets from it into the workspace, and never `git add` it. The
  project is MIT OR Apache-2.0 and has to stay that way.
* **No network-path unwraps.** Every byte from a socket is untrusted. Parsing
  code uses `?` and returns errors; `unwrap`/`expect` are for tests and
  invariants that cannot fail.
* **Keep it small.** The project targets low-end hardware and a machine with
  very little disk. A new dependency has to earn its place; prefer the
  standard library or an existing crate.
* **No web view.** The UIs are native: AppKit on macOS, Kotlin/Android views
  on Android.

## Getting started

```sh
git clone git@github.com:AldaniP/cosync.git
cd cosync
make fetch     # host-only dependency download
make build
make check     # fmt + clippy + tests
```

Requirements, the disk budget and platform notes are in
[`docs/BUILDING.md`](docs/BUILDING.md).

## Making a change

1. Open an issue first for anything larger than a bug fix, so the direction is
   agreed before you write it.
2. Create a branch: `feat/short-name`, `fix/short-name`, `docs/short-name`.
3. Write the change and its tests.
4. Run the full check:

   ```sh
   make check
   ```

   This is exactly what CI runs: `cargo fmt --all -- --check`,
   `cargo clippy --workspace --all-targets -- -D warnings` and
   `cargo test --workspace`.
5. Update the docs you invalidated: `proto/SPEC.md` for anything on the wire,
   `README.md` or `docs/` for behaviour, `CHANGELOG.md` under *Unreleased* for
   user-visible changes.
6. Open a pull request with a short description of the problem, the fix and
   the evidence (test names, command output, a screenshot for UI changes).

## Commit messages

Conventional Commits, imperative mood:

```
feat(share): resume an interrupted transfer
fix(wan): drop duplicate broker copies by fingerprint
docs(architecture): describe the relay handshake
```

The scope is usually the crate or area (`core`, `macos`, `android`, `cli`,
`wan`, `share`, `docs`, `ci`). The body explains *why*, not *what*; the diff
already shows the what.

## Code style

* `rustfmt` decides formatting; do not hand-format around it.
* Clippy runs with `-D warnings`. `#[expect(...)]` with a reason is preferred
  over `#[allow(...)]`.
* Public items get doc comments. Errors that can be returned are documented
  under `# Errors`, panics under `# Panics`, and unsafe blocks carry a
  `// SAFETY:` comment.
* Libraries use `thiserror`; only the app/CLI layer uses `anyhow`.
* `unsafe` is allowed only at the FFI boundary (`objc2`, `jni`, libc calls),
  wrapped in a safe abstraction.

## Tests

| Kind | Location | When to add one |
|---|---|---|
| Unit | `#[cfg(test)]` next to the code | Parsing, crypto derivation, plugin logic, edge cases |
| Integration | `engine/cosync-core/tests/` | Handshake, real TCP link, golden wire vectors |
| End-to-end | `scripts/*-demo.sh` | A flow that needs two real nodes |

The golden vectors in `engine/cosync-core/tests/wire_vectors.rs` pin the wire
format. A change that makes them fail is a protocol change and needs a
`proto/SPEC.md` update (and a version discussion).

## Adding a plugin

1. Create `engine/cosync-core/src/plugin/<name>.rs` with a `Plugin`
   implementation: packet type constants, `capabilities_in`,
   `capabilities_out`, `handle_packet` and an event enum.
2. Export it from `plugin/mod.rs`.
3. Register it in the platform shells that should use it
   (`macos/src/main.rs`, `engine/cosync-core/src/ffi/mod.rs` for
   Android, and optionally the daemon).
4. Add the packet type to the catalogue in `proto/SPEC.md` and to
   `docs/ARCHITECTURE.md`.
5. Add unit tests for encoding, decoding and malformed input.

A plugin never touches a socket. It gets a `PluginContext` with a
`PluginSender`, and the node does the routing.

## Android and macOS specifics

Some things to try to test:

* Android: notification mirroring and reply, the Quick Settings tile, share
  sheet, clipboard, remote lock (device admin), ring, media session, touchpad.
* macOS: menu entries, clipboard loop guard, file picker, Accessibility for
  remote input and media keys, notifications, updater.

Both apps are built in CI on every PR, so a compile error will be caught even
if you cannot build them locally.

## Reviewing

A pull request is ready when CI is green, the description explains the change,
and the docs and changelog are updated. Reviewers look for correctness first,
then for the security boundaries above, then for style.
