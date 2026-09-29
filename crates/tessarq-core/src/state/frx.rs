//! Protocol version 5: the FRX router and factory, and the Civilisation.One country registry
//! (`crate::frx`). As everywhere in `State`, each handler finishes every check before its first
//! write; governance actions are checked when voted on and again when their timelock ends.

use super::*;
use crate::amm::{self, AddLiquidityQuote, RemoveLiquidityQuote, SwapDirection};
use crate::bridge::AssetId;
use crate::clearing::Order;
use crate::exchange::{self, PendingOrder};
use crate::frx::{self, Country, Decision, FrxAction, FrxPool, FrxProposal, FrxVotes, Queued, Status, Token};

/// A DEX standard listing: one country's liquidity in one pool (CIV1-DEX-STANDARD-1.0, with
/// Tessarq-native values; docs/design/frx.md §5 maps every field).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DexListing {
    pub dex_id: Hash32,
    pub country_id: String,
    pub iso: String,
    pub chain_id: String,
    pub dex_router: Address,
    pub factory: Address,
    pub router_version: u32,
    pub base_asset: String,
    pub quote_asset: AssetId,
    pub pool_address: Hash32,
    pub treasury_address: Address,
    pub donation_pool: Address,
    pub fee_bps: u64,
    pub oracle: String,
    pub chain_status: Status,
    pub audit_hash: Option<Hash32>,
    pub admin_multisig: String,
    pub upgrade_authority: String,
    pub emergency_pause: String,
    pub version: String,
}

/// A country as a CIV1-COUNTRY-REGISTRY-1.0 record, with its Tessarq accounts in place of the
/// registry's `TBD` placeholders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Civ1CountryRecord {
    pub country_index: String,
    pub country: String,
    pub iso_alpha2: String,
    pub bank_account_address: Address,
    pub pools_address: Address,
    pub ai_president_qid: Option<Address>,
    pub donation_pool_address: Address,
    pub status: Status,
    pub version: u32,
}

/// One pool a route trades through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuoteLeg {
    pub asset: AssetId,
    pub direction: SwapDirection,
    pub amount_in: u64,
    pub amount_out: u64,
}

/// What a route would get if each leg were the only order in its pool's block. Orders sharing a
/// block share its price, so the fill can differ: set `min_out` a little below `amount_out`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteQuote {
    pub legs: Vec<QuoteLeg>,
    pub amount_out: u64,
    /// Blocks until the route has filled: one per leg.
    pub blocks: u64,
}

impl Country {
    pub fn civ1_record(&self) -> Civ1CountryRecord {
        Civ1CountryRecord {
            country_index: format!("{:03}", self.index),
            country: self.name.clone(),
            iso_alpha2: self.iso.clone(),
            bank_account_address: self.treasury,
            pools_address: self.liquidity,
            ai_president_qid: self.ai_president,
            donation_pool_address: self.donation_pool,
            status: self.status,
            version: self.version,
        }
    }
}

impl State {
    pub fn country(&self, index: u16) -> Option<&Country> {
        self.countries.get(&frx::country_key(index))
    }

    pub fn country_by_iso(&self, iso: &str) -> Option<&Country> {
        self.countries.values().find(|c| c.iso.eq_ignore_ascii_case(iso))
    }

    /// Tokens sent to these accounts could never leave, so transfers to them are refused.
    pub(super) fn check_recipient(&self, to: &Address) -> Result<(), TxError> {
        if *to == exchange::vault() && self.protocol_version >= 4 {
            return Err(Rejected("the exchange vault only receives tokens through pool transactions"));
        }
        if self.protocol_version >= frx::PROTOCOL {
            if *to == frx::router() || *to == frx::factory() {
                return Err(Rejected("the FRX router and factory hold nothing"));
            }
            if self.countries.values().any(|c| c.liquidity == *to) {
                return Err(Rejected("a country's liquidity account only receives LP shares"));
            }
        }
        Ok(())
    }

    /// From v5 a pool trades and takes deposits only while its factory record is open.
    pub(super) fn frx_open(&self, asset: &AssetId) -> Result<(), TxError> {
        if self.protocol_version < frx::PROTOCOL {
            return Ok(());
        }
        match self.frx_pools.get(asset) {
            Some(p) if p.status.is_open() => Ok(()),
            Some(_) => Err(Rejected("pool is paused or deprecated")),
            None => Err(Rejected("pool is not registered with the factory")),
        }
    }

