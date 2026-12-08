# Testing guide for x-alpha

This guide describes how this repository tests itself: where tests live,
what fakes exist and when to use each, how the store and the clock work
under test, how to write a new test, how to run the suite, and what the
suite does and does not cover.

The acceptance strategy is design §16. Ordinary tests make **no internet
calls** and need **no secrets**. If a test you are writing needs the
network or a credential, it is written wrong — use a fake, a loopback
server, or a fixture instead.

Companion document: `docs/contributing.md` (repo map, build/test/lint
commands, phase discipline, hard rules). The design document is
`docs/ARCHITECTURE.md`; §16 is the test-first acceptance strategy and
§16.2 is the 18-scenario table this guide maps coverage against.

## 1. Test organization

### 1.1 Where tests live

| Location | What lives there | Why there |
| --- | --- | --- |
| Inline `#[cfg(test)]` modules inside `src/` | Unit tests for the module they sit in: pure formatting/provenance, strict parsing, text/number/phrase rules, validators, source schema checks, state-transition permissions, retry classification/due times, fixed-offset slot math. | The test is next to the code it pins; it can use the module's private helpers. |
| `src/app/phase5_tests.rs` (18 `#[test]` markers) | Controller/storage/scheduler tests: four content paths committing revision + report + outbox, commit-fault atomicity, preflight, daily reservations, schedule catch-up, clock blocking, backoff/breakers, channel backpressure, transport retries, auth blockers, catalog revocation, restore, daily backup, late results, and **real child-process kill tests**. | These need the real `Controller` and `Store`; they are library tests so they can drive `Controller::run` and the `#[cfg(test)]` fault hooks (`Store::pause`, `X_ALPHA_TEST_*` env vars). |
| `src/telegram/tests.rs` (26 markers) | Telegram sender/receiver/review tests against scripted loopback Bot API servers, plus real process kills around send/inbox/review commit boundaries. | Same reason: needs the real client, controller, and store, plus the test-only `TelegramClient::loopback` constructor. |
| `src/editorial/short/tests.rs` (24 markers) | Every `SP-*` rule family, strict `ShortPlan` envelope, length/URL/charset/emoji/sentence/voice/number/link/fact/currentness/duplicate boundaries, renderer golden frames, repair behavior. | Validator tests belong with the validator. |
| `src/editorial/article/tests.rs` (25 markers) | Every `AR-*` rule family, strict `ArticlePlan` envelope, structure/word boundaries, coverage/provenance/references/repetition, edit round-trips. | Same. |
| `src/editorial/primitives/tests.rs` (6 markers) | Shared scanning primitives (policy/provenance/text). | Primitives are shared; their tests are shared. |
| `src/editorial/pipeline_tests.rs` (21 `#[test]` markers) | Four content paths through both fake providers, repair keeping the first candidate, malformed/null/fenced/wrong-schema plans, numeric commentary as terminal failure, overlong copy, empty/substituted/length responses never reaching plan parsing, auth/quota/unavailable not repaired. | Pipeline tests need both pipelines plus both fakes; they live in the editorial root because they cross the short/article boundary. |
| `src/providers/tests.rs` (3 tests) | The two fake providers through one unchanged trait-object caller; one error = one attempt, no hidden retry; redacted debug output. | The fakes' own contract tests. |
| `src/providers/coarena/tests.rs` (19 markers) | Adapter tests: scripted in-memory transport plus one loopback server; fixtures, substitution headers, spacing/limits, metadata cache, quota shapes. | Adapter tests belong with the adapter. |
| `src/sources/binance.rs` tests (4 tests, inside `mod tests`) | Loopback Binance: valid multi-symbol explicit query + 60 s cache + minute spacing; HTTP failures are single attempts and server minimums preserved; malformed/missing/duplicate/error envelopes are permanent; source-close freshness checked even for cache hits. | The adapter's wire contract, tested without the live host. |
| `src/sources/evidence_tests.rs` (4), `src/sources/opportunity_tests.rs` (6) | Evidence snapshot hashing/bounds; opportunity file validation. | Source contract tests. |
| `src/storage/tests.rs` (12 markers) | Store-level tests (open/verify/migrations/backup/export paths). | Storage contract tests. |
| Other inline `#[cfg(test)]` modules | `config.rs` (6), `retry.rs` (10), `observability.rs` (9), `clock.rs` (3), `primitives/policy.rs` (2), `primitives/text.rs` (5), `sources/facts.rs` (1), `providers/coarena.rs` (1), `storage/sqlite.rs` (2), `telegram/package.rs` (2). | Small contract tests live with the code they pin. |
| `tests/phase8.rs` (22 `#[test]` markers) | Phase 8 integration proofs: four content paths end-to-end with both providers (approved bytes == validated bytes == persisted evidence), provider outage recovery across restart, malformed Binance/opportunity inputs across restart, one bounded repair across restart, Telegram 503 / lost acknowledgment / truncated response / explicit rejection across restart, poll outages, and a process kill around the `/found` commit. | Integration target: on-disk stores, loopback HTTP, fake clock, real controller — the closest thing to production without live services. |
| `tests/failure_sim.rs` (42 markers + included modules = 49 tests, 1 ignored) | Seeded property tests, malformed-input fuzz, clock-movement tests, database-truncation/migration-fault tests, and 4 process-kill chaos tests. | The failure-simulation target: everything that must survive bad input, bad clocks, corrupt storage, and `SIGKILL`. |
| `tests/integration/mod.rs` (5 tests) + `tests/integration/telegram_cli.rs` (1 test) | CLI binary tests: `init` idempotence, every command exposes `--help`, offline `doctor` redacts credentials, state lock prevents a second initializer, queued CLI work (draft/pause/schedule/metrics/backup/audit) against the real store. The binary under test is reached via `env!("CARGO_BIN_EXE_x-alpha")`. | These are the only tests that execute the compiled binary as a subprocess. |

