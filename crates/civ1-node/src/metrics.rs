//! `GET /metrics`: the node's health in the Prometheus text format (version 0.0.4), so that a
//! stalled chain, a validator that has stopped signing, lost peers or an upgrade this binary
//! can't follow raise an alert instead of being found by a user. The alert rules that read these
//! are in `deploy/monitoring/`.
//!
//! Everything here is already public (it is on the chain, or in `GET /status`). Nothing about
//! keys, peers' addresses or clients is exposed.

use std::collections::BTreeMap;
use std::fmt::{Display, Write};
use std::sync::atomic::Ordering;

use civ1_core::crypto::address_of;
use civ1_core::economics::UNIT;
use civ1_core::state::{ContributionStatus, NodeStatus};

use crate::node::Shared;

/// How many of the most recent blocks are searched for each validator's last signature.
const SIGNING_WINDOW: usize = 200;

/// The text of one scrape, built metric by metric.
#[derive(Default)]
struct Scrape(String);

impl Scrape {
    /// Start a metric: its help text and type, once, before its samples.
    fn metric(&mut self, name: &str, kind: &str, help: &str) -> &mut Self {
        let _ = writeln!(self.0, "# HELP civ1_{name} {help}\n# TYPE civ1_{name} {kind}");
        self
    }

    fn sample(&mut self, name: &str, labels: &[(&str, &str)], value: impl Display) -> &mut Self {
        let _ = write!(self.0, "civ1_{name}");
        if !labels.is_empty() {
            let pairs: Vec<String> = labels.iter().map(|(k, v)| format!("{k}=\"{}\"", escape(v))).collect();
            let _ = write!(self.0, "{{{}}}", pairs.join(","));
        }
        let _ = writeln!(self.0, " {value}");
        self
    }

    /// A metric with one unlabelled sample.
    fn gauge(&mut self, name: &str, help: &str, value: impl Display) -> &mut Self {
        self.metric(name, "gauge", help).sample(name, &[], value)
    }

    fn counter(&mut self, name: &str, help: &str, value: impl Display) -> &mut Self {
        self.metric(name, "counter", help).sample(name, &[], value)
    }
}

/// A label value as the text format wants it: backslash, double quote and newline escaped.
fn escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

/// Base units as whole CIV1. A float is exact to 2⁵³, which is finer than a base unit for any
/// amount up to nine million CIV1 and close enough above that for a graph or an alert.
fn civ1(units: u64) -> f64 {
    units as f64 / UNIT as f64
}

