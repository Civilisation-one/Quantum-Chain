# 11. Contributing to the core

**Level:** expert · **Needs:** [guide 9](../advanced/09-protocol-internals.md). This guide covers the rules
that keep a replicated state machine correct, and how to test changes to it.

## Codebase map

```
crates/civ1-core/src/          consensus-critical, no I/O
  crypto.rs      ML-DSA keys, signing contexts, domain-separated SHA3, Hash32/Address
  types.rs       Transaction, TxPayload, DePIN payloads, Block, BlockHeader
  state.rs       ChainParams, State, apply_tx and every payload handler, state root
  chain.rs       Chain: mempool, block build/validate/apply, receipt proofs (BlockApp impl)
  consensus.rs   Tendermint engine: pure state machine driven by messages and timeouts
  smt.rs         sparse Merkle tree behind the state root (canonical, persistent, proofs)
  merkle.rs      binary Merkle tree over transaction hashes (tx_root)
  genesis.rs     Genesis document → initial State and ValidatorSet
  recogniser.rs  deterministic fixed-point field classifier
  thinline.rs    evidence labels, ExperimentRecord
crates/civ1-core/tests/
  common/mod.rs        Sim: deterministic multi-validator network (delays, loss, crashes, partitions)
  consensus_sim.rs     safety and liveness under faults, and a randomized adversarial sweep
  depin_lifecycle.rs   DePIN flows plus state- and block-level adversarial tests
crates/civ1-node/src/          I/O shell around the core
  node.rs        tokio event loop: P2P framing, timers, sync, drives Engine + Chain
  rpc.rs         axum JSON RPC
  store.rs       blocks.log and state.snap: append, snapshot, restore or replay with re-verification
  config.rs      NodeConfig, KeyFile
  main.rs        clap CLI
crates/civ1-node/tests/e2e_testnet.rs   4 real processes over TCP, driven through the CLI
contracts/                    Foundry project (separate toolchain; see guide 7)
```

**Architectural rule:** `civ1-core` never does I/O, never reads the clock and never uses
randomness in consensus paths. Time comes in as parameters (`block_time_ms`, `Chain::now_ms`).
That's what makes the deterministic `Sim` tests possible. Keep it that way.

## The consensus-safety rules

Break any of these and replicas can diverge. That means a chain halt, or worse, a fork.

### Rule 1: Determinism

Every validator must compute bit-identical state from the same block.

- **No floating point** in state transitions. Use integers or fixed-point (see `recogniser.rs`: i128 at a scale of 10⁶).
- **No `HashMap` iteration** in anything that affects state or hashes. Use `BTreeMap` (sorted).
- **No wall clock, no randomness, no environment** inside `State` or `Chain::execute`. Use the block timestamp.
- **Saturating or checked arithmetic** on balances. Pick one deliberately and make every replica take the same branch.
- Derived values (like node `status`) are computed from stored facts at a deterministic time.

Three things in the core save time and must never do more than that. Each is safe for the reason
given, and a change to it has to keep that reason true:

- **Signatures that verified are remembered** (`crypto::memo`). A check is a pure function of four
  byte strings; the memory is keyed by a hash of exactly those four, holds successes only, and
  lives outside `State`. It can't make a signature valid, only spare repeating a check that
  already passed. `tests/sigmemo.rs` replays the same blocks and forgeries with it off, cold and
  warm.
- **A block's signatures are checked on all cores before it is executed** (`crypto::verify_all`).
  The threads decide nothing: they fill the memory, and `execute` then makes every check itself,
  in order. The list of what to check ahead is `State::signature_jobs`; if you change the bytes a
  handler signs, change them there too, or `tests/sigmemo.rs` fails.
- **A block validated as a proposal isn't executed again when it is certified.** `Chain` keeps the
  state that validation produced and uses it only for the same block hash on the same parent
  state root. Within a block, the state tree is updated once, at `finish_block`, not after each
  transaction (`apply_tx_deferred`): the tree depends only on its entries, not on how they got
  there.

### Rule 2: Append, never reorder

Borsh encodes enum variants by **position** and struct fields by **order**. So:

- **New `TxPayload` variants go at the end.** Inserting one in the middle renumbers every later variant: existing signed transactions and block logs decode as the wrong type.
- **Never reorder or rename-and-retype fields** of anything signed or hashed.
- Adding a field to a state struct (`NodeRecord`, `ChainParams`, …) changes the state root, so old block logs no longer verify. That's acceptable on a dev chain, but it's a **protocol change** that needs a coordinated upgrade on a live one. Say so in the commit message.

> This isn't hypothetical. A heartbeat change once inserted `Heartbeat` between `RevokeNode` and
> `SubmitContribution`. It compiled cleanly and would have silently broken decoding of existing
> contribution, attestation and experiment transactions. It was caught in review and moved to the end.

### Rule 2b: Gate new behaviour on the protocol version

