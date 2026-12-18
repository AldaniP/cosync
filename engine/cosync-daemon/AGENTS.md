# AGENTS.md - engine/cosync-daemon/

## Purpose

Binary `cosync`: node headless dan perintah CLI untuk server, NAS, atau
terminal.

## Ownership

- `src/cli.rs` - parsing perintah dan opsi.
- `src/main.rs` - dispatch subcommand (`run`, `pair`, `send`, `trust`, `id`,
  `paths`, `version`, `frame`).
- `src/run.rs` - node headless, lockfile daemon, IPC Unix socket.
- `src/pair.rs` - pairing lewat relay dari CLI.
- `examples/relay_watch.rs` - contoh memantau topik WAN.

## Local Contracts

- Tidak ada logika protokol di sini: semuanya lewat `cosync-core`.
- `anyhow` untuk error CLI, dengan pesan yang bisa dibaca pengguna.
- Socket IPC hanya untuk user yang sama (mode `0600`), satu daemon per user
  dijaga `flock`.
- Jangan pernah `unlink` lock file selama flock dipegang.

## Work Guidance

- Subcommand baru: tambah di `cli.rs`, dispatch di `main.rs`, bantuan di
  `cli::usage()`, dan demo terkait di `scripts/`.
- Output CLI berbahasa Inggris seperti yang sudah ada.

## Verification

- `cargo test -p cosync-daemon`
- `cargo run -p cosync-daemon -- --help`

## Child DOX Index

Tidak ada child doc.
