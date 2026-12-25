---
status: current
---

# RCA: stored vectors unreachable by vector search (issue 294)

Date: 2026-12-25
Repository: `Freshair129/GenesisBlock`
Scope: `hnsw_rs` 0.3.4 as locked by the engine, Studio and mobile lockfiles
Classification: confirmed upstream reverse-link defect.

## Symptom

Some stored vectors are never returned by vector search, even for a query equal
to the stored vector. Asking for `k=200` or raising `ef_search` to 1000 does not
recover them; asking for nearly the whole collection does.

## Evidence

Official `v0.2.10` Windows server binary, synthetic unit vectors (40 clusters,
768 dimensions, cosine collection), one `/v1/node/add` per record, measured
after `index_lag` reached 0:

| Records | Not returned first for their own vector | recall@5 |
|---|---|---|
| 1,000 | 11 | 0.979 |
| 10,000 | 151 | 0.983 |

Reproduced with the library alone (`M=16`, `max_layer=16`,
`ef_construction=200`, `ef_search=100`, `DistL2`), two sequential runs and one
`parallel_insert` run:

| `hnsw_rs` | Missed at 1,000 | Missed at 10,000 |
|---|---|---|
| 0.3.4 | 9, 6, parallel 5 | 159, 155, parallel 175 |
| 0.3.5 | 0, 0, parallel 0 | 1, 1, parallel 3 |

With 0.3.4, almost every missed record is a point drawn into an upper layer
whose in-degree at layer 0 is zero. On `main`, a regression test with 6,000
vectors misses 82.

## Root cause

`hnsw_rs` 0.3.4, `Hnsw::reverse_update_neighborhood_simple` (`src/hnsw.rs`)
stores the reverse link under the new point's top level instead of the layer
being updated:

```rust
let l_n = n_to_add.point_ref.p_id.0 as usize; // 0.3.4
let l_n = l as usize;                         // 0.3.5
```

A point with level > 0 can therefore get no incoming link at layer 0, and a
layer-0 search cannot reach it.

## Why detection failed

- `tests/hnsw_recall_floor_tests.rs` only covers collections at or below
  `EXACT_SCAN_MAX_SLOTS` (4096, `src/lib.rs`), where an exhaustive-scan
  fallback hides the defect.
- Recall benchmarks report an average, which a 1.5% miss rate does not move.

## Prevention

`tests/hnsw_self_recall_tests.rs` searches every stored vector for itself in
collections above the exact-scan threshold, through sequential insert, bulk
insert and reopen, and allows at most 0.1% misses.

Misses measured by that test (64 dimensions, debug build), RED then GREEN:

| Path | Records | 0.3.4 | 0.3.5 |
|---|---|---|---|
| Sequential insert | 5,000 | 60 | 0 |
| Bulk insert | 10,000 | 118 | 0 |
| Reopen | 10,000 | 124 | 0 |

## Still open

The committed `npm/linux-x64-gnu/index.linux-x64-gnu.node` was built with
`hnsw_rs` 0.3.4 and still has this defect. Issue 294 stays open for consumers
that copy that file until it is refreshed from a hosted build.
