# 8. Running a validator network

**Level:** advanced · **Needs:** guides [2](../beginner/02-your-first-local-network.md) and [4](../intermediate/04-depin-node-lifecycle.md)

This guide covers what `tessarq testnet` does for you, how to set up a network across several
machines, and how to keep it healthy.

> **Read first.** Peers **authenticate** (every node proves its ML-DSA identity, and validators
> admit only validators and trusted peers) and there are rate limits, but the P2P stream is **not
> encrypted** after the handshake. Run validators on a private network (a VPN or a WireGuard mesh)
> and never expose ports directly to the internet. See [guide 12](../expert/12-security-and-threat-model.md).

## The node config

```json
{
  "name": "node0",
  "key_file": "key.json",
  "genesis_file": "../genesis.json",
  "data_dir": "data",
  "p2p_listen": "127.0.0.1:26650",
  "rpc_listen": "127.0.0.1:8650",
  "peers": ["8f3c…a1@127.0.0.1:26651", "2b90…77@127.0.0.1:26652", "d41e…0c@127.0.0.1:26653"],
  "timeouts": { "propose_ms": 2000, "prevote_ms": 500, "precommit_ms": 500, "round_delta_ms": 500, "commit_ms": 500 },
  "peer_policy": "validators_only",
  "trusted_peers": []
}
```

| Field | Notes |
|---|---|
| `key_file` | The node's identity key. A key in the validator set makes it a validator; any other key makes it a non-voting full node that verifies everything. Without a key the node can't authenticate, and validators will refuse it. |
| `genesis_file` | Must be byte-identical on every node. The P2P handshake rejects peers with a different genesis hash or chain ID. |
| `data_dir` | Holds `blocks.log` and the state snapshot `state.snap`. Relative paths resolve against the config file's folder. |
| `snapshot_interval_blocks` | Write a state snapshot every this many blocks (default 1000), so restarts re-execute only the blocks after it. `0` turns snapshots off. |
| `blocks_in_memory` | Recent finalised blocks kept in memory (default 1000, roughly 20–50 MB). Older blocks are read from `blocks.log` when an RPC client or a syncing peer asks for them, so memory doesn't grow with the chain's age. |
| `p2p_listen` / `peers` | The node listens on one address and dials every peer, reconnecting if a connection drops. Write peers as `node_id@host:port`: the connection is refused unless the peer proves that identity (a plain `host:port` skips the pin). Listing each peer on every node (a full mesh) is simplest. |
| `peer_policy` | `validators_only` (default): accept only peers that authenticate as a validator or a `trusted_peers` entry. `open`: accept anyone; only for public full nodes, never validators. |
| `trusted_peers` | Addresses of non-validator nodes you run (e.g. RPC full nodes) that validators should admit. |
| `rpc_listen` | Keep this on `127.0.0.1` unless something in front of it (a reverse proxy with auth) protects it. |
| `timeouts` | Consensus step timeouts. Optional; if omitted, the defaults are 3000 / 1000 / 1000 / 500 / 1000 ms. |

## Setting up a multi-machine network

> **Step-by-step runbook:** [deploy/README.md](../../../deploy/README.md) covers servers, the WireGuard
> mesh, install, encrypted keys, the genesis ceremony with `tessarq genesis`, and operations.

`tessarq testnet` is really a genesis-and-config generator. For real machines:

1. **Each validator generates its own key on its own machine**, so private keys never travel:
   ```sh
   tessarq keygen --out key.json        # share only the printed address and the public_key field
   ```
