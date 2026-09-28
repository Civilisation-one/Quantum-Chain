#!/usr/bin/env bash
# Build a static Linux release of the Tessarq binaries and publish it on the public RPC server,
# at https://<rpc site>/downloads/. Run on tessarq-v1 from the source directory:
#
#   deploy/publish-cli.sh
#
# The binaries are linked statically against musl, so they run on any x86_64 Linux distribution
# and inside WSL on Windows. Needs `gcloud` logged in as you. Override the target VM with
# RPC_VM=… and the public site with SITE=….
set -euo pipefail

RPC_VM=${RPC_VM:-tessarq-rpc}
SITE=${SITE:-https://rpc.34-27-178-146.sslip.io}
TARGET=x86_64-unknown-linux-musl
ZONE=${ZONE:-$(curl -s -H 'Metadata-Flavor: Google' \
  http://metadata.google.internal/computeMetadata/v1/instance/zone | cut -d/ -f4)}
[[ -n "$ZONE" ]] || { echo "can't find the zone; set ZONE=us-central1-a" >&2; exit 1; }
cd "$(dirname "$0")/.."

# Toolchain for static builds (one-time).
command -v musl-gcc >/dev/null || sudo apt-get install -y musl-tools
command -v file >/dev/null || sudo apt-get install -y file
rustup target list --installed | grep -qx "$TARGET" || rustup target add "$TARGET"

cargo build --release --locked --target "$TARGET" -p tessarq-node --bins -j 2
bin=target/$TARGET/release
version="$("$bin/tessarq" --version | awk '{print $2}')-$(date -u +%Y%m%d%H%M)"
file "$bin/tessarq" | grep -q 'static' || { echo "the build is not statically linked" >&2; exit 1; }

# Package: a fixed directory name inside, so the install commands never change.
out=$(mktemp -d)
pkg=$out/tessarq-linux-x86_64
mkdir -p "$pkg"
cp "$bin/tessarq" "$bin/tessarq-agent" "$bin/tessarq-faucet" "$bin/tessarq-bridge" LICENSE "$pkg/"
echo "$version" > "$pkg/VERSION"
echo "$version" > "$out/VERSION"
tar -C "$out" -czf "$out/tessarq-linux-x86_64.tar.gz" tessarq-linux-x86_64
cp "$out/tessarq-linux-x86_64.tar.gz" "$out/tessarq-$version-linux-x86_64.tar.gz"
(cd "$out" && sha256sum tessarq-linux-x86_64.tar.gz > tessarq-linux-x86_64.tar.gz.sha256 \
  && sha256sum "tessarq-$version-linux-x86_64.tar.gz" > "tessarq-$version-linux-x86_64.tar.gz.sha256")
rm -rf "$pkg"   # only the packaged files are uploaded
cp deploy/downloads/index.html "$out/"

# Publish into /var/www/downloads on the RPC VM (Caddy serves it).
gcloud compute ssh "$RPC_VM" --zone="$ZONE" --quiet --command 'rm -rf ~/downloads-staging && mkdir ~/downloads-staging'
gcloud compute scp --zone="$ZONE" --quiet "$out"/* "$RPC_VM":~/downloads-staging/
gcloud compute ssh "$RPC_VM" --zone="$ZONE" --quiet --command \
  'sudo install -d -m 0755 /var/www/downloads && sudo install -m 0644 ~/downloads-staging/* /var/www/downloads/ && rm -rf ~/downloads-staging'
rm -rf "$out"

echo "published $version"
code=$(curl -s -o /dev/null -w '%{http_code}' "$SITE/downloads/VERSION" || true)
if [[ "$code" == 200 ]]; then
  echo "live at $SITE/downloads/"
else
  echo "uploaded, but $SITE/downloads/ isn't served yet (HTTP $code). Add the downloads route to"
  echo "the RPC site in /etc/caddy/Caddyfile on $RPC_VM (deploy/downloads/README.md), then reload Caddy."
fi
