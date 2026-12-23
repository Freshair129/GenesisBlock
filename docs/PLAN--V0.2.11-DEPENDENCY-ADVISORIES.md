# Proposal: dependency advisories blocking v0.2.11

- **Status:** proposed, not approved
- **Date:** 2026-12-23
- **Risk (R8):** HIGH (security, database engine, signatures)

## Finding

`cargo audit` on `release/0.2.x` reports 5 vulnerabilities in the root lockfile. `main` has the `curve25519-dalek` and `libsqlite3-sys` ones too.

| Advisory | Crate | Effect on GenesisBlock |
|---|---|---|
| RUSTSEC-2026-0620 | `curve25519-dalek` 4.1.3 | **Not reachable in our builds.** 4.x compiles the AVX-512 backend only on nightly Rust (`build.rs`); CI, release workflows and the Dockerfile use stable. A user who builds from source with nightly on an AVX-512 CPU is exposed. |
| RUSTSEC-2026-0459 | `libsqlite3-sys` 0.30.1 (bundles SQLite 3.46.0) | **Present.** Needs a crafted database plus `-wal` pair. Backup restore accepts only allow-listed names, so a bundle cannot plant `projection.sqlite-wal`. Someone who can write in the data directory can, and query results could then expose process memory. |
| RUSTSEC-2026-0649, 0650, 0659 | `serde_json` 1.0.150 | Not analysed; upgrading is trivial. |

The other advisories in the output (`chrono`, `rustix`, `tokio`, `pin-project-lite`) are warnings and do not fail the job.

## Exceptions are not an option here

`security.yml` says real vulnerabilities must never be placed in the ignore list, and `main` removed one for that reason (`c63c42a4`). An exception for the two crates above would break that policy, so this replaces the earlier suggestion of a dated exception.

## Trial upgrade (scratch worktree, not committed)

| Change | Result |
|---|---|
| `serde_json` 1.0.157 | compiles |
| `ed25519-dalek` 3 (brings `curve25519-dalek` 5.1.0) | compiles, no source change |
| `rusqlite` 0.41 (brings SQLite 3.54) | compiles after adding the `fallible_uint` feature and one `let mut` |
| `cargo check --no-default-features --all-targets` | passes with 3 `unused Result` warnings at `src/lib.rs:14106-14123` |

The 3 warnings are security relevant: they are the SQLite limit and authorizer calls on the query surface, which now return `Result`. They must use `?`, not be silenced.

## Proposal

Upgrade all three in v0.2.11:

1. `serde_json` 1.0.157.
2. `ed25519-dalek` 3.
3. `rusqlite` 0.41, with `rust-version` raised from **1.88 to 1.89**.

The cost is that a patch release raises the minimum Rust version. The alternative is to move `main` first and ship v0.2.11 with a red audit, which this proposal does not recommend.

## Acceptance

- `cargo audit` reports 0 vulnerabilities for the root lockfile, and the Studio and mobile lockfiles are checked too.
- Full Rust suite, `npm test`, clippy with `-D warnings`.
- A database written by v0.2.10 opens: signed journal events, identity key and compaction proofs still verify, and `projection.sqlite` reads.
- The read-only SQL tests prove the authorizer still denies writes and attach.

## Not verified

No tests were run on the upgraded tree. `cargo audit` was not run on it. Old-signature compatibility, the mobile and Windows builds, and the other two lockfiles were not tried.
