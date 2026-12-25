# RCA: RustSec advisory triage for release 0.2.11

## Status / Date

Triage applied; local validation recorded in the task report; hosted CI pending / 2026-12-25.

## Symptom

`scripts/run_security_audit.py` exits non-zero: open RustSec advisories against the three committed lockfiles.

## Root cause

Dependencies were pinned before the advisories were published. No code defect in this repository caused them.

## Why detection worked late

The audit gate runs on manifest or lockfile changes and weekly; advisories filed between runs stay open until triaged.

## Dispositions

| Issue | Advisory | Package | Disposition |
|---|---|---|---|
| 289, 290, 291 | RUSTSEC-2026-0649/-0650/-0659 | serde_json 1.0.157 | Already patched in all three lockfiles. |
| 284 | RUSTSEC-2026-0459 | libsqlite3-sys 0.30.1 | Fixed: 0.39.1 via rusqlite 0.41.1. |
| 285 | RUSTSEC-2026-0486 | rustix 1.1.4 | Fixed: 1.1.6 (root lockfile; the only one with rustix 1.x). |
| 288 | RUSTSEC-2026-0620 | curve25519-dalek 4.1.3 | Exception until 2027-03-25, remove at 0.3.0; upgrade in train R2. |
| 286 | RUSTSEC-2026-0543 | chrono 0.4.x | Exception until 2027-03-25, remove at 1.0.0; no patched release. |

### RUSTSEC-2026-0459 evidence and consequences

`rusqlite` 0.41.0 is the lowest release that requires `libsqlite3-sys` 0.39. It declares Rust 1.89,
so the package minimum moved from 1.88 to 1.89 (owner-side ruling during Task 2).
The `fallible_uint` feature restores `u64`/`usize` conversions. Its `ToSql` and `FromSql`
implementations are the same as in 0.32: out-of-range values return an error, with no wrapping.
`Connection::set_limit`, `authorizer` and `progress_handler` now return `Result`; `query_sql`
propagates these errors and so fails closed.

### RUSTSEC-2026-0620 evidence

The advisory: versions 4.0.0-4.1.3 use AVX-512 only when built with nightly on a CPU with
`avx512ifma` and `avx512vl`; "compile on stable" is a listed workaround. In the 4.1.3 source:

- `build.rs:43` emits `cfg(nightly)` only when rustc's channel is Nightly.
- `src/backend/mod.rs:49,56,91,103,123,153,184,213,231,245`:
  `#[cfg(all(curve25519_dalek_backend = "simd", nightly))]` guards every AVX-512 path.
- `src/backend/vector/mod.rs:19`: `#[cfg(nightly)]`.
- `src/backend/vector/scalar_mul/{pippenger.rs:14,precomputed_straus.rs:16,straus.rs:16,variable_base.rs:5,vartime_double_base.rs:16}`:
  `conditional("avx512ifma,avx512vl", nightly)`.

No workflow, script, Dockerfile or manifest in this repository selects nightly or sets
`curve25519_dalek_backend`. Residual risk: a from-source build with nightly on x86_64 is affected.

### Warnings in the Studio and mobile lockfiles

These are informational warnings. They do not fail the gate, so they have no exception entry.

| Package | Advisory | Pulled in by | Disposition |
|---|---|---|---|
| proc-macro-error 1.0.4 | RUSTSEC-2024-0370 | tauri -> gtk -> glib-macros 0.18 (Studio, mobile) | No action in R1. |
| proc-macro-error2 2.0.1 | RUSTSEC-2026-0173 | lockfile chain hnsw_rs -> env_logger -> jiff -> defmt -> defmt-macros (mobile); `cargo tree` shows no active build edge | No action in R1. |
| unic-char-property, unic-char-range, unic-common, unic-ucd-ident, unic-ucd-version 0.9.0 | RUSTSEC-2025-0081, -0075, -0080, -0100, -0098 | tauri-utils -> urlpattern 0.3 (Studio, mobile) | No action in R1. |
| glib 0.18.5 | RUSTSEC-2024-0429 | tauri GTK stack (Studio, mobile); patched 0.20 is outside the range | No action in R1. |
| tao 0.35.3 | RUSTSEC-2026-0717 | tauri-runtime-wry (Studio, mobile); patched 0.37.2 is outside the range | No action in R1. |
| chacha20 0.10.1 | yanked | rand 0.10 (Studio) | Fixed: 0.10.2. |
| serde, serde_core, serde_derive 1.0.229 | yanked | direct and transitive (Studio) | Fixed: 1.0.230. |
| pin-project-lite 0.2.17 | yanked | tokio (all three) | Fixed: 0.2.19. |

