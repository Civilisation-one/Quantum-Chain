# Owner's guide: from the fee market to a live exchange on Testnet-0

> **Record of Testnet-0.** This is how the bridge and exchange were rolled out on Testnet-0, the
> network that ran before the rename to CIV1. The procedure for a new network, in order and with
> the check after each step, is [deploy/LAUNCH.md](../../deploy/LAUNCH.md). The release loop and
> the reasoning below still apply; the addresses, host names and step 0 belong to that network.

What **you** do at each step, in order. Claude builds the code for each step; you roll it out,
supply keys and money, and make the calls only you can make. The design is
[native-exchange.md](../design/native-exchange.md).

Every protocol step ships the same way (**the release loop**, below), so once you've done it for
the fee market, each later step is the same few commands plus that step's extra part.

## Step 0: this week, before any code (you)

These take weeks to come back, so start them now:

1. **Restore the GitHub repository.** `Civilisation-one/Quantum-Chain` returns "not found" for
   your account, so nothing can be pushed or released. Fix the access or tell Claude where the
   code should live. With a working repo, the VMs update with `git pull` instead of archive uploads.
2. **Book the audit** with [audit-outreach.md](audit-outreach.md). Add the bridge vault contract,
   the bridge, the relayer (`civ1-bridge`) and the AMM to the scope.
3. **Send counsel** [legal-questions.md](legal-questions.md), including the new bridge and exchange
   section.
4. **Pick the committee:** 5 people you trust, each able to keep a key safe on their own machine.
   For Testnet-0 they can be you on 5 separate VMs; for mainnet they must be different people.
5. **Answer the open decisions** X1–X6 in the design, plus the developer-seat count and the
   validator emission size.

## The release loop (you, on civ1-v1)

Use this for every step that says "release".

```sh
# 1. Get the new code (with the repo restored: git pull; otherwise upload civ1-src.tar.gz
#    through Cloud Shell, copy it to v1, and unpack it over ~/civ1)
cd ~/civ1 && tar xzf ~/civ1-src.tar.gz

# 2. Build (about 10 minutes)
. ~/.cargo/env && cargo build --release -p civ1-node -j 2

# 3. Install on all 5 VMs, validators one at a time so the chain never stops
deploy/gcp-rollout.sh install

# 4. Check: every VM shows the new supported_protocol_version and a rising height
deploy/gcp-rollout.sh status

# 5. Only if the release adds a protocol version N: schedule the switch
deploy/gcp-rollout.sh signal N

# 6. About 50 minutes later: every VM shows protocol_version N
deploy/gcp-rollout.sh status
```

If `gcloud` complains about scopes, run `gcloud auth login --no-launch-browser` on v1 first. If a
VM doesn't come back after `install`, the script stops and says where to look: paste that VM's
`sudo journalctl -u civ1 -n 30 --no-pager` to Claude.

If the chain has **stopped** (the log says `halting for protocol upgrade`: a version was signalled
before every VM ran a build that implements it), `install` can't work, because it waits for new
blocks after each validator. Build the new code as above, then run
`deploy/gcp-rollout.sh install-halted`: it installs on every VM without waiting, then waits for the
chain to move. `signal` now refuses while any VM's build doesn't support the version.

## Step 1: size-based fees (protocol 2) — ready now

1. **Release** with `signal 2`.
2. **Test** after the switch: claim from the faucet and send a transfer with the CLI. Both should
   work, and the explorer should show fees of about 0.005 CIV1.

This also completes mainnet gate A3 (an upgrade rehearsed on real machines).

## Step 2: committee keys and relayers installed (before protocol 3)

The USDC side lives on **Base** (Base Sepolia for Testnet-0; design decision 2026-09-28). Each
committee member runs the relayer, `civ1-bridge`, with two keys made on its own machine. For
Testnet-0 the 5 members are our 5 VMs (v1–v4 and civ1-rpc), one each.

1. **Install** (part of every release from now on): the release loop's `install` copies
   `civ1-bridge` to every VM. The first time, on each VM:
   ```sh
   sudo ~/civ1/deploy/bridge/install-bridge.sh ~/civ1/target/release/civ1-bridge
   ```
2. **Keys**, on each VM, exactly as in [deploy/bridge/README.md](../../deploy/bridge/README.md) §2:
   a CIV1 member key (`member.enc.json`) and an Ethereum signer key (`eth.enc.json`), both
   encrypted, plus `member.pub.json`. Paste each VM's two printed addresses and its
   `member.pub.json` to Claude, **in VM order** (v1, v2, v3, v4, rpc). That order is the signer
   order on both chains.
3. **Fund them.** Send each member address 10 CIV1 with `civ1 transfer` from a funded account
   (the faucet allows one claim per IP a day). Send each Ethereum address about 0.01 Base Sepolia ETH
   from a Base Sepolia faucet.

## Step 3: the vault on Base Sepolia (Claude, with your ETH)

