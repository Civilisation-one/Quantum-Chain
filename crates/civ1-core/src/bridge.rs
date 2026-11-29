//! Bridged assets and the committee bridge (protocol version 3; docs/design/native-exchange.md).
//!
//! Assets other than TSRQ exist on Tessarq only as bridged representations of tokens locked in a
//! vault contract on Ethereum. A committee named by a validator quorum confirms each vault deposit
//! with its own on-chain transaction; the asset is minted once `threshold` members confirm the same
//! deposit. Burning an asset records a withdrawal that the committee releases from the vault.
//! Per-asset supply caps, daily mint and withdrawal limits and a pause bound what a compromised
//! committee or a bug can cost (docs/design/amm-security.md §5–6).

use std::collections::BTreeSet;
use std::fmt;

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

use crate::crypto::{address_of, hash_borsh, hash_parts, Address, Hash32, PublicKey};

/// Mint and withdrawal limits reset on fixed UTC-day boundaries of block time.
pub const DAY_MS: u64 = 24 * 60 * 60 * 1000;
pub const MAX_COMMITTEE: usize = 16;
pub const MAX_SYMBOL_LEN: usize = 12;
pub const MAX_DECIMALS: u8 = 18;

/// A 20-byte Ethereum address, `0x`-prefixed hex in JSON.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, BorshSerialize, BorshDeserialize)]
pub struct EthAddress(pub [u8; 20]);

impl EthAddress {
    pub const ZERO: EthAddress = EthAddress([0; 20]);

    pub fn from_hex(s: &str) -> Result<Self, String> {
        let bytes = hex::decode(s.trim_start_matches("0x")).map_err(|e| e.to_string())?;
        Ok(EthAddress(bytes.try_into().map_err(|_| "expected a 20-byte Ethereum address".to_string())?))
    }
}

impl fmt::Display for EthAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{}", hex::encode(self.0))
    }
}

impl fmt::Debug for EthAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for EthAddress {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for EthAddress {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        EthAddress::from_hex(&<String as Deserialize>::deserialize(d)?).map_err(de::Error::custom)
    }
}

pub type AssetId = Hash32;

/// An asset is identified by where it comes from: the Ethereum chain and token contract.
pub fn asset_id(origin_chain_id: u64, origin_token: &EthAddress) -> AssetId {
    hash_borsh(b"tessarq/asset/v1", &(origin_chain_id, origin_token))
}

/// State key of `owner`'s balance of `asset`.
pub fn balance_key(owner: &Address, asset: &AssetId) -> Hash32 {
    hash_parts(b"tessarq/asset-balance/v1", &[&owner.0, &asset.0])
}

/// State key of a minted deposit. The vault address is part of it, so a redeployed vault (whose
/// deposit ids restart at 0) can never collide with the old one.
pub fn deposit_key(vault: &EthAddress, asset: &AssetId, deposit_id: u64) -> Hash32 {
    hash_borsh(b"tessarq/bridge-deposit/v1", &(vault, asset, deposit_id))
}

/// State key of one committee-confirmed claim about a deposit (members confirming different
/// recipients or amounts for the same deposit end up under different keys, and never mint).
pub fn claim_key(vault: &EthAddress, asset: &AssetId, deposit_id: u64, to: &Address, amount: u64) -> Hash32 {
    hash_borsh(b"tessarq/bridge-claim/v1", &(vault, asset, deposit_id, to, amount))
}

pub fn withdrawal_key(asset: &AssetId, id: u64) -> Hash32 {
    hash_borsh(b"tessarq/bridge-withdrawal/v1", &(asset, id))
}