Counts were taken from the tree at the time of writing by counting
`#[test]` markers: 209 in `src/`, 22 in `tests/phase8.rs`, 42 in
`tests/failure_sim.rs` (plus 4 Binance loopback tests and 3 provider-fake
tests pulled in by `#[path]` includes, giving 49 tests in that target),
6 in `tests/integration/`. `tests/medium_fixes.rs` does **not** exist;
do not cite it. If you add a test file, update this table.

### 1.2 What the three integration targets are for

- **`integration`** (`[[test]] name = "integration"`, `path =
  "tests/integration/mod.rs"` in `Cargo.toml`): CLI-level behavior
  against the real store. It is the only target that spawns the
  built binary. Keep it small and fast; it is the smoke layer.
- **`phase8`**: end-to-end editorial + delivery + review proofs with
  restart in the middle. A test here answers "does the whole path
  survive a restart at this exact point and still produce exactly the
  approved bytes?" If your change moves a commit boundary, add or
  update a test here.
- **`failure_sim`**: adversarial coverage — seeded properties,
  truncation fuzz, clock jumps, corrupt storage, chaos kills. A test
  here answers "does the invariant hold for 50–200 seeded inputs,
  for every truncation offset, for a clock that jumps backwards, for
  a database cut to 25%?" If your change adds a numeric boundary, a
  parser, or a time rule, add a case here.

## 2. The fakes

### 2.1 `InMemoryProvider` vs `ScriptedProvider`

Both live in `src/providers/tests.rs` and both implement the same
`ModelProvider` trait object the production adapter implements. That
is the point: the pipelines never see which provider they are talking
to (design §6.1, assumption A09).

| | `InMemoryProvider` | `ScriptedProvider` |
| --- | --- | --- |
| Shape | `replies: BTreeMap<String, String>` keyed by expected schema name | `outcomes: VecDeque<Result<String, ProviderCode>>` |
| Behavior | Returns the reply registered for `request.expected_schema.name` (`ShortPlan` / `ArticlePlan`); if none is registered, returns a minimal `{"schema": ..., "version": 1}` JSON skeleton. Always succeeds. | Pops the next scripted outcome in order. `Ok(content)` returns it as a complete response; `Err(code)` returns a typed `ProviderError` with the matching category and `DeliveryCertainty::OutcomeUnknown`. Panics with `"unexpected call"` if the pipeline makes a call the script did not plan. |
| `capabilities` | Reports the model available, context 32,000, max output 8,192, structured output unknown. | Same. |
| `quota_status` | `QuotaStatus::unknown()` with support `Unsupported`. | `QuotaStatus::unknown()`. Both report `generation_ready() == false` — fakes never claim quota. |
| Use when | You need a successful completion for a given schema and do not care about call order — the happy path through a pipeline, validator tests that need a plan, four-path tests. | You need exact call sequencing or failure injection: first call times out, second succeeds; a length finish; null content; auth failure; daily quota. The panic on an unexpected call is a feature: it catches a pipeline that makes a third call, retries silently, or calls the provider when it should not. |

The contract test
`two_distinct_providers_work_through_an_unchanged_trait_object_caller`
runs both providers through the same `call_core` helper for both
`ShortPlan` and `ArticlePlan` and asserts identical assistant content,
the same returned model, `FinishCategory::Complete`, and absent
usage/cost (`total_tokens` and `reported_cost_usd` are `None` — absent
is not zero). `a_provider_error_is_one_attempt_and_does_not_hide_a_retry`
asserts a scripted timeout is one attempt with certainty
`OutcomeUnknown` and the next call returns the next scripted outcome.
If you change the `ModelProvider` trait, both fakes and this test must
still compile and pass unchanged in shape — that is the provider
independence proof.

### 2.2 The fake clock: `TestClock`

`src/clock.rs` defines the `Clock` trait: `now_utc()` (persisted
instants) and `monotonic()` (deadlines and cache age). Production uses
`SystemClock`; tests inject `TestClock`:

```rust
let clock = Arc::new(TestClock::new("2026-12-07T10:00:00Z".parse().unwrap()));
clock.advance(Duration::from_secs(60));        // moves wall AND monotonic
clock.shift_utc(TimeDelta::minutes(-10));      // moves wall ONLY
```

