# RCA: Hourly Maintenance Deletes Nodes That Have No Edges

## Status / Date

Root cause confirmed; fix implemented / 2026-12-26. Approved by the owner on 2026-12-26.

## Symptom

On a Node.js host, including the MCP server, every non-MASTER node without an
edge was durably retracted after one hour of uptime.

## Evidence

`tests/maintenance_pruning_tests.rs` on `2abd2a73`:

```
maintenance: pruning orphaned node 'lonely'
maintenance deleted a node that has no edges
```

The same code is in tag `v0.2.10` (read, not run). The REST server and the FFI
libraries do not start the loop.

## Root Cause

`start_autonomic_loop` calls `perform_autonomic_optimization` every hour, which
calls `prune_orphaned_nodes`. Its "Legacy Orphan Pruning" block retracted any
node that was not MASTER and had no in or out edge, with no age limit and no
option to turn it off.

## Why Detection Failed

No test called either function. The first pass runs only after one hour, longer
than any test or CI job.

## Fix

- Removed the orphan-pruning block. TTL expiry stays.
- Removed the `generate_meta_graph` call from the hourly task and capped
  `meta_history` at 24 entries per cluster. A new node gets its own cluster id,
  so keeping edgeless nodes would otherwise store one centroid per node per hour.

Nodes already pruned are not restored.

## Prevention

A background task that deletes data needs a test that calls it directly, without
waiting for its timer.
