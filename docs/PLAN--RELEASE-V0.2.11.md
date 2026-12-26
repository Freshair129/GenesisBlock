---
title: "Release Plan: GenesisBlockDB v0.2.11"
doc_id: "PLAN--RELEASE-V0.2.11"
status: draft
version: "0.5.0"
updated: "2026-12-26"
owner: "GenesisBlockDB Engineering"
---

# v0.2.11 Release Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship a patch release on the 0.2.x line that fixes three problems in v0.2.10: large batches that are acknowledged and then lost, stored vectors that search cannot reach, and checkpoints that never complete or leave a database unopenable.

**Architecture:** Branch `release/0.2.x` from tag `v0.2.10`, not from `main`. Backport the vector fix and the CI repairs. Fix the checkpoint regression behind its own root-cause and design approval, then forward-port it to `main`.

**Tech Stack:** Rust (`genesis-block-native`), NAPI-RS, GitHub Actions, npm, GHCR, Homebrew, Scoop.

**Spec:** `ADR--GENESISDB-RETIRE-KIMPACT` (on `main`) (release compatibility boundary), [`SPEC--GENESISDB-JOURNAL-FORMAT-V1`](SPEC--GENESISDB-JOURNAL-FORMAT-V1.md), [`VERSION`](VERSION.md), [issue #294](https://github.com/Freshair129/GenesisBlock/issues/294), [`RCA--CHECKPOINT-FOLD-REOPEN-2026-12-23`](../.brain/rca/RCA--CHECKPOINT-FOLD-REOPEN-2026-12-23.md).

**Risk (R8):** HIGH, because Task 4 changes journal checkpoint behaviour. **Complexity (R10):** C-3.

**Status:** The owner approved D1 to D4 on 2026-12-23. Task 3 is complete. The owner also approved the direction of D5 (A + B + C + D) on 2026-12-23. D6 and D7 are approved as well. The owner approved the spec and ADR text for v0.2.11 on 2026-12-23. Implementation is in progress on `claude/v0.2.11-checkpoint-fixes`.

## Decisions for the owner

D1 to D4 are approved as recommended. D5, D6 and D7 are approved in direction. Approval of the detailed text is Task 4, Step 1b.

| # | Decision | Recommendation | Reason |
|---|---|---|---|
| D1 | Release base | `v0.2.10`, not `main` | `main` contains #280, which removes `impact`, `alpha` and HQL `ALPHA`. Its ADR says that `main` is not a drop-in release of this version and that mixed-version use is not qualified. Release `main` later as `v0.3.0`. |
| D2 | Ship the vector fix alone, or hold it for the checkpoint fix | Hold | v0.2.10 cannot checkpoint a store that holds real-valued embeddings. A v0.2.11 without that fix would move v0.2.9 users onto it. Task 3 corrected the original reason: v0.2.9 also has one of the three causes, the 128 MiB segment limit. |
| D3 | Also backport #283 and #292 | No, defer to `v0.3.0` | Both conflict in `src/lib.rs` and are HIGH risk. Known limit: a journal folded before #239 can still fail to checkpoint on v0.2.11. |
| D4 | Also backport #287 (row lookup join order) | No, unless a 0.2.x consumer needs it | It applies cleanly, but its wall-clock test failed on Windows CI on 2026-11-25 and 2026-12-16. |
| D5 | Checkpoint fix design (Task 4) | A + B + C + D (direction approved) | See Task 4. A must not ship without C. D7 moves B to v0.3.0. |
| D6 | Refuse or split commits above the 64 MiB frame limit (part F) | Yes, in v0.2.11 | v0.2.10 acknowledges such a batch and then loses it. Found while drafting the spec. |
| D7 | Defer B to v0.3.0 and make `full` the default retention for schema 6 storage | Yes | New measurements show that a fold does not save space for graph data, even with B. See section 9.6 of the journal format spec. |

## Evidence

Measured on 2026-12-23, Linux x86_64, 4 cores. Engine probes used 4-dimension vectors and default `frontier_only` retention.

**Vector reachability** (6,000 vectors, 64 dimensions, test from PR #295):

| Build | Vectors not found by their own query |
|---|---|
| `v0.2.10` | 81 |
| `v0.2.10` + `hnsw_rs` 0.3.5 | 12 or fewer (test passes) |
| Database written by `v0.2.10`, reopened by `v0.2.10` | 70 |
| Same database, reopened by the patched build | 0 |

Existing databases therefore recover on upgrade, without a migration.

**Checkpoint after one `bulk_add_nodes` call** (optimized build, `save_state` twice, then reopen):

| Nodes | `v0.2.9` | `v0.2.10` | `main` (`3565ee08`) |
|---|---|---|---|
| 200 | Passes, 70 KB journal | First save 4.5 s, 2.5 MB; second not finished in 50 s | First save 1.4 s, 2.4 MB; second not finished in 50 s |
| 600 | Passes, 209 KB journal | First save 49 s, 109 MB; second fails; **reopen fails: `JOURNAL_PREFLIGHT_FAILED: corrupt segment`** | First save 17 s, 109 MB; second fails; **reopen fails with the same error** |
| 1,000 | Passes, 347 KB journal | Not measured in this build | `COMPACTION_PROOF_TOO_LARGE`; no fold; reopens |

1,000 single `add_node` calls pass on all three versions.

**Official v0.2.10 Linux server**, `POST /v1/bulk/nodes` without embeddings, then SIGTERM:

| Nodes | Shutdown time |
|---|---|
| 100 | 3.9 s |
| 300 | 93.7 s, then 185 s after a restart |
| 600 | Not finished in about 9 minutes |
| 600 with `GENESIS_RETENTION=full` | Under 0.1 s, restarts normally |

**Causes, confirmed by Task 3** (details in the RCA):

| Cause | Effect | Affected |
|---|---|---|
| JSON float parsing is not exact, so stored signatures stop verifying | Checkpoint always fails with real-valued data, even with 5 nodes. Data is kept, but the journal grows. | `v0.2.10`, `main` |
| Each folded event carries its whole source transaction (#239) | Checkpoint size grows as N² and verification as about N³ for a batch of N. A batch of 20 vectors (1,536 dimensions) exceeds a 1 MiB proof limit and never checkpoints. | `v0.2.10`, `main` |
| The fold writes segments above the reader's 128 MiB limit | The database cannot be opened | `v0.2.9`, `v0.2.10`, `main` |

| The writer does not check the 64 MiB frame limit | A larger commit is acknowledged and then discarded. | `v0.2.10`, `main`. `v0.2.9` lacks the check too, but its frames are about 3 times smaller. |

The probes in the table above used integer embeddings, which hide the first cause.

**Lost batch** (one `bulk_add_nodes` call, 1,024 real-valued vectors, 1,536 dimensions, default retention, then close and reopen):

| Build | Call result | Nodes after reopen |
|---|---|---|
| `v0.2.9` | Success | 1,024 |
| `v0.2.10` | Success | **0** |
| `main` (`3565ee08`) | Success | **0** |

The limit is reached at about 727 such vectors in one batch. With `GENESIS_RETENTION=full`, the nodes survive a completed checkpoint, but the journal does not contain them, so a crash before that checkpoint loses them. REST requests should not reach the limit, because the default body limit is 2 MB (code reading, not tested). Embedded Rust and Node.js callers can.

**Regression check:** `v0.2.10` + `hnsw_rs` 0.3.5 passed 1,183 tests in 149 test binaries with no assertion failures. Four binaries did not finish here: `concurrency` and `hnsw_capacity_tests` ran out of memory, and `hql_cypher_tests` and `rebuild_from_truth_tests` reached a 25-minute limit. CI must cover these.

## Global Constraints

- The engine version is `0.2.11` in every file that `npm run version:check` covers.
- No public API, HQL or C ABI removals relative to `v0.2.10`.
- v0.2.11 must open databases written by v0.2.9 and v0.2.10.
- Proof checks from #239 stay enforced. Do not weaken signature or authority verification to reduce size.
- Android `0.1.2` and React Native `0.1.2` are versioned separately and are not republished here. They embed older engines, so the vector defect remains in mobile until a separate release.
- Only the owner approves Task 4's design, merges, and pushes the tag.

## Review Focus

- A batch of 1,024 nodes with 1,536-dimension embeddings: every acknowledged node is present after reopen, with and without a checkpoint. (Task 4)
- `execute_batch` and edge batches, not only `bulk_add_nodes`: same behaviour. (Task 4)
- A checkpoint that would produce an unreadable segment: it fails, and the previous journal remains usable. (Task 4)
- A process killed during a slow checkpoint, as container runtimes do after a grace period: the database reopens. (Task 4)
- A database that v0.2.10 already left unopenable: the operator gets a documented result, not a generic error. (Task 5)

---

### Task 1: Release branch with working CI

`test.yml` and `security.yml` run only for pull requests into `main`, so a pull request into a release branch is untested today. The tag also has a retired macOS runner and a container smoke test that lacks an API key.

**Files:**
- Modify: `.github/workflows/test.yml`, `security.yml`, `mobile-build.yml`, `release.yml`, `server-distribution.yml`
- Modify: `scripts/docker-registry-smoke.sh`, `src/query/hql2/exec.rs`

- [ ] **Step 1:** Owner creates `release/0.2.x` at `v0.2.10`.
- [x] **Step 2:** Add `'release/**'` to the `pull_request.branches` list in `test.yml`, `security.yml` and `mobile-build.yml`.
- [x] **Step 3:** Cherry-pick #241 (`d3eaec80`, `-m 1`), the workflow changes of `21eaca7f`, and the `exec.rs` change of `7c296b70`. All three were checked and apply cleanly.
- [ ] **Step 4:** Open the pull request into `release/0.2.x`. Expected: `Tests` starts, and `fmt + clippy` passes on current stable Rust.
- [ ] **Step 5:** Record the `Security Audit` result. Two exceptions in the tag expired on 2026-10-31, and RUSTSEC-2026-0459 and RUSTSEC-2026-0620 are open. Fix or get owner approval for a dated exception. Do not extend one silently.

### Task 2: Vector reachability fix

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock`, `studio/src-tauri/Cargo.lock`, `genesisblock-mobile/src-tauri/Cargo.lock`
- Test: `tests/hnsw_reachability_tests.rs`

- [x] **Step 1:** Cherry-pick `a9e798b2` and `3fbe1f95` from PR #295. `CHANGELOG.md` conflicts; keep the release branch text, because Task 6 writes the entry.
- [x] **Step 2:** Run `cargo test --locked --no-default-features --test hnsw_reachability_tests`. Expected: 1 passed.
- [x] **Step 3:** Commit.

### Task 3: Root cause of the checkpoint regression (complete)

**Files:**
- Create: `.brain/rca/RCA--CHECKPOINT-FOLD-REOPEN-2026-12-23.md`

- [x] **Step 1:** Write failing tests. The RCA appendix holds six tests. They move to `tests/checkpoint_batch_growth_tests.rs` with the fix, because they fail on `main` today.
- [x] **Step 2:** Run them on `v0.2.9`, `v0.2.10` and `main`. Five pass on `v0.2.9`, none pass on `v0.2.10`, and one passes on `main`.
- [x] **Step 3:** Confirm the first bad commit. `b463eb81` (#239) introduced the batch growth and exposed the float defect. Its parent passes both cases. The segment limit is older (`691db5c6`).
- [x] **Step 4:** Explain each error. `SYNC_AUTH_REQUIRED` comes from float parsing. `JOURNAL_PREFLIGHT_FAILED: corrupt segment` and `COMPACTION_BASE_EVENT_PROOF_INVALID` both come from a segment above the reader limit.
- [x] **Step 5:** Record the RCA.

### Task 4: Checkpoint fix (stops for owner approval)

| Part | Change | Fixes | Risk (R8) |
|---|---|---|---|
| A | Enable `float_roundtrip` in `serde_json` | Checkpoints that always fail | MEDIUM |
| B | Store each source transaction once per base segment, reference it by hash, and replace the 1 MiB limit for it | Batch growth, and batches that never checkpoint | HIGH, format change |
| C | Before publishing a base segment, check that it is within the reader limit. If not, keep the existing journal and report the reason. | New unopenable databases | MEDIUM |
| D | Let the reader open existing base segments above 128 MiB, up to a higher fixed limit | Databases that already fail to open | MEDIUM |
| E | Split a large base into several segments | The size ceiling itself | HIGH, format change |
| F | Check the size of a commit before acknowledging it. Bulk calls split, atomic calls return an error. | Lost batches | MEDIUM |

**Decision (D5, D6 and D7):** A, C, D and F in v0.2.11 with `full` as the default retention for schema 6. B and E in v0.3.0.

- **A needs C.** With A alone, a store of 800 vectors (1,536 dimensions) checkpointed and then could not be opened. Merge C first.
- **B prevents downgrade.** v0.2.10 could not open a database after a fold with B. The v0.3.0 release notes must say so.
- **B still leaves a low ceiling.** A fold would hold about 700 vectors (1,536 dimensions) in 128 MiB. `v0.2.9` held about 4,300.
- **Known limit until E:** a store above the limit keeps its full journal and does not fold. It stays correct but uses more disk.
- **A, C and D alone are not enough.** One batch of 20 vectors (1,536 dimensions) still could not checkpoint with A applied. `full` as the default avoids that fold. An explicit fold of such a batch still fails in v0.2.11.
- **Rejected:** lowering `BULK_CHUNK` to 32. With 1,000 and 3,000 nodes, the second checkpoint did not finish in 90 s.

- [x] **Step 1:** Propose the approved parts as updates to [`SPEC--GENESISDB-JOURNAL-FORMAT-V1`](SPEC--GENESISDB-JOURNAL-FORMAT-V1.md) section 9 and [`ADR--GENESISDB-PEER-MEMBERSHIP-AUTHORIZATION`](adr/ADR--GENESISDB-PEER-MEMBERSHIP-AUTHORIZATION.md).
- [x] **Step 1b: Stop for owner approval** of the v0.2.11 text: spec sections 9.1 to 9.4 and 9.6, and section 7 of [`ADR--GENESISDB-JOURNAL-HISTORY`](adr/ADR--GENESISDB-JOURNAL-HISTORY.md), which also lists the README and test changes.
- [x] **Step 2:** Add the RCA tests, plus one failing test for each of the first four Review Focus items.
- [x] **Step 3:** Implement in the order F, C, D, A, then the default retention change, with one commit for each. The retention commit includes the README and test changes listed in the ADR.
- [x] **Step 4:** Run `cargo test --locked --no-default-features --test checkpoint_batch_growth_tests`. Expected: all pass. `folded_journal_grows_linearly_with_batch_size` needs part B, so add it in v0.3.0.
- [x] **Step 5:** Run `gossip_membership_security_tests`, `journal_format_tests` and `wal_compaction_tests`. Expected: all pass with no assertion changed. Tests that expect a fold may set `frontier_only` explicitly.
- [x] **Step 6:** Compare bulk ingest, open and checkpoint time with `v0.2.9`, and record the results in the pull request. Also measure RAM and journal size after repeated replacement of the same embeddings, because `full` keeps old vectors.

**Results of steps 4 to 6** (2026-12-26, Linux x86_64, 4 cores, Rust 1.101.0, commit `5e338907`):

- Step 4: `checkpoint_batch_growth_tests` 11 passed.
- Step 5: `gossip_membership_security_tests` 25, `journal_format_tests` 10 and `wal_compaction_tests` 2 passed.
- Step 6: official v0.2.9 and v0.2.10 Linux servers against a release build of this branch. `POST /v1/bulk/nodes`, 100 nodes per call, real-valued 384-dimension vectors, default settings, one run each. Shutdown includes the checkpoint.

| Case | Build | Ingest | Shutdown | Open | Disk | RSS after first round / after last |
|---|---|---|---|---|---|---|
| 200 nodes | v0.2.9 | 0.05 s | 0.06 s | 0.06 s | 1.4 MB | 16 / 16 MB |
| | v0.2.10 | 0.13 s | 2.3 s | 0.16 s | 11 MB | 37 / 37 MB |
| | 0.2.11 | 0.14 s | 0.03 s | 0.16 s | 12 MB | 33 / 33 MB |
| 1,000 nodes | v0.2.9 | 0.27 s | 0.26 s | 0.35 s | 7.9 MB | 25 / 25 MB |
| | v0.2.10 | 0.65 s | 11.7 s | 0.84 s | 56 MB | 47 / 47 MB |
| | 0.2.11 | 0.75 s | 0.16 s | 0.80 s | 58 MB | 63 / 63 MB |
| 200 nodes, vectors replaced 10 times | v0.2.9 | 0.05 s | 0.11 s | 0.58 s | 4.4 MB | 15 / 33 MB |
| | v0.2.10 | 0.14 s | 16.6 s | 2.0 s | 113 MB | 38 / 66 MB |
| | 0.2.11 | 0.14 s | 0.26 s | 1.8 s | 116 MB | 31 / 78 MB |

Compared with v0.2.9, 0.2.11 ingests more slowly and uses about 7 to 26 times the disk and about 2 to 2.5 times the memory in these cases. Ingest time is the first round only. The release notes should say so.

### Task 5: Upgrade and recovery

**Files:**
- Test: `tests/upgrade_v0_2_11_tests.rs`
- Modify: `docs/OPERATIONS.md`

- [x] **Step 1:** Open copies of databases written by the official v0.2.9 and v0.2.10 servers. Assert that node count, edge count and one vector query match.
- [ ] **Step 2:** Open databases that v0.2.9 and v0.2.10 left unopenable. In Task 3, two databases broken by large vector data opened with every node once the limit was raised. One broken by a large batch has not been tried.
- [x] **Step 3:** Document the result, the affected versions, and the workaround: set `GENESIS_RETENTION=full` and keep each batch small (for 1,536 dimensions, 500 vectors or fewer). State that a batch already lost by v0.2.10 cannot be recovered from the database and must be loaded again.

### Task 6: Version and changelog

**Files:**
- Modify: version files through the script, `docs/VERSION.md`, `CHANGELOG.md`

- [x] **Step 1:** Run `npm run version:set 0.2.11`, then update the engine row and history in `docs/VERSION.md`.
- [x] **Step 2:** In `CHANGELOG.md`, move the content already shipped in v0.2.10 from `[Unreleased]` to `[0.2.10] - 2026-10-17`. Add `[0.2.11]` with the three fixes, the new default retention, the affected version, and the workaround.
- [x] **Step 3:** Run `npm run version:check` and `npm run docs:validate`. Expected: both exit 0.

### Task 7: Gate, tag and publish (owner)

- [ ] **Step 1:** Confirm that Linux, Windows and macOS jobs passed on the exact commit to be tagged. On 2026-12-22 the `macos-latest` jobs were cancelled because GitHub had no runner. A cancelled job is not a pass.
- [ ] **Step 2:** Owner merges, then pushes the annotated tag `v0.2.11`. This publishes to npm and GHCR and cannot be fully undone.
- [ ] **Step 3:** Run `MCP Distribution` with `registry_version=0.2.11` to test a clean npm install on all platforms.
- [ ] **Step 4:** Run the server and container smoke tests, then repeat the 300-node batch and shutdown check on the published server. Expected: shutdown takes seconds.
- [ ] **Step 5:** Update `Formula/` and `bucket/`, which still install v0.2.7, and run the `package-manager-consumer.yml` workflow.
- [ ] **Step 6:** Owner decides whether to run `npm deprecate` on 0.2.10. Recommended, and it does not need to wait for v0.2.11, because 0.2.10 can lose acknowledged data.

**Rollback:** move the npm `latest` tag and the GHCR `latest` tag back, and publish a corrected `0.2.12`. Do not reuse or move the `v0.2.11` tag. Rolling back to v0.2.10 restores the defects. It can open the database if every segment is within 128 MiB. v0.2.9 lacks the #239 and #240 security fixes and has the 128 MiB defect.

### Task 8: Forward-port to `main`

- [ ] **Step 1:** Merge PR #295 into `main` after updating its branch. Its clippy failure is already fixed on `main`.
- [ ] **Step 2:** Port the RCA tests and the Task 4 fix to `main`, which has the same defects.
- [ ] **Step 3:** Copy the `CHANGELOG.md` and `docs/VERSION.md` entries to `main`.
- [ ] **Step 4:** Close PR #293. It has no remaining difference from `main`.

## Exit criteria

- The RCA tests and Task 4 tests pass on Linux, Windows and macOS.
- Databases from v0.2.9 and v0.2.10 open and return the same data.
- Published npm, GHCR and server artifacts pass their consumer checks.
- `main` contains both fixes.
