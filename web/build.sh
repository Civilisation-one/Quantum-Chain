#!/usr/bin/env bash
# Build the DEX's WebAssembly (crates/civ1-wallet) into web/dex/pkg. web/dex is then a static
# site: serve it as-is (deploy/dex/README.md).
#
#   web/build.sh
#
# Needs the wasm32 target (rust-toolchain.toml installs it) and wasm-bindgen-cli at exactly the
# version of wasm-bindgen in Cargo.lock:
#   cargo install wasm-bindgen-cli --locked --version <that version>
# Nothing else is downloaded or run.
set -euo pipefail
cd "$(dirname "$0")/.."

want=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')
have=$(wasm-bindgen --version 2>/dev/null | awk '{print $2}' || true)
[[ "$have" == "$want" ]] || { echo "needs wasm-bindgen-cli $want (found: ${have:-none}): cargo install wasm-bindgen-cli --locked --version $want" >&2; exit 1; }

cargo build --release --locked -p civ1-wallet --target wasm32-unknown-unknown
rm -rf web/dex/pkg
wasm-bindgen --target web --no-typescript --out-dir web/dex/pkg "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/civ1_wallet.wasm"

# Anyone can rebuild from the same commit and compare: the page's code is what it claims to be.
echo
echo "built web/dex for $(git describe --always --dirty 2>/dev/null || echo 'this tree'):"
(cd web/dex && sha256sum pkg/civ1_wallet_bg.wasm pkg/civ1_wallet.js app.js json.js index.html style.css)