- `advance` moves both clocks together: this is "time passes
  normally".
- `shift_utc` moves only the wall clock: this is how reversal and
  jump tests are written. The clock test
  `wall_jump_does_not_rewind_monotonic_time` advances 12 s, shifts
  UTC back 10 minutes, and asserts monotonic is still 12 s while UTC
  is 588 s before the start.
- A jump of more than 5 minutes blocks new admission and freshness
  decisions until operator resume (design §11); the phase-5 test
  `clock_forward_and_reversal_block_admission_and_saved_candidate_freshness`
  is the coverage for that rule.

Never use a real sleep to wait out a backoff in a test. Retry due
times, breaker windows, spacing, and cache expiry are all driven by
the injected clock; advance it instead. The only real waits in the
suite are bounded receive timeouts in worker/channel tests (for
example 3-second and 5-second test-only waits) and child-process
checkpoint waits in kill tests — and those are upper bounds, not
delays the test is supposed to consume.

### 2.3 Scripted loopback servers (Binance, Telegram, Coarena)

No test touches a live host. Each external system is replaced by a
`std::net::TcpListener` bound to `127.0.0.1:0` (an OS-assigned port)
on a spawned thread, serving a scripted sequence of replies. The
pattern is the same in all three places; the Telegram one in
`src/telegram/tests.rs` is the most complete example:

1. Bind `TcpListener::bind("127.0.0.1:0")`, build a base URL from
   `listener.local_addr()`.
2. Spawn a thread that, for each scripted `Response` in order,
   `accept()`s one connection, reads the request line and headers,
   parses `Content-Length`, reads exactly that many body bytes,
   records `(path, parsed JSON body)` in a shared `Vec`, then writes
   a scripted reply: a normal JSON envelope, a `Dropped` connection
   (write nothing, close), or a `Truncated` body (a `Content-Length`
   header promising 500 bytes, then a cut-off JSON fragment).
3. Construct the real client through its test-only loopback
   constructor (`TelegramClient::loopback`,
   `BinanceAdapter::loopback`, the Coarena test transport) with that
   base URL. Production constructors require HTTPS and the known
   service hosts; the loopback constructor is test-only and asserts
   the host is `127.0.0.1` or `localhost` (Binance adapter,
   `src/sources/binance.rs`).

Why this shape, rather than a mock object:

- The real HTTP client code runs: request construction, headers,
  body bounds, timeouts, response parsing, and error classification
  are all exercised. A mock that returns a canned `Result` would
  skip exactly the code most likely to be wrong.
- `Dropped` and `Truncated` replies exercise the ambiguity boundary
  that the whole delivery design is built around: a dropped response
  after remote acceptance is `uncertain`, not "failed", and a
  truncated body is a malformed success, not a retryable rejection.
- The recorded `(path, body)` vector lets the test assert what the
  client actually sent (method, path, exact JSON), not just what it
  returned. The Coarena test
  `complete_sends_only_the_minimal_wire_contract_and_one_attempt`
  asserts the wire contract this way.

Fixtures for the Coarena adapter also live on disk in
`tests/fixtures/coarena/` (`good.json`, `key.json`, `limits.json`,
`models.json`, `error-200.json`, `length.json`, `malformed.txt`,
`null.json`, `substituted.json`, plus a `README.md`). They are
synthetic contracts, not observations of a live account — an opt-in
live check must still confirm the real metadata shapes, free Luna
eligibility, caps, and output quality before generation is enabled
(`NOTES.md`, Phase 2–3 handoff).

## 3. The store in tests

### 3.1 Temp on-disk SQLite, not in-memory

Integration and failure-sim tests use a **temporary on-disk**
database via `tempfile::TempDir` (for example `temporary_store()` in
`tests/phase8.rs`, `temporary()` in `tests/failure_sim.rs`,
`prepared_store()` in `src/app/phase5_tests.rs`), opened with the
production `Store::open` — production PRAGMAs (WAL,
`synchronous=FULL`, foreign keys on, 5-second busy timeout), the real
migrations, the real process lock, and the real directory/file modes
(0700/0600).

In-memory SQLite alone cannot exercise WAL behavior, process locks,
interrupted writes, or real restore — that is why design §16.1
requires on-disk stores for integration tests. A test that passes
against `:memory:` and fails on disk has found a real durability bug,
not a test-environment quirk. `Store::open` also takes the verified
pre-migration backup and applies migrations under the lock, so a
fresh temp store exercises the same upgrade path as production.

Temp scratch dirs are resolved portably by each suite:
`tests/failure_sim.rs` and `tests/phase8.rs` share the same
`test_tmp_base()` pattern — `$X_ALPHA_TEST_TMP` when set (per-lane
isolation), else `<repo>/target/tmp-failure-sim` /
`tmp-phase8` (created on demand, gitignored via `/target/`), else
the OS temp dir. The old hardcoded
`/home/hatch/workspace/x-build/tmp-f` and `tmp-b` paths only
existed on the dev VM; on any other machine every `failure_sim`
test panicked with NotFound (VPS: 37 failures, one root cause).
Do not point two concurrent runs at the same scratch directory
(set `$X_ALPHA_TEST_TMP` per lane when running lanes in
parallel), and do not "clean them up" while another lane's tests
are running.

