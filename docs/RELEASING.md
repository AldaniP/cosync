# Releasing

## Versioning

CoSync follows [Semantic Versioning](https://semver.org/). The version lives in
one place, `[workspace.package].version` in the root `Cargo.toml`, and every
crate inherits it. Releases are git tags of the form `vMAJOR.MINOR.PATCH`
(for example `v0.3.9`).

The Android `versionCode` is derived from the tag:

```
versionCode = MAJOR * 10000 + MINOR * 100 + PATCH
versionName = the tag without the leading "v"
```

so `v0.3.9` becomes code `309`, name `0.3.9`. Every release must have a higher
code than the one before, otherwise Android refuses to install it as an
update.

## Release checklist

1. Make sure `main` is green.
2. Update [`CHANGELOG.md`](../CHANGELOG.md) (move entries from *Unreleased* into
   the new version).
3. Bump `[workspace.package].version` in `Cargo.toml`, then
   `cargo check` once so `Cargo.lock` follows.
4. Commit e.g. `chore: the workspace version matches the v0.4.0 tag`.
5. Tag and push:

   ```sh
   git tag v0.4.0
   git push origin main v0.4.0
   ```

6. Watch the CI run. The `release` job publishes the GitHub release with the
   artifacts and generated release notes.
7. Optionally add a curated description to the release on GitHub.

## What CI does

`.github/workflows/ci.yml` runs on every push to `main`, every pull request and
every `v*` tag:

| Job | Runner | Output |
|---|---|---|
| `check` | Ubuntu + macOS 15 Intel | `cargo fmt --check`, `clippy -D warnings`, `cargo test --workspace` |
| `build-linux` | Ubuntu | Release build, binary size report |
| `build-macos` | macOS 15 Intel | Release build, `CoSync.app`, `dist/cosync-macos.zip` |
| `android` | Ubuntu | `libcosync_core.so` (arm64-v8a), signed APK, `dist/cosync-release.apk` |
| `release` | Ubuntu | On tags only: downloads the artifacts, writes `.sha256` files and publishes the GitHub release |

The Android job installs NDK r27c, `cargo-ndk`, Java 17 and Gradle 8.5. That is
why it runs in CI: the SDK and NDK are several gigabytes and do not fit on the
small development machine.

### Release assets

| Asset | Contents |
|---|---|
| `cosync-release.apk` | Android APK (arm64-v8a) |
| `cosync-release.apk.sha256` | SHA-256 of the APK |
| `cosync-macos.zip` | `CoSync.app` bundle |
| `cosync-macos.zip.sha256` | SHA-256 of the zip |

Both in-app updaters read these releases. The macOS updater checks the
published SHA-256 before replacing the bundle.

## Android signing

The APK must be signed with the same key for every release. Android refuses to
install an update over an app signed with a different key; the user would have
to uninstall first and lose the app's data.

| Location | Material |
|---|---|
| Local | `~/.cosync/release-signing/cosync-release.keystore` and `keystore.properties` |
| CI | Repository secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD` |

The Gradle build reads `COSYNC_KEYSTORE_PATH`, `COSYNC_KEYSTORE_PASSWORD`,
`COSYNC_KEY_ALIAS` and `COSYNC_KEY_PASSWORD`; CI decodes the base64 secret into
a temporary keystore and exports them.

**Back the key up.** If it is lost, every installed copy must be uninstalled
before a new APK can be installed.

A local build without the key falls back to the debug key. It is usable for
testing, but it cannot replace an installed release APK.

## macOS signing

The bundle is ad-hoc signed (`codesign --sign -`) with the entitlements in
`macos/entitlements.plist`. It is not notarised, so a fresh
download may need right click → **Open** once. The in-app updater verifies the
release checksum and replaces the bundle itself.

## Rolling back

Artifacts are immutable by convention: do not replace an APK under an existing
tag, because installed apps have already pinned the version code and the
signing key. To roll back, publish a new patch release with a higher version
code.

## Local dry run

```sh
make check                 # what the check job runs
make release               # release binaries
make package-macos         # CoSync.app bundle
make sizes                 # binary and cache sizes
```

The Android part can only be exercised with the SDK and NDK, or by pushing a
branch and letting CI build it.