2. **One coordinator builds `genesis.json`.** The easiest way is to run `tessarq testnet` once, then edit the generated `genesis.json`:
   - set `chain_id` to a unique name for your network
   - replace each `validators[].public_key` with the real public keys you collected, and set `power` (equal power is fine to start)
   - set `accounts` (initial balances)
   - review `params` (see [guide 5](../intermediate/05-cli-and-rpc-reference.md#default-chain-parameters))
   - leave `genesis_time_ms` as generated, or set it to any time **in the past**. The first block's timestamp must be later than it. A future value makes early blocks look like they come from the future, and validators refuse them until their clocks catch up.
3. **Distribute `genesis.json`** and have every operator check its hash matches (`sha256sum genesis.json`, or compare `genesis_hash` from `tessarq get status` once running).
4. **Each operator writes a `config.json`** with their real listen addresses and the other validators' peers as `node_id@host:port` (the node IDs are the validator addresses in genesis).
5. **Start the validators.** Blocks are produced once validators with **more than 2/3 of the power** are online and connected.

Delete the throwaway keys that `tessarq testnet` generated. Never use them for a real network.

### Sizing the validator set

With `n` equal-power validators, the network tolerates `f` faulty ones where `n ≥ 3f + 1`:

| Validators | Crashes tolerated while still producing blocks | Byzantine (lying) tolerated |
|---|---|---|
| 1 | 0 | 0 |
| 4 | 1 | 1 |
| 7 | 2 | 2 |
| 10 | 3 | 3 |

**The validator set is fixed in genesis today.** Adding or removing validators means a new
genesis, and so a new chain. Staking and validator rotation are v0.2 work.

## Persistence, restarts and recovery

- Every finalised block and its certificate is appended to `data_dir/blocks.log` and fsynced.
- Every `snapshot_interval_blocks` blocks the node also writes a **state snapshot**, `data_dir/state.snap`, replacing the old one atomically.
- **On start-up, the node resumes from the snapshot** when it matches the log: the blocks must link by hash back to genesis, and the snapshot's state root must equal the one certified in the last block. Only the blocks after the snapshot are re-executed. A missing, corrupt or mismatched snapshot is ignored with a warning (`ignoring state snapshot: ...`), and the node falls back to re-verifying every block: each certificate is checked and each transaction re-executed.
- To force that full re-verification (for example after restoring a data directory from a source you don't fully trust), stop the node, delete `state.snap` and start it again. Full re-verification catches tampering with the log or a mismatched binary before the node rejoins; a snapshot restore checks only the last certificate.
- A half-written last record (from a crash or power cut) is truncated automatically.
- A node that was down catches up with **certified sync**: it asks peers for blocks in batches of 50 and verifies each certificate before applying.
- State is kept in memory. With a snapshot, start-up takes seconds (about 3 s at 1M accounts) plus the blocks since the snapshot. Without one, it grows with chain length.

**Backups:** `blocks.log` is self-verifying, so a copy from any healthy validator can seed a new
node. Copy it without `state.snap`, so the new node re-verifies every block itself. Back up **key files separately and securely**. Losing a validator key means losing its vote
until a new genesis.

**Upgrading the binary.** Releases that change only the CLI, RPC or logging can be rolled out
one node at a time. Releases that change consensus rules go through an **on-chain protocol
upgrade**:

1. The release implementing protocol version N+1 ships. Its `supported_protocol_version` (in `tessarq get status`) is N+1, and it keeps executing version N until the upgrade activates.
2. Operators install it and restart, one validator at a time. Nothing changes on-chain yet.
3. Each validator signals the same plan, far enough ahead (at least `min_upgrade_lead_blocks`):
   ```sh
   tessarq signal-upgrade --key node0/key.json --version 2 --height 250000
   ```
4. At >2/3 of power, `status.scheduled_upgrade` shows the plan on every node.
5. At the activation height the chain switches rules. **A validator still on the old release stops** with `halted for protocol upgrade: block H requires protocol version N+1 ...`. Install the release and start it: it replays its log, syncs, and rejoins.
6. To call off a scheduled upgrade before it activates, >2/3 of power signals `tessarq signal-upgrade --cancel`.

If fewer than 2/3 of validators run the new release at the activation height, the chain **halts
at the boundary** until enough have upgraded: it never forks. Watch `scheduled_upgrade` and
`supported_protocol_version` on every validator in the days before an upgrade.

## Public RPC nodes

Keep validators' RPC on `127.0.0.1`. To serve the public, run separate **full nodes**: give each
its own key (`tessarq keygen`), add its address to every validator's `trusted_peers`, and point
its `peers` at the validators. The RPC limits each client IP to 20 transaction submissions/s
(burst 100) and 200 reads/s (burst 400), answering HTTP 429 beyond that. Put a reverse proxy in
front for TLS.

## Monitoring

| Signal | How to get it | Healthy |
|---|---|---|
| Height is increasing | `tessarq get status` → `height` | Goes up every ~1–3 s |
| Agreement | Compare `block/{h}` → `cert.block_hash` across nodes at the same height | Identical |
| Peers | `status` → `peers` | Equals the number of configured peers |
| Consensus round | `status` → `consensus` (`h=… r=…`) | `r=0` most of the time. A climbing `r` means proposals are failing: check connectivity and clocks. |
| Mempool | `status` → `mempool` | Near 0 when idle |
| Disk | `df -h /var/lib/tessarq` | The block log grows ~20 KB per block even when idle and isn't pruned yet: ~0.4 GB/day at `commit_ms: 4000`, ~1.3 GB/day at 1000. Alert at 80%. |
| Proposal propagation | `status` → `propagation` | `compact_bytes_sent` well below `full_bytes_equivalent` under load; `rebuilt_after_fetch` and `txs_fetched` small next to `rebuilt_locally` (many fetches mean transactions aren't reaching this node before proposals do: check peers) |
| Logs | stderr. Set verbosity with `RUST_LOG=info` (or `debug`). | `finalised height=…` lines |

**Clocks matter.** Blocks whose timestamp runs more than `max_clock_drift_ms` (10 s) ahead of a
validator's clock are refused. Run NTP (or chrony) on every validator.

## Key security

- **Encrypt validator keys.** `tessarq keygen --encrypt` (or `tessarq key-encrypt` for an existing file) stores the seed encrypted with XChaCha20-Poly1305 under an Argon2id-derived key (64 MiB, 3 passes), bound to the public key. The node reads the password from `key_password_file` in its config; the CLI reads `TESSARQ_KEY_PASSWORD_FILE` or `TESSARQ_KEY_PASSWORD`. Passwords must be at least 12 characters.
- Plaintext key files (what `tessarq testnet` writes for local networks) still work, but the node warns at startup. Never use them on a real server.
- **Know what encryption buys you:** it protects backups and stolen disks. It doesn't protect a compromised running server, where the password file sits next to the key. Back up the key file and the password **separately**. HSM or remote-signer support comes later.
- Share only `tessarq export-pubkey` output (public key and address) with the genesis coordinator; the key file never leaves the server.
- Use a separate machine or user account per validator. The [deploy kit](../../../deploy/README.md) sets up a locked-down `tessarq` user and a hardened systemd unit.
- DePIN operators should keep the **operator key** (which controls enroll and revoke) off the device. Only the **node key** needs to live on the hardware.

## Tuning timeouts

Lower timeouts give faster blocks on a fast LAN. Higher ones give stability over slow or lossy
links. Rule of thumb: `propose_ms` should comfortably exceed the time it takes to build a block
and send it to every peer. Proposals travel compact (transaction hashes only; peers rebuild them
from their mempools), but transactions (~5.3 KB each) are still gossiped once to every peer, and
post-quantum signatures are large (a 4-validator commit certificate is ~13 KB), so budget for
bandwidth. All validators should use similar timeouts.
