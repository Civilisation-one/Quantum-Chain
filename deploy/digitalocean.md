# Testnet-0 on DigitalOcean

Four validators as DigitalOcean droplets, paid for by a new account's promotional credit (often
$200 for 60 days). Everything runs from **PowerShell on your Windows PC** using the built-in
`ssh`/`scp`, so you don't need to install anything. This page covers the DigitalOcean parts; the
Tessarq steps are in [README.md](README.md).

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
ssh-keygen -t ed25519 -f $HOME\.ssh\tessarq_do          # press Enter for no passphrase, or set one
Get-Content $HOME\.ssh\tessarq_do.pub                    # copy this line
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
| Hostnames | `tessarq-v1`, `tessarq-v2`, `tessarq-v3`, `tessarq-v4` |
| Tags | `tessarq` |

After a minute, each droplet's page (**Networking**) shows a **public IPv4** and a **private IP**
(10.x.x.x, the VPC). Write down both for all four.

## 4. Firewall (browser)

**Networking → Firewalls → Create Firewall**, name `tessarq`:

| Inbound rule | Protocol / port | Sources |
|---|---|---|
| SSH | TCP 22 | **your own IP** only |
| Custom | **UDP 51820** | tag **`tessarq`** (only the four droplets) |

Keep the default outbound rules, and under **Apply to droplets** choose the tag `tessarq`.

## 5. Get the code onto the droplets (PowerShell)

Use the source archive (`git archive --format=tar.gz -o $HOME\Downloads\tessarq-src.tar.gz HEAD`
in the repository), or `git clone` on each droplet if `main` is pushed.

```powershell
$ips = @("PUBLIC_IP_1", "PUBLIC_IP_2", "PUBLIC_IP_3", "PUBLIC_IP_4")   # in order v1..v4
$key = "$HOME\.ssh\tessarq_do"
foreach ($ip in $ips) {
  scp -i $key -o StrictHostKeyChecking=accept-new $HOME\Downloads\tessarq-src.tar.gz "root@${ip}:"
  ssh -i $key "root@$ip" "mkdir -p tessarq && tar xzf tessarq-src.tar.gz -C tessarq && apt-get update -q && apt-get install -y -q wireguard"
}
```

## 6. Build once on v1, copy to the others

2 GB of RAM is enough to run a node but tight for compiling Rust, so add swap first (≈ 15–25 minutes):

```powershell
ssh -i $key "root@$($ips[0])"
```
```sh
# --- on tessarq-v1 ---
fallocate -l 4G /swapfile && chmod 600 /swapfile && mkswap /swapfile && swapon /swapfile
apt-get install -y build-essential
curl https://sh.rustup.rs -sSf | sh -s -- -y && . ~/.cargo/env
cd ~/tessarq && cargo build --release -p tessarq-node -j 1
exit
```
```powershell
scp -i $key "root@$($ips[0]):tessarq/target/release/tessarq" $HOME\Downloads\tessarq
foreach ($ip in $ips[1..3]) { scp -i $key $HOME\Downloads\tessarq "root@${ip}:tessarq/tessarq-bin" }
```

## 7. Install (each droplet)

```powershell
ssh -i $key "root@$($ips[0])" "~/tessarq/deploy/install.sh ~/tessarq/target/release/tessarq"
foreach ($ip in $ips[1..3]) { ssh -i $key "root@$ip" "chmod +x ~/tessarq/tessarq-bin && ~/tessarq/deploy/install.sh ~/tessarq/tessarq-bin" }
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