## Prevention

Keep the exception registry dated; `validate_security_exceptions.py` fails when an entry expires or
reaches its removal version.

## Baseline (before any change, exit 1)

```text
Scanning Cargo.lock for vulnerabilities (342 crate dependencies)
  RUSTSEC-2026-0620 curve25519-dalek 4.1.3 vulnerability
  RUSTSEC-2026-0459 libsqlite3-sys 0.30.1 vulnerability
  RUSTSEC-2026-0543 chrono 0.4.44 unmaintained
  RUSTSEC-2026-0486 rustix 1.1.4 unsound
  yanked pin-project-lite 0.2.17
  error: 2 vulnerabilities found!
  warning: 3 allowed warnings found
Scanning studio/src-tauri/Cargo.lock for vulnerabilities (587 crate dependencies)
  RUSTSEC-2026-0620 curve25519-dalek 4.1.3 vulnerability
  RUSTSEC-2026-0459 libsqlite3-sys 0.30.1 vulnerability
  RUSTSEC-2026-0543 chrono 0.4.45 unmaintained
  RUSTSEC-2024-0370 proc-macro-error 1.0.4 unmaintained
  RUSTSEC-2025-0081 unic-char-property 0.9.0 unmaintained
  RUSTSEC-2025-0075 unic-char-range 0.9.0 unmaintained
  RUSTSEC-2025-0080 unic-common 0.9.0 unmaintained
  RUSTSEC-2025-0100 unic-ucd-ident 0.9.0 unmaintained
  RUSTSEC-2025-0098 unic-ucd-version 0.9.0 unmaintained
  RUSTSEC-2024-0429 glib 0.18.5 unsound
  RUSTSEC-2026-0717 tao 0.35.3 unsound
  yanked chacha20 0.10.1
  yanked pin-project-lite 0.2.17
  yanked serde 1.0.229
  yanked serde_core 1.0.229
  yanked serde_derive 1.0.229
  error: 2 vulnerabilities found!
  warning: 14 allowed warnings found
Scanning genesisblock-mobile/src-tauri/Cargo.lock for vulnerabilities (547 crate dependencies)
  RUSTSEC-2026-0620 curve25519-dalek 4.1.3 vulnerability
  RUSTSEC-2026-0459 libsqlite3-sys 0.30.1 vulnerability
  RUSTSEC-2026-0543 chrono 0.4.45 unmaintained
  RUSTSEC-2024-0370 proc-macro-error 1.0.4 unmaintained
  RUSTSEC-2026-0173 proc-macro-error2 2.0.1 unmaintained
  RUSTSEC-2025-0081 unic-char-property 0.9.0 unmaintained
  RUSTSEC-2025-0075 unic-char-range 0.9.0 unmaintained
  RUSTSEC-2025-0080 unic-common 0.9.0 unmaintained
  RUSTSEC-2025-0100 unic-ucd-ident 0.9.0 unmaintained
  RUSTSEC-2025-0098 unic-ucd-version 0.9.0 unmaintained
  RUSTSEC-2024-0429 glib 0.18.5 unsound
  RUSTSEC-2026-0717 tao 0.35.3 unsound
  yanked pin-project-lite 0.2.17
  error: 2 vulnerabilities found!
  warning: 11 allowed warnings found
```
