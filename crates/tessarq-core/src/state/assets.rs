//! Protocol version 3: bridged assets and the committee bridge (`crate::bridge`,
//! docs/design/native-exchange.md). As everywhere in `State`, each handler finishes every check
//! before its first write, so a rejected transaction leaves the state untouched.

use super::*;
use crate::bridge::{
    self, AssetBalance, AssetId, AssetInfo, BridgeAction, BridgeCommittee, BridgeProposal, DepositClaim, DepositRecord, EthAddress, ProposalVotes, Withdrawal,
};

impl State {
    pub fn asset_balance(&self, owner: &Address, asset: &AssetId) -> u64 {
        self.asset_balances.get(&bridge::balance_key(owner, asset)).map_or(0, |b| b.amount)
    }

    pub fn committee(&self) -> Option<&BridgeCommittee> {
        self.bridge.get(&bridge::committee_key())
    }

    /// Zero balances are removed, so the state tree only holds accounts that own something.
    pub(super) fn set_asset_balance(&mut self, owner: Address, asset: AssetId, amount: u64) {
        let key = bridge::balance_key(&owner, &asset);
        if amount == 0 {
            self.asset_balances.remove(&key);
        } else {
            self.asset_balances.insert(key, AssetBalance { owner, asset, amount });
        }
    }

    pub(super) fn listed(&self, asset: &AssetId) -> Result<AssetInfo, TxError> {
        self.assets.get(asset).cloned().ok_or(Rejected("unknown asset"))
    }