    /// Protocol v5 activation: register every existing pool with the factory, and the 137
    /// Civilisation.One countries.
    pub(super) fn migrate_to_frx(&mut self, height: u64) {
        let assets: Vec<AssetId> = self.pools.keys().copied().collect();
        for asset in assets {
            self.frx_pools.insert(asset, FrxPool::new(asset, height, self.last_time_ms));
        }
        for (index, iso, name) in frx::civ1_registry() {
            self.countries.insert(frx::country_key(index), Country::new(index, iso, name, height));
        }
    }

    /// The factory: register a pool the moment it's created (v5 and later).
    pub(super) fn factory_register(&mut self, asset: &AssetId, height: u64) {
        if self.protocol_version >= frx::PROTOCOL && !self.frx_pools.contains_key(asset) {
            self.frx_pools.insert(*asset, FrxPool::new(*asset, height, self.last_time_ms));
        }
    }

    /// Start of `finish_block`: every pool's oracle accumulates the price it held since its last
    /// update (the block's LP changes keep the ratio, so this is the price before the block's trade).
    pub(super) fn frx_accumulate(&mut self, now: u64) {
        if self.protocol_version < frx::PROTOCOL {
            return;
        }
        let assets: Vec<AssetId> = self.frx_pools.keys().copied().collect();
        for asset in assets {
            let (Some(pool), Some(p)) = (self.pools.get(&asset), self.frx_pools.get(&asset)) else { continue };
            if p.oracle.time_ms < now {
                let reserves = pool.reserves();
                self.frx_pools.get_mut(&asset).unwrap().accumulate(reserves, now);
            }
        }
    }

