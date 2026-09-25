//! TSRQ economics end to end: genesis supply rules, the per-block fee split, vesting, and rewards
//! paid from the pool without minting.

mod common;
use common::*;

use tessarq_core::chain::{Chain, FinalizedBlock};
use tessarq_core::consensus::{CommitCertificate, Vote, VoteKind};
use tessarq_core::crypto::{Address, Keypair};
use tessarq_core::economics::{self, split_fees, Economics, TOTAL_SUPPLY, UNIT, YEAR_MS};
use tessarq_core::state::{State, TxError};
use tessarq_core::types::{Block, SignedTx, Transaction, TxPayload};

fn tx(key: &Keypair, nonce: u64, fee: u64, payload: TxPayload) -> SignedTx {
    Transaction { chain_id: CHAIN_ID.into(), sender_public_key: key.public().clone(), nonce, fee, payload }.sign(key)
}

fn certify(block: &Block, signers: &[usize]) -> CommitCertificate {
    let hash = block.hash();
    let precommits = signers.iter().map(|&i| Vote::new(&validator_key(i), CHAIN_ID, VoteKind::Precommit, block.header.height, 0, Some(hash))).collect();
    CommitCertificate { height: block.header.height, round: 0, block_hash: hash, precommits }
}

fn sum_balances(s: &State) -> u64 {
    s.accounts.values().map(|a| a.balance).sum()
}

#[test]
fn genesis_must_allocate_exactly_the_supply() {
    let g = genesis(4);
    assert!(State::from_genesis(&g).is_ok());
    let mut short = g.clone();
    short.accounts[0].balance -= 1;
    assert!(State::from_genesis(&short).unwrap_err().contains("exactly"));
    let mut dup = g.clone();
    let first = dup.accounts[0].clone();
    dup.accounts[0].balance -= 5;
    dup.accounts.push(tessarq_core::genesis::GenesisAccount { balance: 5, ..first });
    assert!(State::from_genesis(&dup).unwrap_err().contains("twice"));
    let mut bad = g;
    bad.params.economics.supply_floor = 1;
    assert!(State::from_genesis(&bad).is_err());
}

#[test]
fn fees_are_split_when_the_block_finishes() {
    let g = genesis(4);
    let e: Economics = g.params.economics.clone();
    let mut chain = Chain::new(g.clone(), validator_key(0).address()).unwrap();
    chain.now_ms = GENESIS_TIME + 5_000;
    let fee = 123_457; // deliberately awkward, to exercise rounding
    for u in 0..4 {
        chain.submit_tx(tx(&user_key(u), 0, fee, TxPayload::Transfer { to: user_key((u + 1) % 4).address(), amount: 1 })).unwrap();
    }
    let before = chain.state.clone();
    let fees = 4 * fee;

    // Block 1 has no parent certificate: validators' share goes to the whole set by power.
    let b1 = chain.build(1, None);
    assert_eq!(b1.txs.len(), 4);
    chain.apply_finalized(FinalizedBlock { cert: certify(&b1, &[0, 1, 2]), block: b1 }).unwrap();
    let s = &chain.state;
    let split = split_fees(fees, before.total_supply, &e);
    let delta = |a: &Address| s.account(a).balance as i128 - before.account(a).balance as i128;

    assert_eq!(s.collected_fees, 0);
    assert_eq!(delta(&e.platform), split.platform as i128);
    for d in &e.developers {
        assert_eq!(delta(d), split.per_developer as i128);
    }
    assert_eq!(delta(&economics::insurance_fund()), split.insurance as i128);
    assert_eq!(s.total_supply, before.total_supply - split.burned);
    assert_eq!(s.burned, split.burned);
    assert!(split.burned > 0, "at 1B supply, 57% of fees are burned");
    let validator_gain: i128 = (0..4).map(|i| delta(&validator_key(i).address())).sum();
    assert_eq!(validator_gain, split.validators as i128);
    assert_eq!(sum_balances(s), s.total_supply, "every unit accounted for");

    // Block 2: only the three validators that signed block 1's certificate share the fees.
    chain.now_ms += 1000;
    chain.submit_tx(tx(&user_key(0), 1, fee, TxPayload::Transfer { to: user_key(1).address(), amount: 1 })).unwrap();
    let mid = chain.state.clone();
    let b2 = chain.build(2, chain.last_commit());
    chain.apply_finalized(FinalizedBlock { cert: certify(&b2, &[0, 1, 2]), block: b2 }).unwrap();
    let absent = validator_key(3).address();
    assert_eq!(chain.state.account(&absent).balance, mid.account(&absent).balance, "a non-signer earns nothing");
    assert_eq!(sum_balances(&chain.state), chain.state.total_supply);
}

#[test]
fn vesting_limits_spending_until_it_unlocks() {
    let mut g = genesis(4);
    let dev = Keypair::from_seed([77; 32]);
    let old = g.params.economics.developers[0];
    g.params.economics.developers[0] = dev.address();
    for a in &mut g.accounts {
        if a.address == old {
            a.address = dev.address();
        }
    }
    let mut s = State::from_genesis(&g).unwrap();
    let pay = |nonce, amount| tx(&dev, nonce, 10, TxPayload::Transfer { to: user_key(0).address(), amount });

    // Before the 1-year cliff nothing is spendable, not even a fee.
    assert_eq!(s.apply_tx(&pay(0, 1), GENESIS_TIME + YEAR_MS - 1, 1), Err(TxError::Balance));
    // At the cliff a quarter of the 10M TSRQ has vested.
    let t = GENESIS_TIME + YEAR_MS;
    assert_eq!(s.apply_tx(&pay(0, 2_500_000 * UNIT), t, 2), Err(TxError::Balance), "vested amount minus the fee");
    s.apply_tx(&pay(0, 2_500_000 * UNIT - 10), t, 2).unwrap();
    assert_eq!(s.account(&dev.address()).spendable(t), 0);
    // After four years everything is free.
    assert_eq!(s.account(&dev.address()).spendable(GENESIS_TIME + 4 * YEAR_MS), 7_500_000 * UNIT);
}

#[test]
fn keyless_protocol_accounts_cannot_be_spent_by_anyone() {
    // A protocol address is not SHA3 of any known key: no key we can make maps onto it.
    for i in 0..64u8 {
        let k = Keypair::from_seed([i; 32]);
        for pool in [economics::rewards_pool(), economics::insurance_fund(), economics::ecosystem_treasury()] {
            assert_ne!(k.address(), pool);
        }
    }
    let s = State::from_genesis(&genesis(4)).unwrap();
    assert_eq!(s.account(&economics::rewards_pool()).balance, 400_000_000 * UNIT);
    assert_eq!(s.total_supply, TOTAL_SUPPLY);
}
