# Join Testnet-0: get TSRQ from the faucet and use it

**Level:** beginner. **Time:** 15 minutes (plus about 10 to build the CLI the first time).

Testnet-0 is Tessarq's public test network. The faucet gives out free test TSRQ so you can try
transfers, fees and DePIN nodes without spending anything.

> **Testnet TSRQ has no value.** It can't be sold, and Testnet-0 may be reset at any time, which
> wipes every balance. Never send real money to anyone offering to "buy" or "sell" testnet tokens.

| | |
|---|---|
| Faucet | https://faucet.34-27-178-146.sslip.io |
| Explorer | https://rpc.34-27-178-146.sslip.io/explorer |
| RPC endpoint | `https://rpc.34-27-178-146.sslip.io` |
| Chain ID | `tessarq-testnet-0` |
| Genesis hash | `5b9f372e576fb7ccf048f5fd7d1aa02fdd75089291cc4f5d86c0a123f6887ef0` |

## 1. Get the `tessarq` CLI

You need the CLI to make an address and to send TSRQ. Download it from
**https://rpc.34-27-178-146.sslip.io/downloads/**.

### Linux

```sh
curl -fsSLO https://rpc.34-27-178-146.sslip.io/downloads/tessarq-linux-x86_64.tar.gz
curl -fsSLO https://rpc.34-27-178-146.sslip.io/downloads/tessarq-linux-x86_64.tar.gz.sha256
sha256sum -c tessarq-linux-x86_64.tar.gz.sha256        # must say: OK
tar xzf tessarq-linux-x86_64.tar.gz
sudo install tessarq-linux-x86_64/tessarq /usr/local/bin/
tessarq --version
Q=tessarq
```

The build is statically linked, so it runs on any 64-bit Intel/AMD Linux distribution. No `sudo`?
Use `install -D tessarq-linux-x86_64/tessarq ~/.local/bin/tessarq` with `~/.local/bin` on your
`PATH`.

### Windows: use WSL

Windows runs the Linux build inside WSL (Windows Subsystem for Linux), which is built into
Windows 10 (version 2004 or later) and Windows 11.

1. Open **PowerShell as Administrator** and run `wsl --install`. This installs WSL with Ubuntu.
   Restart when it asks.
2. Open **Ubuntu** from the Start menu. The first time, choose a Linux username and password.
3. In the Ubuntu window, run the **Linux** commands above. The `sudo` password is the one you just
   chose.

Everything else in this guide then runs in that Ubuntu window. Your key files live in your Linux
home folder; Windows Explorer can see it at `\\wsl$\Ubuntu\home\<your Linux username>`. **Keep
key files inside WSL**: don't copy them into OneDrive, Dropbox or other synced folders.

Already have WSL? Run `wsl --update` in PowerShell, then follow the Linux steps in your
distribution.

### macOS, or ARM Linux (e.g. Raspberry Pi)

No prebuilt download yet: build from source with Rust (https://rustup.rs) in a copy of the source
code:

```sh
cargo build --release -p tessarq-node --bin tessarq
Q=target/release/tessarq
```

## 2. Check you're on the right chain

```sh
$Q get status --rpc https://rpc.34-27-178-146.sslip.io
```

Compare `chain_id` and `genesis_hash` with the table above. If the genesis hash is different,
you're talking to a different network (or Testnet-0 has been reset and this guide is out of date).

## 3. Make your address

```sh
$Q keygen --out me.json
```

It prints your **address**: 64 hexadecimal characters, like
`3f1c9a0e5b7d24c8a6e0f93b1d5c7a2e8b4f60d19c3e7a5b2d8f0c6e4a1b9d73`.

- **The address is public.** Share it with anyone who sends you TSRQ.
- **`me.json` is your private key.** Anyone with it controls your balance. Never paste it
  anywhere, including the faucet. The faucet only ever needs the address.

To keep the key encrypted on disk (recommended, even on a testnet), put a password of at least 12
characters in a file and add `--encrypt`:

```sh
umask 077 && head -c 24 /dev/urandom | base64 > me.password
TESSARQ_KEY_PASSWORD_FILE=me.password $Q keygen --encrypt --out me.enc.json
```

Commands that sign with an encrypted key need the same `TESSARQ_KEY_PASSWORD_FILE` (in PowerShell:
`$env:TESSARQ_KEY_PASSWORD_FILE = "me.password"`).

Lost your address? `$Q export-pubkey --key me.json --out me.pub.json` prints it again.

## 4. Claim from the faucet

Open https://faucet.34-27-178-146.sslip.io, paste your address and press **Send me TSRQ**. You
get **100 TSRQ**, and the page shows the transaction hash. It's final within a few seconds.

Or from the command line:

```sh
curl -s https://faucet.34-27-178-146.sslip.io/claim \
  -H 'Content-Type: application/json' -d '{"address":"<your address>"}'
```

### The rules

- **Once every 24 hours per address, and once every 24 hours per internet connection (IP).**
  Two people on the same home or office network share one claim a day.
- A cap across everyone per hour, so the faucet can't be drained.
- Please don't make extra addresses to claim more. If you need more for real testing (for
  example, running a DePIN node or a load test), ask the team.

### What the faucet's messages mean

| Message | What to do |
|---|---|
| `Sent 100 TSRQ. Transaction …` | Done. Check your balance (step 5) |
| `already claimed; try again in 13h 20m` | This address or your connection already claimed. Wait the time shown |
| `the faucet is busy; try again in an hour` | The hourly cap is reached. Try later |
| `address must be 64 hex characters` | You pasted something other than an address: copy the line `keygen` printed, nothing else |
| `that is the faucet's own address` | Paste **your** address, not the faucet's |
| `the chain is unreachable; try again shortly` | The faucet can't reach the network for a moment. Try again in a minute |
| `the faucet is empty` | Tell the team |
| `the node refused the transfer: …` | Tell the team, with the full message |

## 5. Check your balance

```sh
$Q get account/<your address> --rpc https://rpc.34-27-178-146.sslip.io
```

Balances are in **base units**: 1 TSRQ = 1,000,000,000 (10⁹) base units, so 100 TSRQ shows as
`"balance": 100000000000`. `nonce` counts the transactions you've sent.

You can also search for your address in the [explorer](https://rpc.34-27-178-146.sslip.io/explorer).

## 6. Use it: send a transfer

```sh
$Q transfer --rpc https://rpc.34-27-178-146.sslip.io --key me.json \
  --to <recipient address> --amount 1000000000        # 1 TSRQ, in base units
```

- **Amounts are in base units.** `--amount 1000000000` is 1 TSRQ. Double-check the zeros.
- **The fee is added automatically.** Fees are priced by transaction size, about **0.005 TSRQ**
  per transfer (post-quantum signatures make every transaction about 5 KB). You pay the amount
  plus the fee.
- The command prints the transaction hash. Check the recipient's balance with step 5.

If you get `fee below minimum`, you passed a `--fee` that's too low: leave `--fee` out and the CLI
uses the right amount.

## Next steps

- Run a DePIN node on the testnet: [4. The DePIN node lifecycle](../intermediate/04-depin-node-lifecycle.md)
  (use `--rpc https://rpc.34-27-178-146.sslip.io` in place of a local node).
- Every command and RPC endpoint: [5. CLI and RPC reference](../intermediate/05-cli-and-rpc-reference.md).
- Where fees go (platform, developers, burn, validators): [6. Token economics](../intermediate/06-token-economics.md).