Once a chain is live, a change to execution rules ships as a **protocol upgrade**
([ARCHITECTURE.md §4.1](../../ARCHITECTURE.md#41-protocol-versions-and-upgrades)): raise
`chain::PROTOCOL_VERSION` to N, and make every new rule conditional on the version in force, so
the same binary replays old blocks under old rules:

```rust
// A new transaction type introduced in version 2:
TxPayload::NewThing { .. } => {
    self.require_protocol(2)?;
    ...
}
// A changed rule:
let cap = if self.protocol_version >= 2 { new_cap } else { self.params.max_reward_per_event };
```

Test both sides: the old rule before activation, the new one after, and a `Sim` run across the
boundary (see `tests/upgrades.rs`). State-layout changes (new fields) still change the state root
of *every* block, so before mainnet they're done by a new genesis; after mainnet they need a
versioned state migration in `begin_block`.

### Rule 3: Validate everything, then mutate

`apply_tx` must be **atomic**: a transaction that returns `Err` leaves `State` exactly as it was.
Every handler performs all checks first, then writes. Tests enforce this with the
`before = s.clone(); …; assert_eq!(s, before)` pattern. Reuse it for every rejection path you add.

### Rule 4: Domain-separate every signature and hash

A new signed message gets its **own** context in `crypto::ctx` (`civ1/<area>/<thing>/v1`). A new
hash gets its own domain string. Include the chain ID in anything a node signs.

### Rule 5: Replay protection for every node-signed message

Pick a mechanism (strictly increasing sequence, unique ID, or both) and test replay, gaps and
cross-chain reuse.

## Checklist: adding a transaction type

The heartbeat feature (commit `7096c22`) is a complete, recent example of every step.

1. **`types.rs`**: add the payload struct (with a `sign()` helper if it's node-signed) and the `TxPayload` variant **at the end**, with a doc comment saying who may send it.
2. **`crypto.rs`**: a new `ctx` constant if anything new is signed.
3. **`state.rs`**: the match arm in `apply_payload` and a handler that validates fully before mutating. New bounds go in `ChainParams` with defaults, not as magic numbers.
4. **State shape**: new fields are initialised everywhere records are created (e.g. `EnrollNode`).
5. **`rpc.rs`**: expose any new state users need to read.
6. **`main.rs`**: a CLI subcommand, following the existing ones (it fetches genesis and the record, then builds and signs).
7. **Tests**, all three layers:
   - state-level: happy path, one assertion per rejection rule, and the atomicity check
   - `Sim`-level, if the feature interacts with multiple validators or blocks
   - `e2e_testnet`, if it has CLI or RPC surface
8. **Protocol version**: on a live chain, gate the new variant with `require_protocol(N)` and ship it as an upgrade (Rule 2b).
9. **Docs**: the tables in `ARCHITECTURE.md` §2–3, the README quickstart, and the relevant guide.

## Testing

```sh
cargo fmt --all --check                                   # rustfmt.toml: max_width 160
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                                    # everything, as CI runs it
cargo test -p civ1-core --test depin_lifecycle heartbeat   # a filtered subset
cargo test -p civ1-node --test e2e_testnet                 # the multi-process test alone
```

CI (`.github/workflows/ci.yml`) runs fmt, clippy and tests on **Ubuntu and Windows**, the browser
wallet and DEX against a real node in headless Chrome, and `forge fmt --check`, `forge build` and
`forge test` for the contracts. The compiler is pinned in `rust-toolchain.toml`.

Measure before and after any change meant to make the chain faster, on the same machine:

```sh
cargo run --release -p civ1-core --example bench -- 100000 500    # accounts, transfers
```

### The `Sim` harness

`tests/common/mod.rs` runs real `Engine` + `Chain` instances over a simulated network in virtual
time, with a seed:

```rust
let mut sim = Sim::new(4, /*seed*/ 17);
sim.start();
sim.submit_all(&some_signed_tx);
assert!(sim.run_until(60_000, |s| s.nodes.iter().all(|n| /* condition */)));
sim.assert_no_fork();                      // one block hash per height on every replica
```

It can inject delays, message loss, crashes (`revive` to bring a node back), partitions and a
Byzantine equivocator. The same seed gives the same run every time, so a failure is exactly
reproducible. `randomized_adversarial_sweep` runs 8 seeds. When you fix a consensus bug, add the
failing seed as a permanent regression test.

Test helpers: `validator_key(i)` and `user_key(i)` give deterministic keys, `genesis(n)` gives an
n-validator genesis with funded users, and `CHAIN_ID`, `GENESIS_TIME`.

### "Flaky" tests are bugs until proven otherwise

The e2e crash-tolerance step ("progress with node3 down") failed about 1 run in 4 for weeks and
was written off as timing noise. It was two consensus bugs hiding each other: a proposer schedule
that kept a crashed validator as proposer for up to `power` consecutive rounds, and a proposal
check that rejected every valid-block re-proposal by a different validator (see ARCHITECTURE.md
§4.2). Both are fixed, with regression tests. Lessons:

- **Read the logs of a failed run before rerunning it.** Here, commit rounds that climbed by one per height pointed straight at the proposer schedule.
- **Turn the symptom into a deterministic `Sim` test that fails first**, then fix.
- **Run the randomized sweep with many seeds after any consensus change:** `SEEDS=$(seq -s, 1 64) cargo test -p civ1-core --test consensus_sim randomized_adversarial_sweep`.
- **Multi-process tests must listen below port 32768.** Above it, on Linux, is the range the system hands out as source ports for outgoing connections (on Windows and macOS, above 49152, where Windows also reserves blocks and binding fails with `os error 10013`). A node that tries to listen on a port some connection happens to hold fails with "address already in use". That was the second flake found here: the e2e tests listened in that range, the validators dial each other every second, and about one CI run in ten a validator or the faucet never came up. It looked like a stalled chain; three validators were finalising the whole time. Use `ports()` in `e2e_testnet.rs`.
- **A test that times out should say what the processes were doing.** `Net::wait` prints the last lines of every node's log, so a process that failed to start is named in the failure instead of being found an hour later.

## Commits

- One logical change per commit, with a message that explains *why*.
- Call out **protocol-breaking** changes (state-root or encoding changes) explicitly.
- Run the full validation above before committing.
