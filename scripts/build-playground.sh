#!/usr/bin/env sh
# Builds the browser playground into target/playground.
# Serve that folder with any static file server, for example:
#   python3 -m http.server -d target/playground 8000
set -eu
cd "$(dirname "$0")/.."

cargo build --release -p gutshot-web --target wasm32-unknown-unknown

out=target/playground
rm -rf "$out"
mkdir -p "$out"
cp web/index.html web/style.css web/app.js web/worker.js "$out/"
cp assets/logo.svg "$out/"
cp target/wasm32-unknown-unknown/release/gutshot_web.wasm "$out/"
echo "playground built in $out ($(wc -c < "$out/gutshot_web.wasm") byte engine)"
