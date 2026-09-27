# Contract 1 example: IdentityRegistry

`contracts/src/IdentityRegistry.sol` is a minimal EVM identity anchor for the Civilisation.One three-layer architecture. A wallet calls `register(commitment)`, `update(commitment)`, and `revoke()` for itself. The contract stores a 32-byte opaque commitment, version, and active flag. It does not store a DID, name, private key, location, or MirrorME memory.

## Example flow

1. The member generates a random 32-byte salt locally and keeps the identity document and salt encrypted off-chain.
2. An application constructs an unambiguous, versioned encoding of the document and salt, then hashes it locally to obtain `commitment`. Use a cryptographically secure random salt; do not commit a raw or guessable identifier.
3. From the member wallet, call `register(commitment)`. An update uses a fresh salt and a fresh commitment.
4. Readers call `isActive(wallet, commitment)`. Revocation disables the active anchor, but old chain history remains public.

```sh
cd contracts
forge test --match-contract IdentityRegistryTest
```

**Trust boundary:** this contract proves only that a wallet submitted a commitment. It cannot establish a unique human, verify an off-chain DID, guarantee privacy of the underlying material, recover a lost wallet, or validate DePIN work. Those checks need separate consent, verification and recovery protocols. The registry does not grant governance rights or reward authority. It is an EVM example alongside Tessarq's native ML-DSA identity and node enrollment, not a replacement for those native transactions.

Deployment, salt handling, cross-chain binding, recovery and external security review are required before production use.
