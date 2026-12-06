# Civilisation One — Quantum Chain (`CIV1`)

A sovereign, post-quantum Layer-1 blockchain and global immutable knowledge ledger powering the [Civilisation.One DePIN](https://github.com/Civilisation-one/DePIN) and **NuN Nexus of Unity** bio-digital infrastructure.

---

## Core Architecture & Post-Quantum Guarantees

- **Sovereign Tendermint-Style BFT Consensus:** Instant single-slot finality once validators holding `> 2/3` of voting power precommit. No forks or reorgs; safety holds while `< 1/3` of voting power is Byzantine.
- **End-to-End Post-Quantum Cryptography (FIPS 204 + FIPS 203 + SHA3-256):**
  - **Digital Signatures (`ML-DSA-65` / FIPS 204):** Every transaction, consensus vote, block proposal, node enrollment, ConsentGate receipt, LIGI/BiGi stream, and P2P handshake is signed with `ML-DSA-65` under strict domain-separated context strings (`civ1/tx/v1`, `civ1/consent-gate/v1`, `civ1/envelope/v1`, etc.).
  - **Confidential Evidence Vault (`ML-KEM-768` / FIPS 203 + `ChaCha20-Poly1305`):** Off-chain raw BiGi, LIGI, DePIN, and Knowledge payloads are sealed to recipient `ML-KEM-768` encapsulation keys with Associated Data (`aad`) binding and canonical `SHA3-256` `plaintext_commitment` anchoring (`crates/civ1-core/src/pq_vault.rs`).
  - **Authenticated Sparse Merkle State (`SHA3-256`):** Light-client verifiable receipts and node proofs (`civ1 verify-receipt`, `civ1 verify-node`) trusting only `genesis.json`.
- **Hardware Security & Tamper-Evident Audit (`aegisnet-hsm v0.3.2`):**
  - `HsmAuditBridge` (`crates/civ1-node/src/hsm.rs`) binds PKCS#11 HSM tokens (`SoftHSM2` / YubiKey / Nitrokey) via `HsmAtomicSigner` with a strictly monotonic `u64` `state_counter`, hybrid `atomic_sign_hybrid` (`PKCS#11 + ML-DSA-65`), and an append-only `SignedTimeline` audit transcript.
- **Nexus of Unity (`H/A/M/S`) & `ConsentGate` (`Envelope 1.1.0`):**
  - Cryptographic participant classification (`Human`, `Agent`, `Machine`, `System`) across the `H2A`, `H2M`, `H2S`, `A2M`, `A2S`, `M2S`, `S2A`, `S2S` interface matrix.
  - **Null-Policy Enforcement (Fail-Closed):** Network envelopes (`POST /envelope`) and sensitive state transitions require a valid `ConsentGateReceipt` (`SHA3-256` digest + `ML-DSA-65` signature, plus `RootAuthorityGrant` for autonomous `A2M`/`A2S`/`S2A` channels) validated under the **VSha-3946** ethical protocol.
- **Reality Verification (`LIGI` + `BiGi v8.0.3` + `M13` Hybridization):**
  - **Mandatory Sensor Pre-Approval:** Devices must be pre-approved on-chain via `ApproveSensorConnection` before any LIGI or BiGi telemetry is accepted.
  - **LIGI (`MOD-LIGI-001` / `MOD-ASI-005`):** Deterministic integer fixed-point photonic/accelerometer/gyroscope validation (`9_810_000 ± 50_000` µm/s² gravity check) across Android/Termux (`termux-sensor`), Linux `sysfs` (`iio`/`hwmon`), and sandbox environments (`deploy/ligi_device_bridge.py`).
  - **BiGi v8.0.3 Tolerance Layer:** Deterministic integer Padé `fixed_tanh_micro` activation across 6 biological/environmental channels, enforcing T7 thermal VFE halt (`-40 °C..=60 °C`), T8 provenance gate (`0.50..=1.00`), Molecular Mimicry corroboration, Cytokine dampening (`0.65x`), and Epitope Spreading containment (`deploy/bigi_device_bridge.py`).
  - **M13 Hybridization:** Combines 6 BiGi Tanh channels + 6 LiGi physical channels into a 12-channel post-quantum `M13HybridRecord` commitment on-chain.
- **AegisNet ImmuneOS (`v8.0.3-sovereign`) & `LOKI Kernel`:**
  - Autonomous node isolation (`isolated_nodes`) upon `PHYSICS_ANOMALY_DETECTED` or `BIGI_EPITOPE_SPREADING_AND_VFE_SPIKE`, sentinel VFE monitoring (`0.009` target / `0.05` max), LOKI Horizontal Gene Transfer (`HGT`) sync, and governed remediation via `UnisolateNode`.
- **Global Decentralized Knowledge Ledger & ThinLine Discipline:**
  - Anchor immutable domain-tagged `KnowledgeEntry` records (`RecordKnowledge`) and `ExperimentRecord` commitments `E = (H, M, D, C, P, R, Σ, Π)` with `ThinLine` evidence labels.
- **Native Bridge, AMM Pools, FRX Router & Browser WASM DEX:**
  - Protocol versions `1`–`5` implement the EVM committee bridge (v3), batch-cleared constant-product pools (v4), and the FRX router/factory with the 137-country Civilisation.One registry (v5).
  - `web/dex` compiles `civ1-wallet` + `civ1-core` directly to WebAssembly (`./web/build.sh`), keeping encrypted `ML-DSA-65` seeds strictly client-side.


## Architecture diagram

![Quantum-Chain logical topology](assets/diagrams/readme-01-topology.svg)

![CIV1 P2P peer authentication handshake sequence](assets/diagrams/readme-02-handshake-sequence.svg)

The handshake exchanges fresh nonces and public keys, signs a chain- and genesis-bound transcript with the `civ1/p2p/handshake/v1` context, verifies the peer signature, then applies identity pinning and peer-admission policy. **Important limitation:** the current handshake authenticates peers but does not encrypt or integrity-protect the subsequent stream; validator traffic must remain on a private network/VPN until secure transport is implemented.

The diagram is a logical overview, not a deployment map or security certification. It distinguishes the validator/state-machine boundary from cryptographic services, persistent storage, encrypted off-chain evidence, and external EVM bridge custody. See the repository's security review and mainnet-readiness documentation for known limitations and release gates.

---

## Quick Start

```sh
cargo build --release
Q=target/release/civ1

# 1. Launch a 4-validator local BFT network
$Q testnet --validators 4 --dir testnet
for i in 0 1 2 3; do $Q run --config testnet/node$i/config.json & done
$Q get --rpc http://127.0.0.1:8650 status

# 2. Register H/A/M/S entity, enroll a DePIN sensor node & pre-approve LIGI/BiGi connection
$Q keygen --out testnet/sensor.json
$Q register-entity --key testnet/faucet.json --kind human
$Q enroll --key testnet/faucet.json --node-key testnet/sensor.json --resource sensor --capability ligi-bigi-m13 --class member
$Q approve-sensor --key testnet/faucet.json --node-id <node_addr> --device-id sn2-host --device-platform linux-hwmon

# 3. Collect & submit pre-approved LIGI and BiGi v8.0.3 telemetry
python3 deploy/ligi_device_bridge.py --device-id sn2-host --gate-receipt <gate_receipt_id> --out /tmp/ligi.json
$Q submit-ligi --key testnet/faucet.json --node-key testnet/sensor.json --telemetry-file /tmp/ligi.json --gate-receipt <gate_receipt_id>

python3 deploy/bigi_device_bridge.py --device-id sn2-host --gate-receipt <gate_receipt_id> --out /tmp/bigi.json
$Q submit-bigi --key testnet/faucet.json --node-key testnet/sensor.json --telemetry-file /tmp/bigi.json --gate-receipt <gate_receipt_id>

# 4. Seal confidential raw evidence with FIPS 203 ML-KEM-768 + ChaCha20-Poly1305 & anchor knowledge
$Q kem-keygen --out testnet/auditor-kem.json
$Q seal-evidence --recipient testnet/auditor-kem.json --aad "civ1/knowledge/v1" --in README.md --out /tmp/sealed.json
$Q record-knowledge --key testnet/faucet.json --domain "architecture" --title "CIV1 Post-Quantum Spec" --content-file README.md

# 5. Test HSM + SignedTimeline audit bridge
$Q hsm-test
```

---

## HTTP RPC Surface

- **Chain & Light-Client Proofs:** `GET /status`, `GET /explorer`, `GET /blocks`, `GET /block/{height}`, `GET /validators`, `GET /genesis`, `GET /account/{addr}`, `GET /node/{id}`, `GET /node/{id}/proof`, `GET /contribution/{id}`, `GET /receipt/{id}`, `GET /experiment/{id}`
- **Nexus, LIGI, BiGi, M13, ImmuneOS & Knowledge:** `GET /entity/{addr}`, `GET /sensor-approval/{id}`, `GET /bigi/{id}`, `GET /m13/{id}`, `GET /knowledge/{id}`, `GET /isolated/{id}`, `GET /immune/status`
- **Bridge, Pools & FRX (v3–v5):** `GET /assets`, `GET /asset/{id}`, `GET /bridge`, `GET /pools`, `GET /pool/{asset}`, `GET /frx`, `GET /civ1/countries`, `GET /civ1/dex`
- **Transaction & ConsentGate Admission:** `POST /tx`, `POST /envelope`

---

## Validation & Security Checks

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace          # 156 Rust unit, property, consensus_sim & multi-process TCP e2e tests
./web/build.sh                  # Reproducible WebAssembly build for web/dex
cargo audit                     # Dependency vulnerability audit
```

---

## Repository Layout

```text
crates/civ1-core     ML-DSA-65, ML-KEM-768 pq_vault, SHA3-256 SMT, Nexus/ConsentGate, LIGI/BiGi/M13, BFT engine, AMM/FRX
crates/civ1-node     `civ1`, `civ1-agent`, `civ1-faucet`, `civ1-bridge`: P2P, RPC, Explorer, HSM bridge, ImmuneOS v8.0.3
crates/civ1-wallet   CLI & WebAssembly encrypted keyfiles and transaction signing
web/dex              Static browser wallet & DEX powered by `civ1-wallet` WASM
deploy/              Testnet runbooks, systemd/WireGuard configs, `ligi_device_bridge.py`, `bigi_device_bridge.py`
contracts/           Solidity (Foundry): D10 commitment registry, wCIV1, QuantumJobStake
docs/                Architecture, tokenomics, roadmaps, and `SN0_SN1_SN2_READINESS_REPORT.md`
.githooks/pre-push   Automated local Clippy, test, and `cargo audit` gate
```
