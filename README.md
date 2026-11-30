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
| `kaizen-mcp` | MCP tools for AI assistants, served at `/mcp` |
| `kaizen-server` | The server binary: `serve`, `user`, `invite`, `backup` |

The `kaizen` CLI and the Slint desktop app arrive later in the roadmap.

## Running a server

```sh
cargo run -p kaizen-server -- user add --email you@example.com   # first account is the admin
cargo run -p kaizen-server -- serve                               # http://0.0.0.0:8420
cargo run -p kaizen-server -- invite                              # code for a family member
cargo run -p kaizen-server -- backup
cargo run -p kaizen-server -- status                              # running? which addresses?
cargo run -p kaizen-server -- pair                                # QR code to sign a phone in
sudo kaizen-server install                                        # systemd service (launchd on macOS)
```

`install` as root on Linux creates a `kaizen` system user, keeps data in
`/var/lib/kaizen` and starts at boot; without root it installs a user
service. Later commands find the installed data directory on their own.
The server announces itself on the LAN as `_kaizen._tcp` (mDNS) so apps can
find it; set `mdns = false` in `config.toml` to turn that off.

Data lives in `~/.kaizen` (override with `--data-dir` or `KAIZEN_DATA_DIR`):
`kaizen.db`, an optional `config.toml` (`server_name`, `bind`, `port`,
`open_registration`, `mdns`) and `backups/`. `KAIZEN_LOG=debug` turns on more logging.

## Connecting an AI assistant (MCP)

The server speaks MCP over streamable HTTP at `/mcp`. Create an API key from
a signed-in device (`POST /v1/me/api-keys` with `{"name": "claude"}`, or
`{"name": "...", "scopes": ["read"]}` for a read-only key), then add
`http://<server>:8420/mcp` as a remote MCP server with the header
`Authorization: Bearer <key>`. Tools cover tasks, habits, goals, notes, life
areas, tags, people and smart lists; start with `get_daily_summary`.

The REST API is described by OpenAPI 3.1 at `/v1/openapi.json`; a copy lives
in [docs/api/openapi.json](docs/api/openapi.json) for client code generation.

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
