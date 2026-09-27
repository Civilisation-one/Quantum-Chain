# Testnet-0 on Google Cloud (free trial)

Four validators on Google Cloud, paid for by the **$300 / 90-day free trial** for new accounts.
Everything runs from **Cloud Shell**, the browser terminal in the Google Cloud console with
`gcloud` preinstalled, so you don't need to install anything on your PC. This page covers the
Google Cloud parts; the Tessarq steps are in [README.md](README.md).

## Budget

| Item (per VM, us-central1 list prices; check yours) | ≈ per month |
|---|---|
| `e2-small` (2 shared vCPU, 2 GB) | $12 |
| 50 GB balanced disk | $5 |
| External IPv4 address | $3.65 |
| **4 VMs** | **≈ $83** → about **$250 for 90 days** |

- **Disk:** the block log grows by ~20 KB per block even when idle. With the example config's
  `commit_ms: 4000` (a block every ~4–5 s) that's ~0.4 GB a day, ~36 GB over the trial, so 50 GB
  is enough. Faster blocks fill disks faster: at `commit_ms: 1000` it's ~1.3 GB a day.
- **Memory:** nodes keep only the last `blocks_in_memory` blocks in RAM (default 1,000, a few
  tens of MB), so 2 GB is plenty for Testnet-0.

- Traffic **between VMs in the same zone over internal IPs is free**, which is where validator traffic goes. Traffic out to the internet (apt, updates) is charged, but small.
- Don't use `e2-medium` × 4 (≈ $125/month): it would exhaust the $300 before 90 days.
- The trial never auto-charges your card. When credits or time run out, Google stops the resources unless you upgrade the account yourself.

## 1. Account and project (browser)

1. Go to <https://cloud.google.com/free>, then **Get started for free**. A card is needed for identity verification only.
2. Create a project (for example `tessarq-testnet-0`) and select it in the top bar.
3. **Billing → Budgets & alerts → Create budget:** $100, with alerts at 50%, 90% and 100%. This is a warning only, not a cap.
4. Open **Cloud Shell** (the `>_` icon, top right). Every command below runs there.

## 2. Create the four VMs (Cloud Shell)

Pick one zone near you and keep all four VMs in it.

```sh
gcloud config set project tessarq-testnet-0          # your project ID
gcloud services enable compute.googleapis.com
ZONE=us-central1-a                                   # or europe-west4-a, asia-southeast1-b, ...

for i in 1 2 3 4; do
  gcloud compute instances create tessarq-v$i \
    --zone=$ZONE --machine-type=e2-small \
    --image-family=ubuntu-2404-lts-amd64 --image-project=ubuntu-os-cloud \
    --boot-disk-size=50GB --boot-disk-type=pd-balanced
done
gcloud compute instances list --format="table(name,networkInterfaces[0].networkIP,status)"
```

Note each VM's **internal IP** (10.x.x.x). The default network already allows all traffic
between VMs on internal IPs (rule `default-allow-internal`), so WireGuard's UDP 51820 needs no
extra rule. It also has rules for SSH (22) and RDP (3389) from anywhere. Remove the RDP one;
these are Linux VMs:

```sh
gcloud compute firewall-rules delete default-allow-rdp --quiet
```

Clocks are synced from Google's time servers by default.

## 3. Get the code onto the VMs

Either option works.

**A. From GitHub** (after `main` is pushed): on each VM, `git clone` the repository.

**B. Without pushing:** make a source archive on your PC (`git archive --format=tar.gz -o tessarq-src.tar.gz HEAD`),
upload it with Cloud Shell's **⋮ → Upload**, then:

```sh
for i in 1 2 3 4; do gcloud compute scp tessarq-src.tar.gz tessarq-v$i:~ --zone=$ZONE; done
for i in 1 2 3 4; do gcloud compute ssh tessarq-v$i --zone=$ZONE --command 'mkdir -p tessarq && tar xzf tessarq-src.tar.gz -C tessarq'; done
```

## 4. Build once, copy to the others

`e2-small` has 2 GB of RAM, which is enough to run a node but tight for compiling Rust. Add swap
and build on `tessarq-v1` only (≈ 10–20 minutes):

```sh
gcloud compute ssh tessarq-v1 --zone=$ZONE
# --- on tessarq-v1 ---
sudo fallocate -l 4G /swapfile && sudo chmod 600 /swapfile && sudo mkswap /swapfile && sudo swapon /swapfile
sudo apt-get update && sudo apt-get install -y build-essential wireguard
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
cd ~/tessarq && cargo build --release -p tessarq-node -j 2
exit
```

Copy the binary through Cloud Shell to the other three. It goes to the same path it has on v1 —
`~/tessarq` on each VM is the source directory from step 3, so the binary can't be copied to `~`:

```sh
gcloud compute scp tessarq-v1:~/tessarq/target/release/tessarq . --zone=$ZONE
for i in 2 3 4; do gcloud compute ssh tessarq-v$i --zone=$ZONE --command 'mkdir -p ~/tessarq/target/release'; done
for i in 2 3 4; do gcloud compute scp tessarq tessarq-v$i:~/tessarq/target/release/tessarq --zone=$ZONE; done
for i in 2 3 4; do gcloud compute ssh tessarq-v$i --zone=$ZONE --command 'chmod +x ~/tessarq/target/release/tessarq && sudo apt-get update && sudo apt-get install -y wireguard'; done
```

## 5. Install (each VM)

```sh
gcloud compute ssh tessarq-v1 --zone=$ZONE     # then v2, v3, v4
sudo ~/tessarq/deploy/install.sh ~/tessarq/target/release/tessarq
```

## 6. Continue with the runbook

Follow [README.md](README.md) from **step 1 (WireGuard)**, with these Google Cloud specifics:

- In `wg0.conf`, each `Endpoint` is the other VM's **internal IP** (`10.x.x.x:51820`). No extra firewall rule is needed.
- Mesh addresses stay `10.77.0.1`–`10.77.0.4`.
- Steps 3–6 (keys, genesis, config, start, verify) are unchanged. For the explorer from your browser, use `gcloud compute ssh tessarq-v1 --zone=$ZONE -- -L 8650:127.0.0.1:8650` in Cloud Shell, then **Web Preview → Preview on port 8650**, and add `/explorer` to the URL.

## Pausing and cleaning up

```sh
for i in 1 2 3 4; do gcloud compute instances stop tessarq-v$i --zone=$ZONE; done     # pause compute charges (disks and IPs still bill)
for i in 1 2 3 4; do gcloud compute instances start tessarq-v$i --zone=$ZONE; done
for i in 1 2 3 4; do gcloud compute instances delete tessarq-v$i --zone=$ZONE --quiet; done   # when Testnet-0 is over
```

Stopping all four at once halts the chain; starting them resumes from the block logs. Don't stop
more than one at a time if you want the chain to keep running (3 of 4 are needed).
