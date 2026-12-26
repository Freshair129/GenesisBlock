---
status: draft
---

# GenesisBlockDB Production-Readiness Roadmap

**Date:** 2026-12-25 · **Baseline:** `main` at `3565ee0`, engine `0.2.10` ·
**Status:** train R1 approved and implemented on its branch, not yet merged or
released. R2 to R5 are proposed; each needs the owner's approval before work.

## Intent

Take GenesisBlockDB from "pre-1.0 engine with strong test evidence" to a product
that can be sold on **both** surfaces the owner chose on 2026-12-25:

- **Embedded SDK** — the Node addon and the iOS/Android libraries a customer
  links into their own app.
- **Standalone server** — the `genesis-db-server` binary and GHCR image a
  customer runs as a service.

The roadmap orders the work so that each release train ships something usable
on its own, and so that the slow structural work never blocks a correctness fix.

## Goals

1. No known correctness defect in vector retrieval at release time.
2. No unreviewed RustSec advisory against a shipped lockfile.
3. A server operator can authenticate callers, back up without stopping the
   process, see request latency and error rate, and read an audit trail.
4. An SDK customer gets a written compatibility promise for the on-disk format
   and one machine-readable API contract shared by every client.
5. A pull request gets a pass/fail signal in under 30 minutes.

## Non-goals

- Horizontal scaling, sharding, or an on-disk primary store. The engine stays
  in-memory and single-node, which matches `docs/POSITIONING.md` ("local-first").
- TLS termination inside the server binary. Deployments terminate TLS at a
  reverse proxy; the roadmap documents that instead.
- Replacing `chrono`. It is tracked as a reviewed exception until a later
  decision.
- Publishing the root crate to crates.io (already decided in the crates.io ADR).

## Anti-goals

- A "big bang" rewrite of `src/lib.rs`. Structure changes are move-only, one
  seam per pull request, with no behavior change.
- Any change that makes a rebuildable projection outrank the signed journal in
  the durability contract.
- Shipping a server feature (backup, audit log) through REST only, or NAPI only,
  when the capability belongs on both.

## Constraints

- Project policy R1–R10 in `AGENTS.md`: documentation first, RCA before bug
  fixes, risk classification, scope boundary.
- One active writer per worktree. Trains R3 and R4 may be planned in parallel
  but their branches must not edit `src/lib.rs` at the same time.
- Three lockfiles move together: `Cargo.lock`, `studio/src-tauri/Cargo.lock`,
  `genesisblock-mobile/src-tauri/Cargo.lock`.
- Merge, tag, release and registry publication are separate owner-authorized
  actions. No plan in this roadmap performs them.

## Approaches considered

| Approach | Trade-off | Verdict |
|---|---|---|
| **A. Release trains by risk, then by surface** (this document) | Correctness and security ship first as a patch release; shared foundations next; server and SDK tracks after that | **Chosen.** The open retrieval defect and advisories affect both surfaces today and are cheap to fix. |
| B. Finish one surface end to end, then the other | Simpler to reason about, but the second surface keeps a known retrieval defect for months | Rejected: both surfaces share one engine, so the defect is not surface-specific. |
| C. Restructure `src/lib.rs` first, then harden | Later work becomes easier to review | Rejected: a 36,000-line move with a 2–4 hour test loop is the highest-risk way to start, and it fixes nothing a customer can see. |

## Release trains

Each train gets its own implementation plan, written when the previous train's
plan is approved, so later plans are based on code that exists.

| Train | Version | Surfaces | Contents | Plan |
|---|---|---|---|---|
| **R1 Blockers** | 0.2.11 | both | `hnsw_rs` reverse-link defect (issue 294); RustSec triage (issues 284–291); REST quick wins (constant-time key compare, no startup panic on bad CORS value); operations runbook matches the real on-disk layout | [2026-12-25-release-0.2.11-blockers.md](../plans/2026-12-25-release-0.2.11-blockers.md) |
| **R2 Foundations** | 0.3.0 | both | `rust-toolchain.toml`; Dependabot; `cargo-deny` with advisory, source and **license** checks; test tiers (PR gate under 30 minutes, full suite nightly); panic-site audit of journal replay and remote-sync ingress; `curve25519-dalek` 5.x upgrade if R1 only excepted it; journal format that stores each source transaction once, so bulk-loaded databases fold again | to be written |
| **R3 Server GA** | 0.3.x | server | Online backup over REST (wraps existing `Storage::export_backup`); request metrics (count, error count, latency histogram per route); audit log and slow-query log; multiple API keys with rotation; request deadline design that actually cancels work; reverse-proxy/TLS deployment guide | to be written |
| **R4 Embedded GA** | 0.3.x | SDK | OpenAPI document for `/v1/*` generated or checked in CI; Python and Go clients added to `scripts/version.mjs check`; automated NAPI/REST parity check; written on-disk format compatibility policy and upgrade test matrix | to be written |
| **R5 Structure** | continuous after R2 | both | Move-only extraction of `src/lib.rs` seams (journal, relational projection, consensus and gossip, vector collections), each behind its own ADR; large datasets and evidence logs moved out of the git tree | to be written, one per seam |
| **1.0 gate** | 1.0.0 | both | All goals above met; compatibility policy published; soak run and crash-simulation suite green on the release candidate | checklist in R4 |

### Ordering and dependencies

```
R1 ──> R2 ──┬──> R3 (server) ──┐
            ├──> R4 (SDK)   ───┼──> 1.0 gate
            └──> R5 (structure, one seam at a time)
```

- R2's test tiers come before R5: a move-only refactor needs a fast gate to be
  reviewable.
- R3's audit log and request metrics live in `src/router.rs`, so they do not
  contend with R4, which is mostly scripts, docs and client packages.

### Decisions the owner should know about

1. **Request timeout is not in R1.** Most REST handlers call the synchronous
   engine directly; a tower `TimeoutLayer` would return an error to the caller
   while the engine keeps working. The engine already has `QueryBudget`. R3
   designs a deadline that reaches the engine instead of adding a layer that
   only looks like a timeout.
2. **`chrono` (RUSTSEC-2026-0543, unmaintained) becomes a reviewed exception**
   in R1 rather than a migration. It appears in public wire types; replacing it
   is a contract change that deserves its own ADR.
3. **`rusqlite` is upgraded in R1** to pick up the patched bundled SQLite
   (RUSTSEC-2026-0459). `projection.sqlite` is rebuildable from the journal, so
   the blast radius of a SQLite regression is a rebuild, not data loss.

## Exit criteria per train

- **R1:** self-recall regression test green on `hnsw_rs` 0.3.5 and red on 0.3.4;
  `python scripts/run_security_audit.py` exits 0; every open RustSec issue is
  either fixed or has an entry in `.github/security-advisory-exceptions.json`;
  `npm run docs:validate` green.
- **R2:** PR gate median under 30 minutes on all three hosts; `cargo deny check`
  green; no `expect`/`unwrap` reachable from journal replay or sync ingress
  without a documented invariant.
- **R3:** a backup taken over REST from a server under write load restores to a
  database whose stable frontier equals the reported one; `/metrics` exposes a
  latency histogram; every mutating request produces one audit record.
- **R4:** CI fails when a `/v1/*` route changes without the OpenAPI document
  changing; a database written by every released 0.2.x version opens on the
  release candidate.

## Left to the builder

Internal names, module boundaries inside each seam, metric names beyond the
`genesisdb_` prefix, and log record field names are decided in each train's own
plan, not here.
