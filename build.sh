#!/usr/bin/env bash
# Build the game for the browser and serve it on http://localhost:8000
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/hoi6-browser.wasm web/
if [[ "${1:-}" == "serve" ]]; then
    python3 -m http.server 8000 --directory web
fi