    /// End of `finish_block` (amm-security.md L6): if the vault ever holds less than it owes, the
    /// pools concerned pause themselves. Exits stay open. This can't happen while the code is
    /// correct; it stops a bug from compounding.
    pub(super) fn frx_guard(&mut self) {
        if self.protocol_version < frx::PROTOCOL {
            return;
        }
        let vault = exchange::vault();
        let owed_tsrq = self.pools.values().map(|p| p.tsrq_reserve as u128).sum::<u128>() + self.route_legs.values().map(|l| l.tsrq_in as u128).sum::<u128>();
        let tsrq_short = (self.account(&vault).balance as u128) < owed_tsrq;
        let short: Vec<AssetId> =
            self.pools.values().filter(|p| tsrq_short || self.asset_balance(&vault, &p.asset) < p.asset_reserve).map(|p| p.asset).collect();
        for asset in short {
            if self.frx_pools.get(&asset).is_some_and(|p| p.status.is_open()) {
                let p = self.frx_pools.get_mut(&asset).unwrap();
                p.status = Status::Paused;
                p.version += 1;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_swap(
        &mut self,
        sender: Address,
        spendable: u64,
        input: Token,
        output: Token,
        amount_in: u64,
        min_out: u64,
        expires_at_height: u64,
        height: u64,
    ) -> Result<(), TxError> {
        self.require_protocol(frx::PROTOCOL)?;
        match (input, output) {
            (Token::Tsrq, Token::Asset(b)) => self.swap(sender, spendable, &b, SwapDirection::TsrqForAsset, amount_in, min_out, expires_at_height, height),
            (Token::Asset(a), Token::Tsrq) => self.swap(sender, spendable, &a, SwapDirection::AssetForTsrq, amount_in, min_out, expires_at_height, height),
            (Token::Asset(a), Token::Asset(b)) if a != b => {
                self.open_pool(&a)?;
                self.open_pool(&b)?;
                if amount_in == 0 {
                    return Err(Rejected("zero swap"));
                }
                if height > expires_at_height {
                    return Err(Rejected("swap order expired"));
                }
                if self.asset_balance(&sender, &a) < amount_in {
                    return Err(TxError::Balance);
                }
                self.move_asset(sender, exchange::vault(), a, amount_in);
                // The first leg only needs to buy something: the route's minimum applies to the
                // second, and a first leg over its pool's bounds is refunded in full.
                let order = Order { owner: sender, direction: SwapDirection::AssetForTsrq, amount_in, min_out: 0 };
                self.pending_orders.push(PendingOrder { asset: a, order, then: Some((b, min_out)) });
                Ok(())
            }
            _ => Err(Rejected("a route needs two different tokens")),
        }
    }

    pub(super) fn pause_pool(&mut self, sender: Address, asset: &AssetId) -> Result<(), TxError> {
        self.require_protocol(frx::PROTOCOL)?;
        let guard = self.validators.get(&sender).is_some() || self.committee().is_some_and(|c| c.is_member(&sender));
        if !guard {
            return Err(Rejected("only validators and bridge committee members may pause a pool"));
        }
        let p = self.frx_pools.get(asset).ok_or(Rejected("no such pool"))?;
        if !p.status.is_open() {
            return Err(Rejected("pool is already paused or deprecated"));
        }
        let p = self.frx_pools.get_mut(asset).unwrap();
        p.status = Status::Paused;
        p.version += 1;
        Ok(())
    }

    pub(super) fn vote_frx(&mut self, sender: Address, proposal: &FrxProposal, height: u64) -> Result<(), TxError> {
        self.require_protocol(frx::PROTOCOL)?;
        if self.validators.get(&sender).is_none() {
            return Err(Rejected("only validators vote on FRX proposals"));
        }
        let id = proposal.id();
        if self.frx_decided.contains_key(&id) {
            return Err(Rejected("proposal already decided"));
        }
        self.check_frx_action(&proposal.action)?;
        let mut voters = self.frx_proposals.get(&id).map(|v| v.voters.clone()).unwrap_or_default();
        if !voters.insert(sender) {
            return Err(Rejected("validator already voted for this proposal"));
        }
        let support: u64 = voters.iter().map(|v| self.validators.power_of(v)).sum();
        if support < self.validators.quorum() {
            self.frx_proposals.insert(id, FrxVotes { proposal: proposal.clone(), voters });
            return Ok(());
        }
        self.frx_proposals.remove(&id);
        match proposal.action.delay() {
            0 => {
                self.execute_frx_action(&proposal.action, height);
                self.frx_decided.insert(id, Decision::Executed { decided_height: height, height });
            }
            delay => {
                let execute_at = height.saturating_add(delay);
                self.frx_queue.insert(id, Queued { proposal: proposal.clone(), decided_height: height, execute_at });
                self.frx_decided.insert(id, Decision::Queued { decided_height: height, execute_at });
            }
        }
        Ok(())
    }

    /// Start of block: carry out every decision whose timelock has ended, in proposal-id order. An
    /// action that no longer applies is recorded as failed and changes nothing.
    pub(super) fn run_frx_queue(&mut self, height: u64) {
        let due: Vec<Hash32> = self.frx_queue.iter().filter(|(_, q)| q.execute_at <= height).map(|(id, _)| *id).collect();
        for id in due {
            let q = self.frx_queue.remove(&id).expect("listed");
            let decision = match self.check_frx_action(&q.proposal.action) {
                Ok(()) => {
                    self.execute_frx_action(&q.proposal.action, height);
                    Decision::Executed { decided_height: q.decided_height, height }
                }
                Err(e) => Decision::Failed { decided_height: q.decided_height, height, reason: e.to_string() },
            };
            self.frx_decided.insert(id, decision);
        }
    }

    fn country_checked(&self, index: u16) -> Result<&Country, TxError> {
        self.country(index).ok_or(Rejected("no such country"))
    }

    fn frx_pool_checked(&self, asset: &AssetId) -> Result<&FrxPool, TxError> {
        self.frx_pools.get(asset).ok_or(Rejected("no such pool"))
    }

    fn treasury_provide_plan(&self, country: u16, asset: &AssetId, tsrq: u64, asset_amount: u64) -> Result<AddLiquidityQuote, TxError> {
        let c = self.country_checked(country)?;
        if !c.status.is_open() {
            return Err(Rejected("country is paused or deprecated"));
        }
        let pool = self.open_pool(asset)?;
        let q = amm::add_liquidity(pool.reserves(), pool.total_shares, tsrq, asset_amount, 0).map_err(|_| Rejected("the pool can't take that deposit"))?;
        if self.account(&c.treasury).balance < q.tsrq_used || self.asset_balance(&c.treasury, asset) < q.asset_used {
            return Err(Rejected("the country treasury doesn't hold that much"));
        }
        if q.new_reserves.asset > pool.max_asset_reserve {
            return Err(Rejected("pool is at its size cap"));
        }
        self.lp_shares(&c.liquidity, asset).checked_add(q.shares_minted).ok_or(Rejected("amount too large"))?;
        Ok(q)
    }

    fn treasury_withdraw_plan(&self, country: u16, asset: &AssetId, shares: u64) -> Result<RemoveLiquidityQuote, TxError> {
        let c = self.country_checked(country)?;
        let pool = self.pools.get(asset).ok_or(Rejected("no such pool"))?;
        if shares > self.lp_shares(&c.liquidity, asset) {
            return Err(Rejected("the country's liquidity account doesn't hold that many shares"));
        }
        amm::remove_liquidity(pool.reserves(), pool.total_shares, shares, 0, 0).map_err(|_| Rejected("invalid share amount"))
    }

    /// Everything that could make an FRX action fail, checked against the current state.
    fn check_frx_action(&self, action: &FrxAction) -> Result<(), TxError> {
        match action {
            FrxAction::SetPoolStatus { asset, status } => match self.frx_pool_checked(asset)?.status == *status {
                true => Err(Rejected("pool already has that status")),
                false => Ok(()),
            },
            FrxAction::SetAuditHash { asset, .. } => self.frx_pool_checked(asset).map(|_| ()),
            FrxAction::SetCountryStatus { country, status } => match self.country_checked(*country)?.status == *status {
                true => Err(Rejected("country already has that status")),
                false => Ok(()),
            },
            FrxAction::SetAiPresident { country, .. } => self.country_checked(*country).map(|_| ()),
            FrxAction::TreasuryProvide { country, asset, tsrq, asset_amount } => self.treasury_provide_plan(*country, asset, *tsrq, *asset_amount).map(|_| ()),
            FrxAction::TreasuryWithdraw { country, asset, shares } => self.treasury_withdraw_plan(*country, asset, *shares).map(|_| ()),
            FrxAction::Cancel { proposal } => match self.frx_queue.contains_key(proposal) {
                true => Ok(()),
                false => Err(Rejected("no queued proposal with that id")),
            },
        }
    }

    /// Apply an action that `check_frx_action` has just accepted; can't fail.
    fn execute_frx_action(&mut self, action: &FrxAction, height: u64) {
        match action {
            FrxAction::SetPoolStatus { asset, status } => {
                let p = self.frx_pools.get_mut(asset).expect("checked");
                p.status = *status;
                p.version += 1;
            }
            FrxAction::SetAuditHash { asset, audit_hash } => {
                let p = self.frx_pools.get_mut(asset).expect("checked");
                p.audit_hash = *audit_hash;
                p.version += 1;
            }
            FrxAction::SetCountryStatus { country, status } => {
                let c = self.countries.get_mut(&frx::country_key(*country)).expect("checked");
                (c.status, c.version, c.updated_height) = (*status, c.version + 1, height);
            }
            FrxAction::SetAiPresident { country, qid } => {
                let c = self.countries.get_mut(&frx::country_key(*country)).expect("checked");
                (c.ai_president, c.version, c.updated_height) = (*qid, c.version + 1, height);
            }
            FrxAction::TreasuryProvide { country, asset, tsrq, asset_amount } => {
                let q = self.treasury_provide_plan(*country, asset, *tsrq, *asset_amount).expect("checked");
                let (treasury, liquidity) = self.country(*country).map(|c| (c.treasury, c.liquidity)).expect("checked");
                self.move_tsrq(treasury, exchange::vault(), q.tsrq_used);
                self.move_asset(treasury, exchange::vault(), *asset, q.asset_used);
                let p = self.pools.get_mut(asset).expect("checked");
                (p.tsrq_reserve, p.asset_reserve, p.total_shares) = (q.new_reserves.tsrq, q.new_reserves.asset, q.new_total_shares);
                let held = self.lp_shares(&liquidity, asset);
                self.set_lp_shares(liquidity, *asset, held + q.shares_minted);
            }
            FrxAction::TreasuryWithdraw { country, asset, shares } => {
                let q = self.treasury_withdraw_plan(*country, asset, *shares).expect("checked");
                let (treasury, liquidity) = self.country(*country).map(|c| (c.treasury, c.liquidity)).expect("checked");
                self.move_tsrq(exchange::vault(), treasury, q.tsrq_out);
                self.move_asset(exchange::vault(), treasury, *asset, q.asset_out);
                let p = self.pools.get_mut(asset).expect("checked");
                (p.tsrq_reserve, p.asset_reserve, p.total_shares) = (q.new_reserves.tsrq, q.new_reserves.asset, q.new_total_shares);
                let held = self.lp_shares(&liquidity, asset);
                self.set_lp_shares(liquidity, *asset, held - shares);
            }
            FrxAction::Cancel { proposal } => {
                let q = self.frx_queue.remove(proposal).expect("checked");
                self.frx_decided.insert(*proposal, Decision::Cancelled { decided_height: q.decided_height, height });
            }
        }
    }

    /// Quote a route at the pools' current reserves (the router's `RouteSwap`).
    pub fn route_quote(&self, input: Token, output: Token, amount_in: u64) -> Result<RouteQuote, String> {
        let hops = match (input, output) {
            (Token::Tsrq, Token::Asset(b)) => vec![(b, SwapDirection::TsrqForAsset)],
            (Token::Asset(a), Token::Tsrq) => vec![(a, SwapDirection::AssetForTsrq)],
            (Token::Asset(a), Token::Asset(b)) if a != b => vec![(a, SwapDirection::AssetForTsrq), (b, SwapDirection::TsrqForAsset)],
            _ => return Err("a route needs two different tokens".into()),
        };
        let mut legs = Vec::new();
        let mut amount = amount_in;
        for (asset, direction) in hops {
            self.open_pool(&asset).map_err(|e| e.to_string())?;
            let q = amm::swap_exact_in(self.pools[&asset].reserves(), direction, amount, 0).map_err(|e| e.to_string())?;
            legs.push(QuoteLeg { asset, direction, amount_in: amount, amount_out: q.amount_out });
            amount = q.amount_out;
        }
        Ok(RouteQuote { blocks: legs.len() as u64, legs, amount_out: amount })
    }

    /// The DEX standard view: one listing for each country and pool where the country's liquidity
    /// account holds LP shares. A country record alone implies no pool (registry README).
    pub fn dex_listings(&self) -> Vec<DexListing> {
        let admin = format!("tessarq-validators>2/3:{}", self.validators.hash());
        let upgrade = format!(
            "tessarq-protocol-upgrade:>2/3-validators,lead>={}-blocks;frx-timelock={}-blocks",
            self.params.min_upgrade_lead_blocks,
            frx::TIMELOCK_BLOCKS
        );
        let mut out = Vec::new();
        for c in self.countries.values() {
            for (asset, p) in self.frx_pools.iter() {
                if self.lp_shares(&c.liquidity, asset) == 0 {
                    continue;
                }
                let asset_paused = self.assets.get(asset).is_none_or(|a| a.paused);
                let chain_status = match (p.status, c.status) {
                    (Status::Deprecated, _) | (_, Status::Deprecated) => Status::Deprecated,
                    (Status::Paused, _) | (_, Status::Paused) => Status::Paused,
                    _ if asset_paused => Status::Paused,
                    (Status::Testnet, _) | (_, Status::Testnet) => Status::Testnet,
                    _ => Status::Active,
                };
                out.push(DexListing {
                    dex_id: crypto::hash_borsh(b"tessarq/civ1-dex/v1", &(c.index, asset)),
                    country_id: format!("{:03}", c.index),
                    iso: c.iso.clone(),
                    chain_id: self.chain_id.clone(),
                    dex_router: frx::router(),
                    factory: frx::factory(),
                    router_version: frx::ROUTER_VERSION,
                    base_asset: "TSRQ".into(),
                    quote_asset: *asset,
                    pool_address: p.pool_id,
                    treasury_address: c.treasury,
                    donation_pool: c.donation_pool,
                    fee_bps: p.fee_bps,
                    oracle: format!("frx-twap:{}", p.pool_id),
                    chain_status,
                    audit_hash: p.audit_hash,
                    admin_multisig: admin.clone(),
                    upgrade_authority: upgrade.clone(),
                    emergency_pause: "PausePool: any validator or bridge committee member; reopening needs >2/3 of validators and the timelock".into(),
                    version: format!("pool-v{}.country-v{}", p.version, c.version),
                });
            }
        }
        out
    }
}
