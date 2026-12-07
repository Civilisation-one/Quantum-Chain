# A testnet on Google Cloud (free trial)

Four validators and, optionally, a public RPC machine on Google Cloud, paid for by the **$300 / 90-day free trial** for new accounts.
Everything runs from **Cloud Shell**, the browser terminal in the Google Cloud console with
`gcloud` preinstalled, so you don't need to install anything on your PC. This page covers the
Google Cloud parts; the CIV1 steps are in [README.md](README.md).

## Budget

| Item (per VM, us-central1 list prices; check yours) | ≈ per month |
|---|---|
| `e2-small` (2 shared vCPU, 2 GB) | $12 |
| 50 GB balanced disk | $5 |
| External IPv4 address | $3.65 |
| **4 VMs** | **≈ $83** → about **$250 for 90 days** |
| A fifth VM for the public RPC, faucet and downloads (section 7) | + $21 → about **$310 for 90 days**: more than the trial covers, so add it when the network goes public, not before |

- **Disk:** the block log grows by ~20 KB per block even when idle. With the example config's
  `commit_ms: 4000` (a block every ~4–5 s) that's ~0.4 GB a day, ~36 GB over the trial, so 50 GB
  is enough. Faster blocks fill disks faster: at `commit_ms: 1000` it's ~1.3 GB a day.
- **Memory:** nodes keep only the last `blocks_in_memory` blocks in RAM (default 1,000, a few
  tens of MB), so 2 GB is plenty for a testnet.

- Traffic **between VMs in the same zone over internal IPs is free**, which is where validator traffic goes. Traffic out to the internet (apt, updates) is charged, but small.
- Don't use `e2-medium` × 4 (≈ $125/month): it would exhaust the $300 before 90 days.
- The trial never auto-charges your card. When credits or time run out, Google stops the resources unless you upgrade the account yourself.

## 1. Account and project (browser)

1. Go to <https://cloud.google.com/free>, then **Get started for free**. A card is needed for identity verification only.
2. Create a project (for example `civ1-testnet-1`) and select it in the top bar.
3. **Billing → Budgets & alerts → Create budget:** $100, with alerts at 50%, 90% and 100%. This is a warning only, not a cap.
4. Open **Cloud Shell** (the `>_` icon, top right). Every command below runs there.

## 2. Create the four VMs (Cloud Shell)

Pick one zone near you and keep all four VMs in it.

