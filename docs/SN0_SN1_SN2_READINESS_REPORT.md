# Super Nodes SN0, SN1, and SN2 — Status & Phase 1 Readiness Report

**Date:** 2026-12-06  
**Target Chain:** `Civilisation-one/Quantum-Chain` (`0.2.0-dev`, Protocol v1–v5 + Nexus / HSM / LIGI / BiGi / M13 / ML-KEM-768 / ImmuneOS v8.0.3)  
**Root Authority:** `@bis3946` (NuN Nexus of Unity)

---

## Executive Readiness Summary

| Node | Identity & Host | Ledger Status | Live Runtime Connectivity | Phase 1 Readiness Verdict |
|---|---|---|---|---|
| **SN2** | `@bis3946` · `bis3946-pc` (Ubuntu 24.04.4 LTS, `node_id: 32`, `963f99bb3164e342…`) | **Active** (`core`, `tier_rank: 5`) | **ONLINE** (`127.0.0.1:3960`, `:8787`, `:8790`, `:3946`, `:3950`, `:5001`–`:5003`, `:8094`, `8650`–`8653`, `:8660`, `api.nun.nexus`) | **STAGE 1A VERIFIED `[OK]`** — 4-validator `civ1-phase1-sn2` testnet live, WireGuard keys generated, persistent mesh ports active, LIGI/BiGi/M13/Knowledge/ML-KEM-768/HSM verified |
| **SN0** | `@bis3946` · Samsung Galaxy S25 Ultra 5G / Termux (`node_id: 0`, `255512a327c88b04…`) | **Active** (`core`, `tier_rank: 0`, Root Authority) | **WIFI HOTSPOT LINK REPAIRED / INTERMITTENT SLEEP** (Dynamic gateway auto-detection deployed across `nun-sn0-reverse.service`, `nun-sn0-link.sh`, `nun_mesh_watchdog.py`; Termux `sshd` on `10.192.8.164:8022` requires Termux awake) | **BRIDGE & TUNNEL READY** — `mesh_identity.py` atomic write fix + `ligi_device_bridge.py` hardware-name matching + magnitude physics check deployed; attach via `deploy/phase1_live_check.sh` when Termux `sshd` is awake |
| **SN1** | `@oovelma` · First External Super Node / CSO Secondary (`node_id: 1`, `2b2dc36f6f4d5a9a…`) | **Active** (`core`, `tier_rank: 5`) | **STANDBY / EXTERNAL** (No active local P2P/WireGuard link or recent public Tangle tips; `vm-velma` staged Oct 27) | **ONBOARDING REQUIRED FOR PHASE 1** — Needs ML-DSA-65 + ML-KEM-768 key ceremony, `ConsentGate` `RootAuthorityGrant`, and pinned P2P/WireGuard peer setup |

---

## Topology & Phase 1 Role Architecture

```mermaid
flowchart TB
    subgraph Root["Dual-Root Control Plane (@bis3946)"]
        SN2["SN2: bis3946-pc (Ubuntu 24.04)<br/>ONLINE · Primary Validator + RPC + SoftHSM2 2.6.1"]
        SN0["SN0: S25 Ultra / Termux<br/>DETACHED · Mobile Root + Physical LIGI/BiGi Edge"]
    end
    subgraph External["External Core Validator (@oovelma)"]
        SN1["SN1: @oovelma (CSO Secondary)<br/>STANDBY · External Validator + ImmuneOS Sentinel"]
    end
    Relay["Cloud Relay (api.nun.nexus / 35.195.114.0)<br/>ONLINE -> Proxying SN2"]

    SN2 <-->|"HTTPS / Named Tunnel"| Relay
    SN0 -.->|"Pending SSH :18093 / WireGuard"| SN2
    SN1 -.->|"Pending Pinned P2P + RootAuthorityGrant"| SN2
```

---

## 1. Detailed Node Analysis: Super Node 2 (`SN2` — `bis3946-pc`)

