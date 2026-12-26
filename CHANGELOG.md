# Changelog

All notable changes to GenesisBlockDB are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.11] - unreleased

### Changed

- Hourly maintenance (Node.js addon) now only removes nodes whose TTL has
  expired. It no longer builds the meta-graph, so `getMetaHistory` returns only
  the results of explicit builds, at most 24 entries per cluster. To remove a
  node that has no edges, set a TTL or retract it.

### Fixed

- **Hourly maintenance deleted data.** Every non-MASTER node without an edge was
  retracted after one hour of uptime. Nodes already removed this way are not
  restored by upgrading.
- **Crafted `query_sql` text could abort the process.** The one-statement check
  missed a `;` after a variable such as `$x(')`, and a long statement tail then
  overflowed the stack.
- **Acknowledged data could be lost.** In v0.2.10 one commit larger than 64 MiB
  (for example about 730 vectors of 1,536 dimensions in one `bulk_add_nodes`
  call) returned success and was later discarded. Bulk calls now split, and
  atomic calls return `JOURNAL_FRAME_TOO_LARGE`. A batch that was already lost
  cannot be recovered from the database and must be loaded again.
- Checkpoints of real-valued data failed with `SYNC_AUTH_REQUIRED` because JSON
  floats were not parsed exactly.
- Databases could become unopenable (`corrupt segment`) after a checkpoint wrote
  a segment above the reader limit. The writer now stays within 128 MiB, and
  64-bit desktop and server builds read existing segments up to 2 GiB.
- A damaged tail of the active journal (for example zero bytes after a power
  loss) made the database unopenable, and a damaged length field could silently
  discard later frames. A zero-filled tail or an unfinished last frame is now
  copied aside and truncated; a damaged length with a valid frame after it is
  refused. Other damaged frames are refused as before.
- Some stored vectors could be unreachable by search (`hnsw_rs` 0.3.5).
- Workaround for v0.2.10 until you upgrade: set `GENESIS_RETENTION=full` and
  keep each batch small (500 vectors of 1,536 dimensions or fewer).

### Security

- **A keyless server answered any `Host` name (DNS rebinding).** Without
  `GENESIS_API_KEY` the server now returns 403 unless `Host` is `localhost` or a
  loopback address. **Behaviour change:** a keyless server behind a reverse
  proxy that forwards a public host name must now set `GENESIS_API_KEY`.
- **A large `ef_search` aborted the process**, and a large collection default did
  so on every search. Values above 65,536 are now treated as 65,536; affected
  collections work again without migration.
- Updated `rusqlite` to 0.41 (bundled SQLite 3.54, RUSTSEC-2026-0459),
  `ed25519-dalek` to 3 (`curve25519-dalek` 5.1.0, RUSTSEC-2026-0620) and
  `serde_json` to 1.0.157 (RUSTSEC-2026-0649, 0650, 0659).

### Changed

- The minimum Rust version is now 1.89 (was 1.88).
- Schema 6 databases now default to the `full` retention profile. History is
  kept and the journal grows; set `GENESIS_RETENTION=frontier_only` to restore
  folding at every checkpoint.

## [0.2.10] - 2026-10-17

### Security

- The standalone server now fails closed when bound outside loopback without a
  non-empty `GENESIS_API_KEY`; this covers the container's default
  `0.0.0.0` bind. Gossip synchronization now uses operator-configured member
  identities and enforces MASTER authority at reconciliation ingress.
- Bound and expire gossip peer and pending-request state, and enforce
  `AccessPolicy` on unscoped community insight reads.

### Fixed

- Map `/v1/insight/gaps` access-policy failures to the same HTTP 401
  authorization response used by the other community insight routes.
- Keep the Studio and mobile Tauri lockfiles synchronized with engine version
  changes, and include both lockfiles in the version consistency gate.

### Fixed - Keep node properties aligned through REST recovery

The node-ID allocator now starts at zero when replaying an empty snapshot and
resumes after the largest saved key for a populated snapshot. This keeps
journal replay aligned with vector metadata and the SQLite properties
projection. A portable standalone-server regression now covers hard process
termination after acknowledged REST writes and graceful checkpoint/reopen on
three fresh databases. The Windows v0.2.9 release artifact reported in issue
#222 remains historical evidence and was not modified.

### Fixed - deployed benchmark fixture compatibility

GenesisRAG17 workers now accept the deployed per-record `benchmarks[].queries`
fixture shape as well as the legacy root `queries` shape. Benchmark rows are
scoped to the candidate generation before metrics are calculated, preserving
the fixture contract used by the production-like Compose worker.

### Fixed - worker lock recovery after container restart

GenesisRAG17 worker locks now record the process start identity. A restarted
container that reuses PID 1 can recover a legacy lock from the previous process
instance, while a live same-instance owner remains rejected. The worker suite
covers both cases.

## [0.2.9] - 2026-09-27

### Updated - published Python distribution status

- Refresh the npm README and Python SDK guides to document the published
  `genesisblockdb-client` 0.1.0 package and its clean PyPI consumer verification.
  No engine behavior changed.

## [0.2.8] - 2026-09-27

### Fixed - npm release distribution guide

- Refresh the README embedded in the npm package so its installation matrix
  matches the registry, Maven Central, Go proxy, GHCR, GitHub Release, Homebrew,
  and Scoop consumer evidence recorded for issue #166. No engine behavior
  changed.

## [0.2.7] - 2026-09-27

### Published - Android SDK 0.1.2

- Publish `io.github.freshair129:genesisdb-android:0.1.2` to Maven Central with
  `kotlinx-serialization-json` available on the consumer compile classpath. The
  clean x86_64 emulator consumer passed against the public artifact in
  [Mobile Build run 36316221124](https://github.com/Freshair129/GenesisBlock/actions/runs/36316221124).

### Added

- Add standalone REST server binaries and a GHCR image release path with a
  container persistence smoke check.
- Package the MCP server as the `genesisblock-mcp` command in the main npm
  package; add Python wheel/sdist and Go submodule distribution workflows.

### Fixed

- Remove the `atomic-polyfill` dependency from the Rust test dependency graph.

The registry publications for this release remain gated on the matching
version-tag workflows and clean-consumer checks; see the root README for the
verified channel status.

## [0.2.6] - 2026-09-09

### Added - read-only SQL over the relational projection

`Storage::query_sql` and the `querySql` NAPI method run caller-supplied SELECT
against `projection.sqlite`. Sanctioned by
`ADR--GENESISDB-EMBEDDED-SQLITE-SUBSTRATE` §2.2 rule 5; designed in
`SPEC--GENESISDB-READONLY-SQL-SURFACE`.

The relational IR could not express `>`, `LIKE`, `IN`, `OR`, `GROUP BY`,
`ORDER BY` or a subquery - `RelationalFilter` has two fields and one
constructor, `equal` - so reporting work had to leave the engine, which is how
dual-write starts. SQLite could already do all of it; what was missing was a
way to ask.

Read-only is enforced in four places, not by inspecting the SQL text:

- a **separate** `SQLITE_OPEN_READ_ONLY` connection, so SQLite refuses writes
  itself and correctness does not depend on this code telling SELECT from
  INSERT. The shared writable connection is not reused: an authorizer or limit
  left on it would change how the engine's own writes behave.
- an **allow-list** authorizer - anything not positively recognised as a read
  is denied, including action variants SQLite may add later. A deny-list would
  be blind to whatever it did not enumerate.
- `SQLITE_LIMIT_ATTACHED = 0`, so ATTACH cannot reach another file.
- a progress handler that interrupts past a 5s deadline, because a read-only
  query can still burn a core forever.

Over the row cap (10,000) or byte budget is an **error**, never a silent
truncation: a result cut without saying so is a wrong answer that looks right.

Two further rejections exist for a reason other than safety, both found by
measuring the finished implementation rather than by reading it. SQLite compiles
only the **first** statement of its input and silently drops the rest, so
`SELECT ...; DROP TABLE ...` returned the SELECT's rows and an `Ok` (the DROP
provably never ran - the table was still there afterwards). And two result
columns sharing a name collapse into one JSON key: `SELECT id, price AS id`
returned `{"id": <the price>}` - not a field the caller notices missing, but the
wrong value under an expected name. Neither could write anything; both answered
`Ok` to a question that was only half asked, which is the same class of
wrong-answer-that-looks-right as a silently truncated result set, so both get the
same treatment. The multi-statement check is a scanner rather than a parser, and
its failure modes are bounded in one direction: over-reading rejects a legitimate
query out loud, while under-reading lands back on SQLite's own behaviour, which
is already safe. Tests cover the cases that must *not* be rejected too - a `;`
inside a string, a comment, a quoted identifier, and Thai text, the last of which
pins the byte scan against multi-byte UTF-8.

Nine tests, each proven by execution, and every guard was proven to FAIL by
planting the defect rather than by reading the code. Disabling the authorizer
turns two of them red - and doing that exposed a test that would otherwise have
passed for the wrong reason: with the authorizer gone, an `INSERT` written with
placeholders was rejected for having the wrong parameter count, not for being
a write. The cases now assert *why* a statement was refused, and
`a_read_only_pragma_is_denied_by_the_authorizer_alone` exists specifically
because every other case is also caught by the read-only connection or the
attach limit, so none of them can detect the authorizer going missing. Removing
the multi-statement and duplicate-column checks turns their two tests red as
well.

Deliberately **not** exposed over REST. Network-reachable SQL is a different
class of exposure, and the surface reads the whole projection with no
per-caller separation; `napi_rest_parity_tests` carries that as a documented
`None` entry rather than an omission.

### Fixed - snb-bulk-ingestion can now detect an edge regression, and the published cost was optimistic

The harness CLAUDE.md names for "before claiming no perf regression" never timed
its edge phase. It ran `bulk_add_edges` and printed `Bulk Chain Linking
Complete.` — the whole measurement was node-side. That blindness was not
theoretical: the edge projection moved edge ingestion by a factor of several and
this harness reported nothing.

Timing the phase was the easy half. The harder question was whether the harness
could resolve a regression at its size, and measured, it could not: at 4,999
edges its own rate spans 192.7-354.5 us/edge across five runs of ONE build, a
162 us spread against a ~149 us effect. Raised to 40,000, where ten settled runs
span 326.6-431.2 (sd ~35).

Proven by planting the defect rather than by argument: built with the
`Event::Edge` arms removed — the pre-#163 node-only projection — the same
harness reports 40.6-60.2 us/edge over ten runs. The ranges do not touch, and
the worst run without the projection is 5.4x faster than the best run with it.

**The measurement also corrected a number already merged in #163.** That spec
reported 91 -> 240 us/edge, a 2.6x cost. Its benchmark supplied sorted ids
(`e0, e1, ...`), while the API default is `id: None`, which mints a random
`Uuid::new_v4()`. The `edges` table has a TEXT primary key, so sorted ids append
to the B-tree while random ids scatter across it. Isolating that one variable —
same build, same harness, n=8 each, no overlap:

    no edge projection            ~50 us/edge   (40.6-60.2, n=10)
    projection, sorted ids       ~141 us/edge   (134.8-152.1)     2.8x
    projection, random ids       ~343 us/edge   (310.0-377.6)     6.9x

2.8x confirms the earlier 2.6x for sorted ids, so that measurement was not
wrong — it answered a narrower question than it appeared to. **The cost a
default caller pays is 6.9x.** The sorted-id choice was made because it was the
easiest thing to write, not to flatter the result, which is exactly why it went
unnoticed until a second harness measured the same thing differently.

Usefully, that makes it actionable: a caller who supplies sorted edge ids pays
less than half the projection cost of one who lets the engine mint them.

Sizes are env-overridable (`SNB_NODES`, `SNB_EDGES`, `SNB_EDGE_IDS`) because a
rebuild here costs ~13 minutes, which is enough to stop anyone characterising a
noise floor at all. The id default stays random, since that is what a caller
gets.

### Added - edges in the relational projection

