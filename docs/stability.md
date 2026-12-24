# Local release checks

## Startup and recovery

Run only one `pusherd` per data directory. The service takes an exclusive directory lock and binds its Unix socket **before** opening the store, recovering interrupted work or starting workers. It exits on recovery failure. Closing the desktop window does not stop the service.

- **Already running:** reconnect to the service. Do not delete the socket to start another worker.
- **Not a socket:** while the service is stopped, inspect the conflicting file at `pusherd.sock` and move it aside. Pusher never deletes a regular file or link at that path.
- **Cannot lock:** check directory access and use a local filesystem supporting advisory locks. There is no lock file to remove. An exited process releases the lock automatically.

After a crash, the next owner replaces a refused socket, requeues interrupted renders and marks interrupted AI work failed. Review interrupted uploads before retrying; never assume an interrupted upload did not reach the platform.
