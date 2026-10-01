#!/usr/bin/env bash
# Install (or upgrade) the DEX web app: copy a built web/dex to /var/www/tessarq-dex, which Caddy
# serves (deploy/dex/README.md). The swap is atomic, so visitors never load a half-copied app.
#
#   sudo ./install-dex.sh /path/to/web/dex
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "run as root: sudo $0 /path/to/web/dex" >&2
  exit 1
fi
SRC=${1:?usage: $0 /path/to/web/dex}
for f in index.html app.js json.js config.js style.css pkg/tessarq_wallet.js pkg/tessarq_wallet_bg.wasm; do
  [[ -f "$SRC/$f" ]] || { echo "missing $SRC/$f: build it first with web/build.sh" >&2; exit 1; }
done

DEST=/var/www/tessarq-dex
install -d -m 0755 /var/www
rm -rf "$DEST.new"
install -d -m 0755 "$DEST.new" "$DEST.new/pkg"
install -m 0644 "$SRC"/{index.html,app.js,json.js,config.js,style.css} "$DEST.new/"
install -m 0644 "$SRC"/pkg/tessarq_wallet.js "$SRC"/pkg/tessarq_wallet_bg.wasm "$DEST.new/pkg/"
# Keep a site-specific config.js across upgrades.
[[ -f "$DEST/config.js" ]] && install -m 0644 "$DEST/config.js" "$DEST.new/config.js"
rm -rf "$DEST.old"
[[ -d "$DEST" ]] && mv "$DEST" "$DEST.old"
mv "$DEST.new" "$DEST"
rm -rf "$DEST.old"

echo "installed the DEX in $DEST:"
(cd "$DEST" && sha256sum pkg/tessarq_wallet_bg.wasm app.js)
