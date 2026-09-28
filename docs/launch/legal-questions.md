# Questions for legal counsel before Tessarq's genesis

**Purpose:** a briefing and question list for a lawyer experienced in digital assets. It
describes what the protocol actually does, so counsel can advise. **This document is not legal
advice.** It lists the questions; counsel provides the answers, which depend on jurisdiction.

## Facts counsel will need

- **Token:** TSRQ, native to the Tessarq Layer-1. There's a fixed supply of 1,000,000,000 TSRQ created at genesis and never minted afterwards. Supply only falls, through fee burning, down to a floor of 850M.
- **Genesis allocation:**

  | Bucket | Share |
  |---|---|
  | DePIN rewards pool | 40% |
  | Ecosystem treasury | 15% |
  | 13 developer accounts (10M each; 4-year vesting, 1-year cliff) | 13% |
  | Platform reserve (25% at genesis, rest over 3 years) | 10% |
  | Liquidity and bridge | 10% |
  | Validator bootstrap delegations | 5% |
  | Early DePIN and testnet operators (1-year vesting) | 5% |
  | Delegator insurance fund | 2% |

- **Ongoing fee flows** (per block, enforced by the protocol): 21% to the platform account and 1% to each of 13 developer accounts. The remaining 66% is split between burning and the validators who signed the block, with 3% of validator income going to an insurance fund.
- **DePIN rewards:** operators of physical devices earn TSRQ from the rewards pool when validators accept their evidence of work.
- **The bridge:** wTSRQ is an ERC-20 on Ethereum (currently the Sepolia testnet only), minted 1:1 against TSRQ locked on Tessarq, by a committee.
- **Validators:** the Mainnet Beta has 7–10 identified, independent organisations (permissioned). Staking by the public comes later.
- **Data:** only hashes of device evidence go on-chain. Raw data stays with the operators. Node records include operator addresses.
- **Team:** two developers today, the project owner and an AI coding assistant. The structure of the "platform" and "developer" accounts is still open.

## Questions

### Token classification and distribution
1. How is TSRQ likely to be classified in our target jurisdictions (securities, commodities, payment tokens, utility tokens)? What features drive that?
2. Do the genesis allocations to developer and platform accounts, and their ongoing 21% + 13% fee shares, create securities-law or disclosure obligations?
3. Can TSRQ be distributed to DePIN operators as rewards, and to testnet participants from the 5% bucket, without registration? Are there conditions (KYC, geographic restrictions)?
4. What changes if TSRQ or wTSRQ is later listed on an exchange or used in liquidity pools (the 10% liquidity bucket)?

### Entity and accounts
5. What legal entity (or entities) should hold the platform account, the treasury and the admin keys of the Ethereum contracts? Is a foundation, company or DAO wrapper appropriate?
6. Who should the 13 "developer" accounts legally belong to, given the team is currently one person plus an AI assistant? What are the implications of pre-allocating to future contributors?
7. What are the tax consequences of genesis allocations, vesting, fee income, burns and DePIN rewards, for the entity and for recipients?

### Validators and operators
8. What agreements should the Mainnet Beta validators sign (service levels, liability, sanctions compliance, conduct during incidents)?
9. Do validators or the bridge committee take on money-transmission or custody obligations?

### Bridge and markets
10. Does operating the wTSRQ bridge committee create custody, money-transmission or other licensing obligations?

### Data and consumer protection
11. Do on-chain operator addresses and node records raise data-protection issues (e.g. GDPR), given that on-chain data can't be erased? What should the public audit view redact?
12. What disclaimers and terms are needed for the public testnet, the faucet, the explorer and the Mainnet Beta?

### Timing
13. What must be settled **before** genesis, given that the genesis allocation is permanent once the chain launches?

## Added 2026-09-27: native exchange and bridge

The owner chose a native exchange on Tessarq ([design](../design/native-exchange.md)): an AMM built
into the protocol, trading TSRQ against USDC bridged in from Ethereum by a 3-of-5 committee that
custodies the USDC in a vault contract, and seeded from the protocol's liquidity bucket.

- Does operating (or having developed) the bridge committee make the entity or the members a custodian or money transmitter? Does it matter that the members are named individuals?
- Is an automated market maker built into the chain's protocol treated as operating an exchange, and by whom (the developers, the validators, the liquidity committee)?
- The liquidity committee sets the first price by seeding TSRQ from the protocol's bucket against USDC it deposits. Is that an offer or sale of TSRQ?
- Are there restrictions on bridging USDC specifically (issuer terms, sanctions screening obligations for deposits and withdrawals)?
