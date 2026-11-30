# Monitoring and what to do when it alerts

Every node serves its health at `GET /metrics` in the Prometheus text format. This directory has
the rules that turn those numbers into alerts, and this page says what to do about each one.

| File | Purpose |
|---|---|
| `prometheus.example.yml` | Scrape configuration: copy it, list your nodes |
| `alerts.yml` | The alert rules |
| `alerts.test.yml` | Tests for the rules: a healthy network raises nothing, a broken one raises each alert |

## Set it up

On one machine that can reach every node's RPC port (inside the validator mesh):

```sh
sudo apt-get install -y prometheus prometheus-alertmanager
sudo cp deploy/monitoring/alerts.yml /etc/prometheus/alerts.yml
sudo cp deploy/monitoring/prometheus.example.yml /etc/prometheus/prometheus.yml
sudo nano /etc/prometheus/prometheus.yml          # your nodes' addresses
promtool check config /etc/prometheus/prometheus.yml
sudo systemctl restart prometheus
```

Alertmanager decides where an alert goes (e-mail, chat, a pager). Configure at least one route
before relying on any of this: an alert nobody receives is not monitoring.

After editing the rules:

```sh
promtool check rules deploy/monitoring/alerts.yml
promtool test rules deploy/monitoring/alerts.test.yml
```

**Don't publish `/metrics`.** Nothing in it is secret, but there is no reason to serve it to the
world. On the public RPC machine, answer it in Caddy before the request reaches the node, beside
the other `handle` blocks of the RPC site (deploy/downloads/README.md):

```
    handle /metrics {
        respond 404
    }
```

Prometheus scrapes that node over the mesh instead. Tested with Caddy 2.6: `/metrics` gives 404
through the proxy and 200 on the node's own port.

**Behind a proxy, tell the node.** A node whose RPC is reached only through Caddy sees every
request come from Caddy's address, so all clients would share one rate limit. Set
`"trust_forwarded_for": true` in that node's `config.json`: the limit then applies to each
client's own address, taken from the entry Caddy appends to `X-Forwarded-For`. Never set it on a
node that clients can reach directly; there the header is whatever the client says it is.
Tested with Caddy 2.6: one client that exhausts its budget is refused while another is served,
and a client that sends its own `X-Forwarded-For` is still counted by its real address.

## What the numbers mean

| Metric | Meaning |
|---|---|
| `civ1_height` | Height of the last finalised block |
| `civ1_last_block_time_seconds` | That block's timestamp. `time() - civ1_last_block_time_seconds` is how long the chain has been quiet |
| `civ1_consensus_round` | Round the node is in for the next block. 0 is normal |
| `civ1_peers` | Authenticated peers connected |
| `civ1_validators`, `civ1_validator_power` | Size and total voting power of the validator set |
| `civ1_last_commit_power` | Voting power in this node's certificate for the last block. Always more than 2/3 of the total, and often not all of it: a block is final before the slowest signatures arrive |
| `civ1_validator_last_signed_height{validator,address}` | The most recent block that validator signed, among the certificates this node holds for its last 200 blocks. Compare it with `civ1_height`, and take the highest value any node reports |
| `civ1_is_validator` | 1 on a validator, 0 on a full node |
| `civ1_protocol_version`, `civ1_supported_protocol_version` | What the chain runs, and the most this binary can run |
| `civ1_scheduled_upgrade_version`, `civ1_scheduled_upgrade_height` | The scheduled upgrade, or 0 |
| `civ1_mempool_transactions` | Transactions waiting for a block |
| `civ1_depin_nodes{status}` | Enrolled DePIN nodes by status. Only `active` nodes hold a live lease |
| `civ1_depin_contributions{status}` | Contributions quarantined, accepted and rejected |
| `civ1_total_supply`, `civ1_burned`, `civ1_rewards_pool` | In CIV1 |
| `civ1_proposal_*_total`, `civ1_proposals_*_total` | How well compact block propagation is working |

## When an alert fires

Read the node's log first, whatever the alert: `journalctl -u civ1 -n 200 --no-pager`.

