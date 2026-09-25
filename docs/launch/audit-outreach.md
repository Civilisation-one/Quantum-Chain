# Booking the external audit: outreach kit

**Owner action.** Booking needs a person: a signed engagement, payment and repository access.
This page makes it a matter of a few emails. The scope, claims and evidence for the auditors are
in [audit-package.md](audit-package.md).

**Why now:** audit firms are usually booked 4–8 weeks ahead. The Mainnet Beta (target 2026-12-21)
needs the audit finished and the fixes re-checked, so the audit must start by early November.

## 1. Who to ask

Ask 2–3 firms for the Rust chain (part 1) and 1–2 for the contracts (part 2). One firm can do both,
but the best fit for each half is often different. Send requests through each firm's own
website form or its published security-review contact. Don't use addresses from third parties.
Availability and specialities change, so check each firm's recent public reports before choosing.

**Part 1: Rust node, consensus and post-quantum cryptography usage**

| Firm | Why it fits |
|---|---|
| Informal Systems | Built and maintains Tendermint/CometBFT tooling; our engine is Tendermint-style BFT |
| Trail of Bits | Rust, cryptography and blockchain-node audits |
| NCC Group (Cryptography Services) | Cryptographic implementation and protocol review, including post-quantum |
| Zellic | Rust L1 and consensus audits |
| Least Authority | Protocol and cryptography reviews for L1s |
| Sigma Prime | Rust consensus-client engineering (Lighthouse) and audits |

**Part 2: Solidity contracts (D10, wTSRQ, QuantumJobStake)**

| Firm | Why it fits |
|---|---|
| OpenZeppelin | The contracts build on OpenZeppelin libraries |
| ChainSecurity | Solidity audits, formal methods |
| Cantina / Spearbit | Marketplace of independent Solidity reviewers; often has shorter lead times |
| Trail of Bits / Zellic | If one firm should cover both parts |

Ask the Part 1 firms separately whether they can review, or advise on, replacing the unaudited
`ml-dsa` crate (see the audit package).

## 2. The request (copy, fill in the brackets, send)

> **Subject:** Audit request: Tessarq L1 (Rust BFT consensus, post-quantum signatures), start early November 2026
>
> Hello,
>
> We're launching Tessarq, a standalone Layer-1 for decentralised physical infrastructure. It's
> about 4,600 lines of Rust: Tendermint-style BFT consensus, ML-DSA-65 (FIPS 204) signatures on
> every transaction and vote, a sparse Merkle state tree, and a fixed-supply fee/burn model. There
> are also three small Solidity contracts (~400 lines) on Ethereum Sepolia.
>
> We'd like a quote and your earliest start date for [part 1 / part 2 / both]. Our target is to
> start by **early November 2026**, with a fix-review round and permission to publish the final
> report. The attached audit package has the scope, the claims we'd like you to try to break,
> our test evidence and the known limitations. We'll freeze a tagged commit for the review.
>
> Could you tell us: availability, duration, a fixed price or estimate, the team's relevant
> experience (BFT consensus, post-quantum cryptography), and whether the fix review is included?
>
> Thank you,
> [Name], [role], Tessarq
> [email] · [phone, optional]

Attach `audit-package.md` (as a PDF if the firm prefers). If the repository is private, don't
send access until an NDA or engagement is signed; the package contains enough to quote from.

## 3. Comparing quotes

| Question | Why it matters |
|---|---|
| Start date and duration | The start date is the critical path: it decides whether the Beta date holds |
| Who does the work, with what BFT and cryptography experience | Consensus bugs are the ones that matter most here |
| Fixed price or time-and-materials; what a fix review costs | Findings need a re-check before launch (go/no-go gate 1) |
| Is publishing the report allowed | We anchor the published report on Ethereum via D10 |
| What they need from us | Access, a walkthrough call, a frozen commit |

Prefer a slightly later start with the right expertise over an early slot with a generalist team.
If no Rust firm can start before mid-November, **move the Beta date rather than launch unaudited**
(this is the roadmap's standing decision).

## 4. Once one is booked

Tell Claude the start date. Then:

1. **Freeze:** tag the audited commit (`audit-1`); launch-blocking work continues on `main`, and
   anything merged after the tag gets a delta review in the fix round.
2. **Access:** read access to the repository for the named auditors, and a shared channel for
   questions.
3. **Walkthrough:** a 60-minute call on the architecture, the threat model and the two consensus
   bugs fixed on 2026-09-25.
4. **Tracking:** each finding becomes a tracked item; fixes get regression tests and go into
   the fix-review round.
5. **Record:** add the firm, dates and cost to this page, and move ROADMAP-LAUNCH.md's Sprint 0
   "book the audit" item to done.

## Status

| Date | Firm | Part | Status |
|---|---|---|---|
| — | — | — | Not yet requested |
