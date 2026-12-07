# Launching a CIV1 network: the order of operations

One list, in order, for bringing up a CIV1 network from nothing: servers, keys, genesis, the
protocol upgrades, the bridge, the first pool, the contracts and the public services. Each step
names who does it, where the commands are, and the check that says it worked. Do not start a step
until the check of the one before it passes.

The next network is **Testnet-1**, chain id `civ1-testnet-1`. It is a new chain: the rename to
CIV1 changed every address and hash, so nothing carries over from Testnet-0
([CHANGELOG.md](../CHANGELOG.md)).

**Who.** *Operator*: holds one validator's key, on that validator's server. *Coordinator*:
assembles the genesis and the proposals; holds no validator key by virtue of the role. *Member*:
one of the bridge committee. *Owner*: decides what only the owner can (money, the names in the
genesis, going public). On a testnet one person may be all of them; keep the steps separate
anyway, because on mainnet they are different organisations.

## 0. Rehearse on one machine (anyone, 5 minutes)

```sh
cargo build --release -p civ1-node --bins
deploy/rehearsal.sh
```

It runs this whole document on one machine: four operators with encrypted keys, a genesis from
public keys only, the upgrades to the newest protocol version, a device enrolled and attested, a
bridge committee, a listed asset, a seeded pool, a trade, a validator stopped and restarted, and
the contracts deployed to a local EVM chain.

**Check:** it ends with `REHEARSAL PASSED`. If it does not, stop: fix that first. CI runs it on
every change.

## 1. Decide (owner, before any server exists)

| Decision | Where it lands | Can it change later? |
|---|---|---|
| The validators: who, and each one's voting power | `--validator` in the genesis | No. The set is fixed by genesis until staking exists |
| The 14 fee recipients (platform and 13 developer accounts) | `--economics` in the genesis | No |
| The faucet account (testnets only) | `--faucet` | No |
| `min_upgrade_lead_blocks`: notice before a protocol upgrade | the genesis | No. 600 blocks is about 50 minutes at the example timeouts |
| The bridge committee: members and threshold (3 of 5 proposed) | a validator vote, step 7 | Yes, by validator vote |
| The vault's cap and daily limit; the asset's supply cap and daily mint limit | the vault deployment and the listing, step 7 | Listing: yes, by vote. Vault: by its signers |
| The first pool's starting price and size cap | a validator vote, step 8 | Limits: yes. The seeded price is then set by trading |

For a testnet, `--generate-recipients` makes throwaway recipient keys and that is fine. For any
network whose tokens are meant to matter, every recipient exports the public half of a key they
hold, and the coordinator never sees a secret ([README.md](README.md) step 4).

## 2. Servers and the private mesh (each operator)

[README.md](README.md) steps 0–2, or [gcp.md](gcp.md) / [digitalocean.md](digitalocean.md) for
those clouds. Install the release binary, not a local build, once releases exist: every validator
must run the same code.

**Check, on each server:** `civ1 --version` prints the same version and protocol number
everywhere; every server pings every other mesh address; `timedatectl` shows the clock
synchronised.

## 3. Validator keys (each operator, on their own server)

[README.md](README.md) step 3. The key is made on the server that will use it, encrypted at rest,
and only `validator-N.pub.json` leaves the machine.

**Check:** the operator has two separate backups (key file, password). The coordinator has four
`.pub.json` files and no secret.

## 4. Genesis (coordinator), then start (each operator)

[README.md](README.md) steps 4–6. The coordinator sends `genesis.json` to every operator and the
genesis hash over a different channel.

**Check, on each server:** `civ1 get status` shows the announced `genesis_hash`, the operator's
own address as `validator`, a rising `height` and `peers` = 3. Then, from one node:

```sh
curl -s http://127.0.0.1:8650/metrics | grep '^civ1_validator_last_signed_height'
```

Every validator has a line with a recent height. A validator whose line stays at 0 is not
signing: fix it before going on.

## 5. Monitoring, before anything is public (coordinator)

[monitoring/README.md](monitoring/README.md). Prometheus on one machine inside the mesh, the
alert rules, and at least one route in Alertmanager that reaches a person.

**Check:** stop one validator for five minutes. `Civ1NodeDown` reaches the person on call. Start it
again; the alert clears and the validator's last-signed height catches up.

## 6. Protocol upgrades, one version at a time (operators)

A new chain starts at protocol 1. Each later version is switched on by the validators:

```sh
civ1 get status          # height now; supported_protocol_version on every validator
sudo -u civ1 env CIV1_KEY_PASSWORD_FILE=/etc/civ1/key.password \
     civ1 signal-upgrade --key /etc/civ1/key.enc.json --version 2 --height <now + lead + margin>
```

Every operator signals the same version and height. It is scheduled once more than 2/3 of the
voting power has signalled, and takes effect at that height. Then version 3, then 4, then 5.

| Version | Switches on |
|---|---|
| 2 | Size-based minimum fee |
| 3 | Bridged assets and the bridge committee |
| 4 | Exchange pools |
| 5 | The FRX router, pool oracles, the country registry |

**Check after each:** `civ1 get status` shows the new `protocol_version` on every validator.
Never signal a version until every validator's `supported_protocol_version` is at least that
version: a validator that cannot follow halts at the height (cleanly, exit status 3) and the
chain needs more than 2/3 of the power to keep going.

## 7. The bridge: committee, vault, listing, relayers

Needs protocol 3. The order matters, because each part names the one before it.

1. **Members make their keys** (each member, on their own machine):
   [bridge/README.md](bridge/README.md) steps 1–2. Each sends the coordinator `member.pub.json`
   and an Ethereum address, and funds both addresses.
