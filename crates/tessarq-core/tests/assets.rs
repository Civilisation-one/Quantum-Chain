mod common;

use common::{genesis, user_key, validator_key, CHAIN_ID, GENESIS_TIME};

use tessarq_core::crypto::{Bytes, Hash32, Keypair};
use tessarq_core::economics::{self, UNIT};
use tessarq_core::state::{State, TxError};
use tessarq_core::types::{AssetDefinition, BridgeApproval, Transaction, TxPayload};

const T: u64 = GENESIS_TIME + 10_000;

fn funded_genesis() -> tessarq_core::genesis::Genesis {
    let mut g = genesis(4);
    let extra_each = 100 * UNIT;
    let early = economics::early_operators();
    let total_extra = extra_each * 4;
    g.accounts.iter_mut().find(|a| a.address == early).unwrap().balance -= total_extra;
    for i in 0..4 {
        g.accounts.iter_mut().find(|a| a.address == user_key(i).address()).unwrap().balance += extra_each;
    }
    g
}

fn v3_state() -> State {
    let mut s = State::from_genesis(&funded_genesis()).unwrap();
    s.protocol_version = 3;
    s
}

fn tx(s: &State, key: &Keypair, payload: TxPayload) -> tessarq_core::types::SignedTx {
    Transaction {
        chain_id: CHAIN_ID.into(),
        sender_public_key: key.public().clone(),
        nonce: s.account(&key.address()).nonce,
        fee: 0,
        payload,
    }
    .sign_with_min_fee(key, s.params.min_fee, s.protocol_version)
}

fn usdc() -> AssetDefinition {
    AssetDefinition {
        origin_chain_id: 1,
        origin_contract: Bytes(vec![0x11; 20]),
        symbol: "USDC".into(),
        decimals: 6,
        supply_cap: 1_000_000_000_000,
    }
}

fn register_approvals(asset: &AssetDefinition, count: usize) -> Vec<BridgeApproval> {
    (0..count).map(|i| BridgeApproval::register(&validator_key(i), CHAIN_ID, asset)).collect()
}

fn mint_approvals(deposit_id: &Hash32, asset: &Hash32, to: &Hash32, amount: u64, count: usize) -> Vec<BridgeApproval> {
    (0..count).map(|i| BridgeApproval::mint(&validator_key(i), CHAIN_ID, deposit_id, asset, to, amount)).collect()
}

#[test]
fn v3_asset_transactions_are_version_gated() {
    let s0 = State::from_genesis(&funded_genesis()).unwrap();
    let user = user_key(0);
    let mut s = s0.clone();
    let err = s
        .apply_tx(
            &tx(
                &s0,
                &user,
                TxPayload::TransferAsset { asset: Hash32([9; 32]), to: user_key(1).address(), amount: 1 },
            ),
            T,
            1,
        )
        .unwrap_err();
    assert_eq!(err, TxError::Rejected("not available before a later protocol version"));
    assert_eq!(s, s0);
}

#[test]
fn asset_registration_requires_valid_supermajority_and_is_unique() {
    let mut s = v3_state();
    let relayer = user_key(0);
    let asset = usdc();

    let before = s.clone();
    let weak = tx(&s, &relayer, TxPayload::RegisterAsset { asset: asset.clone(), approvals: register_approvals(&asset, 2) });
    assert_eq!(s.apply_tx(&weak, T, 1), Err(TxError::Rejected("bridge approval quorum not reached")));
    assert_eq!(s, before);

    let mut duplicate = register_approvals(&asset, 3);
    duplicate[2] = duplicate[1].clone();
    let bad = tx(&s, &relayer, TxPayload::RegisterAsset { asset: asset.clone(), approvals: duplicate });
    assert_eq!(s.apply_tx(&bad, T, 1), Err(TxError::Rejected("duplicate bridge approval")));

    let good = tx(&s, &relayer, TxPayload::RegisterAsset { asset: asset.clone(), approvals: register_approvals(&asset, 3) });
    s.apply_tx(&good, T, 1).unwrap();
    let id = asset.id();
    let registered = s.asset(&id).unwrap();
    assert_eq!(registered.definition, asset);
    assert_eq!(registered.supply, 0);
    s.audit_asset_supply(&id).unwrap();

    let again = tx(&s, &relayer, TxPayload::RegisterAsset { asset: usdc(), approvals: register_approvals(&usdc(), 3) });
    assert_eq!(s.apply_tx(&again, T, 1), Err(TxError::Rejected("asset already registered")));
}

