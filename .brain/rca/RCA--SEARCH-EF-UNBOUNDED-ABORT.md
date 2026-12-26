# RCA: Unbounded `ef_search` Aborted the Process

## Status / Date

Root cause confirmed; fix implemented / 2026-12-26. Approved by the owner on
2026-12-26.

## Symptom

`memory allocation of 34359738360 bytes failed` (SIGABRT) on a search with a
very large `ef_search`. A collection created with such a default aborted the
process on every search, also after restart. Affects v0.2.10.

## Root Cause

`ef` was taken from the query, the collection or the engine with no upper limit.
`hnsw_rs` 0.3.5 allocates two heaps with `BinaryHeap::with_capacity(ef)`, and a
failed allocation in Rust aborts.

## Why Detection Failed

Validation rejected only 0. The query budget limits candidates and rows, not the
search width.

## Fix

Clamp to `MAX_EF_SEARCH = 65_536` where `ef` is resolved. Clamping instead of
rejecting repairs collections that already store a huge value.

## Outcome (measured)

`tests/search_effort_tests.rs` (per query, collection default, engine-wide).
Before: SIGABRT. After: 3 passed, and the release server keeps running.
