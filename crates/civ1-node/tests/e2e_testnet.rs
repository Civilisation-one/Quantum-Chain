//! Real multi-process testnet: 4 `civ1 run` validator processes over TCP, driven through the CLI.
//! Covers finality/agreement, the DePIN lifecycle, light-client receipt verification, crash
//! tolerance and restart (state snapshot or log re-verification, then catch-up sync).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_civ1");
const AGENT: &str = env!("CARGO_BIN_EXE_civ1-agent");
const FAUCET: &str = env!("CARGO_BIN_EXE_civ1-faucet");

/// The first of 16 consecutive TCP ports for one test: `(p2p, rpc)` bases eight apart, with two
/// more for a test's own service. No other test in this run uses them, and the operating system
/// never hands them out by itself.
///
/// That last part matters. Every outgoing connection is given a source port from the system's
/// ephemeral range (Linux: 32768-60999; Windows and macOS: 49152-65535), and a node that tries to
/// listen on a port which some connection happens to hold fails with "address already in use".
/// The validators here dial each other every second, so with listening ports in that range a
/// validator or the faucet now and then never came up, and the test timed out waiting for it
/// (seen on Linux CI on 2026-10-01 and 2026-11-30). All test ports are therefore below 32768.
/// The block is chosen by process id, so that two test runs on one machine rarely meet.
fn ports(test: u16) -> (u16, u16) {
    const PER_TEST: u16 = 16;
    const TESTS: u16 = 6;
    const FIRST: u16 = 10_000;
    const EPHEMERAL: u16 = 32_768;
    assert!(test < TESTS);
    let block = TESTS * PER_TEST;
    let base = FIRST + (std::process::id() as u16 % ((EPHEMERAL - FIRST) / block)) * block + test * PER_TEST;
    (base, base + 8)
}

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
        self.start_with(i, &[]);
    }

    fn log_path(&self, i: usize) -> PathBuf {
        self.dir.join(format!("node{i}.log"))
    }

    fn start_with(&mut self, i: usize, extra: &[&str]) {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.log_path(i)).unwrap();
        let child = Command::new(BIN)
            .args(["run", "--config"])
            .arg(self.dir.join(format!("node{i}/config.json")))
            .args(extra)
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
        // What each process last said: a node that never started says why here.
        let mut tails = String::new();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            let mut logs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
            logs.sort();
            for log in logs {
                let text = std::fs::read_to_string(&log).unwrap_or_default();
                let last: Vec<&str> = text.lines().rev().take(3).collect();
                tails += &format!("\n  {}: {}", log.file_name().unwrap().to_string_lossy(), last.into_iter().rev().collect::<Vec<_>>().join(" | "));
            }
        }
        panic!("timed out waiting for: {what}{tails}");
    }
}

fn now_s() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64()
}

/// Minimal HTTP GET (the explorer returns HTML, which `civ1 get` doesn't parse).
fn http_get(port: u16, path: &str) -> String {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

fn cli(args: &[&str], dir: &Path) -> String {
    cli_env(args, dir, &[])
}

fn cli_env(args: &[&str], dir: &Path, env: &[(&str, &str)]) -> String {
    let out = Command::new(BIN).args(args).current_dir(dir).envs(env.iter().copied()).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "civ1 {args:?} failed: {}{}", stdout, String::from_utf8_lossy(&out.stderr));
    stdout
}

/// `(restored, replayed)` from a node's most recent start-up log line.
fn last_start(net: &Net, i: usize) -> (u64, u64) {
    let log = std::fs::read_to_string(net.log_path(i)).unwrap();
    let raw = log.lines().rev().find(|l| l.contains("block log verified")).expect("no start-up line");
    // Drop ANSI colour codes (`ESC [ ... m`).
    let mut line = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '' {
            chars.by_ref().find(|&c| c == 'm');
        } else {
            line.push(c);
        }
    }
    let field = |name: &str| {
        let rest = &line[line.find(&format!("{name}=")).unwrap() + name.len() + 1..];
        rest.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
    };
    (field("restored"), field("replayed"))
}

