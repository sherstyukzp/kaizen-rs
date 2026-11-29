# Kaizen (Rust)

Self-hosted backend, CLI and MCP server for [Kaizen](https://usekaizen.net):
tasks, habits, goals and notes. One static binary, SQLite inside, made to run
on anything from a Raspberry Pi to a desktop.

> Status: early development. Nothing here is released yet.

## Layout

| Crate | What it is |
|---|---|
| `kaizen-domain` | Entities, validation and business rules (no I/O) |
| `kaizen-sync` | Sync protocol: records, mutations, push/pull messages |
| `kaizen-store` | SQLite storage: users, tokens, invites and synced records |
| `kaizen-api` | HTTP API `/v1`: auth, CRUD, views, sync |
| `kaizen-server` | The server binary: `serve`, `user`, `invite`, `backup` |

More crates (`kaizen-mcp`, the `kaizen` CLI) arrive as the roadmap progresses.

## Running a server

```sh
cargo run -p kaizen-server -- user add --email you@example.com   # first account is the admin
cargo run -p kaizen-server -- serve                               # http://0.0.0.0:8420
cargo run -p kaizen-server -- invite                              # code for a family member
cargo run -p kaizen-server -- backup
```

Data lives in `~/.kaizen` (override with `--data-dir` or `KAIZEN_DATA_DIR`):
`kaizen.db`, an optional `config.toml` (`server_name`, `bind`, `port`,
`open_registration`) and `backups/`. `KAIZEN_LOG=debug` turns on more logging.

## Development

```sh
cargo fmt --all
cargo clippy --workspace --all-targets
cargo test --workspace
```

Cross builds for the Raspberry Pi use [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild):

```sh
cargo zigbuild --release --target aarch64-unknown-linux-musl     # 64-bit Pi OS
cargo zigbuild --release --target armv7-unknown-linux-musleabihf # 32-bit Pi OS
```

Domain rules carried over from the retired Python server are in
[docs/reference/python-server.md](docs/reference/python-server.md).