/// Key of the single committee entry in the state tree.
pub fn committee_key() -> Hash32 {
    hash_parts(b"tessarq/bridge-committee/v1", &[])
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct AssetInfo {
    pub id: AssetId,
    pub symbol: String,
    pub decimals: u8,
    pub origin_chain_id: u64,
    pub origin_token: EthAddress,
    /// Units in existence on Tessarq: minted minus burned. Always equals the sum of all balances
    /// (and, from version 4, pool reserves).
    pub supply: u64,
    /// Minting stops at this supply.
    pub supply_cap: u64,
    /// Most that can be minted, and separately most that can be withdrawn, per UTC day.
    pub daily_limit: u64,
    /// Paused assets can't be minted or withdrawn; transfers between Tessarq accounts continue.
    pub paused: bool,
    pub window_start_ms: u64,
    pub minted_in_window: u64,
    pub withdrawn_in_window: u64,
    pub next_withdrawal_id: u64,
}

impl AssetInfo {
    /// The limit counters as they stand at `now`: a new UTC day starts from zero.
    pub fn window_at(&self, now_ms: u64) -> (u64, u64, u64) {
        let start = now_ms - now_ms % DAY_MS;
        if start == self.window_start_ms {
            (start, self.minted_in_window, self.withdrawn_in_window)
        } else {
            (start, 0, 0)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct AssetBalance {
    pub owner: Address,
    pub asset: AssetId,
    pub amount: u64,
}

/// The bridge committee and the Ethereum side it serves, set by a validator quorum.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct BridgeCommittee {
    /// Members' Tessarq keys, which confirm deposits and may pause.
    pub members: Vec<PublicKey>,
    /// The same members' Ethereum signer addresses, in the same order, which the vault contract
    /// accepts for releasing withdrawals (recorded here so both chains name the same people).
    pub eth_signers: Vec<EthAddress>,
    /// Confirmations needed to mint; a strict majority of members.
    pub threshold: u16,
    pub eth_chain_id: u64,
    pub vault: EthAddress,
}

impl BridgeCommittee {
    pub fn is_member(&self, addr: &Address) -> bool {
        self.members.iter().any(|pk| address_of(pk) == *addr)
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let n = self.members.len();
        if n == 0 || n > MAX_COMMITTEE {
            return Err("committee needs 1 to 16 members");
        }
        if self.eth_signers.len() != n {
            return Err("every member needs exactly one Ethereum signer");
        }
        if (self.threshold as usize) <= n / 2 || self.threshold as usize > n {
            return Err("threshold must be a strict majority of the members");
        }
        let keys: BTreeSet<Address> = self.members.iter().map(address_of).collect();
        let eth: BTreeSet<&EthAddress> = self.eth_signers.iter().collect();
        if keys.len() != n || eth.len() != n || eth.contains(&EthAddress::ZERO) {
            return Err("committee keys and Ethereum signers must be distinct and non-zero");
        }
        if self.vault == EthAddress::ZERO {
            return Err("vault address missing");
        }
        Ok(())
    }
}

/// What a validator quorum can decide about the bridge.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BridgeAction {
    /// Name (or replace) the committee, its threshold and the vault.
    SetCommittee {
        committee: BridgeCommittee,
    },
    /// List a token from the committee's Ethereum chain as a bridged asset.
    ListAsset {
        symbol: String,
        decimals: u8,
        origin_token: EthAddress,
        supply_cap: u64,
        daily_limit: u64,
    },
    SetLimits {
        asset: AssetId,
        supply_cap: u64,
        daily_limit: u64,
    },
    /// Resume a paused asset. (Pausing needs only one committee member; resuming needs validators.)
    Unpause {
        asset: AssetId,
    },
    /// Protocol v4. Move TSRQ and the asset from the liquidity bucket into the asset's pool,
    /// creating the pool if needed (the only way a pool is created). The LP shares belong to the
    /// bucket, so the protocol's liquidity can only ever go back to the bucket.
    /// `max_asset_reserve` sets the pool's size cap when it's created.
    SeedPool {
        asset: AssetId,
        tsrq: u64,
        asset_amount: u64,
        max_asset_reserve: u64,
    },
    /// Protocol v4. Return some of the bucket's LP shares to the bucket.
    UnseedPool {
        asset: AssetId,
        shares: u64,
    },
    /// Protocol v4. A pool's size cap, per-block price-impact bound and hourly outflow limit.
    SetPoolLimits {
        asset: AssetId,
        max_asset_reserve: u64,
        max_net_in_bps: u64,
        outflow_bps_per_hour: u64,
    },
}

/// A bridge decision put to the validators. `nonce` makes otherwise identical proposals distinct,
/// so the same action can be decided again later (e.g. a second unpause).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct BridgeProposal {
    pub action: BridgeAction,
    pub nonce: u64,
}

impl BridgeProposal {
    pub fn id(&self) -> Hash32 {
        hash_borsh(b"tessarq/bridge-proposal/v1", self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct ProposalVotes {
    pub proposal: BridgeProposal,
    pub voters: BTreeSet<Address>,
}

/// Committee members confirming one claim about a vault deposit.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct DepositClaim {
    pub asset: AssetId,
    pub deposit_id: u64,
    pub to: Address,
    pub amount: u64,
    pub confirmed_by: BTreeSet<Address>,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct DepositRecord {
    pub vault: EthAddress,
    pub asset: AssetId,
    pub deposit_id: u64,
    pub to: Address,
    pub amount: u64,
    pub height: u64,
}

/// A burn on Tessarq, waiting for the committee to release it from the vault.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize, Serialize, Deserialize)]
pub struct Withdrawal {
    pub asset: AssetId,
    pub id: u64,
    pub from: Address,
    pub amount: u64,
    pub eth_recipient: EthAddress,
    pub vault: EthAddress,
    pub height: u64,
    pub time_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Keypair;

    fn committee(n: usize, threshold: u16) -> BridgeCommittee {
        BridgeCommittee {
            members: (0..n).map(|i| Keypair::from_seed([i as u8 + 1; 32]).public().clone()).collect(),
            eth_signers: (0..n).map(|i| EthAddress([i as u8 + 1; 20])).collect(),
            threshold,
            eth_chain_id: 11155111,
            vault: EthAddress([0xaa; 20]),
        }
    }

    #[test]
    fn committee_threshold_must_be_a_strict_majority() {
        assert!(committee(5, 3).validate().is_ok());
        assert!(committee(5, 2).validate().is_err());
        assert!(committee(5, 6).validate().is_err());
        assert!(committee(4, 2).validate().is_err());
        assert!(committee(1, 1).validate().is_ok());
        let mut dup = committee(3, 2);
        dup.eth_signers[1] = dup.eth_signers[0];
        assert!(dup.validate().is_err());
    }

    #[test]
    fn limits_reset_at_the_utc_day_boundary() {
        let a = AssetInfo {
            id: Hash32::ZERO,
            symbol: "USDC".into(),
            decimals: 6,
            origin_chain_id: 1,
            origin_token: EthAddress::ZERO,
            supply: 0,
            supply_cap: 10,
            daily_limit: 5,
            paused: false,
            window_start_ms: 3 * DAY_MS,
            minted_in_window: 4,
            withdrawn_in_window: 2,
            next_withdrawal_id: 0,
        };
        assert_eq!(a.window_at(3 * DAY_MS + 5), (3 * DAY_MS, 4, 2));
        assert_eq!(a.window_at(4 * DAY_MS), (4 * DAY_MS, 0, 0));
    }

    #[test]
    fn eth_address_round_trips_as_hex() {
        let a = EthAddress([0xab; 20]);
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(json, format!("\"0x{}\"", "ab".repeat(20)));
        assert_eq!(serde_json::from_str::<EthAddress>(&json).unwrap(), a);
        assert!(EthAddress::from_hex("0x1234").is_err());
    }
}
