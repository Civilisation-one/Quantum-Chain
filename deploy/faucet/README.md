# Testnet faucet: running `tessarq-faucet`

A small web service that sends testnet TSRQ to anyone who asks: a page where people paste their
address, and `POST /claim`. Each address and each client IP can claim once per cooldown (24 hours
by default), with an hourly cap across everyone on top. The claim record survives restarts.

Run it on the public RPC server (runbook step 7), next to the node, behind the same Caddy.

| File | Purpose |
|---|---|
| `install-faucet.sh` | Installs or upgrades the faucet binary and the systemd unit; creates the `tessarq-faucet` user and a locked-down config directory |
| `tessarq-faucet.service` | Hardened systemd unit; keeps the claim record in `/var/lib/tessarq-faucet` |
| `faucet.example.json` | Faucet config template |

**The faucet key controls every token the faucet holds.** Testnet tokens have no value, but anyone
with the key can drain the faucet, so it's encrypted at rest like a validator key.

## 1. Build and install (RPC server)

Build where you built the node (`cargo build --release -p tessarq-node --bins` also produces
`target/release/tessarq-faucet`), copy the binary and `deploy/faucet/` to the RPC server, then:

```sh
sudo ~/tessarq/deploy/faucet/install-faucet.sh ~/tessarq/target/release/tessarq-faucet
```

## 2. Faucet key (RPC server)

The genesis coordinator made the faucet key (`tessarq keygen --out faucet.json`, runbook step 4)
as a plaintext file. Copy it to the RPC server's home directory, then encrypt it for the faucet
user and delete the plaintext copies:

```sh
sudo install -o tessarq-faucet -g tessarq-faucet -m 0600 ~/faucet.json /etc/tessarq-faucet/faucet.plain.json
sudo -u tessarq-faucet bash -c 'umask 077; head -c 32 /dev/urandom | base64 > /etc/tessarq-faucet/faucet.password'
sudo -u tessarq-faucet env TESSARQ_KEY_PASSWORD_FILE=/etc/tessarq-faucet/faucet.password \
     tessarq key-encrypt --key /etc/tessarq-faucet/faucet.plain.json --out /etc/tessarq-faucet/faucet.enc.json
sudo shred -u /etc/tessarq-faucet/faucet.plain.json ~/faucet.json
```

**Back up** `faucet.enc.json` and `faucet.password` **separately**, then `shred -u` the plaintext
`faucet.json` on the coordinator's machine too.

## 3. Config (RPC server)

```sh
sudo install -o tessarq-faucet -g tessarq-faucet -m 0600 ~/tessarq/deploy/faucet/faucet.example.json /etc/tessarq-faucet/faucet.json
sudo nano /etc/tessarq-faucet/faucet.json     # genesis_hash = `tessarq get status` → genesis_hash
sudo systemctl enable --now tessarq-faucet
sudo journalctl -u tessarq-faucet -n 20 --no-pager    # "faucet started … balance=…", "faucet listening"
```

| Setting | Default | Meaning |
|---|---|---|
| `amount` | `100000000000` (100 TSRQ) | Base units per claim; 1 TSRQ = 10⁹ |
| `cooldown_secs` | `86400` | How long an address or IP waits between claims |
| `max_claims_per_hour` | `120` | Claims across all clients per rolling hour |
| `listen` | `127.0.0.1:8651` | Keep it on localhost: Caddy is the only way in |
| `trust_forwarded_for` | `false` | Set `true` behind Caddy, so the IP limit sees real clients; leave `false` if the faucet is reachable directly |
| `genesis_hash` | none | Refuses to start against another chain |

## 4. Public URL (Caddy)

Add a second site to `/etc/caddy/Caddyfile`, next to the RPC one, and point its DNS name at the
same IP (with no domain, `faucet.<ip-with-dashes>.sslip.io` works):

```
faucet.example.org {
    encode gzip
    reverse_proxy 127.0.0.1:8651
}
```

```sh
sudo systemctl reload caddy
curl https://faucet.example.org/info       # faucet address, balance, amount, cooldown
```

Then open `https://faucet.example.org` in a browser, paste an address from `tessarq keygen`, and
check the balance arrives: `tessarq get account/<address> --rpc https://rpc.example.org`.

## Operating

| Task | How |
|---|---|
| **Upgrade** | `sudo deploy/faucet/install-faucet.sh <new binary> && sudo systemctl restart tessarq-faucet` |
| **Logs** | `journalctl -u tessarq-faucet`: one `sent` line per claim, with address, IP and transaction hash |
| **Change amount or limits** | Edit `faucet.json`, then `systemctl restart tessarq-faucet`; the claim record is kept |
| **Forget all claims** | `systemctl stop tessarq-faucet`, delete `/var/lib/tessarq-faucet/claims.json`, start it |
| **Faucet empty** | Claims return "the faucet is empty" (HTTP 503). Refill with a transfer to the faucet address |
| **New genesis** | The faucet address carries over if the new genesis uses it (`--faucet`). Update `genesis_hash` and forget all claims |
