# Civilisation.One — 137 Country Registry + DEX Standard

## Registry
`country_registry_137.json` and `country_registry_137.csv` contain 137 unique country records.

Address fields are deliberately `TBD`. They are deployment references, not bank credentials or private keys.

## DEX
`dex_standard_v1.json` defines the protocol-neutral DEX registry interface.

### Core relation
Country → Treasury → DEX → Pool → Oracle → Donation Pool → AI-President QID

### Security baseline
- Multisig administration
- Timelocked upgrades
- Emergency pause
- Reentrancy protection
- Slippage limits
- Oracle manipulation protection
- Contract verification
- Independent audit hash

### Important implementation rule
A country record does not imply that each country needs its own liquidity pool. Country identity and DEX liquidity are separate layers.