#[test]
fn four_process_testnet_end_to_end() {
    let pid = std::process::id() as u16;
    let (p2p_base, rpc_base) = ports(0);
    let dir = std::env::temp_dir().join(format!("civ1-e2e-{pid}"));
    let _ = std::fs::remove_dir_all(&dir);
    cli(
        &["testnet", "--validators", "4", "--dir", dir.to_str().unwrap(), "--base-p2p", &p2p_base.to_string(), "--base-rpc", &rpc_base.to_string()],
        Path::new("."),
    );

    // Every node keeps only 5 blocks in memory, so catch-up sync and old-block reads come from
    // the log on disk. node3 also snapshots often, so its restarts below resume from a snapshot.
    for i in 0..4 {
        let path = dir.join(format!("node{i}/config.json"));
        let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        cfg["blocks_in_memory"] = 5.into();
        if i == 3 {
            cfg["snapshot_interval_blocks"] = 4.into();
        }
        std::fs::write(&path, cfg.to_string()).unwrap();
    }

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

    // Read-only explorer and recent-blocks endpoint.
    let recent = net.get(0, "blocks?limit=3").unwrap();
    assert_eq!(recent.as_array().unwrap().len(), 3);
    assert!(recent[0]["height"].as_u64().unwrap() > recent[1]["height"].as_u64().unwrap(), "newest first");
    let page = http_get(rpc_base, "/explorer");
    assert!(page.starts_with("HTTP/1.1 200") && page.contains("CIV1 Explorer") && page.to_lowercase().contains("content-security-policy"), "{page:.300}");

    // Monitoring: the Prometheus endpoint is well formed and agrees with the chain.
    let metrics = |i: u16| -> String {
        let scrape = http_get(rpc_base + i, "/metrics");
        let (head, body) = scrape.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200") && head.to_lowercase().contains("text/plain; version=0.0.4"), "{head}");
        for line in body.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
            let (name, value) = line.rsplit_once(' ').unwrap();
            assert!(name.starts_with("civ1_") && value.parse::<f64>().is_ok(), "malformed sample: {line}");
        }
        body.to_string()
    };
    let sample = |body: &str, name: &str| -> f64 {
        body.lines().find_map(|l| l.strip_prefix(name).and_then(|rest| rest.strip_prefix(' '))).unwrap_or_else(|| panic!("no sample {name}")).parse().unwrap()
    };
    let m = metrics(0);
    assert!(sample(&m, "civ1_height") >= 3.0 && sample(&m, "civ1_validators") == 4.0 && sample(&m, "civ1_is_validator") == 1.0);
    assert!(sample(&m, "civ1_peers") >= 3.0, "connected to the other three validators");
    assert!(sample(&m, "civ1_last_commit_power") >= 30.0 && sample(&m, "civ1_validator_power") == 40.0, "more than 2/3 of the power signed the last block");
    // A block is final at three signatures of four, so no single certificate need hold all
    // four: what shows a validator is alive is that it signed some recent block.
    let signing = |m: &str| m.lines().filter(|l| l.starts_with("civ1_validator_last_signed_height{") && !l.ends_with(" 0")).count();
    assert_eq!(m.lines().filter(|l| l.starts_with("civ1_validator_last_signed_height{")).count(), 4, "one sample per validator");
    net.wait("every validator has signed a recent block", 30, || signing(&metrics(0)) == 4);
    assert!(sample(&m, "civ1_protocol_version") == 1.0 && sample(&m, "civ1_scheduled_upgrade_version") == 0.0);
    assert!(m.contains(r#"civ1_depin_nodes{status="active"} 0"#) && m.contains(r#"civ1_build_info{version=""#));
    let age_s = now_s() - sample(&m, "civ1_last_block_time_seconds");
    assert!((-5.0..30.0).contains(&age_s), "the last block is recent: {age_s} s old");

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
            "--class",
            "country",
            "--simulated",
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
    assert!(metrics(1).contains(r#"civ1_depin_nodes{status="active"} 1"#), "and counted as active in the metrics");
    let rec = net.get(2, &format!("node/{node_id}")).unwrap();
    assert_eq!(rec["heartbeat_sequence"], 1);
    assert!(rec["last_heartbeat_receipt"].is_string(), "{rec}");
    // Public projection: no operator data. The full record is provable from genesis alone.
    assert_eq!(rec["node_class"], "country");
    assert_eq!(rec["simulated"], true);
    assert!(rec.get("operator").is_none() && rec.get("public_key").is_none(), "{rec}");
    let verified = cli(&["verify-node", "--rpc", &net.rpc(1), "--genesis", &format!("{d}/genesis.json"), "--node", &node_id], &dir);
    assert!(verified.contains("node record VALID") && verified.contains("Country (simulated)") && verified.contains("heartbeat 1"), "{verified}");
    heartbeat("1000");
    net.wait("lapsed lease reported offline everywhere", 30, || status_on_all("offline"));

    // Node agent: a member node keeps its own lease alive, paying fees from its own account
    // (no operator key on the device), fails over past a dead RPC endpoint, resumes after a
    // restart, and exits with status 4 once revoked.
    cli(&["keygen", "--out", &format!("{d}/member.json")], &dir);
    // Two-step enrolment: the device signs a request with its node key; the operator submits it.
    let faucet: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("faucet.json")).unwrap()).unwrap();
    let chain_id = net.get(0, "status").unwrap()["chain_id"].as_str().unwrap().to_string();
    let request = [
        "enroll-request",
        "--node-key",
        &format!("{d}/member.json"),
        "--operator",
        faucet["address"].as_str().unwrap(),
        "--chain-id",
        &chain_id,
        "--resource",
        "compute",
        "--capability",
        "edge-box",
        "--class",
        "member",
        "--simulated",
        "--out",
        &format!("{d}/member-request.json"),
    ];
    cli(&request, &dir);
    let mut tampered: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("member-request.json")).unwrap()).unwrap();
    tampered["payload"]["node_class"] = "centre".into();
    std::fs::write(dir.join("tampered-request.json"), tampered.to_string()).unwrap();
    let submit = |req: &str| {
        Command::new(BIN).args(["enroll-submit", "--rpc", &rpc0, "--key", &format!("{d}/faucet.json"), "--request", req]).current_dir(&dir).output().unwrap()
    };
    let refused = submit(&format!("{d}/tampered-request.json"));
    assert!(!refused.status.success() && String::from_utf8_lossy(&refused.stderr).contains("signature is invalid"), "{refused:?}");
    assert!(submit(&format!("{d}/member-request.json")).status.success());
    let member: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("member.json")).unwrap()).unwrap();
    let member_id = member["address"].as_str().unwrap().to_string();
    net.wait("member enrolled", 30, || net.get(0, &format!("node/{member_id}")).is_some());
    cli(&["transfer", "--rpc", &rpc0, "--key", &format!("{d}/faucet.json"), "--to", &member_id, "--amount", "10000"], &dir);
    net.wait("member account funded", 30, || net.get(0, &format!("account/{member_id}")).is_some_and(|a| a["balance"] == 10000));
    let genesis_hash = net.get(0, "status").unwrap()["genesis_hash"].as_str().unwrap().to_string();
    let agent_cfg = |pin: &str| {
        serde_json::json!({
            "node_key_file": "member.json",
            "rpc": ["http://127.0.0.1:9", net.rpc(1), net.rpc(2)],
            "genesis_hash": pin,
            "lease_ms": 5000,
            "renew_every_ms": 1500,
        })
        .to_string()
    };
    std::fs::write(dir.join("agent-wrong.json"), agent_cfg(&"00".repeat(32))).unwrap();
    let wrong = Command::new(AGENT).args(["--config", dir.join("agent-wrong.json").to_str().unwrap(), "--once"]).output().unwrap();
    assert_eq!(wrong.status.code(), Some(1), "agent must refuse an RPC serving another genesis");
    std::fs::write(dir.join("agent.json"), agent_cfg(&genesis_hash)).unwrap();
    let spawn_agent = || {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("agent.log")).unwrap();
        Command::new(AGENT).args(["--config", dir.join("agent.json").to_str().unwrap()]).stdout(Stdio::null()).stderr(log).spawn().unwrap()
    };
    let member_seq = || net.get(0, &format!("node/{member_id}")).and_then(|n| n["heartbeat_sequence"].as_u64()).unwrap_or(0);
    let mut agent = spawn_agent();
    net.wait("agent keeps the member active", 60, || member_seq() >= 2 && net.get(0, &format!("node/{member_id}")).unwrap()["status"] == "active");
    agent.kill().unwrap();
    agent.wait().unwrap();
    let before_restart = member_seq();
    let mut agent = spawn_agent();
    net.wait("agent resumes the sequence after a restart", 60, || member_seq() >= before_restart + 2);
    cli(&["revoke", "--rpc", &rpc0, "--key", &format!("{d}/faucet.json"), "--node", &member_id], &dir);
    let t = Instant::now();
    let exit = loop {
        if let Some(status) = agent.try_wait().unwrap() {
            break status;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "agent kept running after revocation");
        std::thread::sleep(Duration::from_millis(300));
    };
    assert_eq!(exit.code(), Some(4), "revocation is final: exit status 4");
    assert_eq!(net.get(0, &format!("node/{member_id}")).unwrap()["status"], "revoked");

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

    // Compact proposals (T5): proposals carry transaction hashes, and peers rebuild blocks from
    // their mempools. Three bursts of 5 transfers (~5.3 KB each) must save at least their size
    // for each of the 3 peers a proposal goes to, and every node must rebuild proposals.
    let propagation = |i: usize| net.get(i, "status").unwrap()["propagation"].clone();
    let saved = || -> u64 {
        (0..4)
            .map(|i| {
                let p = propagation(i);
                p["full_bytes_equivalent"].as_u64().unwrap() - p["compact_bytes_sent"].as_u64().unwrap()
            })
            .sum()
    };
    let saved_before = saved();
    let senders: Vec<String> = std::iter::once(format!("{d}/faucet.json")).chain((0..4).map(|i| format!("{d}/node{i}/key.json"))).collect();
    for _ in 0..3 {
        for (j, key) in senders.iter().enumerate() {
            cli(&["transfer", "--rpc", &net.rpc(j % 4), "--key", key, "--to", &node_id, "--amount", "1"], &dir);
        }
        net.wait("burst finalised on every node", 30, || (0..4).all(|i| net.get(i, "status").is_some_and(|s| s["mempool"] == 0)));
    }
    let saved_now = saved();
    assert!(saved_now - saved_before >= 15 * 5_000 * 3, "compact proposals saved only {} bytes", saved_now - saved_before);
    for i in 0..4 {
        let p = propagation(i);
        assert!(p["rebuilt_locally"].as_u64().unwrap() + p["rebuilt_after_fetch"].as_u64().unwrap() > 0, "node{i} rebuilt no proposals: {p}");
    }

    // Crash tolerance: 3 of 4 keep finalising.
    net.stop(3);
    let before = net.height(0);
    net.wait("progress with node3 down", 60, || net.height(0) >= before + 5);

    // Restart: node3 resumes from its state snapshot, re-executes only the blocks after it, then
    // catches up via certified sync. Its DePIN state and receipt proofs survive the restart.
    assert!(dir.join("node3/data/state.snap").exists(), "node3 wrote no snapshot");
    net.start(3);
    net.wait("node3 caught up", 90, || net.height(3) + 1 >= net.height(0) && net.height(3) > before + 5);
    let h = net.height(3) - 1;
    assert_eq!(net.block_hash(3, h).unwrap(), net.block_hash(0, h).unwrap(), "restarted node diverged");
    assert!(last_start(&net, 3).0 > 0, "node3 did not restore from its snapshot");
    assert_eq!(net.get(3, &format!("contribution/{event}")).unwrap()["status"], "accepted");
    let verified = cli(&["verify-receipt", "--rpc", &net.rpc(3), "--genesis", &format!("{d}/genesis.json"), "--event", &event], &dir);
    assert!(verified.contains("receipt VALID"), "{verified}");

    // A corrupt snapshot is ignored with a warning: full replay, same chain.
    net.stop(3);
    let snap = dir.join("node3/data/state.snap");
    let mut bytes = std::fs::read(&snap).unwrap();
    let n = bytes.len();
    bytes[n / 2] ^= 0xff;
    std::fs::write(&snap, bytes).unwrap();
    // ...and the log ends in half a record, as after a crash mid-append: it's truncated away.
    let mut log = std::fs::OpenOptions::new().append(true).open(dir.join("node3/data/blocks.log")).unwrap();
    std::io::Write::write_all(&mut log, &[200, 1, 0, 0, 7, 7, 7]).unwrap();
    drop(log);
    net.start(3);
    net.wait("node3 back after full replay", 90, || net.height(3) + 1 >= net.height(0) && net.height(3) > h);
    let (restored, replayed) = last_start(&net, 3);
    assert_eq!(restored, 0);
    assert!(replayed >= h, "expected a full replay, got {replayed} blocks");
    let log3 = std::fs::read_to_string(net.log_path(3)).unwrap();
    assert!(log3.contains("ignoring state snapshot") && log3.contains("truncating a torn record"), "{log3}");
    let h = net.height(3) - 1;
    assert_eq!(net.block_hash(3, h).unwrap(), net.block_hash(0, h).unwrap(), "node3 diverged after full replay");
    // Long-pruned blocks are served from disk, identically everywhere.
    for early in [1, 2, h / 2] {
        let reference = net.block_hash(0, early).expect("old block served from disk");
        for i in 1..4 {
            assert_eq!(net.block_hash(i, early).unwrap(), reference, "node{i} disagrees at old height {early}");
        }
    }
    drop(net);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Upgrade drill: validators schedule protocol version 2 on-chain. Three run a binary that
