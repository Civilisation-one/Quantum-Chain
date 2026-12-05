mod common;

use civ1_core::crypto::{hash, hash_borsh, Hash32, Keypair};
use civ1_core::nexus::{
    sensor_approval_key, BigiTelemetry, ConsentGateReceipt, Envelope, EntityKind, InterfaceDirection, LigiTelemetry,
};
use civ1_core::state::{State, TxError};
use civ1_core::thinline::EvidenceLabel;
use civ1_core::types::{EnrollmentPayload, NodeClass, ResourceClass, Transaction, TxPayload};

fn make_tx(chain_id: &str, sender: &Keypair, nonce: u64, payload: TxPayload) -> civ1_core::types::SignedTx {
    Transaction {
        chain_id: chain_id.to_string(),
        sender_public_key: sender.public().clone(),
        nonce,
        fee: 0,
        payload,
    }
    .sign_with_min_fee(sender, 10, 1)
}

#[test]
fn nexus_consent_gate_ligi_preapproval_immuneos_and_knowledge_ledger() {
    let operator = common::user_key(0);
    let node = Keypair::from_seed([2; 32]);
    let g = common::genesis(1);
    let mut state = State::from_genesis(&g).unwrap();
    let chain_id = g.chain_id.clone();
    let now = common::GENESIS_TIME;

    // 1. Register H/A/M/S entity
    let tx0 = make_tx(
        &chain_id,
        &operator,
        0,
        TxPayload::RegisterEntity { kind: EntityKind::Human, metadata_hash: Hash32([9; 32]) },
    );
    state.apply_tx(&tx0, now, 1).unwrap();
    assert_eq!(state.entities.get(&operator.address()).unwrap().kind, EntityKind::Human);

    // 2. Enroll node
    let enroll = EnrollmentPayload {
        chain_id: chain_id.clone(),
        operator: operator.address(),
        node_id: node.address(),
        resource: ResourceClass::Sensor,
        capability: "ligi-matrix".into(),
        node_class: NodeClass::Member,
        simulated: false,
    };
    let tx1 = make_tx(
        &chain_id,
        &operator,
        1,
        TxPayload::EnrollNode {
            node_public_key: node.public().clone(),
            resource: ResourceClass::Sensor,
            capability: "ligi-matrix".into(),
            node_class: NodeClass::Member,
            simulated: false,
            node_signature: enroll.sign_by_node(&node),
        },
    );
    state.apply_tx(&tx1, now, 1).unwrap();

    // 3. Fail-closed: submitting LIGI telemetry BEFORE sensor connection approval must fail
    let mut good_telemetry = LigiTelemetry {
        device_id: "SUPER_NODE_0_S25_ULTRA".into(),
        device_platform: "android-termux".into(),
        timestamp_ms: 1_000_000,
        photonic_lux_milli: 320_000,
        accel_micro: [1_000, -2_000, 9_810_000],
        gyro_micro: [0, 0, 0],
        qml_vector: hash(b"qml", b"sample-1"),
        state_hash: Hash32::ZERO,
    };
    good_telemetry.state_hash = good_telemetry.compute_state_hash();
    let sig_before = good_telemetry.sign(&node);
    let tx_unapproved = make_tx(
        &chain_id,
        &operator,
        2,
        TxPayload::SubmitLigiTelemetry {
            node_id: node.address(),
            telemetry: good_telemetry.clone(),
            gate_receipt_id: Hash32::ZERO,
            node_signature: sig_before,
        },
    );
    assert_eq!(
        state.apply_tx(&tx_unapproved, now, 1),
        Err(TxError::Rejected("sensor connection not pre-approved"))
    );

    // 4. Approve sensor connection via ConsentGate (H2M)
    let gate = ConsentGateReceipt::issue(
        &operator,
        InterfaceDirection::H2M,
        node.address(),
        "sensor:connect",
        0,
        None,
    );
    let gate_id = gate.receipt_hash;
    let tx2 = make_tx(
        &chain_id,
        &operator,
        2,
        TxPayload::ApproveSensorConnection {
            node_id: node.address(),
            device_id: "SUPER_NODE_0_S25_ULTRA".into(),
            device_platform: "android-termux".into(),
            sensor_types: vec!["Light".into(), "Accelerometer".into(), "Gyroscope".into()],
            gate: gate.clone(),
        },
    );
    state.apply_tx(&tx2, now, 1).unwrap();
    let approval_key = sensor_approval_key(&node.address(), "SUPER_NODE_0_S25_ULTRA");
    assert!(state.sensor_approvals.get(&approval_key).is_some());

    // 5. Submit valid LIGI telemetry wrapped in Envelope 1.1.0
    let sig_good = good_telemetry.sign(&node);
    let tx3 = make_tx(
        &chain_id,
        &operator,
        3,
        TxPayload::SubmitLigiTelemetry {
            node_id: node.address(),
            telemetry: good_telemetry.clone(),
            gate_receipt_id: gate_id,
            node_signature: sig_good,
        },
    );
    let env = Envelope::sign(
        &operator,
        InterfaceDirection::H2M,
        3,
        "2026-12-05T21:45:00Z",
        gate,
        tx3.hash(),
    );
    env.verify(&tx3.hash(), now).unwrap();
    state.apply_tx(&tx3, now, 2).unwrap();
    assert_eq!(state.ligi_telemetry.len(), 1);
    assert!(state.isolated_nodes.is_empty());

    // 6. Anchor a Global Knowledge Ledger record
    let content_hash = hash(b"civ1/knowledge/content/v1", b"Quantum Post-Quantum Ledger Spec");
    let record_id = hash_borsh(b"civ1/knowledge/id/v1", &("physics", "LIGI Spec", content_hash));
    let tx4 = make_tx(
        &chain_id,
        &operator,
        4,
        TxPayload::RecordKnowledge {
            record_id,
            content_hash,
            domain: "physics".into(),
            title: "LIGI Spec".into(),
            label: EvidenceLabel::Preliminary,
            gate_receipt_id: Some(gate_id),
        },
    );
    state.apply_tx(&tx4, now, 2).unwrap();
    assert_eq!(state.knowledge_records.get(&record_id).unwrap().entity_kind, EntityKind::Human);

    // 7. Physics anomaly triggers AegisNet ImmuneOS automatic isolation
    let mut bad_telemetry = good_telemetry.clone();
    bad_telemetry.accel_micro[2] = 15_000_000; // anomaly!
    bad_telemetry.state_hash = bad_telemetry.compute_state_hash();
    let tx5 = make_tx(
        &chain_id,
        &operator,
        5,
        TxPayload::SubmitLigiTelemetry {
            node_id: node.address(),
            telemetry: bad_telemetry,
            gate_receipt_id: gate_id,
            node_signature: good_telemetry.sign(&node), // note: wrong sig rejected first; sign bad_telemetry properly:
        },
    );
    assert_eq!(
        state.apply_tx(&tx5, now, 3),
        Err(TxError::Rejected("invalid node signature on LIGI telemetry"))
    );

    let mut anomaly = good_telemetry;
    anomaly.accel_micro[2] = 15_000_000;
    anomaly.state_hash = anomaly.compute_state_hash();
    let sig_anomaly = anomaly.sign(&node);
    let tx6 = make_tx(
        &chain_id,
        &operator,
        5,
        TxPayload::SubmitLigiTelemetry {
            node_id: node.address(),
            telemetry: anomaly.clone(),
            gate_receipt_id: gate_id,
            node_signature: sig_anomaly.clone(),
        },
    );
    state.apply_tx(&tx6, now, 3).unwrap();
    assert!(state.isolated_nodes.get(&node.address()).unwrap().active);

    // Subsequent telemetry from isolated node is blocked
    let tx7 = make_tx(
        &chain_id,
        &operator,
        6,
        TxPayload::SubmitLigiTelemetry {
            node_id: node.address(),
            telemetry: anomaly,
            gate_receipt_id: gate_id,
            node_signature: sig_anomaly,
        },
    );
    assert_eq!(
        state.apply_tx(&tx7, now, 4),
        Err(TxError::Rejected("node is isolated by AegisNet ImmuneOS"))
    );

    // 7b. Operator unisolates node with valid ConsentGate (`immune:unisolate`)
    let unisolate_gate = ConsentGateReceipt::issue(
        &operator,
        InterfaceDirection::H2M,
        node.address(),
        "immune:unisolate",
        0,
        None,
    );
    let tx8 = make_tx(
        &chain_id,
        &operator,
        6,
        TxPayload::UnisolateNode {
            node_id: node.address(),
            reason: "sensor recalibrated".into(),
            gate: Some(unisolate_gate),
        },
    );
    state.apply_tx(&tx8, now, 4).unwrap();
    assert!(!state.isolated_nodes.get(&node.address()).unwrap().active);

    // 7c. Submit Post-Quantum BiGi v8.0.3 telemetry hybridized with the accepted LIGI record (M13)
    let ligi_id = state.ligi_telemetry.values().find(|r| r.physics_valid).unwrap().id;
    let mut bigi = BigiTelemetry {
        stream_id: "cardiac_ion_voltage_3946".into(),
        device_id: "SUPER_NODE_0_S25_ULTRA".into(),
        eeg_mode: "PROXY_NO_BCI".into(),
        timestamp_ms: now,
        raw_channels_micro: [11_330_000, 24_110_000, 1_004_300, -724_000, 310_000, 120_000],
        channel_anomalies: [false, false, false, false, false, false],
        provenance_ppm: 870_000,
        corroborated_channels: 2,
        volatility_high: false,
        temp_milli_c: 44_000,
        vfe_micro: 32_400,
        state_hash: Hash32::ZERO,
    };
    bigi.state_hash = bigi.compute_state_hash();
    let bigi_sig = bigi.sign(&node);
    let tx9 = make_tx(
        &chain_id,
        &operator,
        7,
        TxPayload::SubmitBigiTelemetry {
            node_id: node.address(),
            telemetry: bigi,
            ligi_record_id: Some(ligi_id),
            gate_receipt_id: gate_id,
            node_signature: bigi_sig,
        },
    );
    state.apply_tx(&tx9, now, 4).unwrap();
    assert_eq!(state.bigi_telemetry.len(), 1);
    assert_eq!(state.m13_hybrids.len(), 1);

    // 8. State root & snapshot round-trip integrity (snapshots are taken between blocks)
    state.finish_block(4, now, common::validator_key(0).address(), None);
    assert_eq!(state.state_root(), state.state_root_from_scratch());
    let snap = state.encode_snapshot();
    let decoded = State::decode_snapshot(&snap).unwrap();
    assert_eq!(decoded.state_root(), state.state_root());
}