```sh
gcloud config set project civ1-testnet-1          # your project ID
gcloud services enable compute.googleapis.com
ZONE=us-central1-a                                   # or europe-west4-a, asia-southeast1-b, ...

for i in 1 2 3 4; do
  gcloud compute instances create civ1-v$i \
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

**B. Without pushing:** make a source archive on your PC (`git archive --format=tar.gz -o civ1-src.tar.gz HEAD`),
upload it with Cloud Shell's **⋮ → Upload**, then:

```sh
for i in 1 2 3 4; do gcloud compute scp civ1-src.tar.gz civ1-v$i:~ --zone=$ZONE; done
for i in 1 2 3 4; do gcloud compute ssh civ1-v$i --zone=$ZONE --command 'mkdir -p civ1 && tar xzf civ1-src.tar.gz -C civ1'; done
```

## 4. Build once, copy to the others

`e2-small` has 2 GB of RAM, which is enough to run a node but tight for compiling Rust. Add swap
and build on `civ1-v1` only (≈ 10–20 minutes):

```sh
gcloud compute ssh civ1-v1 --zone=$ZONE
# --- on civ1-v1 ---
sudo fallocate -l 4G /swapfile && sudo chmod 600 /swapfile && sudo mkswap /swapfile && sudo swapon /swapfile
sudo apt-get update && sudo apt-get install -y build-essential wireguard
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
cd ~/civ1 && cargo build --release -p civ1-node -j 2
exit
```

Copy the binary through Cloud Shell to the other three. It goes to the same path it has on v1 —
`~/civ1` on each VM is the source directory from step 3, so the binary can't be copied to `~`:

```sh
gcloud compute scp civ1-v1:~/civ1/target/release/civ1 . --zone=$ZONE
for i in 2 3 4; do gcloud compute ssh civ1-v$i --zone=$ZONE --command 'mkdir -p ~/civ1/target/release'; done
for i in 2 3 4; do gcloud compute scp civ1 civ1-v$i:~/civ1/target/release/civ1 --zone=$ZONE; done
for i in 2 3 4; do gcloud compute ssh civ1-v$i --zone=$ZONE --command 'chmod +x ~/civ1/target/release/civ1 && sudo apt-get update && sudo apt-get install -y wireguard'; done
```

## 5. Install (each VM)

```sh
gcloud compute ssh civ1-v1 --zone=$ZONE     # then v2, v3, v4
sudo ~/civ1/deploy/install.sh ~/civ1/target/release/civ1
```

## 6. Continue with the runbook

Follow [README.md](README.md) from **step 1 (WireGuard)**, with these Google Cloud specifics:

- In `wg0.conf`, each `Endpoint` is the other VM's **internal IP** (`10.x.x.x:51820`). No extra firewall rule is needed.
- Mesh addresses stay `10.77.0.1`–`10.77.0.4`.
- Steps 3–6 (keys, genesis, config, start, verify) are unchanged. For the explorer from your browser, use `gcloud compute ssh civ1-v1 --zone=$ZONE -- -L 8650:127.0.0.1:8650` in Cloud Shell, then **Web Preview → Preview on port 8650**, and add `/explorer` to the URL.

## 7. The public RPC machine (when the network goes public)

The validators accept nothing from the internet. Public traffic goes to a fifth machine,
`civ1-rpc`, which runs a non-validator node behind Caddy, and the faucet, downloads page and DEX
if you want them. `deploy/gcp-rollout.sh` and `deploy/publish-cli.sh` expect that name.

```sh
gcloud compute instances create civ1-rpc \
  --zone=$ZONE --machine-type=e2-small \
  --image-family=ubuntu-2404-lts-amd64 --image-project=ubuntu-os-cloud \
  --boot-disk-size=50GB --boot-disk-type=pd-balanced --tags=civ1-public
gcloud compute firewall-rules create civ1-public-web \
  --allow=tcp:80,tcp:443 --target-tags=civ1-public --source-ranges=0.0.0.0/0
gcloud compute instances describe civ1-rpc --zone=$ZONE \
  --format='get(networkInterfaces[0].accessConfigs[0].natIP)'      # its public IP
```

Only this machine carries the `civ1-public` tag, so ports 80 and 443 open on it alone. Give it
the binary and install it as in sections 4–5, add it to the mesh as `10.77.0.5`, and follow
[README.md](README.md) step 7: its own key, its address in every validator's `trusted_peers`,
`rpc_listen` on `127.0.0.1:8650`, `"trust_forwarded_for": true`, and Caddy in front
([downloads/README.md](downloads/README.md) has the Caddy site, with `/metrics` closed).

Without a domain, `rpc.<ip-with-dashes>.sslip.io` resolves to the machine and Caddy gets a
certificate for it. An ephemeral public IP changes if the VM is deleted and recreated, and the
name with it; reserve a static address (`gcloud compute addresses create`) before publishing the
name anywhere.

## Pausing and cleaning up

```sh
for i in 1 2 3 4; do gcloud compute instances stop civ1-v$i --zone=$ZONE; done     # pause compute charges (disks and IPs still bill)
for i in 1 2 3 4; do gcloud compute instances start civ1-v$i --zone=$ZONE; done
for i in 1 2 3 4; do gcloud compute instances delete civ1-v$i --zone=$ZONE --quiet; done   # when the testnet is over
```

Stopping all four at once halts the chain; starting them resumes from the block logs. Don't stop
more than one at a time if you want the chain to keep running (3 of 4 are needed).