1. Send about 0.02 Base Sepolia ETH to the deployer (`0x1Cbc…8fB7`, the same key as on Sepolia).
2. Claude deploys `CIV1Vault` with the 5 Ethereum addresses as signers, threshold 3, and the
   caps you chose (X6). It holds Circle's test USDC on Base Sepolia
   (`0x036CbD53842c5426634e7929541eC2318f3dCF7e`):
   ```sh
   cd contracts && SIGNERS=<5 addresses, VM order> THRESHOLD=3 VAULT_CAP=<…> DAILY_LIMIT=<…>      forge script script/DeployVault.s.sol --rpc-url https://sepolia.base.org --broadcast      --account qmc-deployer --password-file ~/.foundry/qmc-deployer.password --sender 0x1Cbc…8fB7
   ```
3. Claude records the vault address and its deployment block in `docs/DEPLOYMENTS.md`.

## Step 4: bridge on CIV1 (protocol 3) and the relayers live

1. **Release** with `signal 3`.
2. **Approve the committee.** Claude writes `committee.json` (the 5 public keys and the 5 Ethereum
   addresses in VM order, threshold 3, `eth_chain_id` 84532, the vault) and `listing.json`
   (USDC, 6 decimals, origin token = Circle's test USDC, supply cap and daily limit). Each
   validator votes for both:
   ```sh
   sudo -u civ1 env CIV1_KEY_PASSWORD_FILE=/etc/civ1/key.password      civ1 vote-bridge --key /etc/civ1/key.enc.json --proposal committee.json
   ```
   Each takes effect when 3 of the 4 validators have voted (`civ1 get bridge`,
   `civ1 get assets`).
3. **Start the relayers.** On each VM, fill in `/etc/civ1-bridge/bridge.json` from
   `deploy/bridge/bridge.example.json`, using `https://sepolia.base.org`, the vault address and
   deployment block, and the genesis hash, then `sudo systemctl enable --now civ1-bridge`. The
   log should show `bridge relayer started` and nothing idle.
4. **Test, end to end.**
   - Get test USDC from Circle's faucet (faucet.circle.com, Base Sepolia).
   - Approve the vault and call `deposit(amount, 0x<your CIV1 address>)` (`cast send`; Claude
     gives the exact commands).
   - The USDC appears on CIV1 once the deposit's Base block is **finalized**, about 15–30
     minutes (`civ1 get asset/<id>/balance/<address>`).
   - Then `civ1 withdraw … --eth-recipient <your address>`: the USDC arrives on Base within a
     minute or two.
   - Every relayer's log shows the deposit and the release, and no `BRIDGE ALARM`.

## Step 5: the exchange (protocol 4)

1. **Release** with `signal 4`.
2. **Seed the first pool.** Send the test USDC to the liquidity bucket's address
   (`civ1 asset-transfer … --to <bucket>`; the address is `protocol_accounts.liquidity_bucket`
   in `civ1 get status`), then each validator votes
   for a `seed_pool` proposal naming how much CIV1 from the bucket goes against it and the pool's
   size cap. The ratio sets the starting price (X5).
3. **Test:** `civ1 swap --asset <id> --direction civ1-for-asset --amount-in …` (it sets
   `min_out` from `GET /pool/<id>/quote` less 0.5%), swap back, then `add-liquidity` and
   `remove-liquidity`.

## Step 6: the web wallet and DEX (built)

The browser app in `web/dex`: wallet, swap through the FRX router, pools and liquidity, bridge
deposit and withdrawal, and the country registry ([deploy/dex/README.md](../../deploy/dex/README.md)).
**Your part:**

1. Once, on v1: install `wasm-bindgen-cli` at the version `web/build.sh` asks for ([deploy/dex/README.md](../../deploy/dex/README.md)).
2. With each release, after `cargo build`: `web/build.sh`.
3. Once, on civ1-rpc: `sudo ~/civ1/deploy/dex/install-dex.sh ~/civ1/web/dex` (after the
   release loop has copied `web/dex` there, or copy it yourself), then add the DEX site to Caddy
   (the block is in the README) and reload Caddy. Later releases update it through
   `gcp-rollout.sh install`.
4. Use it end to end at `https://dex.34-27-178-146.sslip.io`: create a wallet, get CIV1 from the
   faucet, deposit test USDC, swap, add liquidity, withdraw.

## After Testnet-0: the road to mainnet

1. **Testnet-1** with the recruited independent validators, running the mainnet genesis settings
   (fees, emissions, committee, final recipients).
2. Audit findings fixed and re-verified.
3. Two 24-hour soaks and two genesis rehearsals.
4. Go/no-go against the gates in [ROADMAP-LAUNCH.md](../ROADMAP-LAUNCH.md) and
   [mainnet-readiness.md](mainnet-readiness.md).
5. **Mainnet genesis**, then the vault on Base mainnet with low caps, then the first pool.
