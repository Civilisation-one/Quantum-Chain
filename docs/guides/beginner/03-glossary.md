# 3. Glossary

**Level:** beginner · Come back to this page whenever a term is unfamiliar.

| Term | Meaning in TSRQ |
|---|---|
| **Account** | An address with a `balance` and a `nonce`. It exists as soon as it holds tokens; there's no sign-up. |
| **Address** | A 32-byte identifier (64 hex characters) computed as `SHA3("tessarq/address/v1" ‖ public key)`. Accounts, validators and DePIN nodes all have one. |
| **Attestation** | A validator's vote on a quarantined contribution: a verdict (`accept` / `reject`) plus an evidence label. |
| **BFT** | Byzantine fault tolerance: consensus that stays correct even if some participants lie or crash, as long as they hold less than 1/3 of the voting power. |
| **Block** | A batch of transactions with a header: height, time, previous block hash, state root and more. |
| **Borsh** | The binary encoding Tessarq uses for everything it signs and hashes. It's deterministic: one value always gives the same bytes. |
| **Burn** | Destroying tokens permanently. Tessarq currently burns all transaction fees. |
| **Capability** | A free-text description (1–256 bytes) of what a DePIN node offers, e.g. `field-array` or `gpu`. |
| **Chain ID** | The network's name, e.g. `tessarq-local`. It's included in every signature so a transaction can't be replayed on another network. |
| **Commit certificate** | The set of precommit signatures from validators holding more than 2/3 of the power that makes a block final. |
| **Context string** | A label mixed into every signature (`tessarq/tx/v1`, `tessarq/depin/heartbeat/v1`, …) so a signature made for one purpose can't be reused for another. |
| **Contribution** | A signed claim by a DePIN node that it did some work: which resource, how much, over what time window, and a hash of the evidence. |
| **DePIN** | Decentralised physical infrastructure network: real devices doing work that a blockchain coordinates and pays for. |
| **Enrollment** | Registering a DePIN node on the chain. Both the operator and the node key sign it. |
| **Evidence hash** | A SHA3 fingerprint of the raw evidence file. Only the fingerprint goes on-chain; the data itself stays with the operator. |
| **Evidence label** | How strong the evidence is, from `empirically_supported` down to `rejected`. From the ThinLine methodology. |
| **Faucet** | The pre-funded test account created by `tessarq testnet`. |
| **Fee** | What a transaction costs. At least `min_fee` (10 units by default). |
| **Finality** | The point after which a block can never change. On Tessarq, that's as soon as the block has a commit certificate. |
| **Full node** | A node that follows and verifies the chain but doesn't vote (no validator key). |
| **Genesis** | Block zero, defined by `genesis.json`: validators, initial balances and chain parameters. |
| **Heartbeat** | A signed "I'm alive" message from a DePIN node that renews its **lease**. |
| **Height** | A block's position in the chain: 1, 2, 3… |
| **Lease** | How long a node counts as live after its last heartbeat. When the lease expires, the node shows as `offline`. |
| **Light client** | Software that checks a result (such as a receipt) using only the genesis file and a proof, without running a node. |
| **Mempool** | The queue of transactions waiting to go into a block. Being in the mempool doesn't mean a transaction succeeded. |
| **ML-DSA-65** | The post-quantum signature scheme Tessarq uses (NIST FIPS 204, formerly called Dilithium). |
| **Node status** | A DePIN node's state: `pending` (no heartbeat yet), `active`, `degraded`, `offline` (lease expired) or `revoked`. |
| **Nonce** | The number of transactions an account has sent. Each new transaction must carry exactly this number. |
| **Operator** | The account responsible for a DePIN node. It enrolls and revokes the node. |
| **Quarantine** | The starting state of every contribution: recorded, but not trusted and not paid. |
| **Receipt** | Proof that a contribution was finalised with a given status and label, checkable against genesis alone. |
| **Relayer** | Any funded account that submits a transaction on a node's behalf. The node's own signature inside the payload is what makes it authentic. |
| **Resource class** | The kind of work a node does: `compute`, `storage`, `network`, `sensor` or `research`. |
| **Revocation** | The operator permanently disabling a node. It can't be undone. |
| **Slashing** | Taking part of a misbehaving validator's stake as a penalty. *Planned for v0.2; not in the chain yet.* |
| **State root** | One hash that commits to every account, node, contribution and experiment. It's stored in each block header. |
| **Validator** | A node with voting power that proposes and votes on blocks. |
| **wTSRQ** | Wrapped Tessarq: an ERC-20 token on Ethereum Sepolia, meant to be minted 1:1 against TSRQ locked on the native chain. |
