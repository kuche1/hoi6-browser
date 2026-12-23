#!/usr/bin/env bash
# Build the game for the browser and serve it on http://localhost:PORT.
# Usage: ./run.sh PORT
set -euo pipefail
cd "$(dirname "$0")"
if [[ $# -ne 1 ]]; then
    echo "Usage: $0 PORT" >&2
    exit 1
fi
port="$1"
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/hoi6-browser.wasm web/
python3 -m http.server "$port" --directory web
