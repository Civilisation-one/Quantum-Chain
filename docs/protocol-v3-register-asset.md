# `RegisterAsset` — Protocol v3

`RegisterAsset` creates one bridged-asset definition in Tessarq consensus state. It does **not**
mint a balance and does **not** touch the origin-chain token or vault. Its purpose is to establish
the canonical asset identity, display metadata, supply cap and the approval record required before
`BridgeMint` may create Tessarq-side units.

## Transaction

Rust payload:

```rust
TxPayload::RegisterAsset {
    asset: AssetDefinition,
    approvals: Vec<BridgeApproval>,
}
```

The transaction itself is an ordinary signed Tessarq transaction, so the relay account must have a
valid nonce and enough TSRQ to pay the transaction fee. The relay sender has no special asset
authority: authorization comes from the embedded bridge approvals.

`RegisterAsset` is rejected unless protocol version 3 is active.

## Asset definition

```rust
pub struct AssetDefinition {
    pub origin_chain_id: u64,
    pub origin_contract: Bytes,
    pub symbol: String,
    pub decimals: u8,
    pub supply_cap: u64,
}
```

Rules enforced by consensus:

| Field | Rule |
|---|---|
| `origin_chain_id` | Must be non-zero |
| `origin_contract` | Exactly 20 bytes |
| `symbol` | 1–12 ASCII uppercase letters or digits |
| `decimals` | 0–18 |
| `supply_cap` | Must be non-zero |

`supply_cap` is expressed in the asset's smallest units. For a 6-decimal asset, a cap of
`250_000_000_000` represents 250,000 whole tokens.

## Canonical asset ID

The asset ID is deterministic:

```rust
asset_id = hash_borsh(
    b"tessarq/asset-id/v1",
    &(origin_chain_id, origin_contract_bytes),
)
```

The hash primitive is Tessarq's domain-separated SHA3-256 construction. The symbol, decimals and
supply cap are deliberately **not** part of the identity. Therefore one origin
`(chain_id, contract)` can be registered only once.

Two different origin contracts, even if both claim the same symbol, produce different asset IDs.

## Approval message

Every approval signs the canonical Borsh encoding of:

```text
(chain_id, AssetDefinition)
```

using the signature context:

```text
tessarq/bridge/asset/v1
```

A bridge approval contains:

```rust
pub struct BridgeApproval {
    pub validator: Address,
    pub signature: Signature,
}
```

For the first v3 implementation, approvers are the **current Tessarq validators**. Consensus sums
their validator power and requires the same strict >2/3 quorum used by the validator set.

Validation rejects:

- duplicate validator entries;
- an approval from an address outside the validator set;
- a signature that does not verify for the exact `chain_id + AssetDefinition`;
- total approving power below quorum.

Because the signed message includes the Tessarq chain ID, an approval cannot be replayed onto a
different Tessarq chain. Because it includes the complete asset definition, changing the symbol,
decimals or cap invalidates the signatures.

## State transition

After all validation succeeds:

```text
assets[asset_id] = {
    id: asset_id,
    definition: asset,
    supply: 0
}
```

The new record becomes part of the authenticated state tree. Initial outstanding supply is always
zero. A later `BridgeMint` is required to create bridged balances.

If `asset_id` is already present, the transaction fails with:

```text
asset already registered
```

The transition is atomic: a rejected `RegisterAsset` leaves asset state unchanged.

## Example: bridged USDC definition

Illustrative payload before approvals are attached:

```json
{
  "type": "register_asset",
  "asset": {
    "origin_chain_id": 1,
    "origin_contract": "1111111111111111111111111111111111111111",
    "symbol": "USDC",
    "decimals": 6,
    "supply_cap": 250000000000
  },
  "approvals": [
    {
      "validator": "<tessarq-validator-address>",
      "signature": "<ml-dsa-65-signature>"
    }
  ]
}
```

The contract address above is deliberately illustrative, not a production USDC address. Production
registration must use the exact vault-approved origin token address and must collect a fresh quorum
of signatures over that exact definition.

## Registration sequence

1. Choose and verify the origin chain and token contract.
2. Choose the launch `supply_cap` in smallest units.
3. Build the exact `AssetDefinition`.
4. Compute its deterministic `AssetId`.
5. Each bridge approver signs `(tessarq_chain_id, AssetDefinition)` under
   `tessarq/bridge/asset/v1`.
6. Collect approvals exceeding 2/3 of current validator power.
7. A funded account relays `RegisterAsset`.
8. Read back the registered record and computed asset ID from chain state before any bridge mint.

## Security boundary

`RegisterAsset` proves only that a Tessarq validator quorum approved a definition. It does not prove
that an Ethereum contract is genuine, that a vault is solvent, or that the origin token has any
particular issuer.

Before live USDC registration, operators must independently verify the origin-chain token contract,
vault configuration, supply cap and bridge operational controls. A wrong contract address approved
by quorum becomes the canonical Tessarq asset for that origin pair and cannot simply be
re-registered under the same asset ID.
