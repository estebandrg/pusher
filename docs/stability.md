# Local release checks

## Startup and recovery

Run only one `pusherd` per data directory. The service takes an exclusive directory lock and binds its Unix socket **before** opening the store, recovering interrupted work or starting workers. It exits on recovery failure. Closing the desktop window does not stop the service.

- **Already running:** reconnect to the service. Do not delete the socket to start another worker.
- **Not a socket:** while the service is stopped, inspect the conflicting file at `pusherd.sock` and move it aside. Pusher never deletes a regular file or link at that path.
- **Cannot lock:** check directory access and use a local filesystem supporting advisory locks. There is no lock file to remove. An exited process releases the lock automatically.

After a crash, the next owner replaces a refused socket, requeues interrupted renders and marks interrupted AI work failed. An upload cut on its way to TikTok is settled by asking TikTok whether it has the whole file. An upload to YouTube cut by a restart cannot be asked about: check the account before publishing it again.

## Database copies

The service copies `pusher.db` into `backups/` inside the data directory once a day, and before a newer build opens it. The newest seven are kept. A failed copy is logged and does not stop the service. Copies hold the calendar, templates, variants and history, not account tokens, keys or media.

To go back to a copy: close Pusher, stop `pusherd`, run `pusherd restore <data dir>/backups/pusher-<UTC time>.db` and start again. It refuses while the service runs (its directory lock or socket) and when the file is not a Pusher database (SQLite with Pusher's tables, passing a quick check). The current `pusher.db` with its `-wal`, `-shm` and journal files is moved together into `replaced-<UTC time>/` inside the data directory; that folder is never pruned, and its `pusher.db` can be restored the same way. The copy itself is left as it is. Exit status: 0 restored, 1 refused or failed, 2 wrong arguments.

Posts published after the copy are not in it and look unsent, so the restored database has automatic publishing paused. Check the accounts, then resume it in Calendar.

## Start with the session

`pusherd autostart enable` writes `$XDG_CONFIG_HOME/systemd/user/pusherd.service` (default `~/.config/...`), pointing to the program that was run, and runs `systemctl --user daemon-reload` and `enable`. The unit keeps the data directory, `PATH`, `PUSHER_HF_CLI` and `PUSHER_NOTIFICATIONS` of that shell: run it again after moving the program or changing them. It does not start a service now. A user unit starts at login; to have scheduled posts go out after a reboot with nobody logged in, also run `loginctl enable-linger`.

`pusherd autostart status` prints what systemd says and exits 0 only when the service is enabled. `pusherd autostart disable` disables and removes the unit; a running service keeps running. A unit file Pusher did not write is never overwritten or removed. Nothing is enabled without `enable`.

## Desktop notifications

The day before an automatic post it says once when it cannot go out (account not linked, app keys missing or rendered file gone). `pusherd` uses `notify-send` to report a post that was published, was not published, was missed or waits as a draft in TikTok, also with the window closed. It also says once when an account needs to be linked again, when an active campaign has no approved variant left, when an experiment finishes (with its verdict) and when less than 2 GB is free on the data directory's disk; these are looked at every minute, what was said is remembered across restarts, and a condition that ends and comes back is said again. Once every seven days it also says how many posts were published in those days and their last measured views (nothing when there were none); the first week starts counting when this version first runs. Set `PUSHER_NOTIFICATIONS=0` in its environment to turn this off. Without `notify-send` nothing is shown.

## Check this installation

Run `target/debug/pusherd --doctor` (or the installed `pusherd --doctor`). This read-only check reports the selected data directory, Unix socket path problems and executable availability. It does not start a service, access provider credentials or run the tools. A successful check does not certify the browser, network, accounts or GPU.

- Exit 0: HyperFrames, Node, FFmpeg and FFprobe are present with execute bits. Missing `yt-dlp` disables YouTube footage only.
- Exit 1: fix the reported socket or required tool. Cargo builds look for the pinned HyperFrames CLI in the repository even when launched elsewhere. Set `PUSHER_HF_CLI` to override it.
- Exit 2: invalid arguments. Use `--help` or `--version`. Start the service with no arguments.

Both processes use the same path. A nonempty `PUSHER_DATA_DIR` wins. Otherwise an absolute `XDG_DATA_HOME` selects its `pusher/` subdirectory; the fallback is `~/.local/share/pusher`. If only the fallback has an existing database or chat history, Pusher continues using it. If both have databases, XDG wins. No files are moved or merged. Set an explicit data directory to select the other workspace.

## Render failures

The scheduler continues checking calendar entries while a single worker renders queued jobs. For each queued video the worker allows 120 seconds for validation, 30 minutes for rendering and 30 seconds per FFprobe check. Each tool has a 16 MiB limit per output stream. A timeout fails the job and releases the worker. A nonzero validation exit blocks rendering even if the tool printed an OK report.

## Run the local gate

From the repository root, run `bash scripts/check-stable.sh`. Use a checkout with the pinned renderer and Rust dependencies already installed. The script builds the desktop and daemon offline, runs diagnostics and workspace tests, then checks media import, intentional render failure, MP4 reimport, scheduling, account linking and manual and timed publishing. The timed test waits at least 90 seconds. The gate fails on the first broken step.

The integration checks use disposable data, local sockets, a fixture renderer and a loopback stand-in for TikTok. They do not start the desktop, invoke a live model, or publish a post. To test actual HyperFrames rendering separately, with Chrome available:

```sh
cargo test --offline --locked -p pusherd real_footage_round_trip -- --ignored --test-threads=1
cargo build --offline --locked --release -p pusherd -p pusher-gpui
target/release/pusherd --doctor
```

Before distributing a build, check the desktop on the target display and verify the enabled provider and platform integrations separately with authorized test accounts. Passing the offline gate is not a live-service certification.
