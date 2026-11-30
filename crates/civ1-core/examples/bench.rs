//! Measures what the launch roadmap tracks (docs/ROADMAP-LAUNCH.md, "Measured feasibility"):
//! signature cost, transaction size, and the cost of admitting, building, validating and applying
//! one full block at a given state size.
//!
//!   cargo run --release -p civ1-core --example bench -- [accounts] [transactions]
//!
//! Defaults: 100,000 accounts, 500 transfers. Every transfer has its own sender, so every
//! signature is by a different key. Times are wall-clock on this machine; run it a few times and
//! compare like with like (same machine, release build, nothing else running).

use std::time::Instant;

use civ1_core::chain::{Chain, FinalizedBlock};
use civ1_core::consensus::{BlockApp, CommitCertificate, Vote, VoteKind};
use civ1_core::crypto::{self, ctx, hash, Keypair};
use civ1_core::economics::{self, UNIT};
use civ1_core::genesis::{Genesis, GenesisAccount, GenesisValidator};
use civ1_core::state::ChainParams;
use civ1_core::types::{Block, SignedTx, Transaction, TxPayload};

const CHAIN_ID: &str = "civ1-bench";
const GENESIS_TIME: u64 = 1_750_000_000_000;
const VALIDATORS: usize = 4;

fn seeded(tag: u8, i: usize) -> Keypair {
    let mut seed = [tag; 32];
    seed[..8].copy_from_slice(&(i as u64).to_le_bytes());
    Keypair::from_seed(seed)
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// The canonical allocation, with `senders` funded and filler accounts up to `accounts` in all,
/// paid for out of the early-operators bucket.
fn genesis(accounts: usize, senders: &[Keypair], max_txs: u32) -> Genesis {
    let params = ChainParams { max_txs_per_block: max_txs, ..ChainParams::default() };
    let mut list: Vec<GenesisAccount> = economics::genesis_allocation(GENESIS_TIME, params.economics.platform, &params.economics.developers);
    let mut carved = 0u64;
    let mut add = |list: &mut Vec<GenesisAccount>, address, balance: u64| {
        list.push(GenesisAccount { address, balance, vesting: None });
        carved += balance;
    };
    for i in 0..VALIDATORS {
        add(&mut list, seeded(1, i).address(), 1_000 * UNIT);
    }
    for k in senders {
        add(&mut list, k.address(), 1_000 * UNIT);
    }
    let have = list.len();
    for i in 0..accounts.saturating_sub(have) {
        add(&mut list, hash(b"civ1-bench/filler", &(i as u64).to_le_bytes()), 1);
    }
    let bucket = list.iter_mut().find(|a| a.address == economics::early_operators()).expect("the early-operators bucket");
    bucket.balance = bucket.balance.checked_sub(carved).expect("the bucket covers the benchmark accounts");
    let validators = (0..VALIDATORS).map(|i| GenesisValidator { name: format!("v{i}"), public_key: seeded(1, i).public().clone(), power: 10 }).collect();
    Genesis { chain_id: CHAIN_ID.into(), genesis_time_ms: GENESIS_TIME, validators, accounts: list, params }
}

fn certify(block: &Block) -> CommitCertificate {
    let hash = block.hash();
    let precommits = (0..3).map(|i| Vote::new(&seeded(1, i), CHAIN_ID, VoteKind::Precommit, block.header.height, 0, Some(hash))).collect();
    CommitCertificate { height: block.header.height, round: 0, block_hash: hash, precommits }
}

/// One block's life on a proposer and on a node catching up, timed step by step.
fn block_life(g: &Genesis, txs: &[SignedTx], remember: bool) -> Vec<(&'static str, f64)> {
    crypto::memo::set_enabled(remember);
    crypto::memo::clear();
    let now = GENESIS_TIME + 1_000;
    let mut rows = Vec::new();
    let mut chain = Chain::new(g.clone(), seeded(1, 0).address()).expect("a valid genesis");
    chain.now_ms = now;

    // Admission into the mempool, as the node does for every transaction it hears of.
    let t = Instant::now();
    for stx in txs {
        chain.submit_tx(stx.clone()).expect("admitted");
    }
    rows.push(("admit one transaction", ms(t) / txs.len() as f64));

    // The proposer builds the block from its mempool.
    let t = Instant::now();
    let block = chain.build(1, None);
    rows.push(("build the block", ms(t)));
    assert_eq!(block.txs.len(), txs.len(), "every transfer fits and applies");

    // Every validator validates the proposal, as the consensus engine asks it to, then applies
    // the block once it is certified.
    let t = Instant::now();
    assert!(chain.validate_block(&block), "valid");
    rows.push(("validate it (transactions seen before)", ms(t)));
    let fb = FinalizedBlock { cert: certify(&block), block };
    let t = Instant::now();
    chain.apply_finalized(fb.clone()).expect("applies");
    rows.push(("apply it once certified", ms(t)));

    // A node that never saw the transactions: catching up, or replaying its block log at start-up.
    crypto::memo::clear();
    let mut replica = Chain::new(g.clone(), seeded(1, 1).address()).expect("a valid genesis");
    replica.now_ms = now;
    let t = Instant::now();
    replica.apply_finalized(fb).expect("applies");
    rows.push(("apply it on a node catching up", ms(t)));
    assert_eq!(replica.state.state_root(), chain.state.state_root(), "both nodes reach the same state");
    rows
}

fn main() {
    let args: Vec<usize> = std::env::args().skip(1).map(|a| a.replace('_', "").parse().expect("arguments are numbers: [accounts] [transactions]")).collect();
    let accounts = args.first().copied().unwrap_or(100_000);
    let ntx = args.get(1).copied().unwrap_or(500);
    println!(
        "civ1 bench: {accounts} accounts, {ntx} transfers, {VALIDATORS} validators, {} threads available",
        std::thread::available_parallelism().map_or(1, |n| n.get())
    );

    let senders: Vec<Keypair> = (0..ntx).map(|i| seeded(2, i)).collect();
    let g = genesis(accounts, &senders, ntx as u32);
    let t = Instant::now();
    Chain::new(g.clone(), seeded(1, 0).address()).expect("a valid genesis");
    println!("{:<46}{:>10.1} ms", "state from genesis (builds the state tree)", ms(t));

    let to = hash(b"civ1-bench/filler", &0u64.to_le_bytes());
    let unsigned = |k: &Keypair| Transaction {
        chain_id: CHAIN_ID.into(),
        sender_public_key: k.public().clone(),
        nonce: 0,
        fee: 0,
        payload: TxPayload::Transfer { to, amount: UNIT },
    };
    let txs: Vec<SignedTx> = senders.iter().map(|k| unsigned(k).sign_with_min_fee(k, g.params.min_fee, 1)).collect();
    let fee = txs[0].tx.fee;
    let t = Instant::now();
    for k in &senders[..ntx.min(200)] {
        std::hint::black_box(Transaction { fee, ..unsigned(k) }.sign(k));
    }
    println!("{:<46}{:>10.3} ms", "sign one transfer (ML-DSA-65)", ms(t) / ntx.min(200) as f64);

    let sample = &txs[..ntx.min(200)];
    let t = Instant::now();
    for stx in sample {
        assert!(crypto::verify_uncached(&stx.tx.sender_public_key, ctx::TX, &borsh::to_vec(&stx.tx).unwrap(), &stx.signature));
    }
    println!("{:<46}{:>10.3} ms", "verify one signature", ms(t) / sample.len() as f64);
    println!("{:<46}{:>10} bytes", "transfer size", borsh::to_vec(&txs[0]).unwrap().len());
    println!("{:<46}{:>10.1} KiB", format!("a block of {ntx} transfers"), (borsh::to_vec(&txs[0]).unwrap().len() * ntx) as f64 / 1024.0);

    // The same block twice: with every signature checked every time it is met, and with the
    // ones that verified remembered (`crypto::memo`), which is how a node runs.
    let every_time = block_life(&g, &txs, false);
    let remembered = block_life(&g, &txs, true);
    println!("\n{:<46}{:>13}{:>13}{:>9}", format!("one block of {ntx} transfers"), "memo off", "memo on", "");
    for ((name, before), (_, after)) in every_time.iter().zip(&remembered) {
        println!("{name:<46}{before:>10.2} ms{after:>10.2} ms{:>8.1}x", before / after);
    }
}
