# RCA: Keyless REST Server Accepted Any Host Header (DNS Rebinding)

## Status / Date

Server behaviour confirmed; fix implemented / 2026-12-26. Approved by the owner
on 2026-12-26. Not tested with a browser.

## Symptom

A server with no `GENESIS_API_KEY` (the default) served reads and writes for a
request whose `Host` named a foreign domain.

## Root Cause

Loopback binding was the only protection. `api_key_guard` does nothing without a
key, and `cors_layer` limits cross-origin reads only: after DNS rebinding the
page is same-origin with the server. No layer checked `Host`.

## Why Detection Failed

The REST tests sent no `Host` header. The threat model covered other machines and
other origins, not a name that resolves to loopback.

## Fix

`loopback_host_guard` in `src/router.rs`: without a key, 403 unless every `Host`
header and the URI authority name `localhost` or a loopback address. Requests
that name no host are served. It also covers `/metrics`.

## Outcome (measured)

`tests/rest_api_tests.rs` (three tests). Before: 200 for a foreign host. After:
403 for read and write, on the release server binary too.
