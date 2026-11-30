# AGENTS.md — entry point for every agent and contributor

Read this first, whichever tool you are (Claude, Cursor, Codex, a human). Then read
[`CLAUDE.md`](CLAUDE.md) for the project map and commands, and [`docs/PLAN.md`](docs/PLAN.md)
for what is being worked on.

This file is the loop and the invariants: one entry file, layered context files, narrow work
packets, a verifier who is not the author, and receipts instead of claims, cut down to what a
two-developer chain project needs.

## What this repository is

The CIV1 chain: the node and CLI, the contracts, the browser wallet and DEX, the deploy kit and
the docs. It has one history in two repositories:

- [`Civilisation-one/Quantum-Chain`](https://github.com/Civilisation-one/Quantum-Chain) is the
  canonical one.
- [`Civilisation-one/Dev8-DePIN-Distributed-Systems-Engineer`](https://github.com/Civilisation-one/Dev8-DePIN-Distributed-Systems-Engineer)
  is the working line of Developer 8, who owns the DePIN layer: node registration, heartbeats,
  status, bounded work and the public audit view. Changes are made and checked there first when
  they can't be pushed to the canonical repository, so it can be ahead.

The rules below are the same in both. [`docs/PLAN.md`](docs/PLAN.md) says how the two are brought
together. The DePIN specification lives in
[`Civilisation-one/DePIN`](https://github.com/Civilisation-one/DePIN). `CLAUDE.md` has the full map.

## The loop

```
pick a packet → branch → change only the packet's files → run the gate →
open a pull request with receipts → a non-author verifies → the owner merges
```

1. **Pick one packet** from `docs/PLAN.md`. A packet is one reviewable change with a named owner
   and a stated "done when".
2. **Branch.** Never commit to `main`. Name the branch `agent/<fix|feat>-<slug>` (or the branch a
   session was assigned).
3. **Build locally before pushing.** A change that was never compiled is not a change, it is a
   guess. See [Why this rule exists](#why-this-rule-exists).
4. **Run the gate** for the repository you changed (commands in `CLAUDE.md`).
5. **Open a pull request** and fill in the receipts: the exact commands you ran and what they
   printed, with test counts.
6. **Someone who did not write the change verifies it** by running it, not by reading the
   description.
7. **The owner merges.** Merged, released and running on a network are three separate states.
   Each needs its own evidence.

## Invariants

The first six are hard rules. The rest are strong defaults: if one blocks you with no way
forward, say so and propose the alternative instead of stopping silently.

1. **Never commit directly to `main`.** Every change goes through a pull request. **(hard)**
2. **Never bypass the gate** (`--no-verify`, skipping or disabling a test to get green). If a
   check is wrong, fix the check in its own change. **(hard)**
3. **Zero tests run is a failure, not a pass.** So are "not run", "skipped" and "deferred". **(hard)**
4. **Never handle keys or secrets.** Validator keys, bridge signer keys, deployer keys, RPC
   tokens and keystore passwords stay with the owner. Do not read, print, copy or commit them. A
   missing credential is reported, never searched for or worked around. **(hard)**
5. **Never overstate.** No invented metrics, no "audited", "mainnet-ready", "secure" or "live"
   without the evidence. Use the status labels below. The chain is quantum-*resistant*; it does
   not run on quantum hardware. **(hard)**
6. **A consensus change is a protocol change.** Anything that alters signed bytes, a signing
   context, a hash domain, transaction encoding or state layout follows the
   [consensus-safety rules](docs/guides/expert/11-contributing-to-the-core.md#the-consensus-safety-rules):
   append enum variants and never reorder them, validate before mutating, gate new behaviour on
   the protocol version, and say "protocol change" in the commit message. **(hard)**
7. One writer per branch. Do not edit a file another open pull request is changing.
8. Keep packets small. One concern per pull request, so a reviewer can hold it in their head.
9. Do not silently skip an open question that blocks a decision with lasting effect. Write it
   down in the pull request and in `docs/PLAN.md` under the decisions the owner has to make.
10. Do not delete or rewrite these instruction files without the owner asking. Tool-specific
    files point here; they do not start a second rulebook.

## Ask the owner first

These always need a human decision, because they spend money, bind the project legally, or
cannot be undone:

spend · sign · publish a release · reset or start a network · run a genesis ceremony ·
deploy a contract · move tokens · change who holds a key · delete data · anything that changes
tokenomics or the genesis file

"Ask first" means ask and keep going on whatever does not depend on the answer. It does not
mean stop.

## Status labels

Use exactly these. A label is measured, not asserted: say what command produced it.

| Label | Meaning |
|---|---|
| **VERIFIED** | Run by someone other than the author; output recorded |
| **BUILT** | Code exists and its tests pass for the author |
| **IN REVIEW** | Pull request open, waiting for the verifier |
| **SPECIFIED** | Written down, no code |
| **NOT BUILT** | Neither |
| **BLOCKED** | Waiting on a named person or decision |

The Developer 8 task board uses `TODO`, `IN PROGRESS`, `REVIEW` and `BLOCKED`. A task is ticked
only when its named reviewer (Developer 9, 0 or 12) has signed off as well.

## Receipts

Every "done", "green" or "works" in a pull request carries:

- the exact command, and its real output (trimmed is fine, edited is not);
- test counts: how many ran, passed, failed, were skipped;
- for a protocol change: which signing contexts, transaction types or state fields changed;
- how to undo it.

## Agent roles

Defined in [`.claude/agents/`](.claude/agents/). Use them when a task is large enough to split.

| Role | Does | Never |
|---|---|---|
| `scout` | Reads, searches, counts, fact-checks. Returns findings with `path:line` | Edits anything |
| `worker` | Implements one packet in the files it was given; runs the gate | Merges, tags, deploys, touches keys |
| `verifier` | Re-runs what a worker claimed and confirms or reopens it | Writes production code; verifies its own work |

## Why this rule exists

On 2026-11-29 the project was renamed to CIV1 in about 160 single-file edits in the GitHub web
editor. Nothing was compiled in between. `main` stopped building, the tests still imported the
old crate names, and the release workflow packaged binaries that no longer existed. CI was red
on every one of those commits and nothing prevented the merges.

Three controls would each have caught it: build before push (rule 3 of the loop), required CI
checks on `main`, and a verifier who runs the change. All three are in this file or in
`docs/PLAN.md`.