    pub(super) fn transfer_asset(&mut self, sender: Address, asset: &AssetId, to: &Address, amount: u64) -> Result<(), TxError> {
        self.require_protocol(3)?;
        self.listed(asset)?;
        if amount == 0 {
            return Err(Rejected("zero transfer"));
        }
        if *to == crate::exchange::vault() && self.protocol_version >= 4 {
            return Err(Rejected("the exchange vault only receives tokens through pool transactions"));
        }
        let from_balance = self.asset_balance(&sender, asset);
        if from_balance < amount {
            return Err(TxError::Balance);
        }
        if *to != sender {
            // The sum of all balances is the asset's supply, a u64, so this can't overflow; checked
            // anyway so a broken invariant rejects rather than wraps.
            let to_balance = self.asset_balance(to, asset).checked_add(amount).ok_or(Rejected("balance overflow"))?;
            self.set_asset_balance(sender, *asset, from_balance - amount);
            self.set_asset_balance(*to, *asset, to_balance);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn confirm_deposit(
        &mut self,
        sender: Address,
        asset: &AssetId,
        deposit_id: u64,
        to: &Address,
        amount: u64,
        now: u64,
        height: u64,
    ) -> Result<(), TxError> {
        self.require_protocol(3)?;
        let committee = self.committee().cloned().ok_or(Rejected("no bridge committee"))?;
        if !committee.is_member(&sender) {
            return Err(Rejected("only bridge committee members confirm deposits"));
        }
        let info = self.listed(asset)?;
        if info.paused {
            return Err(Rejected("asset is paused"));
        }
        if amount == 0 {
            return Err(Rejected("zero deposit"));
        }
        let deposit = bridge::deposit_key(&committee.vault, asset, deposit_id);
        if self.deposits.contains_key(&deposit) {
            return Err(Rejected("deposit already minted"));
        }
        let claim = bridge::claim_key(&committee.vault, asset, deposit_id, to, amount);
        let mut confirmed = self.deposit_claims.get(&claim).map(|c| c.confirmed_by.clone()).unwrap_or_default();
        if !confirmed.insert(sender) {
            return Err(Rejected("member already confirmed this deposit"));
        }
        // Only current members count: confirmations from members since replaced don't.
        let count = confirmed.iter().filter(|m| committee.is_member(m)).count();
        if count < committee.threshold as usize {
            self.deposit_claims.insert(claim, DepositClaim { asset: *asset, deposit_id, to: *to, amount, confirmed_by: confirmed });
            return Ok(());
        }

        // Threshold reached: mint, within the cap and today's limit.
        let supply = info.supply.checked_add(amount).filter(|s| *s <= info.supply_cap).ok_or(Rejected("asset supply cap reached"))?;
        let (window_start, minted, withdrawn) = info.window_at(now);
        let minted =
            minted.checked_add(amount).filter(|m| *m <= info.daily_limit).ok_or(Rejected("daily mint limit reached; confirm again after 00:00 UTC"))?;
        let to_balance = self.asset_balance(to, asset).checked_add(amount).ok_or(Rejected("balance overflow"))?;

        let a = self.assets.get_mut(asset).unwrap();
        a.supply = supply;
        (a.window_start_ms, a.minted_in_window, a.withdrawn_in_window) = (window_start, minted, withdrawn);
        self.set_asset_balance(*to, *asset, to_balance);
        self.deposits.insert(deposit, DepositRecord { vault: committee.vault, asset: *asset, deposit_id, to: *to, amount, height });
        self.deposit_claims.remove(&claim);
        Ok(())
    }

    pub(super) fn withdraw(&mut self, sender: Address, asset: &AssetId, amount: u64, eth_recipient: &EthAddress, now: u64, height: u64) -> Result<(), TxError> {
        self.require_protocol(3)?;
        let vault = self.committee().ok_or(Rejected("no bridge committee"))?.vault;
        let info = self.listed(asset)?;
        if info.paused {
            return Err(Rejected("asset is paused"));
        }
        if amount == 0 {
            return Err(Rejected("zero withdrawal"));
        }
        if *eth_recipient == EthAddress::ZERO {
            return Err(Rejected("withdrawal to the zero address"));
        }
        let balance = self.asset_balance(&sender, asset);
        if balance < amount {
            return Err(TxError::Balance);
        }
        let (window_start, minted, withdrawn) = info.window_at(now);
        let withdrawn =
            withdrawn.checked_add(amount).filter(|w| *w <= info.daily_limit).ok_or(Rejected("daily withdrawal limit reached; try again after 00:00 UTC"))?;
        let id = info.next_withdrawal_id;

        let a = self.assets.get_mut(asset).unwrap();
        a.supply -= amount;
        a.next_withdrawal_id += 1;
        (a.window_start_ms, a.minted_in_window, a.withdrawn_in_window) = (window_start, minted, withdrawn);
        self.set_asset_balance(sender, *asset, balance - amount);
        self.withdrawals.insert(
            bridge::withdrawal_key(asset, id),
            Withdrawal { asset: *asset, id, from: sender, amount, eth_recipient: *eth_recipient, vault, height, time_ms: now },
        );
        Ok(())
    }

    pub(super) fn pause_asset(&mut self, sender: Address, asset: &AssetId) -> Result<(), TxError> {
        self.require_protocol(3)?;
        if !self.committee().is_some_and(|c| c.is_member(&sender)) {
            return Err(Rejected("only bridge committee members may pause"));
        }
        if self.listed(asset)?.paused {
            return Err(Rejected("asset already paused"));
        }
        self.assets.get_mut(asset).unwrap().paused = true;
        Ok(())
    }

    pub(super) fn vote_bridge(&mut self, sender: Address, proposal: &BridgeProposal, height: u64) -> Result<(), TxError> {
        self.require_protocol(3)?;
        if self.validators.get(&sender).is_none() {
            return Err(Rejected("only validators vote on bridge proposals"));
        }
        let id = proposal.id();
        if self.bridge_decided.contains_key(&id) {
            return Err(Rejected("proposal already decided"));
        }
        self.check_bridge_action(&proposal.action)?;
        let mut voters = self.bridge_proposals.get(&id).map(|v| v.voters.clone()).unwrap_or_default();
        if !voters.insert(sender) {
            return Err(Rejected("validator already voted for this proposal"));
        }
        let support: u64 = voters.iter().map(|v| self.validators.power_of(v)).sum();
        if support < self.validators.quorum() {
            self.bridge_proposals.insert(id, ProposalVotes { proposal: proposal.clone(), voters });
            return Ok(());
        }
        self.execute_bridge_action(&proposal.action);
        self.bridge_proposals.remove(&id);
        self.bridge_decided.insert(id, height);
        Ok(())
    }

    /// Everything that could make a bridge action fail, checked against the current state.
    fn check_bridge_action(&self, action: &BridgeAction) -> Result<(), TxError> {
        match action {
            BridgeAction::SetCommittee { committee } => committee.validate().map_err(Rejected),
            BridgeAction::ListAsset { symbol, decimals, origin_token, supply_cap, daily_limit: _ } => {
                let committee = self.committee().ok_or(Rejected("name a bridge committee before listing assets"))?;
                if symbol.is_empty() || symbol.len() > bridge::MAX_SYMBOL_LEN || !symbol.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Err(Rejected("symbol must be 1-12 ASCII letters or digits"));
                }
                if *decimals > bridge::MAX_DECIMALS {
                    return Err(Rejected("at most 18 decimals"));
                }
                if *origin_token == EthAddress::ZERO || *supply_cap == 0 {
                    return Err(Rejected("origin token and supply cap are required"));
                }
                if self.assets.contains_key(&bridge::asset_id(committee.eth_chain_id, origin_token)) {
                    return Err(Rejected("asset already listed"));
                }
                Ok(())
            }
            BridgeAction::SetLimits { asset, .. } => self.listed(asset).map(|_| ()),
            BridgeAction::Unpause { asset } => match self.listed(asset)?.paused {
                true => Ok(()),
                false => Err(Rejected("asset is not paused")),
            },
            BridgeAction::SeedPool { asset, tsrq, asset_amount, max_asset_reserve } => {
                self.check_seed(asset, *tsrq, *asset_amount, *max_asset_reserve).map(|_| ())
            }
            BridgeAction::UnseedPool { asset, shares } => self.check_unseed(asset, *shares).map(|_| ()),
            BridgeAction::SetPoolLimits { asset, max_net_in_bps, outflow_bps_per_hour, .. } => {
                self.require_protocol(4)?;
                self.pools.get(asset).ok_or(Rejected("no such pool"))?;
                if !(1..=crate::amm::BPS).contains(max_net_in_bps) || !(1..=crate::amm::BPS).contains(outflow_bps_per_hour) {
                    return Err(Rejected("pool bounds must be 1..=10000 bps"));
                }
                Ok(())
            }
        }
    }

    /// Apply an action that `check_bridge_action` has accepted; can't fail.
    fn execute_bridge_action(&mut self, action: &BridgeAction) {
        match action {
            BridgeAction::SetCommittee { committee } => {
                self.bridge.insert(bridge::committee_key(), committee.clone());
            }
            BridgeAction::ListAsset { symbol, decimals, origin_token, supply_cap, daily_limit } => {
                let chain = self.committee().expect("checked").eth_chain_id;
                let id = bridge::asset_id(chain, origin_token);
                self.assets.insert(
                    id,
                    AssetInfo {
                        id,
                        symbol: symbol.clone(),
                        decimals: *decimals,
                        origin_chain_id: chain,
                        origin_token: *origin_token,
                        supply: 0,
                        supply_cap: *supply_cap,
                        daily_limit: *daily_limit,
                        paused: false,
                        window_start_ms: 0,
                        minted_in_window: 0,
                        withdrawn_in_window: 0,
                        next_withdrawal_id: 0,
                    },
                );
            }
            BridgeAction::SetLimits { asset, supply_cap, daily_limit } => {
                let a = self.assets.get_mut(asset).expect("checked");
                (a.supply_cap, a.daily_limit) = (*supply_cap, *daily_limit);
            }
            BridgeAction::Unpause { asset } => self.assets.get_mut(asset).expect("checked").paused = false,
            BridgeAction::SeedPool { asset, tsrq, asset_amount, max_asset_reserve } => self.execute_seed(asset, *tsrq, *asset_amount, *max_asset_reserve),
            BridgeAction::UnseedPool { asset, shares } => self.execute_unseed(asset, *shares),
            BridgeAction::SetPoolLimits { asset, max_asset_reserve, max_net_in_bps, outflow_bps_per_hour } => {
                let p = self.pools.get_mut(asset).expect("checked");
                (p.max_asset_reserve, p.max_net_in_bps, p.outflow_bps_per_hour) = (*max_asset_reserve, *max_net_in_bps, *outflow_bps_per_hour);
            }
        }
    }
}
