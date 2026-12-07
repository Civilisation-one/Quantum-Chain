# Changelog

Civ1 has three independent version numbers:

| Version | Where | Current | Changes when |
|---|---|---|---|
| **Software** | `Cargo.toml` (`civ1 --version`) | `0.2.0-dev` | A release is cut (semver). Pre-release builds carry `-dev`; tagged testnet builds use `v0.2.0-testnet.N` (`.github/workflows/release.yml`) |
| **Protocol** | `chain::PROTOCOL_VERSION`; every block header's `protocol_version` | builds implement **1–5** | Consensus rules change. A chain moves up one version at a time, when >2/3 of validator power signals it (`signal-upgrade`), at a height at least `min_upgrade_lead_blocks` ahead. One binary runs every version up to its own, so history replays under the rules of its time |
| **P2P / snapshot** | `handshake::P2P_VERSION`, `state::SNAPSHOT_FORMAT` | P2P **2**, snapshot **4** | The wire format or the on-disk state snapshot changes. Peers on another P2P version are refused at the handshake; a snapshot in another format is ignored and the node replays its block log |

`civ1 --version` prints the software version and the highest protocol version the build
implements, e.g. `civ1 0.2.0-dev (protocol 5)`. `GET /status` reports the chain's current
`protocol_version` and the node's `supported_protocol_version`.

## Software

### 0.2.0-dev (unreleased)

Not yet released: the v0.2.0 gates in [docs/ROADMAP-v0.2.md](docs/ROADMAP-v0.2.md) (staking and
slashing, post-quantum encrypted P2P, a 24-hour soak) are not met. No release tag exists yet.
Testnet-0 runs development builds of this version.