`projection.sqlite` now carries an `edges` table and an `edges_current` view, so
the read-only SQL surface can join across relationships. Designed in
`SPEC--GENESISDB-EDGE-PROJECTION`; `PROJECTION_SCHEMA_VERSION` goes to 4.

The projection was node-only **by construction**, not by omission: `Event::Edge`
fell through the `_ => {}` arm of `projection_apply_event`. Edges were being
dropped in four places, and only one of them was that arm — `Event::Batch`
matched `Node` alone, `Event::Transaction` projected `nodes` while ignoring its
own `edges` field, and `Event::NodeRetract` deleted a node's rows while leaving
its incident edges behind, which would have made `edges_current` claim
relationships `neighbors` no longer returns.

`retract_edge` is a bitemporal soft-delete, so a bare `SELECT * FROM edges`
includes retracted edges and disagrees with the graph API about what exists now.
Both truths are kept and the one matching `neighbors` is the one with a name.
`edges_current_agrees_with_the_graph_api` is the load-bearing test: two surfaces
that disagree are worse than one that cannot answer.

Existing databases are backfilled on open. Their edges live only in `edges.bin`
and the live map — compaction folds the WAL to live state, so replay does not
reach them. The trigger is "the table is empty while the live map is not" rather
than a version comparison, which would miss a projection that was deleted and
rebuilt. Measured on a real 15,393-edge store: backfill plus the whole open took
6.6 s.

The write cost was measured rather than asserted, because the spec asked for
numbers and not for "shouldn't matter" — 40,000 edges via `bulk_add_edges`,
release build, n=3 per side, medians: **91 µs/edge before, 240 µs after**. That
is 2.6×, not the 4× a single run per side suggested; the baseline that produced
4× happened to be the fastest sample of its distribution. Splitting it,
+51 µs is the INSERT and **+98 µs is the two secondary indexes** — the indexes
cost more than the write. They are kept, because a projection that exists for
querying is not improved by removing its indexes.

Two hypotheses were wrong and are recorded so nobody re-walks them:
`prepare_cached` changed nothing, and there is no per-edge fsync because
`execute_batch` already writes a whole chunk in one transaction.

In use-case terms rather than ratios: rebuilding the real RAG store costs
**+2.3 s** on a pipeline that already spends minutes embedding, single-edge
writes pay 0.25% because that path fsyncs at 58.8 ms/edge regardless, and disk
grows **11.7 → 15.6 MB** (+2.4% of the whole 163 MB store). Bulk loads of
millions are where it would hurt: 1M edges goes 91 s → 240 s.

`snb-bulk-ingestion` cannot guard this, confirmed by running it: it never times
the edge phase, and even timed externally its 747 ms expected effect sits under
its own 2,316 ms run-to-run spread — a signal-to-noise of 0.32.

### Documented - the SQL surface cannot see edges

Measured on the same real store: the engine loads 15,393 edges and the SQL
surface can reach exactly none of them. `SELECT ... FROM edges` answers `no such
table`, because the projection is node-only by construction — `props`,
`node_labels`, `node_versions` and the bookkeeping tables, with no edge write
path anywhere in `src/lib.rs`.

So a report that joins across relationships cannot be written at all — not
slowly, not awkwardly. For a catalog shaped SKU → Variant → Offer that is most
reports, which means the motivation in the surface's own spec ("reporting work
had to leave the engine") is still half true. Stated in
`SPEC--GENESISDB-READONLY-SQL-SURFACE` §8 rather than left for someone to
discover, and `SPEC--GENESISDB-EDGE-PROJECTION` proposes the fix — including
"do nothing" as a serious option, since the graph API already answers graph
questions and the real gap is narrower than it looks: combining traversal with
aggregation in one statement.

### Added - schema introspection through the read-only SQL surface

Running the surface against a real 4,701-node RAG store turned up a gap the
tests could not: `pragma_table_info` was denied, so a surface whose stated
purpose includes diagnostics could not describe its own tables. Callers were
left reading `sqlite_master.sql` and parsing DDL text.

Seven pragma names are now allowed - `table_info`, `table_xinfo`, `table_list`,
`index_list`, `index_info`, `index_xinfo`, `foreign_key_list` - reachable both
as `PRAGMA table_info(t)` and as `SELECT ... FROM pragma_table_info('t')`.

The discriminator is the pragma NAME, and the reason it cannot be anything else
was measured rather than reasoned about. The intuitive rule - a bare pragma
reads, a `= value` pragma writes - is wrong in **both** directions at once:

    SELECT * FROM pragma_table_info('props')  ->  name=table_info    value=Some("props")
    PRAGMA journal_mode = DELETE              ->  name=journal_mode  value=Some("DELETE")
    PRAGMA optimize                           ->  name=optimize      value=None

The table-valued form passes its target table in the very slot a setter uses for
its new value, so "has a value" would deny exactly the introspection this exists
to permit - while `PRAGMA optimize`, carrying no value at all, runs ANALYZE and
writes. Implementing that rule and running the tests turns **three** of them red,
which is what the claim rests on rather than the argument above: introspection
denied, the authorizer sentinel silently allowed, and `PRAGMA optimize` allowed.
Emptying the allow-list instead turns one red.

Every allowed name has no writing form in either syntax. Read-only pragmas that
are not schema introspection stay denied: `compile_options`, and `database_list`
which also discloses file paths. The authorizer sentinel moves from `PRAGMA
table_list` (now allowed) to `PRAGMA compile_options`, keeping its property of
being catchable by no layer other than the authorizer itself.

The statement and function forms are indistinguishable to the authorizer - same
name, same value - so allowing one allows the other. That is stated in the code
and asserted in a test rather than left as an implicit consequence.

## [0.2.5] - 2026-08-29

### Fixed - the Android SDK is on Maven Central, and a release can now ship it

`genesisdb-android` 0.1.1 is published to Maven Central as
`io.github.freshair129:genesisdb-android`, verified anonymously against
`repo1.maven.org` with byte sizes matching what CI bundled. Android consumers
no longer need a GitHub PAT.

- `react-native-genesisdb` 0.1.2 resolves the `.aar` from Central. The GitHub
  Packages repository and its `gpr.user`/`gpr.key` credentials are **removed**,
  not kept as a fallback - a fallback would let a broken Central resolution
  pass on any machine that happens to hold a token, which is the failure mode
  this package already shipped once. `npm install react-native-genesisdb` is
  now enough. The fix merged in 0.1.1's wake but 0.1.1 was already on npm, so
  it stayed undelivered until this version: merged is not shipped.
- Release publishes are **idempotent**. A `v*` tag publishes every surface, but
  the surfaces carry independent versions and rarely all change together;
  republishing an unchanged one returned 409 and turned the whole release red,
  so a release shipping one fixed surface failed because the others had nothing
  to do. `scripts/registry-has-version.sh` now answers "is this exact version
  already published" for npm and GitHub Packages, and each publish step skips
  on an unambiguous yes. It fails toward publishing: a network error, an auth
  failure or an unparseable answer all mean publish, because wrongly skipping
  would go green having shipped nothing, while wrongly publishing costs a loud
  409. The check runs in dry runs too, so a dry run reports what a release
  would skip.
- `maven-central-publish.yml` waits for Central's verdict instead of its 201.
  An upload returning 201 only means Central ACCEPTED the bundle; validation is
  asynchronous and a deployment can go FAILED afterwards while the job stays
  green. `scripts/central-await-validation.sh` polls the status endpoint until
  the deployment settles, and was proven against real Central: a deliberate
  re-upload of the published 0.1.1 returned 201 and then FAILED 15 seconds
  later, turning the job red as intended.
- `react-native-genesisdb`'s lockfile recorded version `0.1.0` while its
  `package.json` said `0.1.1`. Harmless to `npm ci`, which only enforces
  dependency agreement, but wrong; both now say `0.1.2`.


### Added - Maven Central publishing prepared (additive; nothing published yet)

Every Android consumer currently needs a GitHub PAT with `read:packages` in
their own `gradle.properties` just to resolve the `.aar`, because GitHub
Packages requires authentication for every Maven read even from a public
repository. Maven Central requires none. This lands everything for that move
that does not need a credential.

- `android/genesisdb/build.gradle.kts`: the Central-required POM metadata
  (`name`, `description`, `url`, `licenses`, `developers`, `scm`), a javadoc
  jar alongside the existing sources jar, and conditional PGP signing that is a
  no-op without `GPG_SIGNING_KEY` so ordinary builds still work.
- The Maven groupId is now `-PgenesisdbGroup`-overridable and **still defaults
  to `dev.genesisblock`**, so `release.yml`'s GitHub Packages publish is
  unchanged. Hard-coding the Central group would have been an invisible
  breaking change: the next release would publish under a new coordinate while
  `react-native-genesisdb` still asks for the old one, breaking every consumer's
  resolve. A consumer cannot be pointed at an artifact that is not published
  yet, so adoption is additive until it is.
- `scripts/verify-maven-central-pom.sh` + a `maven-central-requirements` CI job
  validate a generated publication against Central's rules with no credential
  and no key. Central only validates after upload and rejects for things
  knowable in advance; this makes those a PR-time failure instead.
- `.github/workflows/maven-central-publish.yml` (`workflow_dispatch`, dry-run by
  default) builds release `.so` slices, runs the same DWARF guard as
  `release.yml`, signs, validates, and uploads. Deliberately its own workflow:
  attaching an untested irreversible publish to `release.yml` is how that file
  earned 0 green runs out of 5 tag pushes.

The Kotlin package stays `dev.genesisblock` and must: JNI symbol names derive
from the fully-qualified class name, so the entry points are literally
`Java_dev_genesisblock_GenesisDB_native*`. A groupId and a JVM package are
independent identifiers.

Still required, and not automatable from here: a Sonatype Central Portal
account, verification of the `io.github.freshair129` namespace (`dev.genesisblock`
is unobtainable - genesisblock.dev belongs to an unrelated business), a GPG key,
and four repository secrets. The publish workflow's header documents each.

### Fixed — the dist-tag verifier failed on moves that had actually succeeded

`npm-dist-tag.yml`'s verify step read the tag back immediately after writing it.
The npm registry serves packuments through a CDN and is eventually consistent,
so a read a second later still returns the old tag. Both real moves —
`react-native-genesisdb@0.1.1` and `@freshair129/gks-genesis-block-native@0.2.4`
— landed correctly and the workflow reported failure anyway.

The step now polls to a ~2 minute deadline and fails only if the tag never
converges. A verifier that cries wolf on every success is worse than no
verifier: it trains you to ignore it.

### Fixed — every npm release stranded `latest` on the first version ever published

`release.yml` published both npm packages with an unconditional
`npm publish --tag beta`. The comments justified it as keeping a "prerelease"
(and, for `react-native-genesisdb`, a "pre-1.0 package") off `latest` — but
under semver a prerelease is a version carrying a `-` identifier
(`0.1.0-beta.1`), not any version below 1.0.0. Reading it the second way pins
`latest` until some 1.0.0 exists, and that is what happened:

| package | `beta` | `latest` (what `npm install` served) |
|---|---|---|
| `react-native-genesisdb` | 0.1.1 | **0.1.0** |
| `@freshair129/gks-genesis-block-native` | 0.2.4 | **0.2.3** |

So `0.2.4` — the tag cut for the sole purpose of delivering
`react-native-genesisdb`'s Android and iOS integration fixes — published
successfully and still did not reach anyone typing
`npm install react-native-genesisdb`. Merging was not shipping; publishing
turned out not to be shipping either.

Both publish steps now derive the dist-tag from the version (`*-*` → `beta`,
otherwise `latest`). New workflow `npm-dist-tag.yml` retags an
already-published version, for repairing releases published under the old
behaviour; it reads the tag back from the registry afterwards and fails if it
did not move, rather than trusting the command's exit code.

### Fixed — the release workflow could not attach an asset to a fresh tag

Found on the `v0.2.4` run — the first time the `Attach .aar` step ran in
normal (non-repair) mode. Every publish succeeded; only the attach went red:

