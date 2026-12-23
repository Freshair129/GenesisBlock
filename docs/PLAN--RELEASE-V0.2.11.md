---
title: "Release Plan: GenesisBlockDB v0.2.11"
doc_id: "PLAN--RELEASE-V0.2.11"
status: draft
version: "0.1.0"
updated: "2026-12-23"
owner: "GenesisBlockDB Engineering"
---

# v0.2.11 Release Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship a patch release on the 0.2.x line that fixes two defects in v0.2.10: stored vectors that search cannot reach, and checkpoints that hang or leave a database unopenable after a batch insert.

**Architecture:** Branch `release/0.2.x` from tag `v0.2.10`, not from `main`. Backport the vector fix and the CI repairs. Fix the checkpoint regression behind its own root-cause and design approval, then forward-port it to `main`.

**Tech Stack:** Rust (`genesis-block-native`), NAPI-RS, GitHub Actions, npm, GHCR, Homebrew, Scoop.

**Spec:** [`ADR--GENESISDB-RETIRE-KIMPACT`](adr/ADR--GENESISDB-RETIRE-KIMPACT.md) (release compatibility boundary), [`SPEC--GENESISDB-JOURNAL-FORMAT-V1`](SPEC--GENESISDB-JOURNAL-FORMAT-V1.md), [`VERSION`](VERSION.md), [issue #294](https://github.com/Freshair129/GenesisBlock/issues/294).

**Risk (R8):** HIGH, because Task 4 changes journal checkpoint behaviour. **Complexity (R10):** C-3.

**Status:** Proposed. Nothing in this plan has been implemented or approved.

## Decisions for the owner

| # | Decision | Recommendation | Reason |
|---|---|---|---|
| D1 | Release base | `v0.2.10`, not `main` | `main` contains #280, which removes `impact`, `alpha` and HQL `ALPHA`. Its ADR says that `main` is not a drop-in release of this version and that mixed-version use is not qualified. Release `main` later as `v0.3.0`. |
| D2 | Ship the vector fix alone, or hold it for the checkpoint fix | Hold | Users on v0.2.9 do not have the checkpoint defect. A v0.2.11 without that fix would move them onto it. |
| D3 | Also backport #283 and #292 | No, defer to `v0.3.0` | Both conflict in `src/lib.rs` and are HIGH risk. Known limit: a journal folded before #239 can still fail to checkpoint on v0.2.11. |
| D4 | Also backport #287 (row lookup join order) | No, unless a 0.2.x consumer needs it | It applies cleanly, but its wall-clock test failed on Windows CI on 2026-11-25 and 2026-12-16. |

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

**Likely cause:** #239 made each folded event carry a proof that contains its whole source transaction. A batch of N nodes then stores N copies of N nodes. `BULK_CHUNK` is 1,024, so N can be 1,024. Task 3 must confirm this.

**Regression check:** `v0.2.10` + `hnsw_rs` 0.3.5 passed 1,183 tests in 149 test binaries with no assertion failures. Four binaries did not finish here: `concurrency` and `hnsw_capacity_tests` ran out of memory, and `hql_cypher_tests` and `rebuild_from_truth_tests` reached a 25-minute limit. CI must cover these.

## Global Constraints

- The engine version is `0.2.11` in every file that `npm run version:check` covers.
- No public API, HQL or C ABI removals relative to `v0.2.10`.
- v0.2.11 must open databases written by v0.2.9 and v0.2.10.
- Proof checks from #239 stay enforced. Do not weaken signature or authority verification to reduce size.
- Android `0.1.2` and React Native `0.1.2` are versioned separately and are not republished here. They embed older engines, so the vector defect remains in mobile until a separate release.
- Only the owner approves Task 4's design, merges, and pushes the tag.

## Review Focus

- A batch of 1,024 nodes with 1,536-dimension embeddings: checkpoint finishes and the database reopens. (Task 4)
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
- [ ] **Step 2:** Add `'release/**'` to the `pull_request.branches` list in `test.yml`, `security.yml` and `mobile-build.yml`.
- [ ] **Step 3:** Cherry-pick #241 (`d3eaec80`, `-m 1`), the workflow changes of `21eaca7f`, and the `exec.rs` change of `7c296b70`. All three were checked and apply cleanly.
- [ ] **Step 4:** Open the pull request into `release/0.2.x`. Expected: `Tests` starts, and `fmt + clippy` passes on current stable Rust.
- [ ] **Step 5:** Record the `Security Audit` result. Two exceptions in the tag expired on 2026-10-31, and RUSTSEC-2026-0459 and RUSTSEC-2026-0620 are open. Fix or get owner approval for a dated exception. Do not extend one silently.

### Task 2: Vector reachability fix

**Files:**
- Modify: `Cargo.toml`, `Cargo.lock`, `studio/src-tauri/Cargo.lock`, `genesisblock-mobile/src-tauri/Cargo.lock`
- Test: `tests/hnsw_reachability_tests.rs`

- [ ] **Step 1:** Cherry-pick `a9e798b2` and `3fbe1f95` from PR #295. `CHANGELOG.md` conflicts; keep the release branch text, because Task 6 writes the entry.
- [ ] **Step 2:** Run `cargo test --locked --no-default-features --test hnsw_reachability_tests`. Expected: 1 passed.
- [ ] **Step 3:** Commit.

### Task 3: Root cause of the checkpoint regression

**Files:**
- Create: `.brain/rca/RCA--COMPACTION-PROOF-BATCH-GROWTH.md`
- Test: `tests/checkpoint_batch_growth_tests.rs`

- [ ] **Step 1:** Write the failing tests. Each opens a new store with default retention, inserts, calls `flush_index()`, calls `save_state()` twice, drops the store and reopens it.

```rust
#[test] fn bulk_600_nodes_checkpoints_twice_and_reopens() {
    // 600 nodes, 4 dimensions, one bulk_add_nodes call
    assert!(first_save.is_ok() && second_save.is_ok());
    assert!(reopened.is_ok());
    assert_eq!(reopened_node_count, 600);
}
#[test] fn folded_journal_size_is_linear_in_batch_size() {
    // journal bytes after one checkpoint, batches of 100 and 400 nodes
    assert!(bytes_400 <= bytes_100 * 8);
}
```

- [ ] **Step 2:** Run them on `v0.2.9` and `v0.2.10`. Expected: they pass on `v0.2.9` and fail on `v0.2.10`.
- [ ] **Step 3:** Bisect between the tags to confirm or reject #239 (`b463eb81`) as the first bad commit.
- [ ] **Step 4:** Explain each observed error separately: `COMPACTION_BASE_EVENT_PROOF_INVALID`, `JOURNAL_PREFLIGHT_FAILED`, and the `SYNC_AUTH_REQUIRED` seen on a 1,000-node batch.
- [ ] **Step 5:** Record the RCA with symptom, evidence, root cause, why detection failed, and prevention.

### Task 4: Checkpoint fix (stops for owner approval)

Candidate designs, for the Task 3 RCA to choose between:

| Option | Effect | Limit |
|---|---|---|
| A. Store each source transaction once per base segment and reference it by hash | Removes the N × N growth | Changes journal contents. Needs a format decision and a downgrade statement. |
| B. Lower `BULK_CHUNK` from 1,024 to 32 | One line. 600 nodes then pass. | Not sufficient: with 1,000 and 3,000 nodes the second checkpoint did not finish in 90 s. Does not cover `execute_batch`. |
| C. Verify a new base segment before it replaces the old journal | Prevents an unopenable database | Does not fix the slowdown. |

**Recommendation:** A plus C. B is a fallback only.

- [ ] **Step 1:** Propose the chosen design as an update to `SPEC--GENESISDB-JOURNAL-FORMAT-V1` and `ADR--GENESISDB-PEER-MEMBERSHIP-AUTHORIZATION`. **Stop for owner approval.**
- [ ] **Step 2:** Add one failing test for each of the first four Review Focus items to `tests/checkpoint_batch_growth_tests.rs`.
- [ ] **Step 3:** Implement the approved design.
- [ ] **Step 4:** Run `cargo test --locked --no-default-features --test checkpoint_batch_growth_tests`. Expected: all pass.
- [ ] **Step 5:** Run `gossip_membership_security_tests`, `journal_format_tests` and `wal_compaction_tests`. Expected: all pass with no assertion changed.
- [ ] **Step 6:** Compare bulk ingest and checkpoint time with `v0.2.9`, and record both in the pull request.

### Task 5: Upgrade and recovery

**Files:**
- Test: `tests/upgrade_v0_2_11_tests.rs`
- Modify: `docs/OPERATIONS.md`

- [ ] **Step 1:** Open copies of databases written by the official v0.2.9 and v0.2.10 servers. Assert that node count, edge count and one vector query match.
- [ ] **Step 2:** Using a database that v0.2.10 left unopenable, determine whether the data can be recovered. This is unknown today.
- [ ] **Step 3:** Document the result, the affected versions, and the workaround: set `GENESIS_RETENTION=full` before loading batches. State that this keeps full history and uses more disk.

### Task 6: Version and changelog

**Files:**
- Modify: version files through the script, `docs/VERSION.md`, `CHANGELOG.md`

- [ ] **Step 1:** Run `npm run version:set 0.2.11`, then update the engine row and history in `docs/VERSION.md`.
- [ ] **Step 2:** In `CHANGELOG.md`, move the content already shipped in v0.2.10 from `[Unreleased]` to `[0.2.10] - 2026-10-17`. Add `[0.2.11]` with the two fixes, the affected version, and the workaround.
- [ ] **Step 3:** Run `npm run version:check` and `npm run docs:validate`. Expected: both exit 0.

### Task 7: Gate, tag and publish (owner)

- [ ] **Step 1:** Confirm that Linux, Windows and macOS jobs passed on the exact commit to be tagged. On 2026-12-22 the `macos-latest` jobs were cancelled because GitHub had no runner. A cancelled job is not a pass.
- [ ] **Step 2:** Owner merges, then pushes the annotated tag `v0.2.11`. This publishes to npm and GHCR and cannot be fully undone.
- [ ] **Step 3:** Run `MCP Distribution` with `registry_version=0.2.11` to test a clean npm install on all platforms.
- [ ] **Step 4:** Run the server and container smoke tests, then repeat the 300-node batch and shutdown check on the published server. Expected: shutdown takes seconds.
- [ ] **Step 5:** Update `Formula/` and `bucket/`, which still install v0.2.7, and run the `package-manager-consumer.yml` workflow.
- [ ] **Step 6:** Owner decides whether to run `npm deprecate` on 0.2.10.

**Rollback:** move the npm `latest` tag and the GHCR `latest` tag back, and publish a corrected `0.2.12`. Do not reuse or move the `v0.2.11` tag. Rolling back to v0.2.10 restores both defects, and v0.2.9 lacks the #239 and #240 security fixes.

### Task 8: Forward-port to `main`

- [ ] **Step 1:** Merge PR #295 into `main` after updating its branch. Its clippy failure is already fixed on `main`.
- [ ] **Step 2:** Port Task 3 tests and the Task 4 fix to `main`, which has the same defect.
- [ ] **Step 3:** Copy the `CHANGELOG.md` and `docs/VERSION.md` entries to `main`.
- [ ] **Step 4:** Close PR #293. It has no remaining difference from `main`.

## Exit criteria

- Task 3 and Task 4 tests pass on Linux, Windows and macOS.
- Databases from v0.2.9 and v0.2.10 open and return the same data.
- Published npm, GHCR and server artifacts pass their consumer checks.
- `main` contains both fixes.
