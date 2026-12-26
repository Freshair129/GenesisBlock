# RCA: checkpoint and backup reject full-precision embeddings

**Status:** confirmed · **Date:** 2026-12-26

## Symptom

`save_state()` and `export_backup()` return `SYNC_AUTH_REQUIRED` under the default
retention once a few normalized embeddings are stored (8 nodes, 64 dimensions).
Under `full` retention the export succeeds and `restore_backup()` returns
`BACKUP_AUTH_REQUIRED`. The journal stays intact and the database reopens.

## Root cause

An event signature covers the serialized event. Checkpoint and restore parse
journal events and serialize them again to verify the signature. By default
`serde_json` parses floats fast and can be off by one unit in the last place, so
the re-serialized bytes differ from the signed bytes and a valid signature fails.

Enabling `serde_json`'s `float_roundtrip` feature, with no other change, makes
checkpoint, export and restore succeed on the same data.

## Why it was not detected

- Checkpoint tests use short literals such as `0.25`, which parse exactly.
- `Drop` discards the error from its final checkpoint.

## Fix (decided)

Enable `float_roundtrip` in `Cargo.toml`. The on-disk format does not change.
Existing journals hold the correct text, so they verify after the upgrade.
Parsing floats becomes somewhat slower; this was not measured.

## Prevention

`tests/checkpoint_full_precision_tests.rs` checkpoints, exports and restores
normalized random embeddings under both retention profiles.

## Outcome (measured)

Both tests fail before the change with the errors above and pass after it.
