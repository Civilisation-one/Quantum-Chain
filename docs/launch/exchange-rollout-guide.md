# Owner's guide: from the fee market to a live exchange on Testnet-0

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
   the bridge and the AMM to the scope.
3. **Send counsel** [legal-questions.md](legal-questions.md), including the new bridge and exchange
   section.
4. **Pick the committee:** 5 people you trust, each able to keep a key safe on their own machine.
   For Testnet-0 they can be you on 5 separate VMs; for mainnet they must be different people.
5. **Answer the open decisions** X1–X6 in the design, plus the developer-seat count and the
   validator emission size.

## The release loop (you, on tessarq-v1)

Use this for every step that says "release".

```sh
# 1. Get the new code (with the repo restored: git pull; otherwise upload tessarq-src.tar.gz
#    through Cloud Shell, copy it to v1, and unpack it over ~/tessarq)
cd ~/tessarq && tar xzf ~/tessarq-src.tar.gz

# 2. Build (about 10 minutes)
. ~/.cargo/env && cargo build --release -p tessarq-node -j 2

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
`sudo journalctl -u tessarq -n 30 --no-pager` to Claude.

## Step 1: size-based fees (protocol 2) — ready now

1. **Release** with `signal 2`.
2. **Test** after the switch: claim from the faucet and send a transfer with the CLI. Both should
   work, and the explorer should show fees of about 0.005 TSRQ.

This also completes mainnet gate A3 (an upgrade rehearsed on real machines).

## Step 2: multiple assets and the bridge on Tessarq (protocol 3)

1. **Committee keys.** Each of the 5 members makes two keys on their own machine and sends Claude
   only the public halves:
   - a Tessarq key: `tessarq keygen --encrypt --out bridge.enc.json`, then `tessarq export-pubkey`;
   - an Ethereum key: a new address from a hardware wallet (or `cast wallet new` for testnet).
2. **Release** with `signal 3`.
3. **Approve the committee on-chain.** Claude writes a `committee.json` proposal with the 5 public
   keys, the 5 Ethereum addresses, the 3-of-5 threshold and the vault address. Each validator
   votes for it:
   ```sh
   sudo -u tessarq env TESSARQ_KEY_PASSWORD_FILE=/etc/tessarq/key.password \
     tessarq vote-bridge --key /etc/tessarq/key.enc.json --proposal committee.json
   ```
   It takes effect when 3 of the 4 validators have voted (`tessarq get bridge` shows it).
4. **List USDC** the same way with a `listing.json` (symbol, token address, supply cap and daily
   limit), then check `tessarq get assets`.

## Step 3: the Ethereum vault (Sepolia first)

1. Put some Sepolia ETH on the deployer (`0x1Cbc…8fB7`).
2. Run the deploy script Claude provides (`forge script …`). It deploys `TessarqVault` with the
   committee's Ethereum addresses and the caps you chose (X6).
3. Record the vault address in `docs/DEPLOYMENTS.md` (Claude does this from the output).

## Step 4: bridge relayers

Each committee member runs `tessarq-bridge` (a daemon like the faucet) with their two keys. It
watches Ethereum and Tessarq and signs deposits and withdrawals. For Testnet-0, run all 5 on your
VMs; Claude provides an install script and guide.

**Test:** deposit test USDC into the Sepolia vault; it should appear on Tessarq within a few
minutes. Withdraw it back.

## Step 5: the exchange (protocol 4)

1. **Release** with `signal 4`.
2. **Seed the first pool.** Send the test USDC to the liquidity bucket's address
   (`tessarq asset-transfer … --to <bucket>`; Claude gives the address), then each validator votes
   for a `seed_pool` proposal naming how much TSRQ from the bucket goes against it and the pool's
   size cap. The ratio sets the starting price (X5).
3. **Test:** `tessarq swap --asset <id> --direction tsrq-for-asset --amount-in …` (it sets
   `min_out` from `GET /pool/<id>/quote` less 0.5%), swap back, then `add-liquidity` and
   `remove-liquidity`.

## Step 6: the web wallet

Claude builds it; it's served by the RPC VM. **Your part:** add its site to Caddy (Claude gives the
block), then use it end to end: create a wallet, get TSRQ from the faucet, deposit test USDC,
swap, withdraw.

## After Testnet-0: the road to mainnet

1. **Testnet-1** with the recruited independent validators, running the mainnet genesis settings
   (fees, emissions, committee, final recipients).
2. Audit findings fixed and re-verified.
3. Two 24-hour soaks and two genesis rehearsals.
4. Go/no-go against the gates in [ROADMAP-LAUNCH.md](../ROADMAP-LAUNCH.md) and
   [mainnet-readiness.md](mainnet-readiness.md).
5. **Mainnet genesis**, then the vault on Ethereum mainnet with low caps, then the first pool.
