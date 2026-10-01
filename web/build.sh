#!/usr/bin/env bash
# Build the DEX's WebAssembly (crates/tessarq-wallet) into web/dex/pkg. web/dex is then a static
# site: serve it as-is (deploy/dex/README.md).
#
#   web/build.sh
#
# Needs the wasm32 target and wasm-pack:
#   rustup target add wasm32-unknown-unknown && cargo install wasm-pack
set -euo pipefail
cd "$(dirname "$0")/.."

command -v wasm-pack >/dev/null || { echo "needs wasm-pack: cargo install wasm-pack" >&2; exit 1; }
rustup target list --installed 2>/dev/null | grep -q wasm32-unknown-unknown \
  || { echo "needs the wasm32 target: rustup target add wasm32-unknown-unknown" >&2; exit 1; }

wasm-pack build crates/tessarq-wallet --release --target web --out-dir ../../web/dex/pkg --no-typescript --no-pack
rm -f web/dex/pkg/.gitignore web/dex/pkg/package.json

# Anyone can rebuild from the same commit and compare: the page's code is what it claims to be.
echo
echo "built web/dex for $(git describe --always --dirty 2>/dev/null || echo 'this tree'):"
(cd web/dex && sha256sum pkg/tessarq_wallet_bg.wasm pkg/tessarq_wallet.js app.js json.js index.html style.css)
