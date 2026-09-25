# 2. Your first local network

**Level:** beginner · **Time:** 15–20 minutes (most of it is compiling) · **Needs:** a terminal

You'll build Tessarq, start four validators on your own machine, create an account, and send it
tokens. Everything runs locally: no real money, and nothing leaves your computer.

## Step 1: Install the tools

You need **Rust** (the language Tessarq is written in) and **git**.

- **Rust:** install from <https://rustup.rs>, then check that it works:
  ```sh
  cargo --version
  ```
- **git:** <https://git-scm.com/downloads>.

On Windows, the rustup installer may ask you to install the Visual Studio C++ build tools. Say yes.

## Step 2: Build

```sh
git clone <repository-url> Quantum-Chain
cd Quantum-Chain
cargo build --release
```

The first build takes a few minutes. When it finishes, the program is at `target/release/tessarq`
(`target\release\tessarq.exe` on Windows). Save the path in a variable so the commands below stay short:

```sh
Q=target/release/tessarq              # bash
```
```powershell
$Q = "target\release\tessarq.exe"     # PowerShell; then run commands as: & $Q status ...
```

Check that it runs:

```sh
$Q --help
```

## Step 3: Create a test network

```sh
$Q testnet --validators 4 --dir testnet
```

Output:

```
testnet `tessarq-local` with 4 validators written to testnet
genesis hash b7e483ea1408fd85160ac1b7ab167042234f672235a0bb1157879be19fac7149
faucet 0693d6b6136841d1aad33582e50452c8cd290048f8aa07daf2ebf9ac6eddc6f4
```

This created:

| File | What it is |
|---|---|
| `testnet/genesis.json` | The **genesis file**: block zero. It lists the validators, the starting balances and the chain rules. Every node must use the same one. |
| `testnet/node0/` … `node3/` | One folder per validator, each with its `key.json` (secret key) and `config.json` (ports and peers) |
| `testnet/faucet.json` | A key for an account pre-funded with about 50 million TSRQ (from the testnet-operators allocation), which you'll spend from |
| `testnet/economics/` | Local keys for the platform and the 13 developer fee recipients (the genesis follows the real 1B TSRQ allocation) |

> **Key files are secrets.** A `key.json` contains the private seed in plain text. On a test
> network that's fine. Never do it with real value (see [guide 8](../advanced/08-running-a-validator-network.md)).

## Step 4: Start the validators

Each validator is a separate process. Start all four in the background:

```sh
for i in 0 1 2 3; do $Q run --config testnet/node$i/config.json 2> testnet/node$i.log & done
```
```powershell
0..3 | ForEach-Object { Start-Process -NoNewWindow -FilePath $Q -ArgumentList "run","--config","testnet/node$_/config.json" -RedirectStandardError "testnet/node$_.log" }
```

Wait a few seconds, then ask a node how it's doing:

```sh
$Q get status
```

```json
{
  "chain_id": "tessarq-local",
  "height": 13,
  "peers": 6,
  "total_supply": 1000000000000000000,
  "validator": "f351b74063c937b932f08210e12fce3ce73fb889ad0b77a52b7101acc4025646",
  ...
}
```

Run it again and `height` should go up about once a second. **That's a working blockchain.** Four
processes are agreeing on each block.

`get` talks to validator 0 at `http://127.0.0.1:8650` by default. The others are on ports 8651–8653:
`$Q get --rpc http://127.0.0.1:8652 status`.

## Step 5: Create an account

```sh
$Q keygen --out alice.json
```

It prints Alice's **address**, a 64-character hex string such as
`77a12d2a23008f773ba387880de7c7013f385deac313d18e128467b2837ae461`. The address is derived from
the public key. The file holds the secret that lets you sign as Alice.

## Step 6: Send tokens

Send Alice 5,000 units from the faucet:

```sh
$Q transfer --key testnet/faucet.json --to <alice-address> --amount 5000
```

```json
{"hash":"bcbdc5e0b8b5e0a8117ff3377d875d8c0efe4b6f25616ee48dc1d6ca998aa29a"}
```

Wait a couple of seconds, then check her balance:

```sh
$Q get account/<alice-address>
```

```json
{ "balance": 5000, "nonce": 0 }
```

- **balance** is how many units the account holds.
- **nonce** counts the transactions the account has *sent*. Alice has only received, so it's 0.
  Every transaction you send must use the next nonce. That's what stops anyone replaying an old
  transaction.

Amounts are in **base units**: 1 TSRQ = 1,000,000,000 units, so `total_supply` above is exactly
1 billion TSRQ, and 5,000 units is a tiny amount. The faucet paid 5,000 plus a **fee** of 10 units.
At the end of each block, fees are split: 30% to the platform, 13% to the developers, and the rest
partly **burned** (so total supply shrinks) and partly paid to validators. Watch `burned` in
`$Q get status`, and see [guide 6](../intermediate/06-token-economics.md).

## Step 7: When a transaction is refused

Try sending more than Alice owns:

```sh
$Q transfer --key alice.json --to <alice-address> --amount 999999999
```

```
error: {"error":"insufficient balance"}
```

Before accepting a transaction, the node **test-runs it** against the current state, including
any of your transactions still waiting to go into a block. If it would fail, you get the reason
straight away and nothing is queued or charged.

A hash back means the transaction passed that test and is queued for the next block. It's
normally included within a second or two. It can still fail if something changes before then
(for example, it's a heartbeat that goes stale while waiting), so for anything important,
**confirm by reading the state** (`get account/...`, `get node/...`).

## Step 8: Stop and clean up

```sh
kill $(jobs -p)                                   # bash: stops the background validators
```
```powershell
Get-Process tessarq | Stop-Process                    # PowerShell
```

Each validator saved its blocks under `testnet/nodeN/data/`. Start them again and they carry on
from where they stopped: each node re-checks every stored block before continuing. To start over,
delete the `testnet` folder.

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `get status` fails with a connection error | The validators aren't running, or haven't finished starting. Check `testnet/node0.log`. |
| `height` stays at 0 | Fewer than 3 of the 4 validators are running. More than 2/3 of the voting power (3 of 4) is needed to finalise a block. |
| `rpc bind 127.0.0.1:8650: ...` in the log | Something else is using the port. Recreate the testnet with `--base-rpc 9650 --base-p2p 27650`. |
| `bad nonce: expected 1, got 0` | You re-sent a transaction that already executed. The CLI reads the current nonce itself, so just run the command again. |

## Next

- [Guide 3: Glossary](03-glossary.md), if any terms were new.
- [Guide 4: The DePIN node lifecycle](../intermediate/04-depin-node-lifecycle.md): enroll a device, keep it alive, and get its work verified and paid.
