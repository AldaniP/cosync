# Windows

No Windows front end exists yet. The engine (`engine/cosync-core`) and the
headless daemon (`engine/cosync-daemon`) are portable Rust and build on
Windows; only the platform glue is missing.

When one is added, put it here, for example:

```
windows/
  cosync-windows/      # Rust binary (Cargo package)
  README.md
```

Guidelines:

- Keep it a thin shell: the protocol, crypto, transports and plugins live in
  `engine/cosync-core`. No protocol logic belongs here.
- Reuse the plugin set of the engine instead of reimplementing features.
- Clipboard access, notifications and the tray/menu integration are the
  parts that are platform specific.
- Add the package to the workspace members in the root `Cargo.toml` and to
  `.github/workflows/ci.yml` once it exists.
