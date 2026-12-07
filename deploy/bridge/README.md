# Bridge relayer: running `civ1-bridge`

Every bridge committee member runs one relayer, on their own machine, with their own two keys:

- a **CIV1 key**, on the committee named by the validators, which confirms vault deposits;
- an **Ethereum key**, one of the vault's signers on Base, which approves withdrawals.

The relayer reads the vault's `Deposit` events up to Base's *finalized* block and confirms each on
CIV1. It also reads the withdrawals burned on CIV1 and approves each on the vault with
exactly the recorded details. USDC moves once a threshold of members (3 of 5 proposed) has
confirmed or approved the same thing, and no member has to wait for another.

It also **watches**. Every release by the vault must match a withdrawal on CIV1, every minted
deposit must match the vault's event, and the vault must hold at least what is minted on CIV1.
On any mismatch it pauses the vault and the asset (any one member may do both), logs
`BRIDGE ALARM`, and stops acting until it's restarted. Lifting the pauses takes a validator quorum
on CIV1 and a signer threshold on the vault. The backing check assumes one vault per asset:
if the committee ever names a new vault, it will read the new one as short and pause until the
USDC has moved. Design: [native-exchange.md](../../docs/design/native-exchange.md) §2.

| File | Purpose |
|---|---|
| `install-bridge.sh` | Installs or upgrades the binary and the systemd unit; creates the `civ1-bridge` user and a locked-down `/etc/civ1-bridge` |
| `civ1-bridge.service` | Hardened systemd unit; keeps progress in `/var/lib/civ1-bridge` |
| `bridge.example.json` | Relayer config template |

**These are hot keys.** The relayer signs on its own, so its keys live on the machine, encrypted
at rest. A threshold of relayer machines can release everything in the vault, bounded by the
vault's cap and daily limit. For mainnet, the members must be separate people on separate
machines. On Testnet-0, all five can run on our own VMs.

## 1. Install (each member's machine)

`cargo build --release -p civ1-node --bins` produces `target/release/civ1-bridge` next to
the node. Copy it and `deploy/bridge/` to the machine, then:

```sh
sudo ~/civ1/deploy/bridge/install-bridge.sh ~/civ1/target/release/civ1-bridge
```

Step 2 uses the `civ1` CLI. A validator or RPC machine already has it. On a machine that runs
only the relayer, pass it as a second argument and the installer puts it on the `PATH`:

```sh
sudo ~/civ1/deploy/bridge/install-bridge.sh ~/civ1/target/release/civ1-bridge ~/civ1/target/release/civ1
```

## 2. Keys (each member, before the committee is proposed)

Both keys are made on the machine that will use them, as the relayer's user, encrypted with one
password file:

```sh
sudo -u civ1-bridge bash -c 'umask 077; head -c 32 /dev/urandom | base64 > /etc/civ1-bridge/key.password'
sudo -u civ1-bridge env CIV1_KEY_PASSWORD_FILE=/etc/civ1-bridge/key.password \
     civ1 keygen --encrypt --out /etc/civ1-bridge/member.enc.json          # prints the CIV1 address
sudo -u civ1-bridge env CIV1_KEY_PASSWORD_FILE=/etc/civ1-bridge/key.password \
     /opt/civ1/bin/civ1-bridge eth-keygen --out /etc/civ1-bridge/eth.enc.json   # prints the Ethereum address
sudo -u civ1-bridge civ1 export-pubkey --key /etc/civ1-bridge/member.enc.json --out /tmp/member.pub.json
```

Send the coordinator **only** `member.pub.json` and the Ethereum address. Back up
`member.enc.json`, `eth.enc.json` and `key.password`, keeping the password apart from the key files.

Then fund both:

- **CIV1:** a few CIV1 to the member address pays for confirmations (faucet on testnet).
- **Base:** a little ETH to the Ethereum address pays for approvals. Each costs a few cents on
  mainnet. On Base Sepolia, use a faucet.