### The chain has stopped

`Civ1ChainStalled`: no block for over a minute.

1. **Is it every node, or one?** Compare `civ1_height` across nodes.
2. **One node:** it has lost its peers (`civ1_peers`) or fallen behind. Check the mesh
   (`sudo wg show`), then restart it: `sudo systemctl restart civ1`. It catches up by itself.
3. **Every node:** fewer than 2/3 of the voting power is online and connected. The chain is safe:
   it cannot fork, it waits. Find which validators are down (`Civ1NodeDown`,
   `civ1_validator_last_signed_height`) and bring them back. The chain resumes as soon as more than
   2/3 is back; nothing needs to be reset.
4. **Every node is up and connected, and it still does not move:** look for
   `halted for protocol upgrade` in the logs (see the upgrade section below). If that isn't it,
   this is a bug. Keep the logs and data directories of every validator and stop changing things:
   a copy of `/var/lib/civ1` from each validator is what a fix will be found from.

Never "fix" a stalled chain by deleting a validator's data directory or by starting from a new
genesis. The first throws away evidence; the second is a different chain.

### A node is down

`Civ1NodeDown`: Prometheus can't reach it.

```sh
systemctl status civ1          # is the service running?
journalctl -u civ1 -n 100 --no-pager
```

- Exit status 3 and `halted for protocol upgrade`: it stopped on purpose. Install the release
  that implements the scheduled version, then `sudo systemctl start civ1`. The unit does not
  restart by itself after this, by design.
- `key file ... names address ...`: the key file predates the rename. `civ1 key-upgrade --key FILE`.
- `Address already in use`: something else holds the port, often an earlier copy still stopping.
- Anything else: start it again; it verifies its block log and catches up. If it fails the same
  way twice, keep the log and the data directory and treat it as a bug.

### A validator has stopped signing

`Civ1ValidatorNotSigning`: no node has seen this validator sign any of the last 100 blocks.
Missing from a single block's certificate means nothing: a block is final as soon as more than
2/3 of the power has signed, so in a healthy network of four most certificates carry three
signatures, and which three varies. Missing from a hundred is a validator that has stopped. The
chain still finalises while more than 2/3 sign, so this is a warning, and the moment to act: the
next one to stop may cost finality. Tell that validator's operator; they follow "A node is down".

### An upgrade this node can't follow

`Civ1UpgradeNotInstalled`: validators have scheduled a protocol version this binary doesn't
implement. At `civ1_scheduled_upgrade_height` the node will halt, cleanly, without forking.
Install the new release before that height and restart. If the upgrade itself was a mistake,
validators cancel it the way they scheduled it: `civ1 signal-upgrade --cancel`, by more than 2/3
of the voting power, before the height is reached.

### Rolling back a bad release

There is no rollback of blocks: a finalised block stays final. A bad release is undone forward.

- **The release misbehaves but follows the same protocol version:** install the previous binary
  on each validator, one at a time, waiting for each to sign again before the next.
- **The release introduced a protocol version that turned out wrong, not yet active:** cancel the
  scheduled upgrade (above).
- **Already active:** the fix is a further release with a new protocol version that corrects the
  rule, scheduled the same way. Until it activates, validators can agree to pause what is at risk
  where the protocol allows it (`pause-asset`, `pause-pool`).

### The rest

| Alert | What to do |
|---|---|
| `Civ1ThinQuorum` | Only just more than 2/3 of the validators are signing. Bring back the ones `Civ1ValidatorNotSigning` names before another one stops |
| `Civ1RoundsFailing` | A proposer is offline or messages are slow. Check `Civ1NodeDown` and the latency between validators |
| `Civ1ValidatorIsolated` | Check the mesh, the firewall and the node's `peers` list |
| `Civ1NodeBehind` | It is catching up. If the gap doesn't shrink, restart it and read its log |
| `Civ1MempoolBacklog` | Load above capacity, or a flood. Look at who is submitting; the RPC limits are per client address |
| `Civ1RewardsPoolLow` | Accepted contributions will soon earn nothing. This is a decision for the owner, not an operation |
