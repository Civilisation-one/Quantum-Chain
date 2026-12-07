## What this changes

<!-- One paragraph. Which packet from docs/PLAN.md, or which Developer 8 task (8.XX). -->

## Receipts

<!-- The exact commands you ran and what they printed. Trimmed is fine, edited is not. -->

| Check | Command | Result |
|---|---|---|
| Format | `cargo fmt --all --check` | |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` | |
| Tests | `cargo test --workspace` | passed / failed / ignored: |
| Contracts | `forge test` | passed / failed / skipped: |

Test count before this change: … After: …

## Protocol impact

- [ ] None: no signed bytes, signing context, hash domain, transaction encoding or state layout changed
- [ ] Protocol change (describe: transaction types appended, contexts added, state fields added, version gate)

## How to undo it

<!-- Revert this pull request? Anything else: a network reset, a redeploy, a snapshot? -->

## Verification

- [ ] Verified by someone who did not write it (name, and what they ran)
- [ ] Needs the owner: spend / sign / release / network / keys / tokenomics