### 3.2 How the kill tests work

Kill tests use **real child processes** via
`std::process::Command`, not simulated faults. The pattern
(`src/app/phase5_tests.rs`, `src/telegram/tests.rs`,
`tests/failure_sim.rs`) is:

1. The parent test spawns the **test binary itself**
   (`std::env::current_exe()`) with `--exact <checkpoint-test-name>
   --nocapture` and environment variables selecting the case
   (Phase 5: `X_ALPHA_TEST_CRASH_CASE` / `X_ALPHA_TEST_STATE`;
   failure-sim: `X_ALPHA_LANE_F_CHILD` / `X_ALPHA_LANE_F_STATE`).
2. The child runs a checkpoint test function that drives the real
   controller/store to the exact commit boundary under test — for
   example `Store::pause` set to `("candidate_saved", false)`,
   `("validation_started", true)`, `("revision_current", false)`,
   or `("revision_current", true)` in Phase 5 — and then prints a
   checkpoint line (`"checkpoint"` in Phase 5/Telegram,
   `"failure-sim checkpoint"` in failure-sim) to stdout via the
   `test_checkpoint()` hook. If the checkpoint is never reached, the
   child panics with "requested crash checkpoint was not reached".
3. The parent reads the child's stdout line by line until it sees
   the checkpoint line, then calls `child.kill()`, waits, and
   asserts the child did not exit successfully.
4. The parent reopens the store and asserts the documented recovery
   behavior: the transaction rolled back or committed atomically,
   the in-flight operation is `outcome_unknown` / `uncertain`, the
   retry/resume path works, and nothing was applied twice.

