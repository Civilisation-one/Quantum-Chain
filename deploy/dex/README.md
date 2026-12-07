# The DEX web app

`web/dex` is a static site: the wallet and exchange in the browser. Keys are made, encrypted
(Argon2id + XChaCha20-Poly1305, the CLI's key-file format) and used in the page by WebAssembly
built from `crates/civ1-wallet`. It talks to any CIV1 RPC node, which allows cross-origin
calls, so it can live on its own domain. Run it on the public RPC server, behind the same Caddy.

## 1. Build (on civ1-v1, with the release)

Once per machine, and again whenever `web/build.sh` says the version in `Cargo.lock` has changed:

```sh
cargo install wasm-bindgen-cli --locked --version "$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"$/\1/p')"   # a few minutes
```

The WebAssembly target comes with the toolchain pinned in `rust-toolchain.toml`.

Then with every release, from the source directory:

```sh
web/build.sh                     # prints the SHA-256 of every file it built
```

`gcp-rollout.sh install` copies the built app to the RPC VM and installs it there, once step 3 has
been done.

## 2. Configure

`web/dex/config.js` names the RPC node, the faucet and the Base explorer. The defaults are
Testnet-0's. The installer keeps an existing `/var/www/civ1-dex/config.js`, so edit that one
for a different network.

## 3. Install and publish (on civ1-rpc, once)

```sh
sudo ~/civ1/deploy/dex/install-dex.sh ~/civ1/web/dex
```

Add a site to `/etc/caddy/Caddyfile`, next to the RPC one (with no domain,
`dex.<ip-with-dashes>.sslip.io` works):

```
dex.34-27-178-146.sslip.io {
    encode gzip
    root * /var/www/civ1-dex
    file_server
    header {
        Content-Security-Policy "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; connect-src 'self' https://rpc.34-27-178-146.sslip.io; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
        X-Content-Type-Options nosniff
        Referrer-Policy no-referrer
        Strict-Transport-Security "max-age=31536000"
        Cache-Control "no-cache"
    }
}
```

```sh
sudo caddy validate --config /etc/caddy/Caddyfile && sudo systemctl reload caddy
```

Then open `https://dex.34-27-178-146.sslip.io`. The header line should show the chain id, height and
protocol version.

`Cache-Control: no-cache` makes browsers check for a new version on every visit, so after an
upgrade nobody keeps running old wallet code. The header CSP is stricter than the page's own (it
allows only the configured RPC node and forbids framing, which a page can't set for itself).

## Checking the app is the code in the repository

`web/build.sh` and `install-dex.sh` print the SHA-256 of the WebAssembly and the scripts. Anyone
can build the same commit and compare with what the site serves:

```sh
curl -s https://dex.34-27-178-146.sslip.io/pkg/civ1_wallet_bg.wasm | sha256sum
```

## Testing locally

```sh
cargo build -p civ1-node && web/build.sh
web/dev-chain.sh                                   # a local chain on protocol 5 with a CIV1/USDC pool
python -m http.server -d web/dex 8000 --bind 127.0.0.1
# open http://127.0.0.1:8000/?rpc=http://127.0.0.1:8650 and import devchain/user.json
node web/test/wallet-e2e.mjs http://127.0.0.1:8650 devchain target/debug/civ1   # WASM vs node and CLI
node web/test/ui-e2e.mjs http://127.0.0.1:8000 http://127.0.0.1:8650 devchain/user.json   # the page, headless
```

## What it does and doesn't do

- **Wallet:** create (the encrypted key file downloads as a backup), import a CLI key file, lock
  (also after 15 idle minutes), send CIV1 and bridged assets. The seed is held only in memory while
  unlocked; the browser stores only the encrypted key file.
- **Swap:** the FRX router (protocol 5) with a quote and a slippage minimum; on protocol 4,
  single-pool swaps.
- **Pools:** reserves, price, the 1-hour time-weighted average, status; add and remove liquidity.
- **Bridge:** deposit instructions (the vault and your address as `civ1Recipient`) and
  withdrawals to Base. Depositing itself happens in your Base wallet, which this page doesn't
  connect to.
- **Countries:** the 137 CIV1 countries, donations, and DEX-standard listings.
- **Not yet:** connecting a Base wallet for one-click deposits, a hardware or extension key store.
  A web page's code comes from its server, so a compromised server could serve a key-stealing
  page; the hashes above let anyone check, and a browser extension or desktop wallet removes that
  risk later.