```
release not found
```

Pushing a tag creates a **tag**, not a GitHub **Release**, and
`gh release upload` fails against a tag that has no Release. Repair mode never
hit this because it targets a tag whose Release exists by definition — so the
step worked when it was first exercised and broke the first time it was used
for its actual purpose.

The step now creates the Release if it is missing, then uploads. `--verify-tag`
is passed so a typo'd `repair_tag` still fails loudly rather than silently
creating a Release for a tag that does not exist.

## [0.2.4] - 2026-08-27

Patch release — **no engine/runtime behaviour changed**. This tag exists to
publish two mobile-SDK surfaces that have been finished on `main` but could
not reach anyone: `rn-npm-publish` and `android-publish` no-op on an unchanged
version, so a version bump is the only delivery mechanism.

- **`react-native-genesisdb` 0.1.0 → 0.1.1.** The published `0.1.0` is broken
  on *both* platforms — its Android `build.gradle` pointed at a repository the
  artifact is not in, and its iOS module imported a Swift package npm cannot
  ship. Both were fixed on `main` weeks of work ago; this tag is what actually
  delivers them.
- **`genesisdb-android` 0.1.0 → 0.1.1.** Adds the `x86_64` ABI, without which
  the SDK cannot run in a standard Android Studio emulator on a Windows or
  Linux host at all.

The rest of this release is CI hardening, artifact-integrity guards, and
documentation corrections — including replacing a published release asset that
turned out to be a 281 MB debug build. Everything below shipped since `v0.2.3`.

### Fixed — two docs described the code inaccurately

Both surfaced during the 2026-08-26/27 research pass, neither is a code change.

- **`CLAUDE.md` / `AGENTS.md` said the C ABI has "8 `genesisdb_*` symbols".**
  It has **17** — the count grew as the relational and QueryIr surface landed,
  and the guidance files never caught up. These two files describe the
  codebase as it *is*, so a stale count actively misleads. Corrected, and
  reworded to point at `include/genesisdb.h` as the authority rather than
  inviting trust in a number in prose. Also dropped "for the *future* iOS
  xcframework / Android JNI bridge" — both shipped and are published.
  - Deliberately **not** changed: `CHANGELOG.md`'s `[0.2.0]` entry and
    `ROADMAP.md`'s Phase 0 checklist item, which also say 8. Those are
    historical records of what that milestone delivered, and 8 was correct
    then — same reasoning that keeps the `MARK N` backreferences intact.
- **`docs/SPEC--MOBILE-SDK.md` §B-4 prescribed an unimplementable approach.**
  It said the Flutter plugin "uses `flutter_rust_bridge` to auto-generate Dart
  bindings from `src/ffi.rs`". `flutter_rust_bridge` consumes idiomatic Rust,
  not a `#[no_mangle] extern "C"` module of `*const c_char` and opaque
  pointers — pointing it at `src/ffi.rs` produces nothing usable, and a real
  frb route would require a whole second binding surface (`src/frb_api.rs`)
  plus a Rust-side dependency that inverts the `mobile` feature's purpose.
  Replaced with the approach that does work — `dart:ffi` + `ffigen` over the
  already-CI-gated `include/genesisdb.h`, zero Rust changes — plus the two
  non-obvious gotchas (iOS static-lib dead-stripping needs `-force_load`;
  Flutter-Android cannot ask a `pub add` user for a GitHub Packages token) and
  a scope estimate. The item remains deferred; only its description changed.

### Changed — `react-native-genesisdb` bumped to 0.1.1 so its fixes actually ship

