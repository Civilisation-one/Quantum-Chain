# Testnet runbook

How to bring up a multi-machine CIV1 network: 4 validators on 4 Linux servers, connected by a
private WireGuard mesh. Allow a morning for the first run. Later runs take minutes.

This page is the servers, keys, genesis and start. [LAUNCH.md](LAUNCH.md) is the whole launch in
order, with the check after each step: upgrades, the bridge, the first pool, contracts and public
services come after this page. Run `deploy/rehearsal.sh` first: it does all of it on one machine
in five minutes, and if it fails there, it will fail here.

**Roles.** Each server has an **operator**, who holds that validator's key. One person is the
**coordinator**, who assembles the genesis. On a testnet you may be all of them, but keep the
steps separate: they're the rehearsal for Mainnet Beta, where operators are different organisations.

| File | Purpose |
|---|---|
| [`LAUNCH.md`](LAUNCH.md) | The whole launch, in order, with the check after each step |
| `rehearsal.sh` | The whole launch on one machine, start to finish, as a test |
| `install.sh` | Installs or upgrades the binary and the systemd unit; creates the `civ1` user and locked-down directories |
| `civ1.service` | Hardened systemd unit; won't restart after an upgrade halt (exit status 3) |
| `config.example.json` | Node config template |
| `wg0.conf.example` | WireGuard mesh template |
| [`digitalocean.md`](digitalocean.md) | The same network on DigitalOcean droplets from Windows PowerShell: droplets, firewall, build, costs |
| [`agent/`](agent/README.md) | DePIN device bring-up: node key on the device, two-step enrolment, `civ1-agent` as a systemd service |
| [`gcp.md`](gcp.md) | The same network on the Google Cloud free trial: VM creation, build, costs |
| [`monitoring/`](monitoring/README.md) | Prometheus alert rules for `GET /metrics`, and what to do when each alert fires |

## 0. Servers

- 4 × Ubuntu 24.04 LTS (or similar systemd distribution), 4+ vCPU, 16 GB RAM, 200 GB SSD, x86-64. Different providers or regions if possible.
- Firewall: allow SSH from your admin IPs, and **UDP 51820 only from the other three servers**. Nothing else inbound.
- Time sync: `timedatectl` should show `System clock synchronized: yes`. Blocks more than 10 s ahead of a validator's clock are rejected.

## 1. WireGuard mesh (each server)

```sh
sudo apt install -y wireguard
sudo sh -c 'umask 077; wg genkey | tee /etc/wireguard/private.key | wg pubkey > /etc/wireguard/public.key'
```

Give each server a mesh address (10.77.0.1–4) and share **public** keys and public IPs among the
operators. Fill in `/etc/wireguard/wg0.conf` from `wg0.conf.example`, then:

```sh
sudo systemctl enable --now wg-quick@wg0
ping -c 3 10.77.0.2            # each server can reach every other mesh address
```

## 2. Install CIV1 (each server)

Get a Linux x86-64 binary, either the `civ1-linux-x86_64` artifact from the latest green CI run
on `main`, or build it on the server:

```sh
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
git clone https://github.com/Civilisation-one/Quantum-Chain && cd Quantum-Chain
cargo build --release
sudo deploy/install.sh target/release/civ1
```

## 3. Validator key (each operator, on their own server)

The key never leaves the server. It's encrypted at rest; the password file is readable only by
the `civ1` user.

```sh
sudo -u civ1 bash -c 'umask 077; head -c 32 /dev/urandom | base64 > /etc/civ1/key.password'
sudo -u civ1 env CIV1_KEY_PASSWORD_FILE=/etc/civ1/key.password \
     civ1 keygen --encrypt --out /etc/civ1/key.enc.json     # prints the validator address
sudo -u civ1 civ1 export-pubkey --key /etc/civ1/key.enc.json --out /tmp/validator-1.pub.json
```

**Back up** `key.enc.json` and `key.password` **separately** (for example the password in a
password manager and the key file in encrypted storage). Either one alone is useless to a thief.

Send the coordinator `validator-1.pub.json` (public, safe to share), your validator address, and
your mesh IP.

## 4. Genesis (coordinator)

After copying all four `validator-N.pub.json` files into the working directory:

```sh
cd ~/civ1
civ1 keygen --out faucet.json               # testnet faucet; keep this key yourself
civ1 genesis --chain-id civ1-testnet-1 \
  --validator validator-1=validator-1.pub.json \
  --validator validator-2=validator-2.pub.json \
  --validator validator-3=validator-3.pub.json \
  --validator validator-4=validator-4.pub.json \
  --generate-recipients recipients \
  --faucet faucet.json \
  --min-upgrade-lead-blocks 600 \
  --out genesis.json
```

