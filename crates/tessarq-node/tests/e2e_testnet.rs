//! Real multi-process testnet: 4 `tessarq run` validator processes over TCP, driven through the CLI.
//! Covers finality/agreement, the DePIN lifecycle, light-client receipt verification, crash
//! tolerance and restart (log re-verification + catch-up sync).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_tessarq");

struct Net {
    dir: PathBuf,
    rpc_base: u16,
    procs: Vec<Option<Child>>,
}

impl Drop for Net {
    fn drop(&mut self) {
        for p in self.procs.iter_mut().flatten() {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}

impl Net {
    fn rpc(&self, i: usize) -> String {
        format!("http://127.0.0.1:{}", self.rpc_base as usize + i)
    }

    fn start(&mut self, i: usize) {
        let log = std::fs::File::create(self.dir.join(format!("node{i}-{}.log", self.procs.len()))).unwrap();
        let child = Command::new(BIN)
            .args(["run", "--config"])
            .arg(self.dir.join(format!("node{i}/config.json")))
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("spawn node");
        self.procs[i] = Some(child);
    }

    fn stop(&mut self, i: usize) {
        if let Some(mut p) = self.procs[i].take() {
            p.kill().unwrap();
            p.wait().unwrap();
        }
    }

    fn get(&self, i: usize, path: &str) -> Option<Value> {
        let out = Command::new(BIN).args(["get", "--rpc", &self.rpc(i), path]).output().ok()?;
        out.status.success().then(|| serde_json::from_slice(&out.stdout).ok()).flatten()
    }

    fn block_hash(&self, i: usize, h: u64) -> Option<Value> {
        self.get(i, &format!("block/{h}")).map(|b| b["cert"]["block_hash"].clone())
    }

    fn height(&self, i: usize) -> u64 {
        self.get(i, "status").and_then(|s| s["height"].as_u64()).unwrap_or(0)
    }

    fn wait(&self, what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        panic!("timed out waiting for: {what}");
    }
}

fn cli(args: &[&str], dir: &Path) -> String {
    let out = Command::new(BIN).args(args).current_dir(dir).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "tessarq {args:?} failed: {}{}", stdout, String::from_utf8_lossy(&out.stderr));
    stdout
}

#[test]
fn four_process_testnet_end_to_end() {
    let pid = std::process::id() as u16;
    let (p2p_base, rpc_base) = (20000 + (pid % 2000) * 4, 30000 + (pid % 2000) * 4);
    let dir = std::env::temp_dir().join(format!("tessarq-e2e-{pid}"));
    let _ = std::fs::remove_dir_all(&dir);
    cli(
        &["testnet", "--validators", "4", "--dir", dir.to_str().unwrap(), "--base-p2p", &p2p_base.to_string(), "--base-rpc", &rpc_base.to_string()],
        Path::new("."),
    );

    let mut net = Net { dir: dir.clone(), rpc_base, procs: (0..4).map(|_| None).collect() };
    for i in 0..4 {
        net.start(i);
    }
    net.wait("all nodes past height 3", 90, || (0..4).all(|i| net.height(i) >= 3));

    // Every node reports the same block hash at a common height.
    let h = 3;
    let reference = net.block_hash(0, h).unwrap();
    for i in 1..4 {
        assert_eq!(net.block_hash(i, h).unwrap(), reference, "node{i} disagrees at height {h}");
    }

    // DePIN lifecycle through the CLI.
    let d = dir.to_str().unwrap();
    let rpc0 = net.rpc(0);
    cli(&["keygen", "--out", &format!("{d}/sensor.json")], &dir);
    cli(
        &[
            "enroll",
            "--rpc",
            &rpc0,
            "--key",
            &format!("{d}/faucet.json"),
            "--node-key",
            &format!("{d}/sensor.json"),
            "--resource",
            "sensor",
            "--capability",
            "field-array",
        ],
        &dir,
    );
    let sensor: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("sensor.json")).unwrap()).unwrap();
    let node_id = sensor["address"].as_str().unwrap().to_string();
    net.wait("enrollment finalised", 30, || net.get(0, &format!("node/{node_id}")).is_some());
    assert_eq!(net.get(0, &format!("node/{node_id}")).unwrap()["status"], "pending", "no heartbeat yet");

    // Signed heartbeats: a lease makes the node active everywhere; a short lease left to lapse
    // takes it offline once finalised block time passes the expiry.
    let heartbeat = |lease_ms: &str| {
        cli(&["heartbeat", "--rpc", &rpc0, "--key", &format!("{d}/faucet.json"), "--node-key", &format!("{d}/sensor.json"), "--lease-ms", lease_ms], &dir)
    };
    let status_on_all = |want: &str| (0..4).all(|i| net.get(i, &format!("node/{node_id}")).is_some_and(|n| n["status"] == want));
    heartbeat("60000");
    net.wait("node active on every validator", 30, || status_on_all("active"));
    let rec = net.get(2, &format!("node/{node_id}")).unwrap();
    assert_eq!(rec["heartbeat_sequence"], 1);
    assert!(rec["last_heartbeat_receipt"].is_string(), "{rec}");
    heartbeat("1000");
    net.wait("lapsed lease reported offline everywhere", 30, || status_on_all("offline"));

    std::fs::write(dir.join("evidence.bin"), b"raw sensor frame").unwrap();
    let field: Vec<f64> = (0..33).map(|i| 1.0 - ((i as f64 - 16.0) / 16.0).powi(2)).collect();
    std::fs::write(dir.join("field.json"), serde_json::to_string(&field).unwrap()).unwrap();
    let out = cli(
        &[
            "contribute",
            "--rpc",
            &rpc0,
            "--key",
            &format!("{d}/faucet.json"),
            "--node-key",
            &format!("{d}/sensor.json"),
            "--quantity",
            "4",
            "--unit",
            "sample-batch",
            "--evidence-file",
            &format!("{d}/evidence.bin"),
            "--observation-file",
            &format!("{d}/field.json"),
        ],
        &dir,
    );
    let event = out.lines().find_map(|l| l.strip_prefix("event_id ")).unwrap().trim().to_string();
    net.wait("contribution quarantined", 30, || net.get(1, &format!("contribution/{event}")).is_some_and(|c| c["status"] == "quarantined"));
    assert_eq!(net.get(1, &format!("contribution/{event}")).unwrap()["assessment"]["label"], "stable_symmetric");

    for i in 0..3 {
        cli(
            &[
                "attest",
                "--rpc",
                &net.rpc(i),
                "--key",
                &format!("{d}/node{i}/key.json"),
                "--event",
                &event,
                "--verdict",
                "accept",
                "--label",
                "reproduced_result",
            ],
            &dir,
        );
    }
    net.wait("contribution accepted on every node", 30, || {
        (0..4).all(|i| net.get(i, &format!("contribution/{event}")).is_some_and(|c| c["status"] == "accepted"))
    });
    let rec = net.get(3, &format!("contribution/{event}")).unwrap();
    assert_eq!(rec["reward"], 200);
    assert_eq!(rec["final_label"], "reproduced_result");

    let verified = cli(&["verify-receipt", "--rpc", &net.rpc(2), "--genesis", &format!("{d}/genesis.json"), "--event", &event], &dir);
    assert!(verified.contains("receipt VALID"), "{verified}");

    // Crash tolerance: 3 of 4 keep finalising.
    net.stop(3);
    let before = net.height(0);
    net.wait("progress with node3 down", 60, || net.height(0) >= before + 5);

    // Restart: node3 re-verifies its log, then catches up via certified sync.
    net.start(3);
    net.wait("node3 caught up", 90, || net.height(3) + 1 >= net.height(0) && net.height(3) > before + 5);
    let h = net.height(3) - 1;
    assert_eq!(net.block_hash(3, h).unwrap(), net.block_hash(0, h).unwrap(), "restarted node diverged");
    drop(net);
    let _ = std::fs::remove_dir_all(&dir);
}