2. **Deploy the vault** (whoever holds the deployer key; the owner pays the gas):
   ```sh
   cd contracts
   SIGNERS=<the members' Ethereum addresses, in committee order> THRESHOLD=3 \
   VAULT_CAP=<...> DAILY_LIMIT=<...> \
     forge script script/DeployVault.s.sol --rpc-url https://sepolia.base.org --broadcast \
     --account <keystore name> --sender <deployer address>
   ```
   On Base Sepolia (84532) and Base (8453) the script knows Circle's USDC address; elsewhere set
   `USDC`. Record the vault address and its deployment block in
   [docs/DEPLOYMENTS.md](../docs/DEPLOYMENTS.md).
3. **Validators name the committee** (coordinator writes `committee.json`; each operator votes):
   ```json
   {"nonce": 0, "action": {"type": "set_committee", "committee": {
     "members": ["<member 1 public key>", "..."],
     "eth_signers": ["0x<member 1 Ethereum address>", "..."],
     "threshold": 3, "eth_chain_id": 84532, "vault": "0x<vault>"}}}
   ```
   ```sh
   sudo -u civ1 env CIV1_KEY_PASSWORD_FILE=/etc/civ1/key.password \
        civ1 vote-bridge --key /etc/civ1/key.enc.json --proposal committee.json
   ```
   The members and the signers are in the **same order** as `SIGNERS` at the vault.
4. **Validators list the asset** (same vote, `listing.json`):
   ```json
   {"nonce": 0, "action": {"type": "list_asset", "symbol": "USDC", "decimals": 6,
     "origin_token": "0x<the USDC the vault holds>",
     "supply_cap": <base units>, "daily_limit": <base units>}}
   ```
5. **Members start their relayers:** [bridge/README.md](bridge/README.md) step 4.

**Check:** `civ1 get bridge` shows the committee and the vault; `civ1 get assets` shows USDC. Then
a deposit end to end: approve the vault, call `deposit(amount, 0x<CIV1 address>)`, and after
the deposit's block is finalised on Base (15–30 minutes) `civ1 get asset/<id>/balance/<address>`
shows it. Then a withdrawal back. Every relayer's log shows both, and no `BRIDGE ALARM`.

## 8. The first pool

Needs protocol 4 (5 for the router). The pool is seeded from the genesis liquidity bucket by
validator vote; nobody's private funds are used.

1. Send the bridged asset that will back the pool to the bucket's address
   (`protocol_accounts.liquidity_bucket` in `civ1 get status`):
   `civ1 asset-transfer --asset <id> --to <bucket> --amount <base units>`.
2. Each operator votes the same `seed.json`:
   ```json
   {"nonce": 0, "action": {"type": "seed_pool", "asset": "<id>",
     "civ1": <base units from the bucket>, "asset_amount": <base units>,
     "max_asset_reserve": <the pool's size cap>}}
   ```
   The ratio of the two amounts is the starting price. It is the owner's decision (step 1), and
   after seeding, trading sets the price.

**Check:** `civ1 get pool/<id>` shows both reserves. A small trade each way:
`civ1 route-swap --input civ1 --output <id> --amount-in <...>` and back.

## 9. The other contracts (owner decides whether and where)

`contracts/script/Deploy.s.sol` deploys the D10 message commitment registry, `WrappedCIV1`
(`wCIV1`) and `QuantumJobStake`. They are independent of the chain's own operation: nothing in
steps 2–8 needs them. Nothing is deployed for CIV1 today; the D10 registry from the earlier
Sepolia deployment is name-neutral and can be reused with `D10=<address>`
([docs/DEPLOYMENTS.md](../docs/DEPLOYMENTS.md)).

```sh
cd contracts
ADMIN=<admin address> REWARDS_POOL=<address> \
  forge script script/Deploy.s.sol --rpc-url <rpc> --broadcast --account <keystore name> --sender <deployer>
```

**Check:** the three addresses are printed; `symbol()` of the token reads `wCIV1`; the addresses
and the deployment transaction are recorded in `docs/DEPLOYMENTS.md`. The admin of a deployment
that matters is a multisig, not one key.

## 10. Public services (coordinator, on a fifth machine)

| Service | Guide | Check |
|---|---|---|
| Public RPC node behind Caddy | [README.md](README.md) step 7 | `https://rpc.<name>/status` answers; `/metrics` gives 404 from outside |
| Faucet (testnets) | [faucet/README.md](faucet/README.md) | A claim arrives; a second claim from the same address is refused |
| Downloads page | [downloads/README.md](downloads/README.md) | The package's SHA-256 matches `SHA256SUMS` |
| Browser wallet and DEX | [dex/README.md](dex/README.md) | Create a wallet, claim, swap, add liquidity |
| A DePIN device | [agent/README.md](agent/README.md) | `civ1 get node/<id>` shows `active`; with the agent stopped it turns `degraded`, then `offline`, as its lease runs out |

## 11. Before telling anyone (owner)

- [ ] The rehearsal passes on the release being run, and CI is green on it.
- [ ] Every validator signs (step 4) and every alert has somewhere to go (step 5).
- [ ] The genesis hash is published where people will look for it, with the release's checksums.
- [ ] The words used in public stay inside "What must not be claimed" in
      [CLAUDE.md](../CLAUDE.md): testnet tokens have no value, the software is not audited, and a
      receipt proves validator agreement, not that a physical thing happened.
- [ ] For anything beyond a testnet: the gates in
      [docs/launch/mainnet-readiness.md](../docs/launch/mainnet-readiness.md).

## When something goes wrong

[monitoring/README.md](monitoring/README.md) has what to do for a stalled chain, a node that is
down, a validator that stopped signing, an upgrade a node cannot follow, and a bad release. Two
rules cover most of it: never delete a validator's data directory to "fix" it, and never start a
new genesis under the same chain id.