Kill cases covered — 20 child scenarios in total: 16 across the three
parent tests below (per the Lane H audit's source count), plus 4
failure-sim chaos kills:

- Phase 5 (`actual_process_kills_recover_network_candidate_validation_and_commit_boundaries`,
  7 cases): kill while fetching, awaiting the provider response,
  saving a candidate, validating, committing, after commit, and
  around a send; plus `killing_backup_or_migration_preserves_previous_verified_snapshot_and_schema`
  (2 cases).
- Telegram (`real_process_kills_preserve_send_certainty_and_inbox_effect_boundaries`,
  7 cases): kills around send commit, inbox commit, and review
  effect commit boundaries.
- Failure-sim chaos (4 cases): kill inside a schedule commit, kill
  between a confirmed article copy part and the next part, kill
  inside a restore staging commit, kill inside the migration-3
  commit.

The checkpoint functions return early when their environment
variable is absent, so they are no-ops in a normal run; they only
do work when spawned as a kill-test child.

### 3.3 Seeded properties and fuzz

`tests/failure_sim.rs` uses a fixed seed,
`PROPERTY_SEED = 0x5a17_fa11_2026_1207`, and a small deterministic
`Seed` generator (a splitmix-style mixer). Property tests run 50–200
seeded cases:

- `property_short_validator_is_identical_for_fifty_seeded_plans_and_evidence`
  and the article equivalent: the validator's verdict is identical
  across seeded plans/evidence (determinism, not just correctness).
- `property_one_hundred_decimals_round_trip_through_factual_text_without_rounding`:
  100 decimal strings survive rendering without rounding.
- `property_fifty_copy_packages_preserve_every_byte_number_and_url`:
  50 copy packages reconstruct byte-exactly.
- `property_slots_remain_monotonic_across_two_hundred_seeded_edits_and_jumps`:
  200 seeded schedule edits and clock jumps keep slots monotonic.
- `property_seeded_model_failures_obey_daily_job_candidate_and_repair_caps`
  and `property_daily_post_caps_survive_seeded_failures_and_unknown_outcome_restarts`:
  caps (8/day, 3/job, 2 candidates, 1 repair) hold under seeded
  failures and restarts.

Fuzz-style tests truncate and corrupt inputs at every offset:
ten truncated offsets for catalogs, settings, and market payloads;
wrong-typed fields; duplicate nested fields (never last-value-wins);
NUL and invalid UTF-8; JSON numeric overflow and non-finite
exponents; huge supply/decimal strings; a 10 MB settings string
rejected by bounded loading; database files truncated to 25%, 50%,
75% (backup must survive); wrong/unknown/empty migration checksums.
The rule for all of them: a corrupt input must be a typed error or a
preserved prior state — never a partial commit, never a silent
default (a missing market pair must never become a zero-valued
fact).

## 4. How to write a new test

### 4.1 The template

Most new tests follow this shape (adapted from `tests/phase8.rs`
and `src/editorial/pipeline_tests.rs`):

```rust
// 1. Fresh temp store (on-disk, production PRAGMAs).
let dir = tempfile::tempdir().unwrap();
let mut store = Store::open(&dir.path().join("state"), now()).unwrap();

// 2. Seeded state: a fixed clock, scripted evidence, a fake provider.
let clock = Arc::new(TestClock::new(fixtures::now()));
let provider = ScriptedProvider { outcomes: VecDeque::from([
    Ok(short_content(false)),
]) };

// 3. Drive the real code (controller step / pipeline run / validator).
//    Advance the fake clock instead of sleeping.

// 4. Assert on stored state, not on logs:
//    - the revision row and its validation report exist;
//    - the outbox part payload equals the validated copy byte-for-byte;
//    - the audit event is present with the right reason code;
//    - the job/attempt counters match the caps.
```

Use the shared fixtures in `src/editorial/fixtures.rs` where they
fit: `fixtures::now()` is `2026-12-07T10:00:00Z`; `fixtures::market()`
is BTCUSDT 97000.1200 / ETHUSDT 3000.0100 with a 24-hour window;
`fixtures::opportunity()` is a `free_mint`, `gas_only` entry for
project "Layer2" with no deadline and no supply. `fixtures::short_plan`
and `fixtures::article_plan` are known-passing plans for those
briefs. If your test needs different evidence, build it the same way
the fixtures do (typed `MarketObservation` / parsed catalog), not by
hand-writing JSON strings.

### 4.2 Determinism rules

- **Fixed seeds** for randomized inputs. Use the file's `PROPERTY_SEED`
  pattern; never seed from the wall clock or from `getrandom`. A
  test that passes only sometimes is a broken test.
- **No real sleeps** for backoff, spacing, or cache expiry. Advance
  the `TestClock`. (Bounded receive/checkpoint timeouts in worker and
  kill tests are the only exception, and they are upper bounds.)
- **No network.** Loopback servers only. No live Binance, Coarena,
  or Telegram host, no matter how "read-only" the call looks.
- **No wall-clock dependence.** Do not assert on `Utc::now()`,
  file mtimes, or elapsed real time. Assert on the fake clock's
  time, on stored timestamps derived from it, or on counters.
- **Assert on stored state, not on logs.** Logs are diagnostics;
  the database is the truth. A test that greps a log line for
  "success" proves nothing about what was committed.
- **One behavior per test, named for it.** Test names in this repo
  are sentences (`malformed_binance_payload_requires_a_corrected_source_after_restart`,
  `stale_binance_close_time_never_reaches_the_provider_or_outbox`).
  A name that says what must hold makes the failure message useful.

### 4.3 The `#[ignore]` protocol

When a test exposes a **production bug**, do not fix production code
from a test-only lane, do not delete the test, and do not weaken it
to make it pass. The protocol, with the one live example in the tree:

```rust
// Production bug: loading JSON with storage.directory="state\u0000invalid"
// currently returns Ok(Settings) with an embedded NUL path. It must instead
// return a typed ConfigInvalid error before command admission or storage use.
#[test]
#[ignore = "Settings::load accepts an embedded NUL storage path; expected ConfigInvalid"]
fn fuzz_json_escaped_nul_storage_path_is_rejected_before_admission() { ... }
```

(`tests/failure_sim.rs`, the only ignored test in the suite.)

1. Mark the test `#[ignore = "<observed>; expected <expected>"]`.
   The message states the observed behavior and the expected
   behavior, both concretely.
2. Put a comment above it with the same information, so the reason
   survives a `grep` for the test name.
3. Report it in the handoff / completion block. An ignored test
   nobody reports is a bug nobody knows about.
4. Never fix production code from a test-only lane to un-ignore it —
   that is a code change, and it belongs to a code lane with its own
   verification. Never delete the test, and never loosen its
   assertion so it passes while the bug remains.

## 5. How to run tests

All commands run from `/home/hatch/workspace/x` with the isolated
environment from `docs/contributing.md` §2.1 (explicit
`$HOME/.cargo/bin/cargo`, `CARGO_HOME=/home/hatch/workspace/x-build/cargo`,
your lane's `CARGO_TARGET_DIR` and `TMPDIR`).

```sh
# Full suite (the gate): library + all three integration targets.
"$HOME/.cargo/bin/cargo" test --locked --all-targets

# One target only:
"$HOME/.cargo/bin/cargo" test --locked --lib
"$HOME/.cargo/bin/cargo" test --locked --test phase8
"$HOME/.cargo/bin/cargo" test --locked --test failure_sim
"$HOME/.cargo/bin/cargo" test --locked --test integration

# One test by name (substring match; --exact for an exact match):
"$HOME/.cargo/bin/cargo" test --locked --test failure_sim chaos_kill
"$HOME/.cargo/bin/cargo" test --locked --lib -- --exact app::phase5_tests::actual_process_kills_recover_network_candidate_validation_and_commit_boundaries

# Run ignored tests (they are skipped by default):
"$HOME/.cargo/bin/cargo" test --locked --test failure_sim -- --ignored

# Run tests single-threaded (useful when isolating a timing flake):
"$HOME/.cargo/bin/cargo" test --locked --test failure_sim -- --test-threads=1
```

Grounded timings: the full suite takes **several minutes** on the
shared VM (the Lane H audit did not run tests, so there is no
authoritative full-suite wall time). Recorded per-target runs:
`failure_sim` finished 48 passed, 1 ignored in **54.27 s** (final
log) and **92.54 s** in the all-targets log run — the difference is
CPU contention from parallel lanes, not a code change. A
`--test-threads=1` run is slower but removes cross-test contention
as a variable when you are chasing a flake.

### 5.1 Interpreting failures

- **A single test fails, everything else passes.** Read the
  assertion first. If it asserts on stored state, the production
  code or the test's setup is wrong — reproduce it in isolation
  (`--exact`, one target) before changing anything.
- **A timing flake under CPU contention.** Re-run the single test
  in isolation (`--exact`, and/or `--test-threads=1`) before
  concluding a real failure. This VM has ~1.5 shared CPUs and
  several lanes compile and test concurrently; a test that fails
  once in a parallel run and passes alone is usually contention,
  not a regression. See §5.2 for the two known cases.
- **A kill test fails with "Missing child checkpoint".** The child
  did not reach its checkpoint line before the parent's wait
  expired (45 s in failure-sim, unbounded line-read in Phase 5 with
  a different failure mode). Under contention the child can be
  slow to start or slow to reach the boundary. Re-run in
  isolation; if it still fails, the checkpoint itself may be
  unreachable (a real bug — the child panics with "requested crash
  checkpoint was not reached").
- **A loopback test fails with a connection error.** Another lane
  or a leftover process may be holding the scratch directory, or
  the scripted server thread panicked (its panic aborts the test
  with the server's assertion). Read the server thread's output,
  not just the test's.
- **Many tests fail at once, especially at startup.** Suspect the
  environment, not the code: wrong `CARGO_TARGET_DIR` (shared with
  another lane), a stale lockfile (`--locked` failure), or a
  missing toolchain (`$HOME/.cargo/bin/cargo` not found). Fix the
  environment and re-run before touching code.
- **A test fails only when run with the full suite, never alone.**
  Suspect shared scratch paths (the hardcoded `tmp-b` / `tmp-f`
  directories in §3.1) or parallel-target contention. Run the
  target alone, then with `--test-threads=1`.

### 5.2 Known flaky tests

Two `chaos_kill` tests in `tests/failure_sim.rs` are known to flake
under CPU contention. Both failed in one isolated chaos run
(`x-build/logs/failure-sim-chaos.log`: 3 passed, 2 failed, 3.42 s)
and passed in the full-suite reruns (48 passed, 1 ignored).

1. `chaos_kill_inside_migration_three_commit_rolls_back_rebuilt_schema_and_restarts_cleanly`
   — failed with `Missing child checkpoint: migration`
   (`tests/failure_sim.rs:1758`). The child never printed its
   checkpoint line before the parent's 45-second `recv_timeout`
   expired. The checkpoint requires the child to open the store and
   reach the migration-3 commit interception; under contention the
   child is slow to start and slow to get there. Mechanism: kill
   timing / child startup latency, not a wrong assertion about
   migration rollback.
2. `chaos_kill_between_confirmed_article_copy_and_next_part_resumes_without_replay`
   — failed with `assertion failed: scalar(&s, "SELECT count(*) FROM outbox_parts WHERE purpose='copy'") >= 2`
   (`tests/failure_sim.rs:1811`). The parent asserted the second
   copy part was committed before the child/controller had finished
   committing it. Mechanism: a race between the kill and the part
   commit under contention, not a replay bug.

How to handle them: re-run the single test in isolation first
(`cargo test --locked --test failure_sim <name> -- --exact`), then
with `--test-threads=1`. If it passes alone, record it as contention
flake and move on; do not "fix" the test by loosening the assertion
or by adding a sleep. If it fails alone repeatedly, treat it as a
real failure and investigate the commit boundary it covers. (A third
one-off flake was also observed in the same period:
`fuzz_ten_truncated_settings_offsets_are_typed_errors` failed once
in a filtered run and passed in the full rerun; same handling.)

Note the discrepancy this creates: the failure-sim report
(`x-build/reports/failure-sim-report.md`) records the chaos group
as 4 passed / 0 failed. That was the full-run result. The isolated
chaos log shows the flake. Both are true; the report describes the
rerun, the log describes the flaky run. Do not cite either number
without saying which run it came from.

## 6. Coverage map

### 6.1 Design §16.2 — the 18-scenario table

| # | Scenario (design §16.2) | Where it is covered |
| --- | --- | --- |
| 1 | Four complete content paths | `src/editorial/pipeline_tests.rs::four_paths_reach_only_their_own_validator_with_both_phase3_fake_adapters`; `src/app/phase5_tests.rs::four_content_paths_commit_their_own_revision_report_and_outbox`; `tests/phase8.rs` (4 approval tests, one per path, with both providers); `src/telegram/tests.rs::controller_workers_complete_all_four_content_paths_and_receive_human_approval`. No path contacts X. |
| 2 | Provider independence | `src/providers/tests.rs::two_distinct_providers_work_through_an_unchanged_trait_object_caller`; pipeline tests run both formats against both fakes; phase8 runs all four paths with both providers. |
| 3 | Provider down | `tests/phase8.rs` provider-outage tests (connection refused, 503, timeout — recover after restart without refunding the attempt / losing bound evidence / creating an empty draft); `src/app/phase5_tests.rs::transport_retries_and_one_repair_share_three_posts_and_two_candidates`, `backoff_and_breaker_state_survive_restart_and_do_not_busy_dispatch`, `provider_panic_and_storage_busy_stop_new_external_dispatch`. |
| 4 | Model bad output | `src/editorial/pipeline_tests.rs::malformed_null_fenced_wrong_schema_and_hallucinated_ids_are_retained`, `empty_substituted_and_length_responses_never_reach_plan_parsing`, `numeric_commentary_is_a_terminal_quality_failure_in_both_formats`, `overlong_copy_is_saved_before_bounded_repair`; `tests/phase8.rs::unparseable_short_plan_is_retained_and_repaired_once_after_restart` (and article equivalent); `src/providers/coarena/tests.rs::reasoning_tools_refusals_unknown_finish_and_extra_choices_are_unusable`. |
| 5 | Provider quotas/configuration | `src/providers/coarena/tests.rs` (daily quota rejection requires explicit metadata refresh; known daily exhaustion and stale metadata prevent dispatch; unknown budget shapes and paid accounts block completions; 401/403/402 and daily-vs-minute 429 have distinct categories); `src/app/phase5_tests.rs::authentication_is_a_persistent_blocker_without_opening_the_breaker`, `daily_model_reservations_survive_restart_and_enforce_day_job_and_concurrency_caps`. |
| 6 | Telegram down | `tests/phase8.rs::telegram_503_during_article_send_requires_reconciliation_after_restart`, `explicit_telegram_rejection_can_be_retried_after_restart_without_regeneration`; `src/telegram/tests.rs::sender_confirms_parts_in_order_and_resumes_confirmed_parts_after_restart`, `ambiguous_send_and_restart_never_replay_confirmed_or_uncertain_parts`, `flood_control_uses_larger_server_minimum_plus_one_second_without_sleeping`. |
| 7 | Lost Telegram acknowledgment | `tests/phase8.rs::lost_telegram_acknowledgment_resumes_after_restart_and_found_without_copy_replay`, `truncated_telegram_send_response_preserves_the_article_until_human_reconciliation`; `src/telegram/tests.rs::human_found_and_explicit_resend_resolve_only_the_selected_uncertain_part`; `tests/phase8.rs::process_kill_around_found_commit_preserves_acknowledgment_and_unblocks_only_remaining_parts`. |
| 8 | Multi-part article | `src/telegram/tests.rs` (part order, confirmed-part resume, expiry after partial delivery cancels final controls); `tests/failure_sim.rs::property_fifty_copy_packages_preserve_every_byte_number_and_url`; phase8 article tests (copy parts + `/found` reconciliation). |
| 9 | Input corruption | `tests/failure_sim.rs` fuzz group (truncated catalogs/settings/market payloads, duplicate fields, wrong types, NUL/invalid UTF-8, numeric overflow, huge supply/decimal strings, 10 MB settings string); `tests/phase8.rs::malformed_opportunities_file_preserves_the_catalog_and_valid_copy_across_restart`, `malformed_binance_payload_requires_a_corrected_source_after_restart`, `missing_binance_pair_cannot_become_zero_valued_evidence_on_restart`. |
| 10 | Opportunity changes | `src/app/phase5_tests.rs::authoritative_catalog_reuses_unchanged_versions_and_blocks_revoked_drafts`; `src/editorial/short/tests.rs::sp_current_opportunity_revoked_edited_expired_and_deadline`; `tests/phase8.rs` opportunity-staleness paths. |
| 11 | Review authorization/races | `src/telegram/tests.rs::inbox_offset_dedup_authorization_and_approval_are_transactional`, `unknown_namespace_revision_chat_and_user_never_apply_review`, `authorized_reply_edit_reject_and_regenerate_use_scripted_get_updates`, `late_send_result_stays_with_superseded_revision_and_cannot_approve_new_copy`, `human_edit_revision_report_outbox_and_audit_commit_together`. |
| 12 | Inbox crash | `src/telegram/tests.rs::real_process_kills_preserve_send_certainty_and_inbox_effect_boundaries`; `tests/phase8.rs::telegram_poll_503_preserves_cursor_and_accepts_one_approval_after_restart`, `telegram_poll_disconnect_preserves_cursor_and_never_infers_approval`, `truncated_telegram_poll_response_is_recoverable_without_replaying_delivery`; `src/telegram/tests.rs::idle_cursor_accepts_lower_random_update_ids_without_replaying_old_actions`, `replayed_older_batch_keeps_active_offset_but_idle_reset_can_adopt_lower_ids`. |
| 13 | Queue/audit atomicity | `src/app/phase5_tests.rs::passing_revision_transaction_has_all_effects_or_none_at_commit_faults`; `tests/failure_sim.rs::chaos_kill_inside_schedule_commit_rolls_back_state_audit_metrics_and_command_together`; `tests/integration/mod.rs` (duplicate `--request-id` admitted once). |
| 14 | Process recovery | Phase 5 kill tests (7 cases), Telegram kill tests (7 cases), failure-sim chaos kills (4 cases) — see §3.2. |
| 15 | Disk/database faults | `tests/failure_sim.rs` (database truncated to 25%/50%/75%, wrong/unknown/empty migration checksums, busy writer paths); `src/app/phase5_tests.rs::provider_panic_and_storage_busy_stop_new_external_dispatch`. |
| 16 | Schedule/clock | `tests/failure_sim.rs::clock_forward_two_hours_across_wib_midnight_accounts_for_missed_and_next_slots`, `clock_backward_two_hours_never_replays_a_slot_or_loses_the_next_day`, `clock_twenty_alternating_minute_jumps_cross_midnight_with_exactly_one_job`, `property_slots_remain_monotonic_across_two_hundred_seeded_edits_and_jumps`; `src/app/phase5_tests.rs::schedule_catchup_capacity_edit_versions_and_midnight_are_durable`, `clock_forward_and_reversal_block_admission_and_saved_candidate_freshness`. |
| 17 | Backups and schema | `src/app/phase5_tests.rs::daily_backup_catches_up_once_and_has_priority_over_content_dispatch`, `restore_records_entities_created_after_backup_as_unresolved`, `killing_backup_or_migration_preserves_previous_verified_snapshot_and_schema`; `tests/failure_sim.rs` migration-fault + chaos migration-kill tests. |
| 18 | Secret/log hygiene | `tests/integration/mod.rs::offline_doctor_reports_blockers_and_redacts_credentials` (sentinel key/token/chat ID must not appear in stdout/stderr/logs); `src/providers/tests.rs::private_payloads_and_requests_have_redacted_debug_output`; `src/telegram/tests.rs::missing_credentials_do_not_block_local_commands_and_errors_redact_secrets`. |

### 6.2 Validator rule families

- Short (`src/editorial/short/validate.rs`, tests in
  `src/editorial/short/tests.rs`): `SP-SCHEMA`, `SP-FACTS`,
  `SP-LENGTH`, `SP-SENTENCES`, `SP-CHARSET`, `SP-EMOJI`, `SP-VOICE`,
  `SP-NUMBERS`, `SP-LINKS`, `SP-CURRENT`, `SP-DUPLICATE` — 11 families.
- Article (`src/editorial/article/validate.rs`, tests in
  `src/editorial/article/tests.rs`): `AR-SCHEMA`, `AR-STRUCTURE`,
  `AR-COVERAGE`, `AR-PROVENANCE`, `AR-REFERENCES`, `AR-REPETITION`,
  `AR-CHARSET`, `AR-EMOJI`, `AR-VOICE`, `AR-NUMBERS`, `AR-CURRENT`,
  `AR-DUPLICATE` — 12 families.
- Each family has boundary tests (accept just inside, reject just
  outside) in its validator test file, plus property coverage in
  `tests/failure_sim.rs` for numeric/length boundaries. If you add
  a rule (see `docs/contributing.md` §5.3), add its boundary tests
  here and update this list.

### 6.3 What is NOT covered by tests

- **Live Telegram acceptance.** Loopback servers prove the client,
  the state machine, and the reconciliation rules. They cannot prove
  that the real Telegram Bot API accepts this bot's messages, that
  the private chat is reachable, or that a human can complete the
  review loop. That is an opt-in live check with a private test
  chat (design §16.3).
- **Live Luna eligibility and output quality.** The Coarena fixtures
  are synthetic. Whether the account can use exactly `gpt-6-luna`
  on the free tier, what the real `/key` and `/limits` shapes are,
  and whether 20 Short Posts + 10 Articles pass at the required
  rates (≥90% first-candidate, ≥95% within the repair allowance,
  every delivered sample passing its validator) is covered by the
  **dry-run** (`examples/dry_run.rs`, outputs in `examples/dry-run/`),
  not by the test suite.
- **Power-loss durability.** Process-kill tests prove recovery from
  `SIGKILL`. They do not prove that acknowledged commits survive a
  VM power loss or a storage failure; that needs a controlled
  reboot/storage test on a disposable copy (design §17, A05).
  Do not claim power-loss durability from kill-test results.
- **The one known production bug** documented by the ignored test
  in §4.3 (embedded NUL in the settings storage path accepted
  instead of a typed `ConfigInvalid` error). It is covered by a
  test that is deliberately ignored until a code lane fixes it.
- **Advisory coverage.** No `cargo audit` run exists for the
  dependency graph (the tool is not installed). "No advisories
  found" has never been established; do not claim it.
