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
| `kaizen-server` | The server binary: `serve`, `install`, `status`, `pair`, `user`, `invite`, `backup` |
| `kaizen-client` | HTTP client for the API, with LAN discovery |
| `kaizen-cli` | The `kaizen` command line app |
| `kaizen-desktop` | Desktop app (Slint) for macOS, Linux and Windows |

## Installing

```sh
# Linux (including Raspberry Pi) and macOS: binaries plus a boot-time service
curl -fsSL https://raw.githubusercontent.com/sherstyukzp/kaizen-rs/main/install.sh | sh
# only the binaries:  ... | sh -s -- --cli-only

# Debian, Ubuntu, Raspberry Pi OS: kaizen_<version>_<arch>.deb from Releases
sudo apt install ./kaizen_0.1.0-1_arm64.deb

# Homebrew (macOS, Linux)
brew install sherstyukzp/kaizen/kaizen && brew services start kaizen
```

Releases carry static binaries for x86_64, arm64 and armv7 Linux (musl, so
any distro), macOS and Windows, with `SHA256SUMS`. The .deb runs the server
as the `kaizen` user with data in `/var/lib/kaizen`. Tagging `vX.Y.Z` runs
[release.yml](.github/workflows/release.yml), which also updates the
[Homebrew tap](https://github.com/sherstyukzp/homebrew-kaizen) when the
`HOMEBREW_TAP_TOKEN` secret is set.

## Running a server

```sh
cargo run -p kaizen-server -- user add --email you@example.com   # first account is the admin
cargo run -p kaizen-server -- serve                               # http://0.0.0.0:8420
cargo run -p kaizen-server -- invite                              # code for a family member
cargo run -p kaizen-server -- backup
cargo run -p kaizen-server -- update                              # latest release, checksum-checked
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
`open_registration`, `mdns`, `backups_keep`, `tls`, `tls_cert`, `tls_key`) and `backups/`. The server writes
a backup there every day and keeps the last 7 (`backups_keep = 0` turns that
off); manual `backup` files are never removed. `KAIZEN_LOG=debug` turns on more logging.

### HTTPS

Set `tls = true` in `config.toml`. The server then creates a self-signed
certificate in `tls/` once and keeps it. The pairing QR code and link carry
its SHA-256 fingerprint, and apps and the CLI trust exactly that certificate
(pinning), so no certificate authority or renewal is involved.
`kaizen-server status` shows the fingerprint; `kaizen login --fingerprint`
takes it by hand. To use a certificate of your own (for example from a
reverse proxy's ACME setup), also set `tls_cert` and `tls_key` to PEM files.

## The `kaizen` CLI

```sh
kaizen discover                       # Kaizen servers on the LAN
kaizen pair pi.local ABCD-EFGH-JKMN   # code from `kaizen-server pair`
kaizen login                          # or email + password
kaizen today
kaizen add Buy milk --due tomorrow -p high
kaizen done milk                      # by title words or the 6-char id
kaizen tasks inbox                    # inbox | upcoming | open | completed
kaizen habits
kaizen log Running --value 5
kaizen goals
kaizen note "Ideas" -c -              # content from stdin
kaizen export > kaizen-backup.json
```

Every command takes `--json` for scripts. The session is kept in
`~/.config/kaizen/cli.json` (mode 0600); `KAIZEN_SERVER` and `KAIZEN_TOKEN`
override it.

## Desktop app

```sh
cargo run -p kaizen-desktop
```

![Kaizen desktop, Today](docs/screenshots/desktop-today.png)

Shows Today (overdue and today's tasks), Inbox, Upcoming, Habits and Goals.
You can add tasks, tick tasks and habits off, and it refreshes every minute. It
signs in with a pairing code or link, or with email and password, and shares
its session with the `kaizen` CLI. On Linux, building needs
`libfontconfig1-dev`, and running needs `libxkbcommon-x11-0` on X11. Set
`SLINT_BACKEND=winit-software` where OpenGL is missing.

## Connecting an AI assistant (MCP)

For assistants that run local MCP servers (Claude Desktop, Claude Code), sign
in with the CLI and add a stdio server with the command `kaizen mcp`. It
forwards to the server's `/mcp` with your device token.

For remote MCP, the server speaks MCP over streamable HTTP at `/mcp`. Create an API key from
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