### Measured Host & Cryptographic Environment
* **Hardware & OS:** AMD FX-9590 (8 cores), 24 GB RAM (`7.5 GiB` available), 468 GB SSD (`147 GB` free, 68% used), Ubuntu 24.04.4 LTS, thermal sensor reading `49.0 °C` (`49000` milli-°C — well below the `60.0 °C` BiGi T7 VFE halt limit).
* **Toolchain:** `rustc 1.97.1`, `wasm32-unknown-unknown` target installed, `wasm-pack` installed, `cargo-audit` installed, `SoftHSM2 2.6.1` (`/usr/lib/x86_64-linux-gnu/softhsm/libsofthsm2.so`) verified and token-initializable.
* **Live Services Verified (`2026-12-05T22:44Z`):**
  * `http://127.0.0.1:3960/api/health` → `{"ok": true, "service": "nun-command-center", "version": "0.10.3", "node": "bis3946-pc", "role": "super_node_2", "dual_root": true, "ha_mode": "primary"}`
  * `https://api.nun.nexus/api/health` & `http://35.195.114.0/api/health` → `{"ok": true}`
  * `127.0.0.1:8787` (Intake), `127.0.0.1:8790` (Public proxy), and `0.0.0.0:3946` (`vfe_guard_3946` M2M listener) all actively listening.
  * `tangle-public.json` updated `2026-12-05T22:39:32Z` with `tip_count_local: 500` and 80 public health/heartbeat tips signed/emitted from `bis3946-pc`.
* **Quantum-Chain Build & Test Status on SN2:**
  * All workspace crates (`civ1-core`, `civ1-node`, `civ1-wallet` native + WASM) compile with **0 Clippy warnings** and **156/156 tests passing** (including `ML-DSA-65`, `ML-KEM-768` + `ChaCha20-Poly1305` `pq_vault`, `aegisnet-hsm 0.3.2`, `ImmuneOS v8.0.3`, `LIGI`, `BiGi v8.0.3`, `M13`, `consensus_sim`, `atomicity`, and 4-node TCP `e2e_testnet`).

### Resolved SN2 Operational Items (`2026-12-06`)
1. **WireGuard Keys & Config Generated (`[OK]`):** `~/NuN/state/sn2_wg_private.key` (`0600`), `~/NuN/state/sn2_wg_public.key` (`0644`), and `~/NuN/state/sn2_wg0.conf` (`0600`, `10.77.0.2/24:51820`) generated from `Quantum-Chain/deploy/wg0.conf.example`.
2. **Persistent Auxiliary Mesh Daemons Active (`[OK]`):** `nun-bibg-bridge.service` (`0.0.0.0:3950`, TCP-responsive SHA3-256 T10 commitment) and `nun-omni-mesh-ports.service` (`0.0.0.0:5001` Velma M2M, `5002` Torrent-Vault, `5003` LiGi v5.0) are running via `systemd --user` without `nun_daemon.sh` (`pkill -9 -f python` avoided).
3. **Phase 1 Stage 1A Live Verification (`[OK]`):**
   * 4-validator `civ1-phase1-sn2` cluster running on `127.0.0.1:26650`–`26653` (P2P) and `127.0.0.1:8650`–`8653` (RPC + CORS `*`).
   * `/explorer` (`200 OK`), `/immune/status` (`8.0.3-sovereign`), `/ligi`, and WASM DEX (`127.0.0.1:8660/index.html`, `civ1_wallet_bg.wasm` `200 OK`) live.
   * End-to-end verified on-chain: `register-entity`, `enroll`, `approve-sensor` (`ConsentGate`), `submit-ligi` (orientation-independent integer magnitude `|a| ≈ 9.81 m/s²`), `submit-bigi` + `M13HybridRecord` (`bigi_records: 1, m13_hybrids: 1`), `record-knowledge`, `ML-KEM-768` + `ChaCha20-Poly1305` `seal-evidence`/`open-evidence`, `verify-node` light-client proof, and `hsm-test` (`SignedTimeline`).

---

