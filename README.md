# Pusher

Makes short vertical videos and publishes them to TikTok, Instagram and YouTube from your own computer.

| Crate | What it is |
|---|---|
| `crates/pusher-core` | Shared rules: calendar, rendering, library, network payloads. |
| `crates/pusherd` | Local service: renders, schedules, publishes, measures. Runs with the window closed. |
| `crates/pusher-gpui` | Desktop app, talks to the service over a local socket. |

## Build and test

Rust is pinned by `rust-toolchain.toml`.

```sh
cargo build --release --locked
PUSHER_NOTIFICATIONS=0 cargo test --locked --workspace -- --test-threads=2
scripts/check-stable.sh   # offline end-to-end checks against a fake TikTok
```

The other `scripts/check-*` scripts check one flow each (scheduling, planner, publishing, account linking, service startup, installed tools).

## Service commands

```sh
pusherd autostart enable|disable|status   # systemd user unit, so scheduled posts go out after a reboot
pusherd restore <backup.db>               # with the service stopped
```

Details in [Stability, data and restore](docs/stability.md).

## Environment

- `PUSHER_NOTIFICATIONS=0` keeps the service from sending desktop notifications.

## Documentation

- [Product definition](docs/definition.md)
- [Service protocol](docs/daemon-protocol.md)
- [Stability, data and restore](docs/stability.md)
- [Media library](docs/media-library.md)