It prints the **genesis hash**. Send `genesis.json` to every operator, and send the hash **over a
different channel**. Each operator checks it after step 5 (`civ1 get status` → `genesis_hash`).
The genesis includes 1,000 CIV1 per validator for fees, and the faucet gets the rest of the
early-operators bucket.

**Fee recipients.** `--generate-recipients recipients` makes fresh keys for the platform account
and the 13 developer accounts and writes them to `recipients/`: that is for testnets, and whoever
holds the directory holds those accounts. A genesis that matters names real recipients instead:
each one runs `civ1 export-pubkey` on their own key, and the coordinator collects the 14 exported
files into one, `{"platform": <file>, "developers": [<13 files>]}`, and passes it as
`--economics`. `civ1 genesis` derives each address from its public key and refuses a file where
they disagree. It refuses bare addresses too, unless told `--unverified-recipients`: an address
alone can't be checked against a key, and a genesis allocation can't be corrected afterwards.

**Keys from before 2026-11-29.** Addresses changed with the rename to CIV1. A key file written by
an earlier build still holds a good key, but names an address that key no longer has, and every
command refuses it. `civ1 key-upgrade --key FILE` corrects the file. Never fund an address
copied from old notes: derive it again with this build.

## 5. Configure and start (each operator)

The `civ1` user can't read your home directory, so copy the files in as root and give them to it:

```sh
cd ~/civ1
sudo install -o civ1 -g civ1 -m 0644 genesis.json /etc/civ1/genesis.json
sudo install -o civ1 -g civ1 -m 0640 deploy/config.example.json /etc/civ1/config.json
sudo -u civ1 nano /etc/civ1/config.json     # name, p2p_listen = your mesh IP, peers = the other three
sudo systemctl enable --now civ1
journalctl -u civ1 -f                         # "finalised height=…" once ≥3 validators are up
```

Peers are written `<validator address>@<mesh IP>:26650`. A node refuses any peer that can't prove
that identity, and with `validators_only` it admits no one outside the validator set.

## 6. Verify

```sh
civ1 get status                  # on each server: same genesis_hash, rising height, peers = 3
ssh -L 8650:127.0.0.1:8650 <server> # then open http://localhost:8650/explorer in your browser
```

Then run the DePIN walkthrough from `docs/guides/intermediate/04-depin-node-lifecycle.md` against
one node (`--rpc http://127.0.0.1:8650` on that server), using the faucet key.

## 7. Optional: a public RPC node

Run a fifth, non-validator node for the public. Give it its own key (step 3), add its address to
every validator's `trusted_peers`, and restart the validators one at a time. Keep its
`rpc_listen` on `127.0.0.1:8650` and put a TLS reverse proxy (Caddy) on the same server in front
of it. The RPC rate-limits per client IP. Behind the proxy, set `"trust_forwarded_for": true` in
this node's `config.json`, or every client shares the proxy's address and one limit; and answer
`/metrics` with 404 in Caddy. Both are in [monitoring/README.md](monitoring/README.md). Never set
`trust_forwarded_for` on a node that clients can reach directly.

To hand out testnet CIV1 from the same server, run the faucet: see [`faucet/README.md`](faucet/README.md).

## Operating

| Task | How |
|---|---|
| **Upgrade the binary (no protocol change)** | `sudo deploy/install.sh <new binary> && sudo systemctl restart civ1`, one server at a time |
| **Protocol upgrade** | Install the new release on every validator first (it keeps running the old rules). Each validator then signals: `civ1 signal-upgrade --key /etc/civ1/key.enc.json --version N --height H` (with `CIV1_KEY_PASSWORD_FILE`). A node still on the old release **stops** at height H with exit status 3, and systemd won't loop it. Install and `systemctl start civ1`. See guide 8. |
| **Logs** | `journalctl -u civ1` (set `RUST_LOG=debug` in the unit for more) |
| **Restart after a crash** | Automatic (`Restart=on-failure`); the node re-verifies its whole block log on start |
| **Move a validator to a new server** | Stop the old one **first** (two running copies of one key would double-sign), copy `key.enc.json`, `key.password` and `/var/lib/civ1/data`, start the new one |
| **Lost key** | The validator's vote is gone until a new genesis. Keep the backups from step 3. |

## Limits to keep in mind

- P2P peers authenticate, but the stream isn't encrypted, which is why the mesh is private (WireGuard).
- The encrypted key protects backups and stolen disks, **not** a compromised running server: the password file sits next to it. HSM or remote-signer support comes later.
- The validator set is fixed by genesis. Adding a validator means a new genesis until staking lands.
