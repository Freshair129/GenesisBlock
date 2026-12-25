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

`libsqlite3-sys` 0.39 no longer builds the bundled SQLite with `SQLITE_ENABLE_MEMORY_MANAGEMENT`
(0.30.1 did). `src/lib.rs` uses no heap-limit or release-memory API. The option also changes how the
page cache is grouped, so memory use may differ; this was not measured.

### Open: the committed Linux addon is not fixed (issues 284, 289, 290, 291, 294)

`npm/linux-x64-gnu/index.linux-x64-gnu.node` is committed and was not rebuilt. Its strings show
`rusqlite` 0.32.1 (`libsqlite3-sys` 0.30.1, SQLite 3.46.0), `serde_json` 1.0.150 and
`hnsw_rs` 0.3.4. npm releases build fresh addons, so they are not affected. A consumer that copies
this file (`npm/linux-x64-gnu/README.md` names the zuri-ai `ki17` image stage) still gets the old
SQLite and the issue 294 vector defect. Whether that addon can reach the `serde_json` defects was
not assessed. The audit reads lockfiles only, so it does not see this file.

Issues 284, 289, 290, 291 and 294 stay open for that consumer until the file and its README
provenance table are refreshed from a hosted build.

## I-2: a missed statement terminator in `query_sql` aborts the process

Found in review of the `rusqlite` upgrade, before release.

**Symptom.** A crafted `query_sql` input ends the whole process with a stack overflow instead of
returning an error. It is reachable through NAPI `querySql` and by Rust callers; there is no REST
route. No write or data exposure: the read-only open and the authorizer still apply.

**Evidence.** `tests/readonly_sql_surface_tests.rs`,
`a_quote_inside_a_variable_suffix_cannot_hide_a_statement_flood`, sends
`SELECT $x('); ` followed by 50,000 times `SELECT 1;`. Before the fix:
`has overflowed its stack` / `fatal runtime error: stack overflow, aborting` (SIGABRT).

**Root cause.** Two things together. `rusqlite` 0.41.1 `prepare` calls itself on the text after
the first statement while it still holds that statement, so depth grows with the number of
statements (0.32.1 did not). The only guard, `sql_first_terminator`, did not know SQLite's variable
tokens: `$`, `@`, `:` and `#` names may carry a `(...)` suffix, so SQLite reads `$x(')` as one
token while the scanner read `'` as opening a string and found no `;`.

**Why it was missed.** The scanner's comment said a missed terminator was harmless because SQLite
ignores the rest. That was true of 0.32.1 and was not re-checked for the upgrade: the changelog
review covered API changes, not this behaviour. No test compared the scanner with SQLite's tokenizer.

**Fix.** The scanner now consumes variable tokens, `?NNN`, byte-order marks and names as
`sqlite3GetToken` does. No SQL length cap was added. Checked once, outside the test suite: on
1,642,144 random inputs that the bundled tokenizer accepts and that contain a terminator, the new
scanner and `sqlite3GetToken` found the same first `;` (no mismatch). NUL bytes, unterminated
quotes and brackets and the comment forms gave no missed terminator: SQLite stops at NUL, rejects an
unterminated quote or bracket, and reads an unterminated comment to the end as the scanner does.

**Prevention.** The doc comment now says a missed terminator aborts the process. The tests cover each
variable prefix and suffix byte. On a `rusqlite` or `libsqlite3-sys` upgrade, re-check
`sqlite3GetToken` and `Connection::prepare` against the scanner.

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
| proc-macro-error 1.0.4 | RUSTSEC-2024-0370 | tauri -> gtk -> glib-macros 0.18 (Studio, mobile) | No action in R1. A procedural macro: it runs at build time and is not part of the shipped binary. Review 2027-03-25. |
| proc-macro-error2 2.0.1 | RUSTSEC-2026-0173 | lockfile chain hnsw_rs -> env_logger -> jiff -> defmt -> defmt-macros (mobile) | No action in R1. In the lockfile only: `cargo tree --target all` shows no build edge for the enabled features. Review 2027-03-25. |
| unic-char-property, unic-char-range, unic-common, unic-ucd-ident, unic-ucd-version 0.9.0 | RUSTSEC-2025-0081, -0075, -0080, -0100, -0098 | tauri-utils -> urlpattern 0.3 (Studio, mobile) | No action in R1. Linked into the shells. The advisories report no defect, only that the crates are unmaintained. Which inputs reach them: not assessed. Review 2027-03-25. |
| glib 0.18.5 (unsound) | RUSTSEC-2024-0429 | tauri GTK stack (Studio, mobile); patched 0.20 is outside the range | No action in R1. The defect is in `VariantStrIter`; no crate source in the local registry outside `glib` names it or `array_iter_str`, and neither shell does. Linux and BSD GTK builds only. Review 2027-03-25. |
| tao 0.35.3 (unsound) | RUSTSEC-2026-0717 | tauri-runtime-wry (Studio, mobile); patched 0.37.2 is outside the range | No action in R1. Linux and BSD only; iOS and Android are not affected. Reachable in principle: `tauri-plugin-dialog` asks a parent window for its display handle. It crashes only if no X11 display can be opened on a non-Wayland backend. Whether Studio can reach that state while a window exists: not assessed. Review 2027-03-25. |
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
