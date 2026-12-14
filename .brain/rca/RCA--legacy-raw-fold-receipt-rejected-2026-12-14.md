# RCA: Journal written before #239 fails checkpoint with SYNC_AUTH_REQUIRED

## Status / Date

Root cause confirmed; fix proposed on a local branch, not pushed, awaiting owner approval / 2026-12-14.

## Symptom

`Storage::save_state` on a folded FUNG profile copy (base segment
`journal/B000000000023.gseg` plus `wal/active.gwal`) fails on `main`
(`e6c87ed6`) and on `3b61ee9`:

```
SYNC_AUTH_REQUIRED: invalid signature or unauthorized event signer 66e632cf1fdfd187
```

`Storage::open` succeeds. The same copy opens and checkpoints on
`41e026b` (a single commit on top of `2cf4855`, i.e. before #239).
Reproduction: an integration probe that opens a copy of the profile and calls
`save_state` (scratch only, not committed).

## Evidence

- `66e632cf1fdfd187` is a peer id: the first 16 hex chars of
  `SHA256(verifying_key)` (`src/lib.rs`, `Storage::open_internal`). Debug output
  showed `signer == local_peer_id`. The key is the profile's own key; it is not
  "unauthorized".
- The rejected event is a `Transaction` with a 64-byte raw ed25519 signature,
  `local_frame_seq = Some(23)`, an empty body, and
  `record_revision_transaction` with 2 `Row` mutations: a fold receipt written
  by an older build. `verify_raw_event_signature` returns `true` for it.
- The rejection comes from the schema-6 guard in
  `verify_event_signature_with_collection_definitions`: a revision checkpoint
  with a revision envelope must carry a compacted checkpoint signature, else
  `false`. `git log -S` places that guard in `b463eb81` (#239, 17 Oct), which is
  after `41e026b`'s base `2cf4855` (15 Oct).
- The sibling replay path (`projection` rebuild, `signer == local_peer_id &&
  verify_raw_event_signature`) already accepts such a receipt, so the two paths
  disagree.
- Journal preflight (`preflight_journal_authorization_in_source_order`) shares
  its signature check with network ingress, so backup/restore preflight
  (`BACKUP_AUTH_REQUIRED`) hits the same rejection.

## Root cause

#239 made schema-6 revision checkpoints require a compacted proof envelope, to
stop peers from injecting raw-signed receipts with an attacker-chosen
`local_frame_seq` (the frame is outside the signed bytes). The check was
applied to the local journal as well, but builds before #239 folded with a raw
self-signature and dropped the source frame. Such receipts can no longer be
verified, and the fold also cannot re-sign them as a compacted checkpoint
because no source event exists (`COMPACTION_REVISION_CHECKPOINT_PROOF_MISSING`
once the preflight is passed).

## Why detection failed

Between #239 and #283 the profile did not open at all
(`REL_SCHEMA_VERSION_CONFLICT`), which hid this failure. No test covered a
journal written by a pre-#239 fold. End-to-end bisect of #239 itself is not
possible for that reason.

## Fix (proposed; NOT approved)

Risk class R8: HIGH (changes a security-sensitive signature rule). The owner has
not approved this design. Per R5/R8 it must not be merged or pushed until the
owner reviews it. Nothing here records an approval.

Signature-rule change (`src/lib.rs`):

- Before: at schema 6 every revision checkpoint (revision envelope, empty body,
  `local_frame_seq` set) needed a compacted checkpoint signature on every path,
  including the local journal preflight. A raw ed25519 signature was rejected.
- After: the local journal preflight
  (`preflight_journal_authorization_in_source_order`, which also serves
  backup/restore preflight) passes `local_journal = true` and additionally
  accepts an event for which `is_own_legacy_raw_fold_receipt` holds: signer is
  the local peer id, revision-checkpoint shape, non-compacted signature, and the
  raw ed25519 signature verifies against the local key over the canonical bytes.
  All network paths (`reconcile_state`, gossip, consensus) still pass `false`
  and are unchanged.
- Fold (`transaction_checkpoint_events`): when no signed source event exists
  for a stored revision checkpoint, carry an own legacy receipt forward with its
  original signature, only if that signature still verifies over the stored
  event. Otherwise it still fails with
  `COMPACTION_REVISION_CHECKPOINT_PROOF_MISSING`.

What this exposes:

- `local_frame_seq` is outside the signed bytes (`canonical_event_bytes` strips
  it). A holder of the journal files can therefore change the local frame of an
  accepted legacy receipt without invalidating its signature. That holder could
  already rewrite unsigned frame headers, so no new capability is given to
  peers. Nobody without the local private key can create a valid receipt.
- Revisions are signed: editing the revision after signing breaks the signature
  and is rejected in the preflight and in the fold (covered by tests).
- The preflight still runs the source-revision checks; for a legacy receipt it
  relies on the rows already being applied to the projection
  (`compacted_source_revision_already_applied`).

Tests (`compacted_row_revision_binding_tests`, no user data):

- `local_journal_accepts_own_legacy_raw_signed_fold_receipt`: fails without the
  preflight change (`SYNC_AUTH_REQUIRED`), passes with it.
- `checkpoint_fold_carries_own_legacy_raw_signed_fold_receipt`: fails with only
  the fold carry disabled (`COMPACTION_REVISION_CHECKPOINT_PROOF_MISSING`),
  passes with it; reopens and checkpoints again.
- `legacy_raw_signed_fold_receipt_stays_rejected_from_peers_and_foreign_signers`.
- `local_journal_rejects_legacy_receipt_edited_after_signing` and
  `fold_rejects_legacy_receipt_that_does_not_sign_the_stored_revision`.

Prevention: keep a fixture-free test for each journal shape an older release
could write; run a pre-release profile copy through `save_state` and backup
before moving a consumer pin.

## Outcome (measured)

Profile copy, `save_state`: before = `SYNC_AUTH_REQUIRED`, after = ok
(`Journal folded to base segment @seq 24`); a second open + `save_state` also
ok. New unit tests in `compacted_row_revision_binding_tests` fail without the
preflight change and pass with it.
