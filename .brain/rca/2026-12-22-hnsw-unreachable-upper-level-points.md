# RCA: stored vectors unreachable by vector search

Date: 2026-12-22. Issue: #294. Risk: LOW (dependency update, no schema or API change).

## Symptom

About 1.5% of stored vectors are not returned even for a query equal to the stored vector. Raising
`ef_search` does not help.

## Evidence

- Official `v0.2.10` server: 11 of 1,000 and 151 of 10,000 records missed (768-d synthetic vectors).
- Library alone, same parameters: `hnsw_rs` 0.3.4 missed 155-175 of 10,000; 0.3.5 missed 1-3.
- With 0.3.4, almost every missed point is above layer 0 and has no incoming link at layer 0.
- `tests/hnsw_reachability_tests.rs` misses 82 of 6,000 on 0.3.4 and passes on 0.3.5.

## Root cause

`hnsw_rs` 0.3.4 `reverse_update_neighborhood_simple` stores the reverse link under the new point's
top layer (`n_to_add.point_ref.p_id.0`) instead of the layer being updated (`l`). Fixed in 0.3.5.

## Why the issue escaped detection

Recall tests use collections below `EXACT_SCAN_MAX_SLOTS`, where an exact scan can hide the graph,
or measure average recall, which stays near 0.98 while specific points are permanently unreachable.

## Prevention

A reachability test above the exact-scan threshold: every stored vector is queried with itself.