Since 0.1.0, among other things: protocol versioning and scheduled upgrades; protocol versions 2–5
(below); the incremental sparse Merkle state tree and light-client proofs; on-disk state snapshots;
compact block propagation (P2P version 2); authenticated peers; node classes, heartbeats and the
`civ1-agent`; the faucet, the explorer and the deploy kit; the bridge relayer `civ1-bridge`
and `Civ1Vault` on Base; the browser wallet and DEX (`web/dex`, with `crates/civ1-wallet`
compiled to WebAssembly, sharing the CLI's key-file format), cross-origin access to the RPC, and
the protocol accounts in `GET /status`. Details are in the git history.

**Breaking: the rename to CIV1 (2026-11-29) starts a new chain.** Every signing context and hash
domain now begins with `civ1/`, so the same key has a different
address, and no signature, block hash, genesis hash or state root carries over. A build from this
point cannot join a network started by an earlier build (Testnet-0 included) or read its block
log or snapshot. Addresses written down before the rename, including the placeholder recipients
that were in `genesis/economics.placeholder.json` (now removed), no longer belong to their keys.
A key file written by an earlier build holds a good key but names its old address: every command
and the browser wallet refuse it until `civ1 key-upgrade` has corrected the file (the browser
corrects a stored wallet itself, and says so). `civ1 genesis` takes fee recipients by exported
public key and derives their addresses, and refuses bare addresses unless told
`--unverified-recipients`. The crates and binaries are `civ1-*`, the token
is CIV1 in the CLI and RPC (`civ1`, `civ1_for_asset`, `civ1_reserve`), and the snapshot magic is
`CIV1SNAP`. The protocol, P2P and snapshot version numbers are unchanged, because there is no
earlier `civ1` network to tell apart.

**Monitoring (2026-11-30).** Every node serves `GET /metrics` in the Prometheus format, and
`deploy/monitoring/` has alert rules (a stalled chain, a validator that stopped signing, a thin
quorum, lost peers, an upgrade this binary can't follow), tests for those rules, and what to do
when each fires. A node behind a reverse proxy can limit each client separately
(`trust_forwarded_for`), instead of all clients sharing the proxy's address.

**One name everywhere (2026-11-30).** The wrapped token contract is `WrappedCIV1`, symbol
`wCIV1`, and no earlier name of the project is left in the code, tests or docs. No contract is
deployed for CIV1 yet: the Sepolia test deployments made under earlier names are retired
([DEPLOYMENTS.md](docs/DEPLOYMENTS.md)), except the name-neutral D10 registry.

**Faster, with the same results (2026-11-30).** A node used to verify each transaction's signature
four or five times, and to execute each block twice. Signatures that verified are now remembered,
a block's signatures are checked on all cores when the node hasn't seen them, a block validated as
a proposal isn't executed again at commit, and the state tree is updated once per block. A
validator's work for a block of 500 transfers falls from 229–404 ms to 47–153 ms, depending on
state size ([measurements](docs/ROADMAP-LAUNCH.md#measured-feasibility-release-build-this-machine-2026-09-25)).
No rule, encoding, hash or state root changes: it is not a protocol change.

**Launch kit (2026-11-30).** [deploy/LAUNCH.md](deploy/LAUNCH.md) is a whole launch in order, with
the check after each step: servers, keys, genesis, the protocol upgrades, the bridge committee
and vault, the first pool, the contracts, the public services. `deploy/rehearsal.sh` runs all of
it on one machine in about five minutes, and CI runs it on every change. The rehearsal found
that the "validator not signing" alert would have fired on a healthy network (a block is final
at three signatures of four, so one certificate rarely holds all four): the metric is now
`civ1_validator_last_signed_height` and the alert fires on a validator absent from a hundred
blocks.

**Dependencies (2026-11-30).** Twelve dependencies with published advisories are updated, and CI
checks the lockfile against the advisory database every week. A new test pins what a key, a
signature, a transaction hash and a genesis come out as, so that a dependency which changed
any of them (and so started a new chain) cannot be merged unnoticed; it gives the same values
before and after this update.

### 0.1.0 (2026-09-24)

The QMC baseline, imported as-is: post-quantum Tendermint-style BFT with a fixed validator set,
the native DePIN lifecycle and 26 tests.

## Protocol

| Version | Built | Adds | Design |
|---|---|---|---|
| **1** | 2026-09-25 (`e0bbe57`) | The genesis rules: transfers, the DePIN lifecycle, ThinLine records, and `SignalUpgrade` with validator-scheduled upgrades and a clean halt for old binaries | [ARCHITECTURE.md §4.1](docs/ARCHITECTURE.md) |
| **2** | 2026-09-27 (`4e7da49`) | Size-based minimum fee: `max(min_fee, ⌈size × 0.001 CIV1 / 1024⌉)` | [TOKENOMICS.md](docs/TOKENOMICS.md) |
| **3** | 2026-09-28 (`dcd36d6`, `b05e7a5`) | Bridged assets and the committee bridge (`TransferAsset`, `ConfirmDeposit`, `Withdraw`, `PauseAsset`, `VoteBridge`); the fee split moves from 30/13/57 to 21/13/66 at activation | [native-exchange.md §1–2](docs/design/native-exchange.md) |
| **4** | 2026-09-28 (`82a04de`) | Exchange pools with one clearing price per block (`Swap`, `AddLiquidity`, `RemoveLiquidity`; `SeedPool`, `UnseedPool`, `SetPoolLimits` by validator decision) | [native-exchange.md §3–4](docs/design/native-exchange.md), [amm-security.md](docs/design/amm-security.md) |
| **5** | 2026-09-29 (`783ed67`) | FRX: the native router (`RouteSwap`) and factory, pool oracles, `PausePool`, timelocked `VoteFrx` governance, the 137 Civilisation.One countries with their treasuries, and DEX-standard listings | [frx.md](docs/design/frx.md) |

Activation on a chain is separate from the build: each version takes effect only when its
validators schedule it, one version at a time.

## P2P and snapshot formats

| Format | Version | Since |
|---|---|---|
| P2P | 1 | 2026-09-25 (`7e14609`): authenticated handshake with a version check |
| P2P | 2 | 2026-09-25 (`26aaad3`): proposals carry transaction hashes (compact blocks). Version 1 peers are refused |
| Snapshot | 1 | 2026-09-25 (`36484d7`): on-disk state snapshots |
| Snapshot | 2 | 2026-09-25 (`1262a97`): node classes in node records |
| Snapshot | 3 | 2026-09-28 (`dcd36d6`): bridge state. Protocol 4 (`82a04de`) added pools to the body without raising the number, so a snapshot written before it fails to decode and the node replays its log (safe, only slower) |
| Snapshot | 4 | 2026-09-29 (`783ed67`): FRX state |
