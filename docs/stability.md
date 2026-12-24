# Local release checks

## Startup and recovery

Run only one `pusherd` per data directory. The service takes an exclusive directory lock and binds its Unix socket **before** opening the store, recovering interrupted work or starting workers. It exits on recovery failure. Closing the desktop window does not stop the service.

- **Already running:** reconnect to the service. Do not delete the socket to start another worker.
- **Not a socket:** while the service is stopped, inspect the conflicting file at `pusherd.sock` and move it aside. Pusher never deletes a regular file or link at that path.
- **Cannot lock:** check directory access and use a local filesystem supporting advisory locks. There is no lock file to remove. An exited process releases the lock automatically.

After a crash, the next owner replaces a refused socket, requeues interrupted renders and marks interrupted AI work failed. Review interrupted uploads before retrying; never assume an interrupted upload did not reach the platform.

## Check this installation

Run `target/debug/pusherd --doctor` (or the installed `pusherd --doctor`). This read-only check reports the selected data directory, Unix socket path problems and executable availability. It does not start a service, access provider credentials or run the tools. A successful check does not certify the browser, network, accounts or GPU.

- Exit 0: HyperFrames, Node, FFmpeg and FFprobe are present with execute bits. Missing `yt-dlp` disables YouTube footage only.
- Exit 1: fix the reported socket or required tool. Cargo builds look for the pinned HyperFrames CLI in the repository even when launched elsewhere. Set `PUSHER_HF_CLI` to override it.
- Exit 2: invalid arguments. Use `--help` or `--version`. Start the service with no arguments.

Both processes use the same path. A nonempty `PUSHER_DATA_DIR` wins. Otherwise an absolute `XDG_DATA_HOME` selects its `pusher/` subdirectory; the fallback is `~/.local/share/pusher`. If only the fallback has an existing database or chat history, Pusher continues using it. If both have databases, XDG wins. No files are moved or merged. Set an explicit data directory to select the other workspace.

## Render failures

The scheduler continues checking calendar entries while a single worker renders queued jobs. For each queued video the worker allows 120 seconds for validation, 30 minutes for rendering and 30 seconds per FFprobe check. Each tool has a 16 MiB limit per output stream. A timeout fails the job and releases the worker. A nonzero validation exit blocks rendering even if the tool printed an OK report.
