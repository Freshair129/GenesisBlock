# RCA: folding a bulk insert fails or multiplies the journal size

**Status:** root cause confirmed, fix awaiting owner approval · **Date:** 2026-12-26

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

## Proposed fix

When a proof exceeds its cap, or the folded payload would exceed the 64 MiB
authorization budget that restore enforces, skip the fold and write the snapshot
anyway, as `full` retention does. No format or signature rule changes. The
journal does not shrink for such databases until a later format stores each
source transaction once and references it by hash.
