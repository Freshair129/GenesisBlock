# RCA: Crafted `query_sql` Text Aborts the Process

## Status / Date

Root cause confirmed; fix implemented / 2026-12-26. Approved by the owner on 2026-12-26.

## Symptom

`query_sql` with `SELECT $x('); ` followed by 50,000 statements ends the process.

## Evidence

On `2abd2a73`, with the test from `eac6ab53`:

```
has overflowed its stack
fatal runtime error: stack overflow, aborting   (SIGABRT)
```

## Root Cause

`sql_first_terminator` did not read SQLite variable tokens. It took the quote in
`$x(')` as the start of a string and missed the `;` after it. `rusqlite` 0.41
`prepare` recurses once for every further statement (as stated in `eac6ab53`;
the recursion was not traced again).

## Why Detection Failed

The `rusqlite` upgrade on the 0.2.x line did not carry the fix that `main`-based
work (PR 298) made after the same upgrade. Existing tests assumed that a missed
`;` was harmless.

## Fix

Backport of the `src/lib.rs` and test changes of `eac6ab53`: the scanner splits
input as SQLite's tokenizer does.

## Prevention

When a dependency upgrade is carried to two release lines, carry the fixes that
follow it too.