## 3. On-chain setup (coordinator, once)

Its order matters, and [exchange-rollout-guide.md](../../docs/launch/exchange-rollout-guide.md)
walks through it:

1. Deploy the vault with the members' Ethereum addresses as `SIGNERS`, **in the same order** as
   the CIV1 keys in the committee (`contracts/script/DeployVault.s.sol`). Note the vault address
   and the block it was deployed in.
2. Validators vote a `set_committee` proposal: members' `public_key`s, the same Ethereum addresses
   in the same order, the threshold, `eth_chain_id` (Base Sepolia 84532, Base 8453) and the vault.
3. Validators vote a `list_asset` proposal for USDC (`origin_token` = the USDC address the vault
   holds, `decimals` 6).

A relayer started before this waits quietly: it logs what's missing once and acts as soon as it's there.

## 4. Config and start (each member)

```sh
sudo install -o civ1-bridge -g civ1-bridge -m 0600 ~/civ1/deploy/bridge/bridge.example.json /etc/civ1-bridge/bridge.json
sudo nano /etc/civ1-bridge/bridge.json
sudo systemctl enable --now civ1-bridge
sudo journalctl -u civ1-bridge -n 20 --no-pager    # "bridge relayer started member=… signer=… vault=…"
```

| Setting | Default | Meaning |
|---|---|---|
| `rpc` | `http://127.0.0.1:8650` | A CIV1 node, **preferably your own**: withdrawals are approved as it reports them |
| `genesis_hash` | none | Refuses to start against another chain |
| `eth_rpc` | required | Base JSON-RPC (`https://sepolia.base.org`, `https://mainnet.base.org`, or a provider's). Its chain id must match the committee's |
| `vault` | required | The vault this member serves. The relayer is idle while the committee names another |
| `from_block` | required | The vault's deployment block: where the first event scan starts |
| `eth_head` | `finalized` | Which Base block counts as settled. `finalized` means the L1 batch is final (about 15–30 minutes on Base), which protects against sequencer reorgs. Keep it on mainnet |
| `confirmations` | `0` | Extra blocks to stay behind `eth_head` |
| `log_chunk` | `2000` | Blocks per `eth_getLogs` request; lower it if the endpoint limits ranges |
| `poll_secs` | `15` | Seconds between passes |
| `state_file` | required | Scan progress and deposits not yet minted (`/var/lib/civ1-bridge/state.json`) |
| `max_fee_per_gas_wei` | `5000000000` (5 gwei) | Never pay more per gas on Base; hundreds of times its usual price |
| `pause_on_mismatch` | `true` | Pause both sides on a mismatch. Leave it on |
| `eth_key_password_file` | the CIV1 key's | A separate password for the Ethereum key, if you want one |

## 5. What the log tells you

| Line | Meaning |
|---|---|
| `deposit seen on Base` → `confirmed deposit` → `deposit minted` | A deposit, end to end |
| `approved withdrawal` → `withdrawal released on Base` | A withdrawal, end to end |
| `the vault would refuse the approval (DailyLimitExceeded)` | Waiting for 00:00 UTC; retried automatically |
| `… (SafeERC20FailedOperation)` or `(… blacklisted)` | The recipient is blacklisted by Circle; the USDC stays in the vault (known limit) |
| `confirming deposit N: daily mint limit reached` | Waiting for 00:00 UTC on CIV1's side |
| `needs ETH on Base for gas` | Top up the Ethereum address |
| `… is paused …; holding deposits and withdrawals` | Someone paused; nothing moves until validators resume |
| `BRIDGE ALARM: …` | **The chains disagree.** The relayer paused both sides and stopped. Tell the other members and the validators, and don't restart it until the cause is understood |

## Upgrades

`deploy/gcp-rollout.sh install` upgrades the relayer on every VM where `civ1-bridge` is
enabled. Elsewhere: build, run `install-bridge.sh` with the new binary, then
`sudo systemctl restart civ1-bridge`. The relayer's progress survives restarts.
