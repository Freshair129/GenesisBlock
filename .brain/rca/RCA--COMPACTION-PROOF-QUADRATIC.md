# RCA: folding a bulk insert fails or multiplies the journal size

**Status:** confirmed, checkpoint failure fixed; quadratic growth open for R2 · **Date:** 2026-12-26

## Symptom

After a bulk insert under the default retention, `save_state()` and
`export_backup()` return `COMPACTION_PROOF_TOO_LARGE`. Smaller batches succeed but
the "compacted" journal grows. Measured with `float_roundtrip` enabled, release
build, one checkpoint:

| Dimensions | Nodes | Batch | Journal before | After | Result |
|---|---|---|---|---|---|
| 64 | 1,024 | 1 | 5.7 MB | 11.2 MB | ok |
| 64 | 1,024 | 16 | 5.0 MB | 56 MB | ok |
| 64 | 1,024 | 64 | 4.9 MB | 373 MB | ok |
| 64 | 1,024 | 256 | 4.9 MB | 4.9 MB | `COMPACTION_PROOF_TOO_LARGE` |
| 768 | 256 | 16 | 11.7 MB | 270 MB | ok |
| 768 | 256 | 64 | 11.7 MB | 11.7 MB | `COMPACTION_PROOF_TOO_LARGE` |

## Root cause

On schema 6, `build_compacted_wal` writes one materialization per live node,
vector and edge. Each carries a `CompactedBaseEventEnvelope` that embeds the whole
signed source transaction. For a batch of N nodes, that transaction is stored
about 2N times, so size grows with the square of the batch. An envelope over
1 MiB (`COMPACTED_BASE_EVENT_MAX_BYTES`) is an error, which aborts the checkpoint.
`bulk_add_nodes` uses batches of 1,024. Introduced by b463eb8 (PR 239).

Raising the cap would only move the failure and allow gigabyte journals.

## Why it was not detected

- `RCA--CHECKPOINT-FLOAT-ROUNDTRIP` stopped these checkpoints earlier.
- The vector memory audit saw this error on 1,000 rows and left it open.

## Fix (decided)

Approved by the owner on 2026-12-26. When a proof exceeds its cap, or the journal
exceeds the authorization budget (64 MiB or 100,000 events) before or after the
fold, the checkpoint skips the fold and writes the snapshot, as `full` retention
does. The payload size is checked while it is built, which also bounds memory.
`compact()` returns the error. Signature failures still abort the checkpoint. No
format or signature rule changes.

This does not remove the root cause. Such journals do not shrink, and medium
batches still grow, up to 64 MiB. The roadmap lists a format that stores each
source transaction once under R2.

## Prevention

`src/journal_authorization_budget_tests.rs` covers an oversized proof, an
oversized folded journal, an oversized source journal, and a forged signature.

## Outcome (measured)

Release build, default retention: checkpoint, then export, restore and reopen.
All four runs succeed and return every node.

| Dimensions | Nodes | Batch | Journal before | After |
|---|---|---|---|---|
| 64 | 10,000 | 1,024 | 48 MB | 48 MB (fold skipped) |
| 768 | 256 | 64 | 11.7 MB | 11.7 MB (fold skipped) |
| 64 | 1,024 | 64 | 4.9 MB | 4.9 MB (fold skipped; was 373 MB) |
| 64 | 1,024 | 16 | 5.0 MB | 57 MB (still grows) |
