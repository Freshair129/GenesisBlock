# RCA: A damaged active-journal tail makes the database unopenable

- **Status:** root cause confirmed; fix B was approved, then **narrowed** (see "Narrowed scope") and implemented on the v0.2.11 branch
- **Date:** 2026-12-23
- **Severity:** HIGH (durability and recovery path)
- **Affected:** `v0.2.6` to `v0.2.10` contain commit `28b58cba`; reproduced on the v0.2.11 branch and, for the bad-CRC case, on `v0.2.10`

## Symptom

Reproduced on Linux with a temporary database, two acknowledged nodes, then one change to `wal/active.gwal`:

| Change to the file | `full` | `frontier_only` |
|---|---|---|
| none | opens | opens |
| one byte flipped in the last frame | `JOURNAL_PREFLIGHT_FAILED: corrupt journal frame` | opens (active file already folded to 14 bytes) |
| 4096 zero bytes appended | `JOURNAL_PREFLIGHT_FAILED: corrupt journal frame` | `JOURNAL_PREFLIGHT_FAILED: corrupt journal frame` |

A zero-filled tail is a common result of power loss: the file size reaches the disk and the data does not.

Second symptom, from the same classification. Three acknowledged nodes under `full`, one bit flipped in the **first** frame's length field (+1 MiB): the database **opens with no error** and the active file shrinks from 5,294 to 1,101 bytes. Every frame from the damaged one onward is removed.

## Evidence (`src/lib.rs`, v0.2.11 branch)

- `walk_frames` (4725) stops at the first frame with a bad length or CRC.
- `preflight_journal` → `visit_verified_journal_with_base` → `frames` accepts a bad tail only when it is **incomplete**: shorter than a header, or a declared length past the end of the file. A complete frame with a bad CRC is an error.
- 16 zero bytes parse as a complete frame (`len = 0`, `crc = 0`) whose CRC does not match, so a zero tail is an error.
- `journal_truncate_torn_active` (29430) would truncate it, but runs after preflight, so it is never reached.
- A damaged length that points past the end of the file looks "incomplete", so preflight accepts it and truncation removes everything after it.

## Root cause

The reader decides between "torn write" and "corruption" from the declared length alone. That field is not covered by a separate check, and the rule matches neither crash artifacts (zero fill, partly written last frame) nor mid-file damage.

The spec (`SPEC--GENESISDB-JOURNAL-FORMAT-V1.md`, frame rules) says recovery truncates at the first bad frame of the active file. The implementation is stricter for complete frames and looser for length damage.

## Why it was not detected

`corrupt_frame_crc_stops_replay_at_the_tear` opened with the old default, which folded the active file to its 14-byte header before the test damaged it. The test never touched a frame. It only started failing when `full` became the default on the v0.2.11 branch, where it now sets `frontier_only`.

## Proposed fix

Truncating at the first bad frame, as the spec says literally, would silently drop acknowledged frames after mid-file damage. So classify by what follows the bad point.

1. Find the first offset that is not a valid frame.
2. **Torn tail** (truncate and open) only if **no valid frame** with a higher `commit_seq` starts at any later offset.
3. **Corruption** (refuse, `JOURNAL_PREFLIGHT_FAILED`, name the offset) if a later valid frame exists. Nothing is changed on disk.
4. Before any truncation, copy the removed bytes to `wal/active.gwal.torn-<offset>`, sync it, and log `JOURNAL_TAIL_TRUNCATED: offset, bytes`. Opening read-only skips the frames and writes nothing.
5. A complete frame longer than the 64 MiB limit stays an error (spec 9.4).

Scope: the active file only. Sealed segments keep their current strict rule.

### Trade-offs

- A bit flip in the **last** acknowledged frame cannot be told apart from a torn write. It is truncated; the copy in step 4 keeps the bytes.
- A power loss during an unsynced batch can leave a bad frame before good ones. Rule 3 refuses, although none of them was acknowledged. This is the safe direction and needs a manual step (documented in `OPERATIONS.md`).
- The scan in step 2 runs only after damage. It checks the header before computing a CRC.

| Option | Result | Verdict |
|---|---|---|
| A. Truncate at the first bad frame | matches spec text; loses acknowledged data after mid-file damage | rejected |
| B. Rules above | opens after crash artifacts, refuses mid-file damage | **recommended** |
| C. Accept only an all-zero tail | smallest change; a partly written last frame still blocks open, and length damage still truncates silently | fallback if v0.2.11 must stay minimal |

### Acceptance tests (written first, each must fail before the change)

Under `full`: zero tail opens with all nodes; bad CRC in the last frame truncates it and leaves a `.torn-*` copy; bad CRC in a middle frame refuses and leaves the file byte-identical; damaged length in a middle frame refuses and leaves the file byte-identical; read-only open of a torn tail writes nothing. `corrupt_frame_crc_stops_replay_at_the_tear` must damage a real frame.

### Proposed spec text (replaces the truncation sentence)

> Recovery truncates the active file at the first bad frame only when no later valid frame exists. The removed bytes are first copied to `wal/active.gwal.torn-<offset>`. A bad frame followed by a valid frame is corruption: open fails and the file is not modified.

## Not verified

No real power-loss test. Windows and macOS not tried. The length-field case was measured by file size only; which data a reopen can still rebuild from the snapshot was not checked.

## Narrowed scope (owner decision)

B as written contradicted three existing contract tests (`crash_simulation_tests`, `journal_recovery_p4_tests`), which require a complete corrupt tail frame and an oversized length to be rejected. They had not been checked before B was proposed. The implemented rule truncates only:

- a tail that is all zero bytes, or
- an unfinished frame (within the 64 MiB limit) with no valid frame after it.

Every other damage is refused and the file is left unchanged. Still open: a last frame written to full length with wrong data needs manual recovery.

## Outcome (measured, Linux)

`tests/journal_tail_tests.rs` covers the narrowed rule. The zero tail and the silent truncation after a damaged length failed before the change. The three contract tests are unchanged.