#[test]
fn bridge_mint_transfer_burn_and_snapshot_preserve_supply() {
    let mut s = v3_state();
    let relayer = user_key(0);
    let holder = user_key(1);
    let receiver = user_key(2);
    let definition = usdc();
    let asset = definition.id();

    let register = tx(&s, &relayer, TxPayload::RegisterAsset { asset: definition.clone(), approvals: register_approvals(&definition, 3) });
    s.apply_tx(&register, T, 1).unwrap();

    let deposit_id = Hash32([0x44; 32]);
    let mint_amount = 500_000_000;
    let mint = tx(
        &s,
        &relayer,
        TxPayload::BridgeMint {
            deposit_id,
            asset,
            to: holder.address(),
            amount: mint_amount,
            approvals: mint_approvals(&deposit_id, &asset, &holder.address(), mint_amount, 3),
        },
    );
    s.apply_tx(&mint, T, 2).unwrap();
    assert_eq!(s.asset_balance(&holder.address(), &asset), mint_amount);
    assert_eq!(s.asset(&asset).unwrap().supply, mint_amount);
    assert_eq!(s.bridge_deposit(&deposit_id).unwrap().amount, mint_amount);
    s.audit_asset_supply(&asset).unwrap();

    let before_replay = s.clone();
    let replay = tx(
        &s,
        &relayer,
        TxPayload::BridgeMint {
            deposit_id,
            asset,
            to: holder.address(),
            amount: mint_amount,
            approvals: mint_approvals(&deposit_id, &asset, &holder.address(), mint_amount, 3),
        },
    );
    assert_eq!(s.apply_tx(&replay, T, 2), Err(TxError::Rejected("bridge deposit already minted")));
    assert_eq!(s, before_replay);

    let moved = 125_000_000;
    let transfer = tx(&s, &holder, TxPayload::TransferAsset { asset, to: receiver.address(), amount: moved });
    s.apply_tx(&transfer, T, 3).unwrap();
    assert_eq!(s.asset_balance(&holder.address(), &asset), mint_amount - moved);
    assert_eq!(s.asset_balance(&receiver.address(), &asset), moved);
    s.audit_asset_supply(&asset).unwrap();

    let burned = 25_000_000;
    let burn = tx(
        &s,
        &receiver,
        TxPayload::BridgeBurn { asset, amount: burned, eth_recipient: Bytes(vec![0xAB; 20]) },
    );
    s.apply_tx(&burn, T, 4).unwrap();
    assert_eq!(s.asset_balance(&receiver.address(), &asset), moved - burned);
    assert_eq!(s.asset(&asset).unwrap().supply, mint_amount - burned);
    let withdrawal = s.bridge_withdrawal(0).unwrap();
    assert_eq!(withdrawal.from, receiver.address());
    assert_eq!(withdrawal.amount, burned);
    assert_eq!(withdrawal.eth_recipient, Bytes(vec![0xAB; 20]));
    assert_eq!(s.next_bridge_withdrawal_id, 1);
    s.audit_asset_supply(&asset).unwrap();
    assert_eq!(s.state_root(), s.state_root_from_scratch());

    s.finish_block(4, T, validator_key(0).address(), None);
    let bytes = s.encode_snapshot();
    let restored = State::decode_snapshot(&bytes).unwrap();
    assert_eq!(restored, s);
    restored.audit_asset_supply(&asset).unwrap();
}

#[test]
fn mint_rejects_wrong_signatures_cap_overflow_and_bad_withdrawals_atomically() {
    let mut s = v3_state();
    let relayer = user_key(0);
    let holder = user_key(1);
    let mut definition = usdc();
    definition.supply_cap = 1_000;
    let asset = definition.id();
    s.apply_tx(
        &tx(&s, &relayer, TxPayload::RegisterAsset { asset: definition.clone(), approvals: register_approvals(&definition, 3) }),
        T,
        1,
    )
    .unwrap();

    let deposit_id = Hash32([0x55; 32]);
    let amount = 900;
    let mut approvals = mint_approvals(&deposit_id, &asset, &holder.address(), amount, 3);
    approvals[0] = BridgeApproval::mint(&validator_key(0), CHAIN_ID, &deposit_id, &asset, &holder.address(), amount + 1);
    let before = s.clone();
    let bad_sig = tx(&s, &relayer, TxPayload::BridgeMint { deposit_id, asset, to: holder.address(), amount, approvals });
    assert_eq!(s.apply_tx(&bad_sig, T, 2), Err(TxError::Rejected("invalid bridge approval signature")));
    assert_eq!(s, before);

    let mint = tx(
        &s,
        &relayer,
        TxPayload::BridgeMint {
            deposit_id,
            asset,
            to: holder.address(),
            amount,
            approvals: mint_approvals(&deposit_id, &asset, &holder.address(), amount, 3),
        },
    );
    s.apply_tx(&mint, T, 2).unwrap();

    let over_id = Hash32([0x56; 32]);
    let before_cap = s.clone();
    let over = tx(
        &s,
        &relayer,
        TxPayload::BridgeMint {
            deposit_id: over_id,
            asset,
            to: holder.address(),
            amount: 101,
            approvals: mint_approvals(&over_id, &asset, &holder.address(), 101, 3),
        },
    );
    assert_eq!(s.apply_tx(&over, T, 3), Err(TxError::Rejected("asset supply cap exceeded")));
    assert_eq!(s, before_cap);

    let before_burn = s.clone();
    let bad_burn = tx(&s, &holder, TxPayload::BridgeBurn { asset, amount: 1, eth_recipient: Bytes(vec![1; 19]) });
    assert_eq!(
        s.apply_tx(&bad_burn, T, 4),
        Err(TxError::Rejected("bridge withdrawal needs non-zero amount and 20-byte recipient"))
    );
    assert_eq!(s, before_burn);
}
