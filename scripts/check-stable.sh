#!/usr/bin/env bash
# Exercise the local release candidate. No model logins, real destinations or
# account state. The scheduling check intentionally waits for a future slot.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
scratch=$(mktemp -d /tmp/pusher-stable-XXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
export TMPDIR="$scratch" PUSHER_DATA_DIR="$scratch/data"
export PUSHER_KEEP=0 PUSHER_REAL_RENDER=0 CARGO_NET_OFFLINE=true
export PUSHER_NOTIFICATIONS=0
export HYPERFRAMES_NO_UPDATE_CHECK=1 HYPERFRAMES_NO_TELEMETRY=1 DO_NOT_TRACK=1
export NO_PROXY=localhost,127.0.0.1 no_proxy=localhost,127.0.0.1
unset PUSHER_HF_CLI PUSHER_TIKTOK_TEST_BASE
cargo build --offline --locked -p pusherd -p pusher-gpui
target/debug/pusherd --doctor
python3 -I -S scripts/check-doctor.py
python3 -I -S scripts/check-service.py
cargo test --offline --locked --workspace -- --test-threads=2
ffmpeg -nostdin -v error -f lavfi -i color=c=blue:s=1080x1920:r=24:d=1 -pix_fmt yuv420p "$scratch/clip.mp4"
PUSHER_SMOKE_MP4="$scratch/clip.mp4" bash scripts/check-media-queue.sh
bash scripts/check-daemon-slots.sh
bash scripts/check-tiktok-link.sh
bash scripts/check-publish-flow.sh
echo 'PASS offline release checks (loopback publishing and fixture renderer)'