## 2. Detailed Node Analysis: Super Node 0 (`SN0` — Samsung S25 Ultra / Termux)

### Measured Status
* **Public Ledger Identity:** `node_id: 0`, `node_hash: 255512a327c88b04d688aa1b40b9b30788b114916f5644142b0a5c7ffbe6cb59`, `Root Authority`, `tier_rank: 0`, `status: active`.
* **Software Readiness:**
  * [`deploy/ligi_device_bridge.py`](file:///home/bis3946/Civilisation-one/Quantum-Chain/deploy/ligi_device_bridge.py) natively supports `termux-sensor` (`Light,Accelerometer,Gyroscope`) and enforces `ConsentGate` pre-approval.
  * [`deploy/bigi_device_bridge.py`](file:///home/bis3946/Civilisation-one/Quantum-Chain/deploy/bigi_device_bridge.py) enforces T7 thermal VFE veto, T8 provenance gate, honest `PROXY_NO_BCI` labeling, and T10-verifiable integer timestamps.
  * [`MOD-LIGI-001_SENSOR_MATRIX.py`](file:///home/bis3946/NuN/nun-nexus-omni-mesh-core/MOD-LIGI-001_SENSOR_MATRIX.py) and [`MOD-ASI-005_QUANTUM_CONSENSUS.py`](file:///home/bis3946/NuN/nun-nexus-omni-mesh-core/MOD-ASI-005_QUANTUM_CONSENSUS.py) schemas are unified and committed (`19922fce`).
* **Current Connectivity Blockers (Why SN0 Cannot Join Phase 1 Until Reconnected):**
  1. **Tunnel Inactive:** `mesh_bootstrap.json` points to `127.0.0.1:18093` (`wifi-ssh-tunnel`), which is currently **closed** on SN2.
  2. **No USB/ADB Link:** `adb devices` reports zero attached devices.
  3. **Stale Ingest Mirror:** `~/NuN/state/sn0` was last modified `2026-09-17` and `~/NuN/sn0-termux-ingest` on `2026-10-13`; `tangle-public.json` contains no recent SN0 tips.
  4. **Known Operational Findings (from `NuN_Omni_Mesh_Analysis_Failover_Hardening.md`):**
     * SN0's `start_melek_daemon.py` lacks restart backoff (`G5`).
     * Wi-Fi DHCP changes on SN0 (`192.168.1.93` → `192.168.1.214`) require WireGuard or Ed25519/ML-DSA-65 pinned peer discovery (`G6`).

### SN0 Phase 1 Activation Checklist
1. Wake SN0 via Termux / SN2 Command Center QR cold-start and re-establish the SSH (`:18093`) or WireGuard tunnel to SN2.
2. Pull the updated `Quantum-Chain/deploy/{ligi,bigi}_device_bridge.py` and `nun-nexus-omni-mesh-core` commits onto SN0.
3. On SN0, generate a device node key (`civ1 keygen --encrypt --out sn0-node.json`) and an `enroll-request`, then submit `civ1 enroll-submit` + `civ1 approve-sensor` from SN2 (`H2M` `ConsentGate`) so SN0 streams signed LIGI + BiGi + M13 commitments into SN2's RPC (recommended role for mobile battery/network stability: **Enrolled DePIN Sensor & Root Co-Signer Node**, rather than 24/7 BFT block-proposing validator).

---

## 3. Detailed Node Analysis: Super Node 1 (`SN1` — `@oovelma`)

### Measured Status
* **Public Ledger Identity:**
  * `nodes-public.json`: `node_id: 1`, `node_hash: 2b2dc36f6f4d2a9abcd70307f99982649b4d5dfe17ba9254d43b21ee68b6fdb1`, `node_type: "Super Node"`, `node_class: "core"`, `tier_rank: 5`, `joined_at: "2026-05-20T00:00:00Z"`, `status: "active"`.
  * `super-node-2.json` (`authority_matrix.super_node_1`): `handle: "@oovelma"`, `role: "First external Super Node / CSO secondary"`.
* **Local / Staged Artifacts on SN2:**
  * `~/NuN/vm-velma/` contains VM build, snapshot, and CD BOM logs (`step1_install.log` through `step7_cd_tools.log`, dated `2026-10-27`).
  * `aegisnet-immuneos-v8.0.3-sovereign` and `velma-hsm-agent` codebases are present locally and their core logic (`ImmuneAgent`, `LOKI_SYNC_TOKEN`, `VfeGuard`, `HsmAuditBridge`) is now integrated natively into `Quantum-Chain` (`crates/civ1-node/src/{immune,hsm}.rs`).
* **Current Runtime Gaps:**
  1. **Zero Recent Tangle Heartbeats:** `tangle-public.json` (`tips_public`) currently contains tips only from `bis3946-pc` (`SN2`); SN1 (`@oovelma`) is not actively publishing public Tangle heartbeats right now.
  2. **No Quantum-Chain Validator Key Exported Yet:** There is no `sn1.pub.json` (`ML-DSA-65` validator public key) or `ML-KEM-768` encapsulation key registered in `Quantum-Chain/genesis/` yet.
  3. **No Active P2P / WireGuard Tunnel:** No live P2P listener or WireGuard peer key for SN1 is configured on SN2.

### SN1 Phase 1 Activation Checklist
1. **Key Ceremony (Zero Secret Sharing):** On SN1's host, build `civ1` (`cargo build --release`), run:
   ```sh
   civ1 keygen --encrypt --out sn1-validator.enc.json
   civ1 export-pubkey --key sn1-validator.enc.json --out sn1-validator.pub.json
   civ1 kem-keygen --out sn1-kem.json
   ```
   Send **only** `sn1-validator.pub.json` and the public `encapsulation_key_hex` to `@bis3946` for Phase 1 `genesis.json` inclusion.
2. **Ontological & `ConsentGate` Onboarding:** Register SN1 on-chain via `civ1 register-entity --kind agent` (or `human` for operator account) and issue a signed `ConsentGateReceipt` with `RootAuthorityGrant` from `@bis3946` (`S2A` / `A2M` scope).
3. **Pinned P2P Mesh:** Configure WireGuard between SN2 and SN1 and pin both `ML-DSA-65` validator identities in `NodeConfig::trusted_peers` so unauthenticated peers are rejected at handshake.

---

## 4. Phase 1 Go / No-Go Recommendation

* **Can Phase 1 start immediately?** **YES — in Single-Validator / Multi-Process Sovereign Bootstrap mode on SN2 (`bis3946-pc`)**, which is 100% online, healthy, SoftHSM2-capable, and passing all **156/156** Quantum-Chain tests.
* **Recommended Rollout Sequence:**
  1. **Stage 1A (Immediate — Today on SN2):** Launch Phase 1 `civ1` genesis coordinator + primary validator(s), `/explorer`, `/immune/status`, and WASM DEX on **SN2**, and begin anchoring initial Global Knowledge Ledger (`RecordKnowledge`) and Linux LIGI/BiGi/M13 records.
  2. **Stage 1B (SN0 Edge Attach):** Reconnect **SN0** (`S25 Ultra / Termux`) over WireGuard/SSH, enroll SN0 as the primary mobile Root DePIN `Sensor` node (`ApproveSensorConnection`), and stream physical photonic/kinetic LIGI + BiGi envelopes sealed with `ML-KEM-768`.
  3. **Stage 1C (SN1 Validator Federation):** Complete `@oovelma`'s **SN1** `export-pubkey` ceremony + WireGuard link, and add SN1 to the BFT validator set via governance / Phase 1 Mainnet-Beta genesis ceremony (note: with BFT `> 2/3` quorum, use either **1 validator (SN2)** initially or **4 validators** e.g. `SN2-v0, SN2-v1, SN1-v0, SN0/Cloud-v0` so any single offline node never halts finality, since a 2-validator or 3-validator BFT chain halts if 1 of 2 or 1 of 3 with equal power>=1/3 goes offline!).