`0.1.0` is what is on npm, and it is the version carrying **both** integration
breakages. The Android repository declaration (#138) and the iOS module
imports (#140) were fixed on `main` *after* it shipped — and `rn-npm-publish`
no-ops on an unchanged version (npm returns `403`), so those fixes reach zero
consumers until a tag publishes a new version. Bumping `package.json` (and the
matching `modules.json` surface) is the delivery mechanism, not bookkeeping.
Also corrected the README's Publishing section, which asserted `0.1.0` "is
live" as a standing fact.

### Added — the Android `.aar` now ships an `x86_64` slice (emulator support)

`genesisdb-android` built only `arm64-v8a` and `armeabi-v7a`, so the published
`.aar` had no slice for the ABI that the standard Android Studio AVD runs as on
a Windows or Linux dev machine: **x86_64**. A consumer on either host could not
run their app in an emulator at all — `System.loadLibrary("genesis_block_native")`
found no matching slice and the app died at load with `UnsatisfiedLinkError`.
Only physical ARM hardware worked. It also blocked any emulator-based
acceptance job, since GitHub's runners are x86_64.

- **`x86_64-linux-android` is now built and staged everywhere the two ARM
  targets were**: `mobile-build.yml`'s `android-build` job, `release.yml`'s
  `android-publish` job, and `scripts/gen-android-jnilibs.sh` (the local-dev
  mirror of the CI staging step). `abiFilters` in
  `android/genesisdb/build.gradle.kts` lists the matching ABI name, `x86_64`.
  The Rust triple and the Android ABI name are deliberately different spellings
  (`x86_64-linux-android` vs `x86_64`); `cargo ndk` takes the triple, `jniLibs/`
  and `abiFilters` take the ABI name.
- **`genesisdb-android` is bumped 0.1.0 → 0.1.1** (a new ABI is a new
  artifact), in `build.gradle.kts`, `modules.json`'s `genesisdb-android`
  surface entry, and `react-native-genesisdb/android/build.gradle`'s dependency
  coordinate. The already-published 0.1.0 asset on the v0.2.0 release stays
  two-ABI; 0.1.1 is what the next `v*` tag push produces.
- **Size stays bounded.** The third slice adds roughly +7-10 MiB uncompressed,
  next to arm64-v8a's 7 MiB and armeabi-v7a's 5 MiB. That is only acceptable
  because the debug-build defect below was fixed first — `android-publish`'s
  DWARF guard already globs `jniLibs/*/`, so the new slice is checked with no
  list to keep in sync, and its 40 MiB ceiling is **per slice**, not for the
  `.aar` as a whole, so a third ABI does not move anything toward it.

Not verifiable on the Windows dev host (no NDK): the cross-compile, the
staging, and the resulting `.aar` are proven only by CI.

### Fixed — `react-native-genesisdb`'s iOS half is now installable from npm

The remaining half of the `0.1.0` breakage. `GenesisDbModule.swift` imported
`GenesisDB` / `GenesisDBTypes` — SPM products of `ios/genesisdb`, which sits
above this package's root and so can never be in the npm tarball. `pod install`
succeeded and the build then failed with **`no such module 'GenesisDB'`** for
everyone who installed from npm; only a monorepo checkout worked, via a manual
"Add Package Dependency" step in Xcode.

CocoaPods cannot express a dependency on a Swift Package, so there is no
podspec-level fix, and giving `ios/genesisdb` its own repo would not have
helped either — the consumer would still need that manual Xcode step.

- **The SDK sources are vendored into the pod** (`react-native-genesisdb/ios/vendor/`)
  by the new `scripts/vendor-rn-ios-sdk.mjs`. The podspec's existing
  `s.source_files = "ios/**/*.{h,m,mm,swift}"` compiles them into the pod's own
  module, so `GenesisDbModule.swift` needs no import at all and the pod is
  self-contained. **`pod install` is now sufficient** — the manual Xcode step
  is gone.
- The script rewrites the SPM module imports: `import GenesisDBTypes` is
  dropped (same module now) and `import CGenesisDBFFI` becomes
  `import GenesisBlockDB` — the Clang module the published xcframework vends
  via `include/module.modulemap`, which is what made this approach possible at
  all. Rewrites are asserted to match exactly once; a silent no-op would ship a
  pod that cannot compile, which is the bug being fixed.
- The copies are **committed**, unlike the gitignored `include/genesisdb.h`
  copy under `ios/`, because they must be in the npm tarball and in a fresh
  checkout. Drift is prevented the same way the header's is: new CI job
  **`rn-ios-vendor-freshness`** re-runs the script and fails on
  `git diff --exit-code`. `.gitattributes` pins them to `eol=lf` so a CRLF
  checkout on the Windows dev box cannot flake that gate — the same reason the
  header is pinned.
- New CI job **`rn-ios-pod-typecheck`** compiles the vendored sources for the
  iOS Simulator **against the published xcframework the podspec actually
  downloads**, reading the URL and checksum out of the podspec rather than
  pinning them a seventh time. This is the gate that would have caught the
  original bug: `ios-swift-tests` covers HEAD Swift against a HEAD engine
  build, but nothing covered HEAD's Swift against the *released* binary a real
  `pod install` links.
- Corrected the README's Platform status row, the "not yet a drop-in
  `pod install`" claim, and the Testing section's coverage statement.

Still not covered: a full `pod install` in a real RN host app, and
`android/build.gradle`'s Maven resolution — this monorepo has no RN host app,
which is why both `0.1.0` breakages shipped unnoticed.

### Fixed — the published Android `.aar` release asset was a debug build

- `genesisdb-android-0.1.0.aar`, attached to the `v0.2.0` GitHub Release,
  ships **281 MB of native libraries** — `arm64-v8a` 141.9 MiB and
  `armeabi-v7a` 126.3 MiB. Parsing the ELF section table of the arm64 slice:

  | section | bytes | share of file |
  |---|---|---|
  | `.text` (the code that runs) | 12,185,948 | **8.2%** |
  | `.debug_*` (DWARF) | 116,129,829 | 78.0% |
  | `.symtab` + `.strtab` | 15,413,407 | 10.4% |

  `[profile.release]` in `Cargo.toml` sets `strip = "symbols"`, so a release
  build emits no DWARF at all — 116 MB of it proves this asset was built
  without `--release`. For calibration the release/LTO/stripped `linux-x64`
  cdylib on npm is 9.2 MB *including* napi.
- **Root cause:** `release.yml`'s `android-publish` job builds correctly with
  `--release` but only published to GitHub Packages — it never attached the
  `.aar` to the Release. So that asset was uploaded by hand, and the artifact
  picked came from `mobile-build.yml`'s `android-build`, which omits
  `--release` deliberately for CI speed (its own comment says so). Same class
  of manual-upload defect as the Windows-zipped xcframework fixed earlier.
- **Fix:** `android-publish` now runs `assembleRelease` and attaches the
  `.aar` itself (`contents: write`), so the asset can only ever come from the
  job that builds it with `--release`.
- **Guard:** a new step fails the job if any staged `.so` still carries
  `.debug_*` sections, or exceeds a 40 MiB ceiling. A debug build can no
  longer reach a release asset silently.
- **Repair path:** `workflow_dispatch` gained a `repair_tag` input. Running
  the workflow manually with e.g. `repair_tag: v0.2.0` checks out *that tag's*
  source, rebuilds, and replaces the release's assets — so a repaired asset
  matches the code it claims to be — while skipping the registry publishes
  (that version is already live; republishing returns 409).
- **Not affected:** `dev.genesisblock:genesisdb-android:0.1.0` on GitHub
  Packages is produced by `android-publish`'s `--release` build and is
  expected to be correct. This could not be verified directly — reading it
  requires a token with `read:packages`, which the available token lacks.
- **Confirmed by the first repair run:** the release build's slices are
  `arm64-v8a` **7 MiB** and `armeabi-v7a` **5 MiB** — against 141.9 MiB and
  126.3 MiB for the debug asset, a ~20× reduction — and the new DWARF guard
  passed, so the diagnosis and the guard both hold.

### Fixed — repair mode could not repair a tag older than itself

The first `repair_tag: v0.2.0` run built correctly and then failed on the very
last step: it read the surface version from `android/genesisdb/build.gradle.kts`,
but repair mode checks out the *tag's* source, and at `v0.2.0` that file has
neither the `genesisdbAndroidVersion` val nor a `publishing {}` block — both
arrived later with the issue-#125 publish work. A repair mechanism that reads
its own configuration out of the old tree can therefore be older than the tree
it is repairing.

- The asset name now comes from `modules.json`, which has carried
  `genesisdb-android`'s version since well before that tag and is the declared
  SSOT for surface versions, with the `build.gradle.kts` lookup kept as a
  fallback. Verified against both `main` and `v0.2.0`'s `modules.json`.
- The `build`, `publish`, and `rn-npm-publish` jobs are now skipped in repair
  mode too. Previously only the `gradle :genesisdb:publish` *step* was gated,
  so a repair dispatch still fired every registry publish and collected
  expected-but-noisy 403/409 "already published" failures.
- No asset was lost: the upload runs last, so the failed run left the existing
  (defective) asset untouched.

### Fixed — `react-native-genesisdb@0.1.0`'s documented integration path did not work

Both halves of the published RN package were broken for anyone who installed
it from npm rather than from a monorepo checkout. Neither is covered by CI —
there is no RN host app in this repo to resolve against — which is why both
shipped unnoticed.

- **Android: the `.aar` was unresolvable.** `react-native-genesisdb/android/build.gradle`
  declared `repositories { google(); mavenCentral() }` but depends on
  `dev.genesisblock:genesisdb-android:0.1.0`, which is published to **GitHub
  Packages**, not Maven Central. Every npm consumer's Android build failed to
  resolve it. Added the GitHub Packages repository (reading `gpr.user`/`gpr.key`
  properties, falling back to `GITHUB_ACTOR`/`GITHUB_TOKEN`) and a new
  README "Installation — Android" section documenting the `read:packages`
  token requirement, which the README had never mentioned at all.
- **iOS: the module imported is not shipped.** `GenesisDbModule.swift` does
  `import GenesisDB` / `import GenesisDBTypes` — products of the monorepo's
  `ios/genesisdb` package, which sits above this package's root and therefore
  cannot be included in the npm tarball. The podspec's `prepare_command`
  fetches `GenesisBlockDB.xcframework` (module `GenesisBlockDB`, the raw C
  ABI) — a *different* module. So `pod install` succeeds and the build then
  fails with "no such module 'GenesisDB'". **Not fixed** — there is no
  podspec-level fix; documented honestly instead, with the two candidate
  structural fixes named (root-level SPM repo per issue #125, or vendoring
  the Swift sources into this package at publish time).
- Corrected the "Platform status" table, which claimed Android was simply
  "Working" and implied iOS needed only an extra manual step, and refreshed
  the stale "Publishing" section that still said the npm job "hasn't run yet"
  (it has — `0.1.0` is live).

### Changed — runtime log prefixes now name subsystems, not MARK milestones

- Engine log and error strings previously carried internal product-milestone
  prefixes (`Mark IX:`, `Mark X:`, `Mark VI:`, `Mark VII:`). These told an
  operator nothing: `Mark IX` does not match any version they installed, and
  the numeral silently encoded a subsystem they had no way to decode. Renamed
  to the subsystem the message actually comes from — which is what every
  comparable engine (PostgreSQL, RocksDB, SQLite) prints:

  | was | now |
  |---|---|
  | `Mark IX:` (journal append/fold) | `wal:` |
  | `Mark IX:` (stale snapshot cursor) | `recovery:` |
  | `Mark IX:` (state persist / instant load) | `snapshot:` |
  | `Mark IX:` (index compaction) | `compaction:` |
  | `Mark IX:` (graceful shutdown) | `shutdown:` |
  | `Mark X:` (event/proposal rejection) | `consensus:` |
  | `Mark VI:` (autonomic maintenance, pruning) | `maintenance:` |
  | `Mark VII:` (TTL expiry) | `ttl:` |

  This is an information upgrade, not cosmetic de-quirking: the prefix now
  identifies the failing subsystem at a glance. 18 strings in `src/lib.rs`.
- The 4 existing `Gossip:` prefixes were lowercased to `gossip:` so every
  subsystem prefix in the engine now shares one casing convention (matching
  the pre-existing `replay_vector:`).
- Crate-level rustdoc header dropped its `Mark VI:` milestone subtitle (it is
  public-facing via `cargo doc`, and the engine long outgrew that milestone's
  theme).
- **Deliberately unchanged:** the ~180 `MARK N` backreferences across `docs/`
  and the one code comment at `src/lib.rs:5306`. Those are historical
  provenance — for work predating this project's semver discipline the MARK
  tag is the only surviving record of when something landed, and rewriting
  them would fabricate history for no reader benefit.
- No behavioral change; no test asserts on engine log text (verified — the
  `Mark`-prefixed lines under `tests/` are the tests' own `println!`s).

### Fixed — CI linted only one of the two feature configurations

- `.github/workflows/test.yml`'s `lint` job ran clippy **only** under
  `--no-default-features`, which builds the storage core with the
  `napi-bindings` feature **off**. The default build — the one that actually
  compiles the `#[cfg(feature = "napi-bindings")]` cdylib surface — was never
  linted, so two clippy errors sat undetected on `main`. Because `src/lib.rs`
  carries `#![deny(clippy::all)]`, they were hard **errors**, not warnings:
  - `clippy::needless_question_mark` in `GenesisDatabase::execute_hql` — an
    `Ok(... ?)` wrapper that just re-wraps what `?` unwrapped. Now returns the
    `map_err` result directly, matching how the sibling `flush_index` wrapper
    already ends.
  - `clippy::too_many_arguments` (8/7) on the `GenesisDatabase::create_collection`
    napi wrapper. Silenced with `#[allow]` — the same attribute the core
    `Storage::create_collection` already carries for the identical signature.
    An options struct was rejected deliberately: `createCollection` is
    **positional** in the generated `index.d.ts`, so a `#[napi(object)]`
    parameter would be a breaking change for every JS caller.
- The `lint` job now runs a second `cargo clippy --all-targets -- -D warnings`
  step covering the default (napi-on) build, so this gap cannot regress.
  Linting the napi build on the `ubuntu-latest` lint runner is safe: clippy is
  check-only (every target compiles with `--emit=metadata`, never `link`), so
  it does not hit the napi-symbol link problem that forces `cargo test` to use
  `--no-default-features` on Linux.

### Added — iOS on-device acceptance test (issue #125 follow-up)

- **`mobile-acceptance/ios/`**: a genuinely independent, blank SPM package
  (not a dependency on `ios/genesisdb`) that consumes the *published*
  `v0.2.0` `GenesisBlockDB.xcframework` release asset via
  `.binaryTarget(url:, checksum:)` — the actual distribution mechanism a
  real external consumer uses, which `ios/genesisdb`'s own `Package.swift`
  deliberately does not exercise (it links a local host-arch build instead,
  to keep its own tests executable).
- `RoundTripTests.swift` calls the raw `genesisdb_*` C functions directly
  (`open`/`add_node`/`retrieve_context`/`flush_index`) and runs for real
  inside the iOS Simulator — the xcframework's `aarch64-apple-ios-sim` slice
  executes natively there on an Apple Silicon macOS runner, unlike the
  device slice.
- New CI job `.github/workflows/mobile-build.yml`'s `ios-acceptance-test`:
  finds an available iPhone simulator dynamically (not hardcoded, since the
  default device list shifts with the runner's Xcode version) and runs
  `xcodebuild test` against it.
- Updates `docs/SPEC--MOBILE-SDK.md`'s Phase B DoD checklist (new item,
  pending its first CI run before being checked off) and `ios/README.md`'s
  "Not yet done" section.

### Fixed — v0.2.0 xcframework.zip release asset was corrupt for SwiftPM

- Found by `ios-acceptance-test`'s first real run: the published `v0.2.0`
  `GenesisBlockDB.xcframework.zip` release asset had been zipped by hand on
  the Windows dev box (per `release.yml`'s header comment, this asset ships
  as a manual step, not a package-manager publish). Windows zip tools write
  the zip "version made by" host byte as 0 (MS-DOS/FAT); macOS's
  Info-ZIP-based unzip — what SwiftPM's `binaryTarget` extraction shells out
  to — treats a non-Unix host byte as a signal to distrust the archive's
  path separators and aborts with `"appears to use backslashes as path
  separators"`, even though every entry inside the archive was already
  forward-slash (confirmed via Python's `zipfile` module: zero backslashes
  in any of the 5 entry names — the host-attribute byte alone tripped it).
- `.github/workflows/mobile-build.yml`'s `ios-xcframework` job now zips its
  own output with BSD `zip` on the macOS runner, which writes the Unix host
  byte and extracts cleanly (new `GenesisBlockDB-xcframework-zip` artifact).
  Future re-publishes of this asset should always come from that job's
  output, never a manual Windows-side zip.
- Replaced the `v0.2.0` release asset in place (same URL) with a correctly
  zipped rebuild from the same staticlibs/headers — new SHA256
  `a4d2b0f267a15c1b8b82c349655b0fe2bc521fd2b1905c7c2bd6714e3f8db97f`
  (old, broken: `8359846a8e668770816e0d84940aead0a85812f5aa67f91e7c2ff8308d37bc72`).
  Updated the pinned checksum everywhere it's referenced:
  `react-native-genesisdb.podspec`, `ios/README.md`,
  `mobile-acceptance/ios/{Package.swift,README.md}`,
  `docs/SPEC--MOBILE-SDK.md`.

### Fixed — two more `ios-acceptance-test` bugs found iterating past the zip fix

- **Wrong scheme name.** `mobile-acceptance/ios/Package.swift` declares no
  `products:` (only a `binaryTarget` + a `testTarget`), so `xcodebuild`'s
  implicit-workspace scheme generation doesn't produce a scheme matching the
  package name — it auto-vends one whole-package scheme named
  `"<PackageName>-Package"` instead. `-scheme GenesisAcceptance` and a
  follow-up guess, `-scheme GenesisAcceptanceTests`, both don't exist; only
  `GenesisAcceptance-Package` does (confirmed via an added `xcodebuild -list`
  diagnostic step, now kept in the CI job for future naming drift). Fixed in
  `.github/workflows/mobile-build.yml` and `mobile-acceptance/ios/README.md`'s
  two documented local-run commands.
- **Missing Clang module map.** With the scheme name fixed, the build
  actually compiled `RoundTripTests.swift` and failed for real:
  `error: unable to resolve module dependency: 'GenesisBlockDB'` on `import
  GenesisBlockDB`. Root cause: `GenesisBlockDB.xcframework` wraps a plain C
  static library + `genesisdb.h` with no Clang module map, so Swift has no
  module named `GenesisBlockDB` to import — independent of scheme or zip
  correctness. `ios/genesisdb`'s own package sidesteps this with a *local*
  `CGenesisDBFFI` system-library target + module map, but a `binaryTarget`
  consumer of the published xcframework (this package, and any real
  external consumer) has no such local target to lean on — the module map
  has to live inside the xcframework itself. Added `include/module.modulemap`
  (`module GenesisBlockDB { header "genesisdb.h" export * }`);
  `ios-xcframework`'s existing `-headers include/` step already copies the
  whole directory into each library slice's `Headers/`, so no CI change was
  needed beyond that file.
- Rebuilt and re-published the `v0.2.0` `GenesisBlockDB.xcframework.zip`
  release asset again to pick up the module map — new SHA256
  `607df0d82d68550a20927ae171928ad1decd7253fb647da450dec87deea1c26d`
  (previous: `a4d2b0f267a15c1b8b82c349655b0fe2bc521fd2b1905c7c2bd6714e3f8db97f`),
  repinned in the same five files as the previous fix.

## [0.2.3] - 2026-08-25

Patch release — no engine/runtime code changed since v0.2.2. Cuts a real
release tag now that the missing `package.json` `repository` field (0.2.2)
is fixed, so the main native-addon npm publish — which failed on `v0.2.2`
with a provenance/repository-URL verification error — can finally succeed.
`genesisdb-android` and `react-native-genesisdb` are already confirmed live
from prior tags; this tag's only job left to prove out is the main package.

### Fixed — npm provenance rejected the main native-addon publish: missing `repository.url`

Found by actually pushing the `v0.2.2` tag: with `NPM_TOKEN` set and the
`napi.triples.additional` fix (0.2.2) in place, `napi artifacts` succeeded
for the first time ever, but the subsequent `npm publish` step failed:

```
npm error code E422
npm error 422 Unprocessable Entity - PUT .../@freshair129%2fgks-genesis-block-native-win32-x64-msvc
npm error Error verifying sigstore provenance bundle: Failed to validate
repository information: package.json: "repository.url" is "", expected to
match "https://github.com/Freshair129/GenesisBlock" from provenance
```

Root cause: root `package.json` had no top-level `repository` field at
all. `release.yml`'s publish step runs with npm provenance enabled (`npm
config set provenance true`), which cryptographically ties the publish to
this exact GitHub repo/workflow run — npm's registry then requires
`package.json`'s `repository.url` to match, and an empty/missing field
fails verification outright. `react-native-genesisdb/package.json` already
had this field (its own publish succeeded cleanly); the root package.json
was the one surface missing it.

- Added a `repository: { type: "git", url: "https://github.com/Freshair129/GenesisBlock" }`
  field to `package.json`.
- Re-ran `napi create-npm-dir -t .` to regenerate the committed
  `npm/{linux-x64-gnu,win32-x64-msvc,darwin-x64,darwin-arm64}/package.json`
  skeletons (added in 0.2.2's `napi.triples.additional` fix) so they pick up
  the `repository` field too — `napi`'s own scaffolder copies `repository`
  from the root package.json into each per-platform package. Also
  incidentally caught these skeletons up from a stale `0.2.1` to the
  current `0.2.2` version string.

Separately, not a bug: the same `v0.2.2` tag's `android-publish` job failed
with a `409 Conflict` — expected, not a defect. `genesisdb-android:0.1.0`
was already published successfully during the `v0.2.1` run and is still
live; GitHub Packages correctly rejects re-publishing an unchanged version
at the same coordinate. Nothing to fix there.

## [0.2.2] - 2026-08-25

Patch release — no engine/runtime code changed since v0.2.1. Cuts a real
release tag now that the `NPM_TOKEN` repo secret (the last missing
prerequisite from `release.yml`'s own header comment) has been added, so the
`v0.2.1` npm-publish attempts that failed with `ENEEDAUTH` can finally
succeed for real: the main native-addon package, `genesisdb-android` (already
live on GitHub Packages since v0.2.1 and expected to re-publish harmlessly),
and `react-native-genesisdb`.

### Fixed — `napi artifacts` silently dropped Apple Silicon macOS from every npm release

Found by actually pushing the `v0.2.1` tag and watching `release.yml`'s `publish` job run for real for the first time ever (every prior tag either got stuck on a dead `macos-13` runner or was cancelled before reaching this job) — it failed with `TypeError: No dist dir found for .../bindings-aarch64-apple-darwin/index.darwin-arm64.node`.

Root cause: `package.json`'s `napi` config declared `aarch64-apple-darwin` under `targets` (used for cross-compilation), but napi-rs's packaging tooling (`napi create-npm-dir`, `napi artifacts`) doesn't read that key at all — it reads `napi.triples.additional`, which was never set. Without it, only the three napi-rs *default* platforms (`x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`, `x86_64-apple-darwin`) got a per-platform npm package; Apple Silicon macOS was silently excluded from `napi create-npm-dir`'s output, so `napi artifacts` had nowhere to write the arm64 macOS binary and threw. `optionalDependencies` in the root `package.json` already listed a `-darwin-arm64` package (pinned to a stale `0.2.0`, expecting this to work) — so this was an unintentional regression/oversight, not a deliberate exclusion.

- Added `napi.triples.additional: ["aarch64-apple-darwin"]` to `package.json`.
- Ran `napi create-npm-dir -t .` and committed the resulting `npm/{darwin-arm64,darwin-x64,linux-x64-gnu,win32-x64-msvc}/{package.json,README.md}` skeletons — these are the standard napi-rs per-platform package placeholders CI fills the compiled `.node` binary into at publish time; they had never existed in this repo at all before.
- Verified the fix locally: simulated the full `napi artifacts` step with dummy per-platform `.node` files matching the real CI artifact layout — confirmed all 4 platforms now resolve and write correctly (previously 3 succeeded silently and the 4th threw, aborting the whole step).

Not fixed here (separate, non-blocking, no behavioral impact): `napi.binaryName: "genesis-block"` in `package.json` is also not a key napi-rs's tooling reads (it reads `napi.name`, defaulting to `"index"` when absent) — every actual build artifact is already consistently named `index.<platform>.node` on both the build and packaging sides, so there's no naming mismatch today, just a misleading/dead config key. Left alone to keep this fix minimal; renaming would touch the binary file name itself and `index.js`'s loader.

## [0.2.1] - 2026-08-24

Patch release — no engine/runtime code changed. Cuts a real release tag so
the mobile SDK publish-infrastructure work (issue #125) and the two docs-only
release-asset PRs actually run through the release pipeline: `v0.2.0` was
already tagged (pointing at an earlier commit) before this infrastructure
existed, and tags don't move, so a new patch version is the correct way to
get CI to build+publish with today's `release.yml`.

### Added — mobile SDK package-manager publishing infrastructure (issue #125)

- **`genesisdb-android` → GitHub Packages**: `android/genesisdb/build.gradle.kts`
  gained a `maven-publish`-backed `publishing {}` block (AGP `singleVariant`
  release component + sources jar) publishing `dev.genesisblock:genesisdb-android:0.1.0`
  to `https://maven.pkg.github.com/Freshair129/GenesisBlock`. Chosen over
  Maven Central: zero new account/GPG-signing setup, authenticates with the
  workflow's own `GITHUB_TOKEN` (no new repo secret). Tradeoff documented in
  `android/README.md`: unlike Maven Central, GitHub Packages requires
  authentication for every read of a Maven artifact, even on a public repo.
- **`GenesisBlockDB.xcframework` → wired into `react-native-genesisdb`'s
  podspec automatically**: `react-native-genesisdb.podspec` gained a
  `prepare_command` that downloads, SHA256-verifies, and unzips the v0.2.0
  release zip during `pod install`, plus `s.vendored_frameworks` pointing at
  the result. **Correction to prior docs**: this never needed a CocoaPods
  Trunk publish — RN autolinking (`use_native_modules!`) picks the podspec up
  directly from `node_modules`, the same mechanism virtually every
  third-party RN native module already relies on for its iOS half. A true
  standalone-SPM-outside-RN registry path for `ios/genesisdb` (which would
  need its own root-level repo, since `.package(url:)` requires
  `Package.swift` at the repo root) is deliberately deferred — smaller
  audience than the RN+CocoaPods path this PR unblocks.
- **`react-native-genesisdb` → npm**: `.github/workflows/release.yml` gained
  an `rn-npm-publish` job publishing the package (unscoped, `--tag beta`) on
  every `v*` tag push, reusing the existing `NPM_TOKEN` secret.
- **Found + fixed while touching `release.yml`**: the `x86_64-apple-darwin`
  build leg was pinned to `macos-13`, and the v0.2.0 tag's run had been stuck
  `queued` with no runner assigned for 9+ hours — GitHub has been winding
  down `macos-13` hosted-runner capacity. Switched to `macos-14` (still
  cross-compiles `x86_64-apple-darwin` fine, same approach the iOS
  device/simulator jobs already use in `mobile-build.yml`).
- **None of this has actually published anything yet** — all three jobs are
  infrastructure gated on the next `v*` tag push; `implementation
  "dev.genesisblock:genesisdb-android:0.1.0"` and `npm install
  react-native-genesisdb` still don't resolve until that happens. See
  `docs/SPEC--MOBILE-SDK.md`'s Phase B DoD checklist and issue #125 for what
  remains (Maven Central, a real SPM registry path, on-device acceptance).

### Added — v0.2.0 GitHub Release: mobile SDK binary assets published

- **`GenesisBlockDB.xcframework.zip` and `genesisdb-android-0.1.0.aar` are
  now real, downloadable release assets** on the
  [v0.2.0 GitHub Release](https://github.com/Freshair129/GenesisBlock/releases/tag/v0.2.0)
  (tagged from main; also the engine's first non-beta release — no `v0.2.0`
  tag/release existed before this despite the engine being at `0.2.0` for
  some time). Both were built by CI (`.github/workflows/mobile-build.yml`'s
  `ios-xcframework`/`android-aar` jobs) from the same main commit, then
  downloaded, packaged, and re-downloaded to independently verify their
  checksums end-to-end before upload:
  - `GenesisBlockDB.xcframework.zip` — device + simulator slices, SHA256
    `8359846a8e668770816e0d84940aead0a85812f5aa67f91e7c2ff8308d37bc72`.
  - `genesisdb-android-0.1.0.aar` — SHA256
    `7c3733065c2fe936d50b5e69e50a4bd958a851f322d48676dc7a9700f54bed77`.
  - **What this unblocks:** `s.vendored_frameworks`/a Gradle `flatDir`
    reference now has a concrete URL + checksum to point at, instead of
    nothing.
  - **What this deliberately does NOT unblock** (documented in
    `ios/README.md`, `android/README.md`,
    `react-native-genesisdb/react-native-genesisdb.podspec`, and
    `react-native-genesisdb/README.md`): no Maven Central/GitHub Packages
    entry for the `.aar`, no CocoaPods Trunk/SPM registry entry for the
    xcframework, no npm publish of `react-native-genesisdb`, no
    `prepare_command` wiring the xcframework into the podspec, and
    `ios/genesisdb/Package.swift` deliberately still links a local host-arch
    build rather than the published binary target — swapping to
    `.binaryTarget(url:, checksum:)` would drop `GenesisDBTests`' ability to
    actually execute, since the xcframework's slices are cross-compiled for
    `aarch64-apple-ios`/`-sim` and cannot run on the build host.
- **Fixed a registration gap in `modules.json`**: `genesisdb-ios` (the
  iOS SwiftPM package shipped in Phase B-1, PR #122) had no surface entry at
  all — only `genesisdb-android` and `react-native-genesisdb` were listed.
  Added it (`path: ios/genesisdb`, `version: 0.1.0`,
  `targetsSchemaVersion: 3`, `minEngineVersion: 0.2.0`), matching the
  Android entry's shape.

### Added — `react-native-genesisdb`'s iOS module wired to the B-1 Swift SDK

- **`GenesisDbModule.swift` is real code, no longer a stub.** Every method
  (open/close/addNode/search/executeHql/retrieveContext/flushIndex) now calls
  the `GenesisDB` actor from `ios/genesisdb`, mirroring
  `GenesisDbModule.kt`'s structure exactly: a small `InstanceRegistry` — its
  own tiny `actor`, the Swift-native equivalent of Kotlin's
  `ConcurrentHashMap` + `AtomicInteger` — maps an opaque `dbId` int to the
  live actor instance (handles never cross the RN bridge as raw pointers,
  same precision-loss rationale as the Android side). No changes needed to
  the existing `@objc`/`.m` bridge signatures or the TS layer — the RN-facing
  contract was already correct, only the Swift method bodies were stubs.
- **Two things this wiring genuinely cannot solve alone** (documented in
  `react-native-genesisdb/README.md` "iOS integration status" and the
  podspec, mirroring `android/build.gradle`'s identical "references an
  unpublished artifact" shape for `genesisdb-android`): the
  `GenesisBlockDB.xcframework` isn't published as a release asset yet, and
  CocoaPods has no mechanism to depend on a Swift Package — a consuming app
  must add `ios/genesisdb` as an Xcode-level SPM dependency alongside
  `pod install`. Neither is verified by this monorepo's CI (no real RN host
  app exists here to resolve either dependency against) — the same
  host-only carve-out already established for the rest of the mobile SDK.

### Added — MARK XVI Phase B-1: iOS Swift SDK

- **`ios/genesisdb/`**: a real SwiftPM package wrapping the C ABI (`src/ffi.rs`)
  — full parity with the Android SDK (B-2), not the 4-method spec snippet:
  `GenesisDB` is an `actor` covering all 16 `genesisdb_*` symbols (add_node,
  search, execute_hql, execute_query_ir, query_ir_capabilities,
  retrieve_context, the 6 relational-surface calls, commit_transaction,
  flush_index), and `Types.swift` mirrors `Types.kt`'s `CodingKeys`/wire
  contract exactly (the C ABI serializes the same un-renamed `serde_json`
  structs as the REST server and the Android JNI bridge — **snake_case**, not
  the napi-rs camelCase in `index.d.ts`).
- Modeled as a Swift `actor` rather than a plain class: every call is
  serialized onto the actor's executor, so — unlike `GenesisDB.kt`, which
  documents "not thread-safe to call concurrently" as a caller obligation —
  a caller here cannot race `close()` against another method by construction.
- **Fixed a cross-platform bug found while porting**: the Rust `ContextPackage`
  struct's `coverage: CoverageReport` field (no `#[serde(default)]`, always on
  the wire) was missing entirely from the Android SDK's `Types.kt`, so every
  Android caller of `retrieveContext` silently lost that data to
  `ignoreUnknownKeys`. Added `CoverageReport` + the field to `Types.kt` and
  its `WireFormatTest.kt` fixture, alongside the Swift version that has it
  from the start.
- **`WireFormatTests.swift`**: pure-Swift, zero-C-dependency tests proving the
  wire contract (mirrors `WireFormatTest.kt` test-for-test) — the same
  no-native-lib property `android-jvm-tests` has.
- **`RoundTripTests.swift`**: a REAL, executed `addNode`/`retrieveContext`/
  `search` round trip against a host-architecture build of the compiled
  engine (not a cross-compiled iOS slice, which can't execute on the build
  machine) — stronger verification than B-2 has today, since Android has no
  accessible on-host JNI execution path in this CI.
- New CI jobs in `mobile-build.yml`: **`ios-xcframework`** assembles the real
  `GenesisBlockDB.xcframework` from `ios-build`'s staticlib output via
  `xcodebuild -create-xcframework` (mirrors `android-aar`); **`ios-swift-tests`**
  runs both Swift test targets. `ios/**` added to the workflow's path triggers.
- `Package.swift` links directly against a locally-built
  `libgenesis_block_native.a` via `unsafeFlags` — explicitly documented as the
  CI/local-dev shape, not the eventual published package (which swaps to a
  `.binaryTarget(url:, checksum:)` pointing at a release xcframework asset,
  same as the spec's original plan).
- Not yet done (same host-only carve-out already established for B-2/B-3):
  publishing the xcframework as a release asset, on-device/Xcode-project
  acceptance, and wiring `react-native-genesisdb`'s iOS stub to this package.

### Fixed — four storage-readiness-audit items (security + ops)

- **Collection-name path traversal closed.** A collection name becomes part of
  six on-disk filenames (`vec_`, `meta_`, `fvec_`, `bqmean_`, `sq8scale_`)
  joined to the DB directory and was never validated. Worse than the audit
  recorded: besides `create_collection`, the CRDT/WAL `replay_vector` path
  auto-provisions a collection from a **peer-supplied** name. Names are now an
  ASCII `[A-Za-z0-9_-]` allowlist, ≤64 chars, no leading `-`. The caller path
  fails loudly; the remote path drops the event as inert (one malformed peer
  event must not abort recovery). Tests pin the *filesystem* outcome — a
  sentinel directory beside the DB stays empty — not just the error string.
  Loading an existing manifest is deliberately not re-validated.
- **HQL fuzz suite was vacuous.** `must_not_panic` called `catch_unwind` and
  discarded the result, so a genuinely panicking parser still passed every
  "must not panic" case. The result is now asserted; the whole suite still
  passes, which is the first time that has actually been demonstrated.
- **REST server graceful shutdown + final checkpoint.** `genesis-db-server`
  ran `axum::serve` with no shutdown handling: Ctrl-C/SIGTERM killed the
  process mid-flight and `Drop` never ran. It now drains in-flight requests on
  SIGINT (and SIGTERM on Unix — what every container runtime sends), then
  `save_state()`s on the quiescent engine. Durability never depended on this
  (the journal holds every acked write); the checkpoint buys an instant next
  start and, under `frontier_only`, the fold that bounds journal growth. A
  failed final checkpoint is logged, never hidden, never fatal.
- **Backup restore no longer demands exact `engine_version` equality**, which
  made every bundle unrestorable after any release (0.2.0 → 0.2.1 refused even
  with an identical on-disk schema). Compatibility is governed by the existing
  `schema_version` gate — newer schema still rejected, older still migrated on
  open. New test restores a same-schema bundle stamped with an older engine
  version and checks the graph inside it.

### Added — WP-3.3 moat follow-ups measured (libSQL/DiskANN + real bge-m3 corpus)

- **`docs/REPORT--MOAT-FOLLOWUPS.md`**: both follow-ups the WP-3.3 decision made
  prerequisites for public moat positioning are now measured, and **neither
  caveat was hiding a weakness**.
- **Real embeddings are conservative, not flattering.** At matched N (11,266 ×
  1024), real bge-m3 vectors *raise* every vector-touching ratio versus the DIY
  SQLite assembly — q1 52.3× → 67.2×, q3 28.7× → 36.9×, q4 16.2× → 22.8× — while
  the graph-only control moves −4% (noise) and the baseline's O(N) scan barely
  moves. Clustered vectors navigate the HNSW graph in fewer hops; a brute scan
  is distribution-blind.
- **libSQL 0.9 + native DiskANN does not close the gap.** It beat the brute scan
  by only 1.21× (synthetic) / 1.88× (real) and left the engine ~12–13× ahead on
  the vector axis and ~47× on the fused shape, at **8.5×–11.8× the engine's
  ingest cost**. The decision doc's prediction held for the fused shapes and
  understated the single-axis result.
- **New `moat-libsql` binary** (`benches/moat_libsql.rs`, gated behind the
  `libsql-baseline` feature, kept out of `bins`). It is a separate process by
  necessity: `libsql-ffi` and `rusqlite` both export the bundled `sqlite3_*`
  symbols, so one binary either fails to link (LNK2005) or silently resolves
  every call into one implementation — which would have run the engine's own
  `projection.sqlite` and the competitor on the same accidental SQLite.
  Comparability is preserved by identical seed/corpus/protocol/host instead, and
  the deviation is disclosed in the report.
- **New `benchmark/gen_corpus_bge_m3.py`**: builds a real-embedding corpus
  deterministically from this repository's own prose via a local Ollama bge-m3,
  L2-normalized, with a provenance manifest (model, dim, count, sha256, source
  commit, extraction rules) that the bench copies into `result.json`. Resumable:
  embeddings append row-by-row so an interrupted run continues.
- moat-bench gains `GB_MOAT_VECTORS` (real-corpus mode); both runs pass
  `verify_report.py`. `DECISION--WP33-GNSE-BACKLOG` and `REPORT--G3-MOAT-VERDICT`
  updated with the outcome — public positioning is unblocked, with the standing
  rule that no ratio is quoted without its N.

### Added — E2 vector time-travel (epoch stamps + filtered ANN + horizon-aware compaction)

- **`tx_as_of` now works on vector SEARCH with epoch-complete candidates**
  (SPEC--GENESISDB-EPOCH-HNSW §3.1/§3.3): `NodeMetadata` gains
  `created_seq`/`retired_seq` stamps (meta snapshot **v2, `GBP2` magic,
  manifest `mv: 2`** — GBP1/bincode/V0 snapshots migrate on load with zeroed
  stamps, "always existed"), and `hybrid_search` under a tx selector
  enumerates candidates by the epoch predicate instead of gating on the live
  map: retracted nodes resurrect, not-yet-committed nodes drop, and a
  re-embedded node resolves to the embedding that was current at t (the
  displaced row is stamped at re-embed time, making the dedupe epoch-correct).
- Candidate generation: `hnsw_rs::search_filter` (first use — the plain
  `search()` was already a `filter: None` wrapper) with an **exact-arena-scan
  fallback** when the predicate's survivor fraction falls below 10% or the
  collection is small — the standard filtered-ANN failure handled correct-by-
  construction; historical queries are audit-shaped. Resolution goes through
  the `node_versions` chain at t (`tx_view_node`, shared with the E1 graph
  path); the old post-resolution `apply_tx_view` pass is removed.
- **Every staging path is persist-first** so the frame's own seq stamps
  `created_seq` (add_node/add_vector reordered; consensus/sync Vector and
  Node arms reordered — extending the Slice-0 rationale); journal replay and
  transactions stamp with the replayed frame's seq.
- **Compaction respects the horizon** (§3.4): a non-live row survives iff
  `retired_seq >= history_horizon()` under a history-retaining profile —
  compaction no longer destroys history the journal still retains. Under
  `frontier_only` the filter reduces to the old live-set behavior exactly
  (C4 cost neutrality); as a side effect, re-embed orphan rows are now
  reclaimed there instead of lingering until the node dies.
- **Fixed (current view)**: a re-embedded node can no longer be ranked by its
  ORPHANED old embedding — pre-E2 the stale HNSW slot could outrank the
  node's current vector until compaction reclaimed it; the current view now
  skips stamped (historical) rows. Pre-epoch migrated rows keep the old
  last-writer-wins behavior.
- Capabilities (C5): `temporal.tx_as_of` upgrades to `"epoch_candidates"`;
  new `temporal.vector_tx_as_of` advertises the implementation + the active
  retention profile.
- moat-bench gains **q6, the vector-time-travel row** (1000-node tx cohort in
  its own collection vs a stamped brute-scan SQLite table; capability row,
  excluded from `min_cross`).
- New `tests/epoch_e2_tests.rs` (quadrants, historical-embedding re-embed,
  snapshot reopen + journal replay, compact-then-query under full vs
  frontier_only, GBP1→GBP2 migration, SEARCH/TRAVERSE agreement);
  `meta_format_migration_tests` updated to the GBP2 container.

### Added — E1 retired-adjacency overlay (epoch-complete tx_as_of traverse)

- **`tx_as_of` can now resurrect retracted nodes on TRAVERSE** (SPEC--GENESISDB-
  EPOCH-HNSW §3.2, phase E1): `retract_node` moves incident edges into a
  retired-adjacency overlay (`edges_retired` + string-keyed adjacency, stamped
  with the NodeRetract frame seq) instead of destroying them; a new
  `neighbors_tx_view` BFS unions the overlay and resolves every candidate —
  including nodes absent from current indexes — through the `node_versions`
  chain at the selector. The formerly `#[ignore]`d WP-3.1 RED test
  (`matrix_retraction_belief_before_still_serves`) is un-ignored and green.
- Overlay lifecycle: persisted in `edges_retired.bin` (snapshot instant-load),
  rebuilt by journal replay and CRDT reconcile (retraction paths are now
  persist-first everywhere, extending the Slice-0 rationale), and **cleared on
  every successful fold** — the fold stays the single history-destruction
  boundary (I6), so `frontier_only` keeps its exact cost profile.
- Capabilities: additive `temporal.tx_as_of_traverse = "epoch_candidates"`;
  the existing `tx_as_of` key is unchanged (SEARCH stays post-resolution
  until E2 vector epoch candidates).
- New `tests/epoch_e1_tests.rs`: multi-hop through a retracted intermediate,
  snapshot-reopen + journal-replay overlay rebuild, fold-clears + loud
  `beyond_horizon`, retract-then-recreate view separation.

### Added — epoch-HNSW spec (draft)

- **`docs/SPEC--GENESISDB-EPOCH-HNSW.md`**: design spec for the WP-3.3-funded
  epoch-segmented indexes / vector time-travel line. Three mechanisms, no journal
  format change: epoch stamps on vector metadata (`meta` snapshot v2, migrate
  ladder), a retired-adjacency overlay that turns the WP-3.1 RED test green
  (tx_as_of resurrection of retracted nodes), and filtered-ANN + exact-scan-floor
  vector time-travel with horizon-aware compaction. Phased E1/E2 with per-phase
  DoD; true per-epoch HNSW sub-indexes stay evidence-gated (E3).

### Decided — WP-3.3 GNSE backlog gate (USER)

- **Fund selectively** (`docs/DECISION--WP33-GNSE-BACKLOG.md`): epoch-segmented
  HNSW / vector time-travel is FUNDED off the WP-3.2 PROCEED evidence (it also
  un-ignores the WP-3.1 RED test — `tx_as_of` resurrection of retracted nodes);
  segment stores + page cache, CommitFrame prev-hash chain, and SQLite property
  demotion stay deferred on their original §8 triggers. Scheduled follow-ups
  before any public moat positioning: libSQL DiskANN baseline row + real-corpus
  (bge-m3) moat run. This closes the GNSE remediation line (WP-0.1 → WP-3.3).

### Added — WP-3.2 G3 moat bench + PROCEED verdict

- **`moat-bench`** (`benches/moat_bench.rs`, bins-gated `[[bin]]`;
  wrappers `benchmark/run_moat_bench.{sh,ps1}`): the engine's fused
  vector+graph+AS-OF jobs vs the DIY single-SQLite-file assembly ROUND2
  named as the primary embedded competitor (brute f32 scan =
  sqlite-vec-stable model, recursive-CTE hops, shared Rust RRF glue,
  audit-history temporal pattern). Both sides in-process in one Rust
  binary — reported wins are lower bounds. Deterministic seeded corpus,
  clone-and-run, trust-gated through `verify_report.py`.
- **Verdict: PROCEED** (`docs/REPORT--G3-MOAT-VERDICT.md`, consumed by the
  WP-3.3 decision gate). At 100k×1024: Q1 fused 187.9×, Q3 114.9×,
  controls 92×/83.9× — every cross-dimension query clears the ROUND2
  G3-e ≥5× bar by an order of magnitude, and the advantage grows with
  dimension span (Q1 > Q3 > controls). The baseline structurally fails
  2/5 WP-3.1 bitemporal correctness scenarios (no tx axis; no provenance
  identity). Disclosed honestly: ingest stays the engine's weak side
  (141.9 s vs 33.1 s bulk), Q2 skipped until the FTS axis (S3) ships,
  synthetic corpus carries no recall claim.

### Added — WP-3.1 bitemporal correctness suite

`tests/bitemporal_matrix_wp31_tests.rs` — the correctness matrix the DIY
SQLite assembly must also pass in the moat bench (interview ROUND2 G3-e bar;
GNSE plan Phase 3 "Prove or kill"). Tests only, no engine changes:

- **valid×tx four-quadrant matrix** on a superseded node — including the
  two-axis case: "at commit S1 the recorded belief about 2022 had an OPEN
  validity window" vs today's closed one.
- **Retraction across tx time** — current view and at-or-after beliefs drop
  the node. The belief-BEFORE half is a deliberate `#[ignore]`d TDD RED
  test: the disclosed `implemented_post_resolution` semantics (WP-2.2)
  cannot resurrect a retracted node from current indexes; un-ignore when
  epoch-segmented indexes land (WP-3.3 gate). Not rewritten to assert the
  gap as expected behavior.
- **Correction-after-the-fact** — a retroactive `retract_edge` changes the
  answer to the same valid-time question across tx time.
- **Interval-overlap boundaries** — `valid_from <= as_of < valid_to`
  (start inclusive, end exclusive) probed at all four boundary points.
- **Audit reconstruction** — create → 2 supersessions → retract fully
  reconstructed from the `node_versions` chain; the WP-2.3 `caused_by`
  auto-chain walked backwards v3→v2→v1 purely from stored identities.
- **Reopen survival** — chain length and both temporal axes re-verified
  after a process restart.

### Added — WP-2.3 caused_by auto-chain + queryable recorded_at

- **`caused_by` auto-chain on supersede** (`supersede_node`): when the caller
  passes no provenance, the new version's `caused_by` now defaults to the
  identity of the version the supersession closed — `<id>@<frame_seq>` of
  the closing frame — instead of staying empty. The embedded frame seq
  resolves that exact version back through the WP-2.1 `node_versions`
  tx-time chain, so every unannotated supersession is self-documenting.
  An explicit caller-provided `caused_by` always wins, unchanged.
- **`recorded_at` queryable in HQL pattern clauses**: `qual_tail` (grammar
  `src/query/hql.pest`, kept in sync with `src/query/ast.rs`) gains a
  `recorded_at` accessor — `e.recorded_at` works in WHERE, ORDER BY, and
  RETURN of `MATCH` patterns. Edge bindings project their tx-time ingestion
  timestamp (RFC3339, so string comparison is chronological); node bindings
  resolve to null (NodeOutput carries no `recorded_at`), mirroring the
  `score`/`depth` convention. First time tx-time is reachable from query
  text rather than only via the `node_versions` API.

New suite: `tests/wp23_semantics_tests.rs` (auto-chain resolves through the
version chain, explicit provenance wins, RETURN projection, WHERE filtering
incl. the null-on-node case).

### Added — WP-2.2 tx_as_of + the as_of semantics fix

- **`temporal.tx_as_of` on the Typed Query IR** (search + traverse; NAPI,
  REST, and new FFI/JNI surfaces `genesisdb_execute_query_ir` /
  `genesisdb_query_ir_capabilities` + JNI mirrors; `include/genesisdb.h`
  regenerated): a replica-local commit-seq selector — "what did this replica
  believe at its commit N". Selectors below `history_horizon()` fail
  explicitly with `beyond_horizon` (ADR D4 rule 2). Interim semantics,
  disclosed by capabilities as `tx_as_of: "implemented_post_resolution"`:
  candidates come from current indexes, then each result node is re-resolved
  through the WP-2.1 version chain at N — nodes with no committed version
  at-or-below N, or retracted at N, are dropped (epoch-segmented indexes
  remain gated GNSE backlog).
- **`as_of` (valid-time) semantics fix** in `hybrid_search` and `neighbors`:
  a node whose current version postdates the selector now resolves its
  historically valid version from the chain (with its closed validity
  window) instead of being silently hidden — closing the superseded-node
  defect the GNSE review flagged, which `temporal_queries_tests` had
  codified as expected behavior (that assertion is now inverted). Chain
  lookup runs only when the current version fails the window (cold path);
  below the fold horizon the node stays hidden, matching the disclosed
  retention forfeit.

New suite: `tests/tx_as_of_wp22_tests.rs` (historical resolution,
not-yet-committed drop, beyond-horizon rejection, superseded-version
resolution on the search path).

### Added — WP-2.1 node_versions (tx-time version chain)

The first queryable tx-time surface (GNSE plan Phase 2): a per-entity version
chain in the SQLite projection, keyed by the LOCAL frame seq (ADR D2 —
replica-local commit order; PROJECTION_SCHEMA_VERSION 2 → 3, additive
migration).

- Every committed `Node` frame appends a chain row (deliberately NOT
  clock-LWW-gated — the chain records what was committed, in frame order);
  `NodeRetract` frames append retraction markers, so resolve-at-commit past a
  retraction answers "retracted", not the last live version. Supersede
  naturally yields close+new row pairs.
- Read API `node_versions(id, at_seq?)` on Storage, NAPI (`nodeVersions`),
  and REST (`GET /v1/node/versions?id=..&at_seq=..`): frame-ordered chain +
  optional resolve-at-commit. Lookup is by id string, so a retracted node's
  chain stays addressable after its interning entry is gone.
- **ADR D4 enforced:** rows below `history_horizon()` are never served (a
  projection rebuild would not recover them — the chain stays strictly
  rebuildable, proven by test), and `at_seq` below the horizon fails
  explicitly with `beyond_horizon` — never silently the current state. Under
  `frontier_only` this means the chain collapses at every fold, exactly the
  forfeit the capabilities surface discloses; under `full`/`budget` (WP-1.3)
  real history accumulates.

New suite: `tests/node_versions_wp21_tests.rs` (chain shape across
supersede, resolve-at-commit, retraction resolution, journal rebuild
identity, beyond-horizon behavior after a fold).

### Added — WP-1.3 retention profiles (ADR D3)

Journal retention is now a per-database setting: `OpenOptions.retention`
(`"frontier_only"` | `"full"` | `"budget:<bytes>"`; REST server env
`GENESIS_RETENTION`; unrecognized values fail `open` loudly — no
silent-default trap).

- **`frontier_only`** (default, unchanged behavior): fold at every
  checkpoint; forfeits tx-time history — and the capabilities surface now
  says so.
- **`full`**: checkpoints never fold; history accumulates as sealed segments
  and the journal retains full post-adoption history. Explicit `compact()`
  still folds.
- **`budget:<bytes>`**: checkpoints fold only when sealed history exceeds the
  byte budget — the bounded-disk contract, retaining up to the budget of
  tx-time history between folds. The active-file seal threshold derives from
  the budget (N/4, clamped to [64 KiB, 64 MiB]) so small (mobile-sized)
  budgets actually seal and trip. Interim semantics: a tripped budget folds
  the whole history window (the ADR's oldest-first partial fold needs a
  state-as-of-boundary materializer — deferred), which still bounds disk.
- **Horizon honesty (ADR I6, previously unreachable from any surface):**
  `query_ir_capabilities` gains `temporal.{history_horizon, tx_epoch_start,
  retention_profile, tx_time_retention}`; `GET /v1/frontier` gains
  `history_horizon` + `retention_profile` (additive); new NAPI
  `historyHorizon()`.
- Tombstone GC (Slice 1) now also runs on non-folding checkpoints, so the
  registry/snapshot stay bounded under `full`/`budget`.
- Deferred, per plan: default flip to `budget:4GiB` (belongs with the WP-2.x
  tx-time landing), the peer-aware retention floor (the sync commit-seq
  cursor is not yet used by requesters), and the archive hook.

New suite: `tests/retention_wp13_tests.rs` (fail-loud parsing, per-profile
fold behavior, bounded-disk under churn with journal-only recovery, horizon/
retention disclosure).

### Added — Slice-1 tombstone retention

Closes the two documented Slice-0 residuals (deletion convergence and the
fold's destruction of retraction history), within an interim 30-day retention
window (`TOMBSTONE_RETENTION_SECS`; policy moves to WP-1.3 retention profiles):

- **Node tombstone registry** (`Storage.tombstones`): every retraction records
  `{clock, retracted_at}`, persisted in `state.json` and re-emitted into the
  fold payload as `NodeRetract` frames — so the deletion survives snapshots,
  folds, and journal-only recovery.
- **CRDT deletion convergence:** `reconcile_state` now gates `Node` upserts by
  tombstone LWW — a stale peer re-push can no longer resurrect a retracted
  node after the origin folds (previously guaranteed resurrection: no local
  copy remained to win LWW). Remote `NodeRetract` events are recorded even
  when no local node is resident, with clock-idempotent re-offer handling.
  A genuinely newer upsert clears the tombstone (legitimate re-create).
- **Retracted edges survive the fold** within the retention window, restoring
  `retract_edge`'s documented time-travel contract (`as_of` before the
  retraction / `include_invalid`) after a checkpoint when the journal is the
  only surviving copy. Retention comparisons parse RFC3339 (no lexicographic
  string compare); unparseable stamps are conservatively retained.
- **GC at the fold boundary:** tombstones and retracted edges older than the
  window leave the fold payload; expired tombstones are dropped from the
  registry and the snapshot. Known residual: a peer partitioned longer than
  the window can still resurrect a delete — WP-1.3 territory.
- `Event::NodeRetract` gains a `retracted_at` field (`serde(default)`;
  additive within the unreleased v3 format — no schema bump).

New regression suite: `tests/durability_slice1_tests.rs` (stale-push LWW,
fold/snapshot/journal-only tombstone survival, legitimate re-create,
retracted-edge time travel after fold, GC at the window).

### Fixed — Slice-0 durability (SCHEMA_VERSION 2 → 3)

Four acked-write-loss / resurrection defects from the 2026-08-19 storage-
readiness audit (RCA--SLICE0-DURABILITY). All four were silent — no test
injected I/O errors or crashed inside the checkpoint window.

- **Journal write errors are no longer swallowed.** The WAL writer thread
  previously discarded `write_all`/`flush` results and acked on `sync_all()`
  alone, so an ENOSPC/EIO frame was acknowledged as durable. The ack now
  requires the whole batch's write + flush + fsync to succeed, and after any
  I/O failure the writer is poisoned (every append refused with a failed ack)
  until a successful fold rebuilds a clean active file — a torn tail can no
  longer sit under later "successful" appends that replay would never reach.
- **`retract_node` is journaled.** Node retraction (including the hourly
  autonomic TTL/orphan prune) used to mutate memory only; a crash before the
  next checkpoint resurrected the node and its cascaded edges on replay, and
  CRDT peers re-pushed it. A new `Event::NodeRetract` frame is now persisted
  *before* the in-memory removal, replayed as a removal, applied to the SQLite
  projection (props/labels rows deleted, including on rebuild), replicated via
  `events_since` (clock-stamped), and applied with node-style LWW on
  `reconcile_state`. **This new frame kind is why SCHEMA_VERSION bumps to 3:**
  older engines silently skip unknown journal events — a downgrade would
  silently resurrect deletions — so it fails closed instead.
- **A checkpoint can no longer write a snapshot without its journal cursor.**
  If `build_compacted_wal()` failed, `save_state` used to write `state.json`
  with no `journal` cursor; the next open then skipped replay entirely,
  silently dropping every write acked after the save. `save_state` now aborts
  loudly on a failed payload build (the previous snapshot + full journal
  remain a complete recovery source), propagates `state.json` write errors,
  and the cursor-less recovery branch — still reachable for pre-frontier
  snapshots — now replays the full journal on top of the instant load
  (idempotent LWW; same one-time duplicate-arena-rows tradeoff as the legacy
  `wal_frontier` branch).
- **A stale snapshot older than a completed fold is no longer trusted.** In
  the crash window between `journal_fold` and the `state.json` rename, the old
  snapshot still holds state that was deleted and folded away; base-segment
  replay can only add, so recovery resurrected it. Open now detects
  `history_horizon() > snapshot frontier` and recovers from the journal alone
  (the base segment is a complete recovery source, invariant I8).

New regression suite: `tests/durability_slice0_tests.rs` (crash-image and
clean-reopen retraction survival, stale-snapshot-vs-fold, cursor-less
snapshot tail recovery).

### Changed — BREAKING (on-disk + API), WP-1.2 framed journal
- **On-disk journal format (SCHEMA_VERSION 1 → 2).** `genesis-graph.wal` (JSONL)
  is replaced by a framed journal: `wal/active.gwal` (GWA1 header + frames
  `[u32 len | u64 commit_seq | u32 crc32c | SignedEvent JSON]`) plus sealed,
  zstd-compressed `journal/*.gseg` segments. Frames wrap the **original**
  event bytes, so peer signatures now survive checkpointing (previously
  compaction re-signed every event with the local key). Migration is automatic
  and **one-way**: on first open the legacy WAL is sealed as segment 0
  (`kind=legacy_jsonl`, recovery-only). An engine older than the on-disk
  version now fails closed with `SCHEMA_VERSION_UNSUPPORTED` — never a partial
  read. See [ADR--GENESISDB-JOURNAL-HISTORY](docs/adr/ADR--GENESISDB-JOURNAL-HISTORY.md)
  and [SPEC--GENESISDB-JOURNAL-FORMAT-V1](docs/SPEC--GENESISDB-JOURNAL-FORMAT-V1.md).
- **Checkpoint folds instead of truncating.** `save_state()` now folds the
  journal into a base segment (live state) rather than rewriting the WAL file,
  so the journal remains a complete standalone recovery source at every instant
  and the seal is durable *before* the snapshot manifest advances (invariants
  I7/I9). Disk stays bounded exactly as before (interim `frontier_only`
  retention profile; budget profiles land in WP-1.3).
- **`stableFrontier()` / `GET /v1/frontier` semantics changed.**
  `stable_frontier` is now the **frame** frontier — the commit sequence of the
  last durable journal frame, advancing on *every* mutation. The previous
  meaning (sequence of the last transaction) is now `txnFrontier()`, and that
  is the value `GenesisTransaction.expected_frontier` must be CAS'd against.
  `GET /v1/frontier` returns `{"frame": N, "txn": M}` instead of a bare number;
  SDKs reading the old scalar should read `.txn`. `CommitResult.commit_sequence`
  is now the transaction's frame stamp.
- **Transaction sequences are replica-local.** `GenesisTransactionEvent.commit_sequence`
  is demoted to `origin_commit_seq` (serde alias keeps old WAL lines parsing);
  a replica no longer merges a peer's sequence into its own counter, which also
  removes a `applied_transactions` uniqueness collision that could abort a whole
  reconcile batch.

### Added
- **HQL Cypher-style graph patterns (path 1):** a fifth HQL command,
  `MATCH (a:Label {k:v})-[r:REL]->(b) ...`, matching linear path patterns by
  deterministic left-to-right expansion over the graph indices — **no query
  planner**. Supports node label/prop constraints, edge type + direction
  (`->`/`<-`/`-`), `{id:"…"}` anchoring, and variable-qualified
  `WHERE`/`ORDER BY`/`LIMIT`/`RETURN` (`a`, `a.id`, `a.label`, `a.prop.<key>`)
  plus `AS OF`. `MATCH (` routes to patterns; `MATCH <t> SIMILAR TO …` remains
  the hybrid command (no breaking change). v1 is linear-path-only (no
  variable-length `*`, branching, or `OR`). Lands on both NAPI (`executeHql`)
  and REST (`/v1/query/hql`) with no signature change. See
  `docs/adr/ADR--GENESISDB-HQL-CYPHER-PATTERNS.md`; tests in
  `tests/hql_cypher_tests.rs`.

## [0.2.0] - 2026-06-29

First non-beta release. Lays the MARK XVI foundation for embedding
GenesisBlockDB in-process on mobile (iOS/Android), the same way SQLite ships
inside an app — no server, no network.

### Added
- **Mobile build features (`Cargo.toml`):** `mobile` builds the storage core for
  iOS/Android targets (no napi, no bins, no sysinfo); `ffi` exposes the C ABI
  layer. `sysinfo` (bench-only RSS probe) is now an optional dependency owned by
  the `bins` feature, so it never enters a mobile build.
- **C FFI layer (`src/ffi.rs`):** 8 `#[no_mangle]` C symbols
  (`genesisdb_open`/`close`/`add_node`/`search`/`execute_hql`/
  `retrieve_context`/`flush_index`/`free_string`) over the synchronous `Storage`
  core, gated behind the `ffi` feature. `catch_unwind`-guarded so panics never
  cross the boundary; JSON-in/JSON-out mirrors the REST/NAPI contract. Consumed
  by the future iOS xcframework and Android JNI bridge.
- **Mobile cross-compile CI (`.github/workflows/mobile-build.yml`):** `ios-build`
  (macOS runner → `aarch64-apple-ios` + simulator), `android-build` (Linux +
  cargo-ndk → arm64 + armv7), and `host-mobile-check`
  (`cargo test --no-default-features --features mobile`).
- **Spec & roadmap:** `docs/SPEC--MOBILE-SDK.md` (Phase 0/A/B, Levels A+B) and the
  MARK XVI section in `ROADMAP.md`.

### Notes
- No engine behavior change for existing surfaces. `Storage::open(OpenOptions)`
  already takes a caller-supplied DB path, so mobile sandboxing needs no core
  change. iOS/Android cross-compile is validated only by the new CI on
  GitHub-hosted runners (the dev host is Windows).

## [0.1.0-beta.2] - 2026-06-25

### Added
- CI test gate (`.github/workflows/test.yml`): runs `cargo test`
  (Linux/Windows/macOS, via `--no-default-features`) and `npm test`
  (Linux/Windows/macOS) on every PR and push to `main`. Replaces
  the prior situation where the only `main` workflow was a perf audit that
  skipped itself on Linux, so no CI gate actually exercised the test suites.
- Security audit gate (`.github/workflows/security.yml`): `cargo audit` against
  the RustSec advisory database on push/PR and weekly.
- **Version control (semver SSOT):** `scripts/version.mjs` keeps the engine
  version (`x.y.z[-prerelease]`) in lock-step across `Cargo.toml`,
  `package.json`, and `modules.json` (`npm run version:get|check|set|bump`). CI
  `version-consistency` job fails the build on drift.
- **Update system:**
  - `GET /v1/version` (REST) and `versionSync()` (NAPI) report
    `{engine_name, version, schema_version}` so clients/ops can see the running
    version. Engine version is baked from `CARGO_PKG_VERSION` (`ENGINE_VERSION`).
  - `scripts/check-update.mjs` (`npm run update:check`) — notify-only update
    check against the npm registry (never auto-installs).
  - Schema-version compatibility gate on open: a database written by a newer
    engine is refused with a clear error (forward-incompat protection); older /
    pre-versioned snapshots open via the existing migration path.
- `SECURITY.md` (vulnerability reporting policy), `docs/OPERATIONS.md` runbook,
  and this `CHANGELOG.md`.

### Changed
- **core/napi split (#161):** the napi bindings are now gated behind a
  default-on `napi-bindings` feature. With it off
  (`cargo build/test --no-default-features`), the storage core, REST server, and
  all integration tests compile as plain native binaries with no `napi_*`
  symbols — so they link and run on Linux. The CI test gate now runs `cargo test
  --no-default-features` on **all three** platforms (Linux/Windows/macOS); the
  default build still produces the napi cdylib unchanged. `temporal_queries_tests`
  was converted from the async `GenesisDatabase` wrapper to the sync `Storage`
  core so it runs in both modes.
- `package.json`: native build moved from the `install` script to `prepare`, so
  registry consumers receive the prebuilt platform addon (via napi
  `optionalDependencies`) instead of being forced to compile Rust on every
  `npm install`. Local dev clones still build on install.

### Fixed
- Deterministic rerank: the rerank+compaction path was nondeterministic under
  load (two same-sign BQ vectors collapse to one binary code, so the approximate
  HNSW prefilter could surface only one of the tied pair). When a rerank sidecar
  is present and the over-fetch already covers ~every slot, the full sidecar is
  now scored exactly. Large collections keep the HNSW path (recall benchmarks
  unaffected).
- `/v1/query/hql` now accepts both the raw-JSON-string body and the
  `{"query": "..."}` object body the Python/Go SDKs send (was: raw string only,
  which rejected every SDK request).
- Hardened panic paths in the engine: NaN-safe sort in hybrid search
  (`partial_cmp` no longer `unwrap`s), and the gossip/swarm UDP setup
  (`local_addr` / `set_broadcast`) now fails gracefully instead of panicking the
  background task.

## [0.1.0-beta.1] - 2026-06-25

First beta cut.

### Added
- WAL compaction: `WalMsg::Checkpoint` truncates the WAL through the writer
  thread; compaction is wired into `save_state()`. Bounds previously-unbounded
  WAL growth.
- `Cargo.lock` is now tracked.
- `modules.json` multi-surface version manifest (engine + 6 client surfaces,
  schemaVersion 1).
- napi cross-compile matrix and npm publish on version tag
  (`.github/workflows/release.yml`).

[Unreleased]: https://github.com/Freshair129/GenesisBlock/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/Freshair129/GenesisBlock/compare/v0.1.0-beta.2...v0.2.0
[0.1.0-beta.2]: https://github.com/Freshair129/GenesisBlock/compare/v0.1.0-beta.1...v0.1.0-beta.2
[0.1.0-beta.1]: https://github.com/Freshair129/GenesisBlock/releases/tag/v0.1.0-beta.1
