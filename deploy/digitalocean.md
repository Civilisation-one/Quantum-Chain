# Testnet-0 on DigitalOcean

Four validators as DigitalOcean droplets, paid for by a new account's promotional credit (often
$200 for 60 days). Everything runs from **PowerShell on your Windows PC** using the built-in
`ssh`/`scp`, so you don't need to install anything. This page covers the DigitalOcean parts; the
CIV1 steps are in [README.md](README.md).

## Budget

| Item | ≈ per month |
|---|---|
| Basic droplet, Regular SSD, **2 GB / 1 vCPU / 50 GB** | $12 |
| **4 droplets** | **≈ $48** → about **$96 over 60 days** |

- **Disk:** the block log grows by ~20 KB per block even when idle: ~0.4 GB a day with the example
  config's `commit_ms: 4000`, so 50 GB lasts far beyond the 60 days.

- Traffic between droplets over the **private VPC network** in one region is free, and that's where validator traffic goes. Each droplet also includes a public outbound transfer allowance.
- **Powered-off droplets are still billed.** Only *destroying* a droplet stops charges (see the end of this page).
- The $200 credit comes through DigitalOcean's promotional or referral sign-up offers. **Check that the credit shows under Billing before creating droplets**; without it you'd pay the normal price.

## 1. Account (browser)

1. Sign up at <https://www.digitalocean.com> through their current free-credit offer and verify the account (card or PayPal).
2. **Billing:** confirm the promotional credit is listed. Then **Settings → Billing alerts** at $25.

## 2. SSH key (PowerShell on your PC)

```powershell
ssh-keygen -t ed25519 -f $HOME\.ssh\civ1_do          # press Enter for no passphrase, or set one
Get-Content $HOME\.ssh\civ1_do.pub                    # copy this line
```

## 3. Create the four droplets (browser)

**Create → Droplets**, then:

| Setting | Value |
|---|---|
| Region | One region for all four, near you (e.g. NYC3, AMS3, FRA1, SGP1) |
| Image | **Ubuntu 24.04 (LTS) x64** |
| Size | **Basic → Regular → $12/mo (2 GB / 1 CPU / 50 GB)** |
| Authentication | **SSH Key → New SSH Key**: paste the line from step 2 |
| Quantity | **4** |
| Hostnames | `civ1-v1`, `civ1-v2`, `civ1-v3`, `civ1-v4` |
| Tags | `civ1` |

After a minute, each droplet's page (**Networking**) shows a **public IPv4** and a **private IP**
(10.x.x.x, the VPC). Write down both for all four.

## 4. Firewall (browser)

**Networking → Firewalls → Create Firewall**, name `civ1`:

| Inbound rule | Protocol / port | Sources |
|---|---|---|
| SSH | TCP 22 | **your own IP** only |
| Custom | **UDP 51820** | tag **`civ1`** (only the four droplets) |

Keep the default outbound rules, and under **Apply to droplets** choose the tag `civ1`.

## 5. Get the code onto the droplets (PowerShell)

Use the source archive (`git archive --format=tar.gz -o $HOME\Downloads\civ1-src.tar.gz HEAD`
in the repository), or `git clone` on each droplet if `main` is pushed.

```powershell
$ips = @("PUBLIC_IP_1", "PUBLIC_IP_2", "PUBLIC_IP_3", "PUBLIC_IP_4")   # in order v1..v4
$key = "$HOME\.ssh\civ1_do"
foreach ($ip in $ips) {
  scp -i $key -o StrictHostKeyChecking=accept-new $HOME\Downloads\civ1-src.tar.gz "root@${ip}:"
  ssh -i $key "root@$ip" "mkdir -p civ1 && tar xzf civ1-src.tar.gz -C civ1 && apt-get update -q && apt-get install -y -q wireguard"
}
```

## 6. Build once on v1, copy to the others

2 GB of RAM is enough to run a node but tight for compiling Rust, so add swap first (≈ 15–25 minutes):

```powershell
ssh -i $key "root@$($ips[0])"
```
```sh
# --- on civ1-v1 ---
fallocate -l 4G /swapfile && chmod 600 /swapfile && mkswap /swapfile && swapon /swapfile
apt-get install -y build-essential
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
cd ~/civ1 && cargo build --release -p civ1-node -j 1
exit
```
```powershell
scp -i $key "root@$($ips[0]):civ1/target/release/civ1" $HOME\Downloads\civ1
foreach ($ip in $ips[1..3]) { scp -i $key $HOME\Downloads\civ1 "root@${ip}:civ1/civ1-bin" }
```

## 7. Install (each droplet)

```powershell
ssh -i $key "root@$($ips[0])" "~/civ1/deploy/install.sh ~/civ1/target/release/civ1"
foreach ($ip in $ips[1..3]) { ssh -i $key "root@$ip" "chmod +x ~/civ1/civ1-bin && ~/civ1/deploy/install.sh ~/civ1/civ1-bin" }
```

You're logged in as `root` on droplets, so `sudo` in the runbook is optional.

## 8. Continue with the runbook

Follow [README.md](README.md) from **step 1 (WireGuard)**, with these DigitalOcean specifics:

- In `wg0.conf`, each `Endpoint` is the other droplet's **private IP** (`10.x.x.x:51820`), so validator traffic stays on the free VPC network.
- Mesh addresses stay `10.77.0.1`–`10.77.0.4`.
- Steps 3–6 (keys, genesis, config, start, verify) are unchanged. To see the explorer, open a tunnel from PowerShell with `ssh -i $key -L 8650:127.0.0.1:8650 root@PUBLIC_IP_1`, then browse to <http://localhost:8650/explorer>.

## Stopping and cleaning up

Droplets bill while they exist, powered on or off. To stop charges: **Droplet → Destroy**. To keep
a validator's state for later, first take a **snapshot** (billed per GB, much cheaper), and
**back up its `key.enc.json` and `key.password` separately** before destroying it.

Stopping all four halts the chain; restoring them from snapshots resumes from the block logs.
The chain needs 3 of 4 running to keep producing blocks.