/// implements it and cross the activation height; the fourth runs an old binary and must exit
/// cleanly with an actionable message at the boundary. After its operator "installs" the new
/// release, it replays its log, syncs, and rejoins the same chain.
#[test]
fn upgrade_drill_old_binary_halts_new_binary_continues() {
    let pid = std::process::id() as u16;
    let (p2p_base, rpc_base) = ports(1);
    let dir = std::env::temp_dir().join(format!("civ1-upgrade-{pid}"));
    let _ = std::fs::remove_dir_all(&dir);
    cli(
        &["testnet", "--validators", "4", "--dir", dir.to_str().unwrap(), "--base-p2p", &p2p_base.to_string(), "--base-rpc", &rpc_base.to_string()],
        Path::new("."),
    );
    // This build implements version 2; node3 plays the previous release.
    let old_binary = ["--max-protocol-version", "1"];
    let mut net = Net { dir: dir.clone(), rpc_base, procs: (0..4).map(|_| None).collect() };
    for i in 0..3 {
        net.start(i);
    }
    net.start_with(3, &old_binary);
    net.wait("all nodes past height 3", 90, || (0..4).all(|i| net.height(i) >= 3));
    assert_eq!(net.get(3, "status").unwrap()["supported_protocol_version"], 1);

    let d = dir.to_str().unwrap();
    let activation = net.height(0) + 30;
    for i in 0..3 {
        let key = format!("{d}/node{i}/key.json");
        cli(&["signal-upgrade", "--rpc", &net.rpc(i), "--key", &key, "--version", "2", "--height", &activation.to_string()], &dir);
    }
    net.wait("upgrade scheduled on every node", 30, || {
        (0..4).all(|i| net.get(i, "status").is_some_and(|s| s["scheduled_upgrade"]["activation_height"] == activation))
    });

    net.wait("upgraded validators cross the activation height", 120, || (0..3).all(|i| net.height(i) >= activation + 3));
    for i in 0..3 {
        assert_eq!(net.get(i, "status").unwrap()["protocol_version"], 2);
    }
    assert_eq!(net.get(0, &format!("block/{activation}")).unwrap()["block"]["header"]["protocol_version"], 2);

    // Version 2 prices fees by size: the old flat fee is refused; the CLI's default pays enough.
    let key0 = format!("{d}/node0/key.json");
    let to = cli(&["keygen", "--out", &format!("{d}/payee.json")], &dir).trim().to_string();
    let flat = Command::new(BIN).args(["transfer", "--rpc", &net.rpc(0), "--key", &key0, "--fee", "10", "--to", &to, "--amount", "1"]).output().unwrap();
    assert!(!flat.status.success() && String::from_utf8_lossy(&flat.stderr).contains("fee below minimum"), "{flat:?}");
    cli(&["transfer", "--rpc", &net.rpc(0), "--key", &key0, "--to", &to, "--amount", "1"], &dir);
    net.wait("sized-fee transfer finalised", 30, || net.get(0, &format!("account/{to}")).unwrap()["balance"] == 1);

    // The old binary exited on its own, at the boundary, saying what to do.
    let t = Instant::now();
    let exit = loop {
        if let Some(status) = net.procs[3].as_mut().unwrap().try_wait().unwrap() {
            break status;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "old binary kept running past the upgrade");
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(exit.code(), Some(3), "a clean upgrade halt exits with status 3 so supervisors don't restart it");
    net.procs[3] = None;
    let log = std::fs::read_to_string(net.log_path(3)).unwrap();
    assert!(log.contains("halted for protocol upgrade") && log.contains(&format!("block {activation} requires protocol version 2")), "{log}");

    // Operator installs the new release: replay, sync, rejoin, same chain.
    net.start(3);
    net.wait("upgraded node3 rejoins past the boundary", 90, || net.height(3) >= activation + 3);
    for h in [activation - 1, activation, activation + 1] {
        assert_eq!(net.block_hash(3, h).unwrap(), net.block_hash(0, h).unwrap(), "node3 diverged at height {h}");
    }
    drop(net);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Peer authentication: validators admit only validators and their configured trusted peers.
/// A trusted full node syncs; a stranger with a valid key and the right genesis gets nothing; a
/// peer pinned to the wrong identity is refused.
#[test]
fn only_authenticated_validators_and_trusted_peers_are_admitted() {
    let pid = std::process::id() as u16;
    let (p2p_base, rpc_base) = ports(2);
    let dir = std::env::temp_dir().join(format!("civ1-peers-{pid}"));
    let _ = std::fs::remove_dir_all(&dir);
    cli(
        &["testnet", "--validators", "4", "--dir", dir.to_str().unwrap(), "--base-p2p", &p2p_base.to_string(), "--base-rpc", &rpc_base.to_string()],
        Path::new("."),
    );
    let read = |p: &Path| -> Value { serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap() };
    let addr_of = |p: &Path| read(p)["address"].as_str().unwrap().to_string();
    let validators: Vec<String> = (0..4).map(|i| addr_of(&dir.join(format!("node{i}/key.json")))).collect();

    // Two extra identities: a full node the validators trust, and a stranger.
    for (i, name) in [(4, "trusted"), (5, "stranger")] {
        let nd = dir.join(format!("node{i}"));
        std::fs::create_dir_all(&nd).unwrap();
        cli(&["keygen", "--out", nd.join("key.json").to_str().unwrap()], &dir);
        let mut peers: Vec<String> = (0..4).map(|j| format!("{}@127.0.0.1:{}", validators[j], p2p_base as usize + j)).collect();
        if name == "trusted" {
            // Pin validator 0's address to validator 1's identity: that connection must be refused.
            peers[0] = format!("{}@127.0.0.1:{}", validators[1], p2p_base);
        }
        let cfg = serde_json::json!({
            "name": name, "key_file": "key.json", "genesis_file": "../genesis.json", "data_dir": "data",
            "p2p_listen": format!("127.0.0.1:{}", p2p_base as usize + i), "rpc_listen": format!("127.0.0.1:{}", rpc_base as usize + i),
            "peers": peers,
        });
        std::fs::write(nd.join("config.json"), serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
    }
    let trusted = addr_of(&dir.join("node4/key.json"));
    for i in 0..4 {
        let p = dir.join(format!("node{i}/config.json"));
        let mut cfg = read(&p);
        cfg["trusted_peers"] = serde_json::json!([trusted]);
        std::fs::write(&p, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
    }

    // Validator 0 runs from an encrypted key: encrypt, delete the plaintext, point the config at a
    // password file.
    let pw = "testnet-0 key password";
    let (plain, enc) = (dir.join("node0/key.json"), dir.join("node0/key.enc.json"));
    cli_env(&["key-encrypt", "--key", plain.to_str().unwrap(), "--out", enc.to_str().unwrap()], &dir, &[("CIV1_KEY_PASSWORD", pw)]);
    std::fs::remove_file(&plain).unwrap();
    std::fs::write(dir.join("node0/key.password"), format!("{pw}\n")).unwrap();
    assert!(!std::fs::read_to_string(&enc).unwrap().contains("\"seed\""), "no plaintext seed on disk");
    let cfg_path = dir.join("node0/config.json");
    let mut cfg = read(&cfg_path);
    cfg["key_file"] = serde_json::json!("key.enc.json");
    cfg["key_password_file"] = serde_json::json!("key.password");
    std::fs::write(&cfg_path, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

    let mut net = Net { dir: dir.clone(), rpc_base, procs: (0..6).map(|_| None).collect() };
    for i in 0..6 {
        net.start(i);
    }
    net.wait("validators past height 5", 90, || (0..4).all(|i| net.height(i) >= 5));
    assert_eq!(net.get(0, "status").unwrap()["validator"], validators[0], "validator 0 unlocked its encrypted key");
    net.wait("trusted full node syncs", 60, || net.height(4) >= 5);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(net.height(5), 0, "the stranger must not receive a single block");

    let log = |i: usize| std::fs::read_to_string(net.log_path(i)).unwrap_or_default();
    assert!((0..4).any(|i| log(i).contains("is not a validator or trusted peer")), "validators must log the refusal");
    assert!(log(4).contains(&format!("expected {}", validators[1])), "the wrong pin must be refused: {}", log(4));
    drop(net);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Genesis ceremony without moving private keys: operators export public keys; the coordinator
/// builds the genesis from those and the fee-recipient file; the result passes the node's checks.
#[test]
fn genesis_from_exported_public_keys() {
    let dir = std::env::temp_dir().join(format!("civ1-genesis-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.to_str().unwrap();
    let mut args: Vec<String> = vec!["genesis".into(), "--chain-id".into(), "civ1-testnet-0".into()];
    for i in 0..4 {
        cli(&["keygen", "--out", &format!("{d}/v{i}.json")], &dir);
        cli(&["export-pubkey", "--key", &format!("{d}/v{i}.json"), "--out", &format!("{d}/v{i}.pub.json")], &dir);
        let exported = std::fs::read_to_string(dir.join(format!("v{i}.pub.json"))).unwrap();
        assert!(!exported.contains("seed"), "the exported file carries no secret");
        args.extend(["--validator".into(), format!("val{i}={d}/v{i}.pub.json")]);
    }
    // Fee recipients, as a ceremony does it: each recipient exports its public key, and the
    // coordinator collects the exported files into one.
    let mut exported: Vec<Value> = Vec::new();
    for i in 0..14 {
        cli(&["keygen", "--out", &format!("{d}/r{i}.json")], &dir);
        cli(&["export-pubkey", "--key", &format!("{d}/r{i}.json"), "--out", &format!("{d}/r{i}.pub.json")], &dir);
        exported.push(serde_json::from_str(&std::fs::read_to_string(dir.join(format!("r{i}.pub.json"))).unwrap()).unwrap());
    }
    let recipients = serde_json::json!({ "platform": exported[0], "developers": &exported[1..] });
    std::fs::write(dir.join("economics.json"), recipients.to_string()).unwrap();

    // The faucet is named by its exported public key, so its address is derived, not copied.
    let faucet = cli(&["keygen", "--out", &format!("{d}/faucet.json")], &dir).trim().to_string();
    cli(&["export-pubkey", "--key", &format!("{d}/faucet.json"), "--out", &format!("{d}/faucet.pub.json")], &dir);
    let common = args.clone();
    args.extend([
        "--economics".into(),
        format!("{d}/economics.json"),
        "--faucet".into(),
        format!("{d}/faucet.pub.json"),
        "--out".into(),
        format!("{d}/genesis.json"),
    ]);
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = cli(&argv, &dir);
    assert!(out.contains("genesis hash") && out.contains("with 4 validators") && out.contains(&format!("faucet {faucet}")), "{out}");

    let g: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("genesis.json")).unwrap()).unwrap();
    assert_eq!(g["validators"].as_array().unwrap().len(), 4);
    assert_eq!(g["params"]["min_upgrade_lead_blocks"], 3600, "production lead time by default");
    let accounts = g["accounts"].as_array().unwrap();
    let total: u128 = accounts.iter().map(|a| a["balance"].as_u64().unwrap() as u128).sum();
    assert_eq!(total, 1_000_000_000u128 * 1_000_000_000, "exactly 1B CIV1");
    for r in &exported {
        assert!(accounts.iter().any(|a| a["address"] == r["address"]), "every recipient is funded at its derived address");
    }

    // What a genesis must refuse. `genesis` runs it with the given recipients arguments.
    let genesis = |name: &str, recipients_args: &[&str]| {
        let mut a: Vec<String> = common.clone();
        a.extend(recipients_args.iter().map(|x| x.to_string()));
        a.extend(["--out".into(), format!("{d}/{name}.json")]);
        Command::new(BIN).args(&a).output().unwrap()
    };
    let stderr = |o: &std::process::Output| String::from_utf8_lossy(&o.stderr).to_string();
    let write = |name: &str, v: &Value| {
        std::fs::write(dir.join(name), v.to_string()).unwrap();
        format!("{d}/{name}")
    };

    // A malformed recipients file.
    let bad = genesis("g-bad", &["--economics", &write("bad.json", &serde_json::json!({ "platform": "00", "developers": [] }))]);
    assert!(!bad.status.success());

    // Bare addresses can't be checked against a key: refused, unless the coordinator insists.
    let addresses: Vec<&Value> = exported.iter().map(|r| &r["address"]).collect();
    let bare = write("bare.json", &serde_json::json!({ "platform": addresses[0], "developers": &addresses[1..] }));
    let refused = genesis("g-bare", &["--economics", &bare]);
    assert!(
        !refused.status.success() && stderr(&refused).contains("bare address") && stderr(&refused).contains("--unverified-recipients"),
        "{}",
        stderr(&refused)
    );
    assert!(!dir.join("g-bare.json").exists(), "no genesis is written when the recipients are refused");
    assert!(genesis("g-bare-ok", &["--economics", &bare, "--unverified-recipients"]).status.success());

    // An address that isn't its public key's: what a file from before the address domain changed
    // would carry. Refused whatever the flag says.
    let mut stale = recipients.clone();
    stale["developers"][3]["address"] = Value::String("ab".repeat(32));
    let stale = write("stale.json", &stale);
    for extra in [&[][..], &["--unverified-recipients"][..]] {
        let o = genesis("g-stale", &[&["--economics", &stale][..], extra].concat());
        assert!(!o.status.success() && stderr(&o).contains("developer 4") && stderr(&o).contains("not the address of its public key"), "{}", stderr(&o));
    }

    // A testnet genesis generates its recipients, and writes their public halves in the form
    // `--economics` takes, so the same allocation can be rebuilt from them.
    let generated = genesis("g-generated", &["--generate-recipients", &format!("{d}/recipients")]);
    assert!(generated.status.success(), "{}", stderr(&generated));
    assert!(dir.join("recipients/platform.json").exists() && dir.join("recipients/developer-13.json").exists());
    assert!(genesis("g-rebuilt", &["--economics", &format!("{d}/recipients/economics.json")]).status.success());
    let both = genesis("g-both", &["--economics", &bare, "--generate-recipients", &format!("{d}/recipients2")]);
    assert!(!both.status.success(), "--economics and --generate-recipients exclude each other");
    assert!(!genesis("g-neither", &[]).status.success(), "one of them is required");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A key file from before the rename names an address its key no longer has. Every command
/// refuses it, with the way out; `key-upgrade` corrects the file and changes nothing else.
#[test]
fn a_key_file_naming_a_stale_address_is_refused_until_upgraded() {
    let dir = std::env::temp_dir().join(format!("civ1-stale-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.to_str().unwrap();
    let key = format!("{d}/k.json");
    let address = cli(&["keygen", "--out", &key], &dir).trim().to_string();
    let fresh: Value = serde_json::from_str(&std::fs::read_to_string(&key).unwrap()).unwrap();
    assert_eq!(fresh["address"], address.as_str());

    let mut stale = fresh.clone();
    let old_address = "cd".repeat(32);
    stale["address"] = Value::String(old_address.clone());
    std::fs::write(&key, stale.to_string()).unwrap();

    let export = Command::new(BIN).args(["export-pubkey", "--key", &key, "--out", &format!("{d}/k.pub.json")]).output().unwrap();
    let err = String::from_utf8_lossy(&export.stderr).to_string();
    assert!(!export.status.success() && err.contains(&old_address) && err.contains(&address) && err.contains("key-upgrade"), "{err}");
    assert!(!dir.join("k.pub.json").exists(), "nothing is exported from a stale file");
    let transfer = Command::new(BIN).args(["transfer", "--rpc", "http://127.0.0.1:1", "--key", &key, "--to", &address, "--amount", "1"]).output().unwrap();
    assert!(!transfer.status.success() && String::from_utf8_lossy(&transfer.stderr).contains("key-upgrade"), "refused before anything is signed or sent");

    let upgraded = cli(&["key-upgrade", "--key", &key], &dir);
    assert!(upgraded.starts_with(&address) && upgraded.contains(&old_address), "{upgraded}");
    let after: Value = serde_json::from_str(&std::fs::read_to_string(&key).unwrap()).unwrap();
    assert_eq!(after, fresh, "only the address changed");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600, "still readable by its owner only");
    }
    assert!(cli(&["key-upgrade", "--key", &key], &dir).contains("already current"));
    assert_eq!(cli(&["export-pubkey", "--key", &key, "--out", &format!("{d}/k.pub.json")], &dir).trim(), address);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Minimal HTTP POST of a JSON body with an `X-Forwarded-For` header; returns (status, body).
fn http_post(port: u16, path: &str, body: &str, forwarded_for: &str) -> (u16, Value) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nX-Forwarded-For: {forwarded_for}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let status = out[9..12].parse().unwrap();
    let json = out.split_once("\r\n\r\n").map_or("null", |(_, b)| b);
    (status, serde_json::from_str(json).unwrap_or(Value::Null))
}

#[test]
fn faucet_sends_once_per_address_and_ip() {
    let pid = std::process::id() as u16;
    let (p2p_base, rpc_base) = ports(3);
    let faucet_port = rpc_base + 6;
    let dir = std::env::temp_dir().join(format!("civ1-faucet-{pid}"));
    let _ = std::fs::remove_dir_all(&dir);
    cli(
        &["testnet", "--validators", "4", "--dir", dir.to_str().unwrap(), "--base-p2p", &p2p_base.to_string(), "--base-rpc", &rpc_base.to_string()],
        Path::new("."),
    );
    let mut net = Net { dir: dir.clone(), rpc_base, procs: (0..4).map(|_| None).collect() };
    for i in 0..4 {
        net.start(i);
    }
    net.wait("chain past height 2", 90, || net.height(0) >= 2);

    // node0's validator account (1,000 CIV1 for fees) stands in for the faucet key.
    let unit = 1_000_000_000u64;
    let cfg = serde_json::json!({
        "key_file": dir.join("node0/key.json"),
        "rpc": net.rpc(0),
        "listen": format!("127.0.0.1:{faucet_port}"),
        "amount": unit,
        "cooldown_secs": 3600,
        "state_file": "faucet-state.json",
        "trust_forwarded_for": true,
    });
    std::fs::write(dir.join("faucet.json"), cfg.to_string()).unwrap();
    let spawn = || {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("faucet.log")).unwrap();
        Command::new(FAUCET).args(["--config", dir.join("faucet.json").to_str().unwrap()]).stdout(Stdio::null()).stderr(log).spawn().unwrap()
    };
    let up = || std::net::TcpStream::connect(("127.0.0.1", faucet_port)).is_ok();
    let mut faucet = spawn();
    net.wait("faucet listening", 30, up);
    assert!(http_get(faucet_port, "/").contains("CIV1 Faucet"));
    let info: Value = serde_json::from_str(http_get(faucet_port, "/info").split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(info["amount"], unit);

    let d = dir.to_str().unwrap();
    let addr = |name: &str| cli(&["keygen", "--out", &format!("{d}/{name}.json")], &dir).trim().to_string();
    let (a, b, c) = (addr("a"), addr("b"), addr("c"));
    let claim = |to: &str, ip: &str| http_post(faucet_port, "/claim", &format!(r#"{{"address":"{to}"}}"#), ip);

    // Two claims back to back: the second uses the next nonce while the first is still pending.
    let (s, v) = claim(&a, "198.51.100.1");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["amount"], unit);
    let (s, v) = claim(&b, "198.51.100.2");
    assert_eq!(s, 200, "{v}");

    // Once per address and once per IP; malformed addresses are refused.
    let (s, v) = claim(&a, "198.51.100.3");
    assert_eq!(s, 429, "same address again: {v}");
    assert!(v["retry_after_secs"].as_u64().unwrap() > 3500);
    let (s, _) = claim(&c, "198.51.100.1");
    assert_eq!(s, 429, "same IP again");
    let (s, _) = claim("not-an-address", "198.51.100.4");
    assert_eq!(s, 400);

    let balance = |who: &str| net.get(0, &format!("account/{who}")).and_then(|v| v["balance"].as_u64()).unwrap_or(0);
    net.wait("both claims finalised", 60, || balance(&a) == unit && balance(&b) == unit);

    // The claim record survives a restart.
    faucet.kill().unwrap();
    faucet.wait().unwrap();
    net.wait("faucet stopped", 10, || !up());
    let mut faucet = spawn();
    net.wait("faucet back", 30, up);
    let (s, _) = claim(&a, "198.51.100.5");
    assert_eq!(s, 429, "cooldown remembered across restarts");
    let (s, v) = claim(&c, "198.51.100.6");
    assert_eq!(s, 200, "{v}");
    net.wait("third claim finalised", 60, || balance(&c) == unit);

    faucet.kill().unwrap();
    let _ = faucet.wait();
    drop(net);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Protocols v3 to v5 over real processes: the network upgrades v1 → v2 → v3 in place, validators
/// name a bridge committee and list an asset with `vote-bridge`, two of three members confirm a
/// deposit, the minted asset is withdrawn; then v4, a pool seeded from the liquidity bucket, and a
/// swap; then v5 (FRX), which registers the pool and the 137 countries, a routed swap, and a pool
/// paused by one validator. All through the CLI and RPC.
#[test]
fn bridge_and_exchange_over_rpc_through_protocol_5() {
    let pid = std::process::id() as u16;
    let (p2p_base, rpc_base) = ports(4);
    let dir = std::env::temp_dir().join(format!("civ1-bridge-{pid}"));
    let _ = std::fs::remove_dir_all(&dir);
    cli(
        &["testnet", "--validators", "4", "--dir", dir.to_str().unwrap(), "--base-p2p", &p2p_base.to_string(), "--base-rpc", &rpc_base.to_string()],
        Path::new("."),
    );
    let mut net = Net { dir: dir.clone(), rpc_base, procs: (0..4).map(|_| None).collect() };
    for i in 0..4 {
        net.start(i);
    }
    net.wait("chain past height 2", 90, || net.height(0) >= 2);
    let d = dir.to_str().unwrap();
    let rpc = net.rpc(0);
    let status = |k: &str| net.get(0, "status").unwrap()[k].clone();

    for version in [2u64, 3] {
        let at = net.height(0) + 25; // local testnets need a 20-block lead
        for i in 0..3 {
            cli(
                &[
                    "signal-upgrade",
                    "--rpc",
                    &net.rpc(i),
                    "--key",
                    &format!("{d}/node{i}/key.json"),
                    "--version",
                    &version.to_string(),
                    "--height",
                    &at.to_string(),
                ],
                &dir,
            );
        }
        net.wait(&format!("protocol {version} active"), 120, || status("protocol_version") == version);
    }

    // Committee members and a user, funded from the local faucet one transfer at a time (the CLI
    // takes the nonce from finalised state).
    let key = |name: &str| cli(&["keygen", "--out", &format!("{d}/{name}.json")], &dir).trim().to_string();
    let (m0, m1, m2, alice) = (key("m0"), key("m1"), key("m2"), key("alice"));
    let civ1 = |who: &str| net.get(0, &format!("account/{who}")).and_then(|a| a["balance"].as_u64()).unwrap_or(0);
    for who in [&m0, &m1, &m2, &alice] {
        cli(&["transfer", "--rpc", &rpc, "--key", &format!("{d}/faucet.json"), "--to", who, "--amount", "1000000000"], &dir);
        net.wait("member funded", 30, || civ1(who) > 0);
    }

    let vote = |name: &str, proposal: Value| {
        let file = format!("{d}/{name}.json");
        std::fs::write(&file, proposal.to_string()).unwrap();
        for i in 0..3 {
            cli(&["vote-bridge", "--rpc", &net.rpc(i), "--key", &format!("{d}/node{i}/key.json"), "--proposal", &file], &dir);
        }
    };
    let public_key = |name: &str| -> Value {
        serde_json::from_str::<Value>(&std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap()).unwrap()["public_key"].clone()
    };
    vote(
        "committee",
        serde_json::json!({ "nonce": 0, "action": { "type": "set_committee", "committee": {
            "members": [public_key("m0"), public_key("m1"), public_key("m2")],
            "eth_signers": [format!("0x{}", "41".repeat(20)), format!("0x{}", "42".repeat(20)), format!("0x{}", "43".repeat(20))],
            "threshold": 2, "eth_chain_id": 11155111, "vault": format!("0x{}", "aa".repeat(20)) } } }),
    );
    net.wait("committee named", 30, || net.get(0, "bridge").is_some_and(|b| b["threshold"] == 2));
    vote(
        "listing",
        serde_json::json!({ "nonce": 0, "action": { "type": "list_asset", "symbol": "USDC", "decimals": 6,
            "origin_token": format!("0x{}", "1c".repeat(20)), "supply_cap": 1_000_000_000_000u64, "daily_limit": 1_000_000_000u64 } }),
    );
    net.wait("USDC listed", 30, || net.get(0, "assets").is_some_and(|a| a.as_array().is_some_and(|a| a.len() == 1)));
    let usdc = net.get(0, "assets").unwrap()[0]["id"].as_str().unwrap().to_string();

    // Two of three members confirm deposit 0: minted once.
    let balance = |who: &str| net.get(0, &format!("asset/{usdc}/balance/{who}")).and_then(|b| b["amount"].as_u64()).unwrap_or(0);
    for m in ["m0", "m1"] {
        cli(
            &[
                "confirm-deposit",
                "--rpc",
                &rpc,
                "--key",
                &format!("{d}/{m}.json"),
                "--asset",
                &usdc,
                "--deposit-id",
                "0",
                "--to",
                &alice,
                "--amount",
                "5000000",
            ],
            &dir,
        );
        std::thread::sleep(Duration::from_millis(300));
    }
    net.wait("deposit minted", 30, || balance(&alice) == 5_000_000);
    assert_eq!(net.get(0, &format!("deposit/{usdc}/0")).unwrap()["amount"], 5_000_000);
    let late = Command::new(BIN)
        .args([
            "confirm-deposit",
            "--rpc",
            &rpc,
            "--key",
            &format!("{d}/m2.json"),
            "--asset",
            &usdc,
            "--deposit-id",
            "0",
            "--to",
            &alice,
            "--amount",
            "5000000",
        ])
        .output()
        .unwrap();
    assert!(!late.status.success() && String::from_utf8_lossy(&late.stderr).contains("already minted"), "{late:?}");

    // Withdraw part of it to Ethereum: burned on Civ1, queued for the committee.
    let eth = format!("0x{}", "77".repeat(20));
    cli(&["withdraw", "--rpc", &rpc, "--key", &format!("{d}/alice.json"), "--asset", &usdc, "--amount", "2000000", "--eth-recipient", &eth], &dir);
    net.wait("withdrawal recorded", 30, || net.get(0, &format!("withdrawals/{usdc}")).is_some_and(|w| w.as_array().is_some_and(|w| w.len() == 1)));
    let w = &net.get(0, &format!("withdrawals/{usdc}")).unwrap()[0];
    assert_eq!((w["amount"].as_u64(), w["eth_recipient"].as_str()), (Some(2_000_000), Some(eth.as_str())));
    assert_eq!(balance(&alice), 3_000_000);
    assert_eq!(net.get(0, &format!("asset/{usdc}")).unwrap()["supply"], 3_000_000);

    // Protocol v4: validators seed a pool from the liquidity bucket, then a swap clears at the end
    // of its block.
    let at = net.height(0) + 25;
    for i in 0..3 {
        cli(&["signal-upgrade", "--rpc", &net.rpc(i), "--key", &format!("{d}/node{i}/key.json"), "--version", "4", "--height", &at.to_string()], &dir);
    }
    net.wait("protocol 4 active", 120, || status("protocol_version") == 4);
    let bucket = civ1_core::economics::liquidity_bridge().to_string();
    cli(&["asset-transfer", "--rpc", &rpc, "--key", &format!("{d}/alice.json"), "--asset", &usdc, "--to", &bucket, "--amount", "2000000"], &dir);
    net.wait("bucket funded", 30, || balance(&bucket) == 2_000_000);
    vote(
        "seed",
        serde_json::json!({ "nonce": 0, "action": { "type": "seed_pool", "asset": usdc, "civ1": 2_000_000_000u64, "asset_amount": 2_000_000u64, "max_asset_reserve": 1_000_000_000u64 } }),
    );
    net.wait("pool seeded", 30, || net.get(0, &format!("pool/{usdc}")).is_some_and(|p| p["asset_reserve"] == 2_000_000));
    let out =
        cli(&["swap", "--rpc", &rpc, "--key", &format!("{d}/m0.json"), "--asset", &usdc, "--direction", "civ1-for-asset", "--amount-in", "10000000"], &dir);
    assert!(out.contains("min_out"), "{out}");
    net.wait("swap filled", 30, || balance(&m0) > 0);
    let pool = net.get(0, &format!("pool/{usdc}")).unwrap();
    assert_eq!(pool["civ1_reserve"], 2_010_000_000u64);
    assert_eq!(pool["asset_reserve"].as_u64().unwrap(), 2_000_000 - balance(&m0));

    // Protocol v5: FRX registers the pool and the countries; a route through the router; one
    // validator pauses the pool, and routes into it are refused.
    let at = net.height(0) + 25;
    for i in 0..3 {
        cli(&["signal-upgrade", "--rpc", &net.rpc(i), "--key", &format!("{d}/node{i}/key.json"), "--version", "5", "--height", &at.to_string()], &dir);
    }
    net.wait("protocol 5 active", 120, || status("protocol_version") == 5);
    let frx = net.get(0, "frx").unwrap();
    assert_eq!((frx["active"].as_bool(), frx["pools"].as_u64(), frx["countries"].as_u64()), (Some(true), Some(1), Some(137)));
    let factory = &net.get(0, &format!("frx/pool/{usdc}")).unwrap()["factory"];
    assert_eq!(factory["status"], "ACTIVE");
    let countries = net.get(0, "civ1/countries").unwrap();
    assert_eq!((countries["schema"].as_str(), countries["count"].as_u64()), (Some("CIV1-COUNTRY-REGISTRY-1.0"), Some(137)));
    assert_eq!(countries["countries"][0]["iso_alpha2"], "US");
    assert!(countries["countries"][0]["bank_account_address"].as_str().is_some_and(|a| a.len() == 64), "a real account in place of TBD");
    assert_eq!(net.get(0, "civ1/dex").unwrap()["listings"].as_array().map(Vec::len), Some(0), "no country has liquidity yet");

    let before = balance(&m1);
    let out = cli(&["route-swap", "--rpc", &rpc, "--key", &format!("{d}/m1.json"), "--input", "civ1", "--output", &usdc, "--amount-in", "10000000"], &dir);
    assert!(out.contains("min_out"), "{out}");
    net.wait("route filled", 30, || balance(&m1) > before);

    cli(&["pause-pool", "--rpc", &rpc, "--key", &format!("{d}/node3/key.json"), "--asset", &usdc], &dir);
    net.wait("pool paused", 30, || net.get(0, &format!("frx/pool/{usdc}")).is_some_and(|p| p["factory"]["status"] == "PAUSED"));
    let refused = Command::new(BIN)
        .args([
            "route-swap",
            "--rpc",
            &rpc,
            "--key",
            &format!("{d}/m1.json"),
            "--input",
            "civ1",
            "--output",
            &usdc,
            "--amount-in",
            "10000000",
            "--min-out",
            "1",
        ])
        .output()
        .unwrap();
    assert!(!refused.status.success() && String::from_utf8_lossy(&refused.stderr).contains("paused"), "{refused:?}");

    drop(net);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Foundry's `anvil`, `forge` and `cast`, from `FOUNDRY_BIN`, `~/.foundry/bin` or `PATH`.
fn foundry(tool: &str) -> Option<PathBuf> {
    let exe = format!("{tool}{}", std::env::consts::EXE_SUFFIX);
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".foundry/bin"));
    let path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    std::env::var_os("FOUNDRY_BIN").map(PathBuf::from).into_iter().chain(home).chain(path).map(|d| d.join(&exe)).find(|p| p.is_file())
}

fn run_tool(tool: &Path, args: &[&str], dir: &Path) -> String {
    let out = Command::new(tool).args(args).current_dir(dir).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{} {args:?} failed: {stdout}{}", tool.display(), String::from_utf8_lossy(&out.stderr));
    stdout
}

/// The relayer against a real EVM: anvil runs the real `Civ1Vault` and a mock USDC, and three
/// committee members run `civ1-bridge` against a four-validator testnet at protocol 3. A
/// deposit on the EVM side is minted on Civ1 and a withdrawal is released on the EVM side with
/// no manual step; then a release that Civ1 never recorded, forged by two signers, makes the
/// relayers pause the vault and the asset. Skipped when Foundry isn't installed, unless
/// CIV1_REQUIRE_FOUNDRY is set: then it fails instead.
#[test]
fn bridge_relayers_move_usdc_both_ways_and_pause_on_a_forged_release() {
    const BRIDGE: &str = env!("CARGO_BIN_EXE_civ1-bridge");
    let (Some(anvil), Some(forge), Some(cast)) = (foundry("anvil"), foundry("forge"), foundry("cast")) else {
        // A skipped test reads as a passed one. Where the test is expected to run (CI on Linux
        // sets CIV1_REQUIRE_FOUNDRY), missing tools are a failure.
        assert!(
            std::env::var("CIV1_REQUIRE_FOUNDRY").map_or(true, |v| v.is_empty()),
            "CIV1_REQUIRE_FOUNDRY is set, but anvil, forge and cast were not all found"
        );
        eprintln!("skipped: Foundry (anvil, forge, cast) not found");
        return;
    };
    let pid = std::process::id() as u16;
    let (p2p_base, rpc_base) = ports(5);
    let anvil_port = rpc_base + 6;
    let dir = std::env::temp_dir().join(format!("civ1-relayer-{pid}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.to_str().unwrap().to_string();
    let contracts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts");
    let eth_rpc = format!("http://127.0.0.1:{anvil_port}");

    // Anvil's well-known development keys: 0 deploys and deposits, 1-3 are the committee signers.
    const DEV: [&str; 4] = [
        "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
        "59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d",
        "5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a",
        "7c852118294e51e653712a81e05800f419141751be58f605c371e15141b007a6",
    ];
    let anvil_log = std::fs::File::create(dir.join("anvil.log")).unwrap();
    let anvil_proc =
        Command::new(&anvil).args(["--port", &anvil_port.to_string(), "--chain-id", "84532"]).stdout(anvil_log).stderr(Stdio::null()).spawn().unwrap();
    let mut procs: Vec<Option<Child>> = (0..4).map(|_| None).collect();
    procs.push(Some(anvil_proc));
    cli(&["testnet", "--validators", "4", "--dir", &d, "--base-p2p", &p2p_base.to_string(), "--base-rpc", &rpc_base.to_string()], Path::new("."));
    let mut net = Net { dir: dir.clone(), rpc_base, procs };
    for i in 0..4 {
        net.start(i);
    }
    let started = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", anvil_port)).is_err() {
        assert!(started.elapsed() < Duration::from_secs(30), "anvil didn't start");
        std::thread::sleep(Duration::from_millis(200));
    }

    // Signer addresses, from the relayer's own key import.
    let import = |i: usize| -> String {
        use std::io::Write;
        let mut child = Command::new(BRIDGE)
            .args(["eth-import", "--plaintext", "--out", &format!("{d}/eth{i}.json")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(DEV[i].as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let user_eth = import(0);
    let signers: Vec<String> = (1..4).map(import).collect();

    let pk0 = format!("0x{}", DEV[0]);
    let create = |args: &[&str]| -> String {
        let mut a = vec!["create", "--rpc-url", &eth_rpc, "--private-key", &pk0, "--broadcast"];
        a.extend_from_slice(args);
        let out = run_tool(&forge, &a, &contracts);
        out.lines().find_map(|l| l.strip_prefix("Deployed to: ")).expect("forge create output").trim().to_string()
    };
    let usdc = create(&["test/Civ1Vault.t.sol:MockUSDC"]);
    let signer_list = format!("[{}]", signers.join(","));
    let vault = create(&["src/Civ1Vault.sol:Civ1Vault", "--constructor-args", &usdc, &signer_list, "2", "1000000000000", "1000000000000"]);
    let cast_call = |to: &str, sig: &str, args: &[&str]| -> String {
        let mut a = vec!["call", "--rpc-url", &eth_rpc, to, sig];
        a.extend_from_slice(args);
        run_tool(&cast, &a, &dir).split_whitespace().next().unwrap_or_default().to_string()
    };
    let cast_send = |key: &str, to: &str, sig: &str, args: &[&str]| {
        let pk = format!("0x{key}");
        let mut a = vec!["send", "--rpc-url", &eth_rpc, "--private-key", &pk, to, sig];
        a.extend_from_slice(args);
        run_tool(&cast, &a, &dir);
    };

    // Civ1 at protocol 3, with the committee naming the vault and USDC listed.
    net.wait("chain past height 2", 90, || net.height(0) >= 2);
    for version in [2u64, 3] {
        let at = net.height(0) + 25;
        for i in 0..3 {
            cli(
                &[
                    "signal-upgrade",
                    "--rpc",
                    &net.rpc(i),
                    "--key",
                    &format!("{d}/node{i}/key.json"),
                    "--version",
                    &version.to_string(),
                    "--height",
                    &at.to_string(),
                ],
                &dir,
            );
        }
        net.wait(&format!("protocol {version} active"), 120, || net.get(0, "status").unwrap()["protocol_version"] == version);
    }
    let rpc = net.rpc(0);
    let key = |name: &str| cli(&["keygen", "--out", &format!("{d}/{name}.json")], &dir).trim().to_string();
    let (m0, m1, m2, alice) = (key("m0"), key("m1"), key("m2"), key("alice"));
    let civ1 = |who: &str| net.get(0, &format!("account/{who}")).and_then(|a| a["balance"].as_u64()).unwrap_or(0);
    for who in [&m0, &m1, &m2, &alice] {
        cli(&["transfer", "--rpc", &rpc, "--key", &format!("{d}/faucet.json"), "--to", who, "--amount", "1000000000"], &dir);
        net.wait("account funded", 30, || civ1(who) > 0);
    }
    let vote = |name: &str, proposal: Value| {
        let file = format!("{d}/{name}.json");
        std::fs::write(&file, proposal.to_string()).unwrap();
        for i in 0..3 {
            cli(&["vote-bridge", "--rpc", &net.rpc(i), "--key", &format!("{d}/node{i}/key.json"), "--proposal", &file], &dir);
        }
    };
    let public_key = |name: &str| -> Value {
        serde_json::from_str::<Value>(&std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap()).unwrap()["public_key"].clone()
    };
    vote(
        "committee",
        serde_json::json!({ "nonce": 0, "action": { "type": "set_committee", "committee": {
            "members": [public_key("m0"), public_key("m1"), public_key("m2")],
            "eth_signers": signers, "threshold": 2, "eth_chain_id": 84532, "vault": vault } } }),
    );
    net.wait("committee named", 30, || net.get(0, "bridge").is_some_and(|b| b["threshold"] == 2));
    vote(
        "listing",
        serde_json::json!({ "nonce": 0, "action": { "type": "list_asset", "symbol": "USDC", "decimals": 6,
            "origin_token": usdc, "supply_cap": 1_000_000_000_000u64, "daily_limit": 1_000_000_000u64 } }),
    );
    net.wait("USDC listed", 30, || net.get(0, "assets").is_some_and(|a| a.as_array().is_some_and(|a| a.len() == 1)));
    let asset = net.get(0, "assets").unwrap()[0]["id"].as_str().unwrap().to_string();

    // One relayer per member, each against its own validator's RPC.
    for i in 0..3 {
        let config = serde_json::json!({
            "civ1_key_file": format!("m{i}.json"), "eth_key_file": format!("eth{}.json", i + 1),
            "rpc": net.rpc(i), "eth_rpc": eth_rpc, "vault": vault, "from_block": 0, "eth_head": "latest",
            "poll_secs": 1, "state_file": format!("relayer{i}-state.json"),
        });
        std::fs::write(dir.join(format!("relayer{i}.json")), config.to_string()).unwrap();
        let log = std::fs::File::create(dir.join(format!("relayer{i}.log"))).unwrap();
        let child = Command::new(BRIDGE)
            .args(["run", "--config", dir.join(format!("relayer{i}.json")).to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        net.procs.push(Some(child));
    }

    // Deposit on the EVM side: minted on Civ1 by the relayers.
    cast_send(DEV[0], &usdc, "mint(address,uint256)", &[&user_eth, "10000000"]);
    cast_send(DEV[0], &usdc, "approve(address,uint256)", &[&vault, "10000000"]);
    cast_send(DEV[0], &vault, "deposit(uint256,bytes32)", &["5000000", &format!("0x{alice}")]);
    let balance = |who: &str| net.get(0, &format!("asset/{asset}/balance/{who}")).and_then(|b| b["amount"].as_u64()).unwrap_or(0);
    net.wait("deposit minted on Civ1", 60, || balance(&alice) == 5_000_000);
    assert_eq!(net.get(0, &format!("deposit/{asset}/0")).unwrap()["amount"], 5_000_000);

    // Withdrawal on Civ1: released on the EVM side by the relayers.
    let recipient = format!("0x{}", "77".repeat(20));
    cli(&["withdraw", "--rpc", &rpc, "--key", &format!("{d}/alice.json"), "--asset", &asset, "--amount", "2000000", "--eth-recipient", &recipient], &dir);
    net.wait("withdrawal released on the EVM side", 60, || cast_call(&usdc, "balanceOf(address)(uint256)", &[&recipient]) == "2000000");
    assert_eq!(cast_call(&vault, "released(uint64)(bool)", &["0"]), "true");
    assert_eq!(cast_call(&usdc, "balanceOf(address)(uint256)", &[&vault]), "3000000");
    assert_eq!(net.get(0, &format!("asset/{asset}")).unwrap()["supply"], 3_000_000);
    for i in 0..3 {
        assert!(!std::fs::read_to_string(dir.join(format!("relayer{i}.log"))).unwrap().contains("ALARM"));
    }

    // Two signers release withdrawal 5, which Civ1 never recorded: the relayers pause both sides.
    let thief = format!("0x{}", "66".repeat(20));
    for s in [DEV[1], DEV[2]] {
        cast_send(s, &vault, "approveWithdrawal(uint64,address,uint256)", &["5", &thief, "1000000"]);
    }
    net.wait("vault paused by a relayer", 60, || cast_call(&vault, "paused()(bool)", &[]) == "true");
    net.wait("asset paused on Civ1", 60, || net.get(0, &format!("asset/{asset}")).is_some_and(|a| a["paused"] == true));
    // Whichever relayer saw the forged release first logs the alarm before it pauses anything, so
    // by now at least one log has it. The others may not have polled yet.
    assert!((0..3).any(|i| std::fs::read_to_string(dir.join(format!("relayer{i}.log"))).unwrap().contains("BRIDGE ALARM")));

    drop(net);
    let _ = std::fs::remove_dir_all(&dir);
}
