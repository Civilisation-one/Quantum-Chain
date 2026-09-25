# DePIN device bring-up: running `tessarq-agent`

How to put a physical device on Tessarq as a DePIN node: its own post-quantum key, an enrolment
the operator approves, and an agent that keeps its lease alive with signed heartbeats. Allow an
hour the first time.

**What you need**
- A Linux device with systemd and network access to a Tessarq RPC endpoint: a Raspberry Pi 4/5,
  a small x86 box or a VM (arm64 or x86_64).
- The operator's own machine, holding the operator key. **The operator key never goes on the
  device**: it controls enrolment and revocation.
- The chain ID and genesis hash (`tessarq get status` on any node).

| File | Purpose |
|---|---|
| `install-agent.sh` | Installs or upgrades the agent (and optionally the `tessarq` CLI) and the systemd unit; creates the `tessarq-agent` user and a locked-down config directory |
| `tessarq-agent.service` | Hardened systemd unit; won't restart after the node is revoked (exit status 4) |
| `agent.example.json` | Agent config template |

## 1. Build and install (device)

Build on the device (slow on a Pi, but simple) or cross-compile for its architecture:

```sh
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
git clone https://github.com/Civilisation-one/Quantum-Chain && cd Quantum-Chain
cargo build --release -p tessarq-node --bins
sudo deploy/agent/install-agent.sh target/release/tessarq-agent target/release/tessarq
```

## 2. Node key (device)

The node key is created on the device and never leaves it. It's encrypted at rest; the password
file is readable only by the `tessarq-agent` user.

```sh
sudo -u tessarq-agent bash -c 'umask 077; head -c 32 /dev/urandom | base64 > /etc/tessarq-agent/node.password'
sudo -u tessarq-agent env TESSARQ_KEY_PASSWORD_FILE=/etc/tessarq-agent/node.password \
     tessarq keygen --encrypt --out /etc/tessarq-agent/node.enc.json     # prints the node address
```

Back up `node.enc.json` and `node.password` separately. If the node key is lost, the node can't be
recovered: revoke it and enrol a new key.

## 3. Enrolment request (device) and submission (operator)

The device signs a request naming the operator, its class and what it offers:

```sh
sudo -u tessarq-agent env TESSARQ_KEY_PASSWORD_FILE=/etc/tessarq-agent/node.password \
     tessarq enroll-request --node-key /etc/tessarq-agent/node.enc.json \
       --operator <operator address> --chain-id <chain id> \
       --resource sensor --capability field-array --class member \
       --out /tmp/enroll-request.json
```

- `--class`: `centre`, `country`, `member` or `observer` (proposed taxonomy, awaiting confirmation).
- `--resource`: `compute`, `storage`, `network`, `sensor` or `research`; the node can only submit work of this class.
- Add `--simulated` for a test device that must never be presented as deployed capacity.

Copy `enroll-request.json` to the operator's machine (it holds no secrets). There:

```sh
tessarq enroll-submit --rpc <rpc> --key operator.enc.json --request enroll-request.json
tessarq transfer --rpc <rpc> --key operator.enc.json --to <node address> --amount 100000
```

`enroll-submit` refuses a request for another operator or chain, or one whose signature doesn't
match (for example an edited class). The transfer funds the **node's own account**, which pays its
heartbeat fees. At the default fee of 10 units every 3 minutes that's ~4,800 units a day; top it
up before it runs out (the agent logs a warning when it can't pay).

## 4. Configure and start the agent (device)

```sh
sudo -u tessarq-agent cp deploy/agent/agent.example.json /etc/tessarq-agent/agent.json
sudo -u tessarq-agent nano /etc/tessarq-agent/agent.json   # rpc endpoints, genesis_hash
sudo systemctl enable --now tessarq-agent
journalctl -u tessarq-agent -f                             # "lease renewed" every renew_every_ms
```

| Field | Notes |
|---|---|
| `node_key_file`, `key_password_file` | Relative to the config file's folder |
| `rpc` | One or more endpoints, tried in order; the agent fails over when one doesn't answer. Use your operator's or a public full node's RPC, never a validator's. |
| `genesis_hash` | Pins the chain: the agent refuses to start against an RPC serving another genesis |
| `lease_ms` / `renew_every_ms` | Default 10-minute lease renewed every 3 minutes, so one lost heartbeat doesn't take the node offline. On-chain heartbeats are for minute-scale liveness; each costs ~5.4 KB of chain capacity. |
| `degraded_flag_file` | If this file exists, heartbeats report `degraded`. Point your device's health check at it. |

Check from anywhere, with only the genesis file:

```sh
tessarq get node/<node address>                                   # public view: status, lease, receipt
tessarq verify-node --genesis genesis.json --node <node address>  # proof against genesis
```

## Operating

| Situation | What happens / what to do |
|---|---|
| Agent restarts, device reboots, crash | It resumes: the next sequence and nonce always come from finalised chain state |
| RPC endpoint down | It tries the next one; if none answer it retries every 10 s. The node goes `offline` once the lease runs out, and back to `active` with the next heartbeat. |
| Node account empty | Heartbeats stop with a "fund it" warning; transfer more from the operator account |
| Device lost, stolen or key exposed | From the operator machine: `tessarq revoke --key operator.enc.json --node <node address>`. The agent exits with status 4 and systemd leaves it stopped. Revocation is final; enrol a new key. |
| Upgrade the agent | `sudo deploy/agent/install-agent.sh <new tessarq-agent> && sudo systemctl restart tessarq-agent` |

**Claims.** An `active` status proves the node key is alive and heartbeating, not that the
hardware delivers any particular capacity: verified capacity comes only from accepted
contributions. Label test devices `--simulated`.
