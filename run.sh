#!/usr/bin/env bash
# Build the game and serve it on http://localhost:PORT, with multiplayer
# at /ws (see server/src/main.rs).
# Usage: ./run.sh PORT
set -euo pipefail
cd "$(dirname "$0")"
if [[ $# -ne 1 ]]; then
    echo "Usage: $0 PORT" >&2
    exit 1
fi
port="$1"
cargo build --release --target wasm32-unknown-unknown -p hoi6-browser
cp target/wasm32-unknown-unknown/release/hoi6-browser.wasm web/
cargo build --release -p server
exec target/release/server "$port" web