pub fn render(s: &Shared) -> String {
    let c = s.chain.read().unwrap();
    let st = &c.state;
    let mut m = Scrape::default();

    m.metric("build_info", "gauge", "The running build. Always 1; the labels carry the information.").sample(
        "build_info",
        &[("version", env!("CARGO_PKG_VERSION")), ("chain_id", &st.chain_id)],
        1,
    );
    m.gauge("height", "Height of the last finalised block.", c.height());
    m.gauge(
        "last_block_time_seconds",
        "Timestamp of the last finalised block (Unix time). A chain is stalled when time() minus this keeps growing.",
        format!("{:.3}", st.last_time_ms as f64 / 1000.0),
    );
    m.gauge(
        "consensus_round",
        "Round the consensus engine is in for the next block. 0 when blocks are finalising at the first attempt.",
        s.round.load(Ordering::Relaxed),
    );
    m.gauge("peers", "Peers connected and authenticated.", s.peers.load(Ordering::Relaxed));
    m.gauge("mempool_transactions", "Transactions admitted and waiting for a block.", c.mempool_len());
    m.gauge("signatures_remembered", "Signatures that verified and are remembered, so they are not checked again.", civ1_core::crypto::memo::len());

    m.gauge("protocol_version", "Protocol version the chain is running.", st.protocol_version);
    m.gauge("supported_protocol_version", "Highest protocol version this binary implements.", c.max_protocol_version);
    let upgrade = st.scheduled_upgrade;
    m.gauge("scheduled_upgrade_version", "Protocol version of the scheduled upgrade, or 0 when none is scheduled.", upgrade.map_or(0, |u| u.version));
    m.gauge(
        "scheduled_upgrade_height",
        "Height at which the scheduled upgrade activates, or 0 when none is scheduled.",
        upgrade.map_or(0, |u| u.activation_height),
    );

    // When each validator last signed. A block is final as soon as more than 2/3 of the power has
    // signed it, so a certificate usually lacks the slowest validators: in a healthy network of
    // four, most carry three signatures, and which three varies. Being absent from one
    // certificate therefore means nothing; being absent from all the recent ones means the
    // validator has stopped. Both the certificate this node made for each block and the one the
    // next proposer put in its block are read, over the last blocks held in memory.
    let vset = &st.validators;
    let mut last_signed: BTreeMap<_, u64> = BTreeMap::new();
    for fb in c.blocks.iter().rev().take(SIGNING_WINDOW) {
        for cert in [Some(&fb.cert), fb.block.last_commit.as_ref()].into_iter().flatten() {
            for v in cert.precommits.iter().filter(|v| v.block_hash == Some(cert.block_hash)) {
                let h = last_signed.entry(v.validator).or_default();
                *h = (*h).max(cert.height);
            }
        }
    }
    let names: BTreeMap<_, _> = c.genesis.validators.iter().map(|v| (address_of(&v.public_key), v.name.as_str())).collect();
    let total_power: u64 = vset.validators.iter().map(|v| v.power).sum();
    let signed_power: u64 = c.last_commit().map_or(0, |cert| cert.precommits.iter().map(|v| vset.power_of(&v.validator)).sum());
    m.gauge("validators", "Validators in the set.", vset.validators.len());
    m.gauge("validator_power", "Total voting power of the validator set.", total_power);
    m.gauge(
        "last_commit_power",
        "Voting power in this node's certificate for the last block. Always more than 2/3 of the total, and often not all of it: the block was final before the slowest signatures arrived.",
        signed_power,
    );
    m.gauge("is_validator", "1 when this node is a validator, 0 when it is a full node.", u8::from(s.validator.is_some()));
    m.metric(
        "validator_last_signed_height",
        "gauge",
        "Height of the most recent block this validator signed, among the certificates this node holds for its last blocks. 0 if none of them.",
    );
    for v in &vset.validators {
        let address = v.address.to_hex();
        let name = names.get(&v.address).copied().unwrap_or("");
        m.sample("validator_last_signed_height", &[("validator", name), ("address", &address)], last_signed.get(&v.address).copied().unwrap_or(0));
    }

    m.gauge("total_supply", "Total supply, in CIV1.", civ1(st.total_supply));
    m.gauge("burned", "CIV1 burned since genesis.", civ1(st.burned));
    m.gauge("rewards_pool", "Balance of the DePIN rewards pool, in CIV1.", civ1(st.account(&civ1_core::economics::rewards_pool()).balance));

    // DePIN: node status as of the last finalised block's time, which is how the chain derives it.
    let mut by_status: BTreeMap<&str, u64> = ["pending", "active", "degraded", "offline", "revoked"].into_iter().map(|k| (k, 0)).collect();
    for n in st.nodes.values() {
        let k = match n.status_at(st.last_time_ms) {
            NodeStatus::Pending => "pending",
            NodeStatus::Active => "active",
            NodeStatus::Degraded => "degraded",
            NodeStatus::Offline => "offline",
            NodeStatus::Revoked => "revoked",
        };
        *by_status.get_mut(k).unwrap() += 1;
    }
    m.metric("depin_nodes", "gauge", "Enrolled DePIN nodes by status, as of the last finalised block. Only `active` nodes hold a live lease.");
    for (status, n) in &by_status {
        m.sample("depin_nodes", &[("status", status)], n);
    }
    let mut by_verdict: BTreeMap<&str, u64> = ["quarantined", "accepted", "rejected"].into_iter().map(|k| (k, 0)).collect();
    for r in st.contributions.values() {
        let k = match r.status {
            ContributionStatus::Quarantined => "quarantined",
            ContributionStatus::Accepted => "accepted",
            ContributionStatus::Rejected => "rejected",
        };
        *by_verdict.get_mut(k).unwrap() += 1;
    }
    m.metric("depin_contributions", "gauge", "DePIN contributions on the chain by status.");
    for (status, n) in &by_verdict {
        m.sample("depin_contributions", &[("status", status)], n);
    }

    let p = &s.propagation;
    m.counter("proposal_bytes_sent_total", "Bytes of compact block proposals sent to peers.", p.compact_bytes_sent.load(Ordering::Relaxed));
    m.counter("proposal_full_bytes_total", "Bytes the same proposals would have taken sent in full.", p.full_bytes_equivalent.load(Ordering::Relaxed));
    m.counter("proposals_rebuilt_locally_total", "Proposals rebuilt entirely from this node's own mempool.", p.rebuilt_locally.load(Ordering::Relaxed));
    m.counter("proposals_rebuilt_after_fetch_total", "Proposals that needed transactions fetched from a peer.", p.rebuilt_after_fetch.load(Ordering::Relaxed));
    m.counter("proposal_transactions_fetched_total", "Transactions fetched from peers to rebuild proposals.", p.txs_fetched.load(Ordering::Relaxed));
    m.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_format_is_well_formed() {
        let mut m = Scrape::default();
        m.gauge("height", "Height.", 7);
        m.metric("depin_nodes", "gauge", "Nodes.").sample("depin_nodes", &[("status", "active")], 2).sample("depin_nodes", &[("status", "a\"b\\c\nd")], 0);
        assert_eq!(
            m.0,
            "# HELP civ1_height Height.\n# TYPE civ1_height gauge\nciv1_height 7\n\
             # HELP civ1_depin_nodes Nodes.\n# TYPE civ1_depin_nodes gauge\nciv1_depin_nodes{status=\"active\"} 2\nciv1_depin_nodes{status=\"a\\\"b\\\\c\\nd\"} 0\n"
        );
        assert_eq!(civ1(1_500_000_000), 1.5);
    }
}
