# Contributing to SQ-Alpha 2.0

This guide is for a future agent or developer picking up this repository.
It assumes the reader knows Rust. It does not teach Rust; it documents
*this* repository's conventions, layout, gates, and traps — the things that
are not obvious from the language alone.

The binding design document is `docs/ARCHITECTURE.md`. When this guide and
the design document disagree, the design document wins, and the disagreement
should be reported, not silently resolved by editing one side.

Related documents:

- `docs/ARCHITECTURE.md` — the design specification (19 sections).
- `NOTES.md` — phase handoffs; read the latest handoff before touching a
  module, because it records what the previous phase actually built, what
  it deliberately left out, and what the next phase may assume.
- `docs/adr/` — architecture decision records (SQLite vs JSONL, Binance vs
  CoinGecko, blocking workers vs async, Luna adapter shape).
- `docs/runbook/` — operator runbook and recovery playbook.
- `docs/testing.md` — the testing guide (test organization, fakes,
  determinism rules, the `#[ignore]` protocol).
- `README.md` — the operator guide for a person who knows no Rust.
  Do not duplicate its content here; this guide is for contributors.

## 1. Repo map

Top-level layout (verified against the actual tree):

| Path | Contents |
| --- | --- |
| `Cargo.toml` / `Cargo.lock` | Package `sq-alpha` 0.1.0, edition 2021, `rust-version = "1.100.1"`, `publish = false`. The lockfile is committed; verification commands use `--locked`. |
| `src/` | The application: one library crate (`src/lib.rs`) plus one thin binary (`src/main.rs`). |
| `tests/` | Integration targets: `phase8.rs`, `failure_sim.rs`, `integration/mod.rs` (+ `integration/telegram_cli.rs`), `fixtures/coarena/`. |
| `examples/` | `dry_run.rs` and `dry-run/` — the opt-in live acceptance sample outputs (20 Short Posts, 10 Articles). |
| `config/settings.json` | Non-secret, versioned operating settings (see §4). |
| `inputs/opportunities.json` | The human-maintained verified opportunity catalog (see §4). |
| `docs/` | `ARCHITECTURE.md`, `CHANGELOG.md`, `adr/`, `research/`, `runbook/`, plus this guide and `docs/testing.md`. |
| `state/` | Runtime state: the SQLite database, lock file, backups. Untracked; never commit it, never copy it into the repo. |
| `NOTES.md` | Phase handoffs (the running implementation log). |
| `README.md` | Operator guide. |

### 1.1 `src/` modules, one line each

| Module | Responsibility |
| --- | --- |
| `src/main.rs` | CLI entry point only: parses args, initializes JSON logging, calls `app::commands::execute`, maps `AppError` to an exit code. |
| `src/lib.rs` | Library root; re-exports the module tree for tests (`app`, `clock`, `config`, `domain`, `editorial`, `observability`, `providers`, `retry`, `scheduler`, `sources`, `storage`, `telegram`). |
| `src/config.rs` | Typed settings from `config/settings.json` plus secrets from one explicit `.env` path; bounds and validation; no ancestor-directory search. |
| `src/clock.rs` | `Clock` trait (UTC wall time + monotonic elapsed time), `SystemClock`, and `TestClock` for tests. |
| `src/domain/ids.rs` | Database IDs and content hashes (SHA-256 over typed fields in a specified order). |
| `src/domain/evidence.rs` | Immutable evidence snapshots with ordered typed hashes and bounded raw evidence. |
| `src/domain/draft.rs` | Shared draft lifecycle metadata, validation contexts and reports; no generation logic. |
| `src/domain/errors.rs` | Stable domain error codes (`ErrorCode`) and `AppError` with its exit-code mapping. |
| `src/app/controller.rs` | The controller: the only writer of domain state; event loop, dispatch, state transitions. Performs no HTTP. |
| `src/app/commands.rs` | CLI definition (clap) and command admission: mutating commands write the command inbox; read commands use read-only connections. |
| `src/app/recovery.rs` | Startup and restore reconciliation. |
| `src/app/workers.rs` | Bounded channels and worker supervision (content worker, Telegram receiver/sender). |
| `src/app/phase5_tests.rs` | Phase 5 controller/storage/scheduler tests, including real child-process kill tests. |
| `src/sources/market.rs` | The `MarketSource` contract. |
| `src/sources/binance.rs` | Keyless public Binance market adapter (explicit multi-symbol ticker request). |
| `src/sources/opportunities.rs` | Verified-file parsing and import (`parse_file` validates the whole file or rejects it). |
| `src/sources/facts.rs` | Typed fact ledger, checked `rust_decimal` values, exact formatting, versioned Indonesian fact-frame catalog. |
| `src/sources/evidence_tests.rs`, `src/sources/opportunity_tests.rs` | Source contract tests. |
| `src/providers/mod.rs` | The `ModelProvider` contract and provider-neutral DTOs. |
| `src/providers/coarena.rs` | Blocking Coarena chat-completions adapter (model `gpt-6-luna`). |
| `src/providers/coarena/tests.rs` | Adapter tests: scripted in-memory transport plus one loopback server. |
| `src/providers/tests.rs` | The two fake providers: `InMemoryProvider` and `ScriptedProvider` (see `docs/testing.md`). |
| `src/editorial/mod.rs` | Editorial module root. |
| `src/editorial/short/` | Short Post pipeline: `brief.rs`, `prompt.rs`, `plan.rs` (strict `ShortPlan`), `render.rs`, `validate.rs` (`ShortPostValidator`), `pipeline.rs`. |
| `src/editorial/article/` | Article pipeline: same file shape, independent implementation (`ArticlePlan`, `ArticleValidator`). |
| `src/editorial/primitives/` | Shared primitives only: `policy.rs` (phrase/number-word scanning), `provenance.rs` (source-map and fact-reference checks), `text.rs` (alphabet, URLs, budget primitives). Shared code must not own a format's stage ordering or acceptance decision. |
| `src/editorial/journal.rs` | `EditorialJournal`: the persistence boundary (intent before dispatch, raw response before parsing, report before revision commit). |
| `src/editorial/fixtures.rs` | Scripted source/plan fixtures used by pipeline tests; no I/O. |
| `src/editorial/pipeline_tests.rs` | Four-path pipeline tests against both fake providers. |
| `src/scheduler.rs` | UTC slots, fixed-offset WIB scheduling, deduplication, missed-slot rules. |
| `src/retry.rs` | Error classification, due times, breakers, deterministic jitter. |
| `src/storage/mod.rs` | Repository operations and transaction boundaries. |
| `src/storage/sqlite.rs` | SQLite adapter, prepared statements, process lock, PRAGMA verification, pre-migration backup. |
| `src/storage/migrations.rs` | Numbered transactional migrations (current version 3). |
| `src/storage/backup.rs` | Online-backup and restore operations. |
| `src/storage/export.rs` | JSONL audit export and draft export. |
| `src/storage/repository.rs` | Repository operations: state + audit + metrics + outbox committed in one transaction. |
| `src/storage/schema/001.sql`, `002.sql`, `003.sql` | The migration SQL. SQL bytes are part of the on-disk contract; changing them breaks stored checksums. |
| `src/storage/journal.rs` | Durable journal adapter (storage-side implementation of the editorial journal boundary). |
| `src/storage/tests.rs` | Storage tests. |
| `src/telegram/client.rs` | Bounded blocking Bot API calls (`getMe`, `getChat`, `getWebhookInfo`, `getUpdates`, `sendMessage`, `editMessageText`). |
| `src/telegram/receive.rs` | `getUpdates` handshake, durable offset, inbox deduplication. |
| `src/telegram/review.rs` | Human review commands and revision checks. |
| `src/telegram/package.rs` | Review cards, copy envelopes, part splitting, byte ranges. |
| `src/telegram/deliver.rs` | Persisted send attempts and reconciliation (`uncertain` state, `/found`, explicit resend). |
| `src/telegram/edit.rs` | Reconstructing human edits into new plans/revisions. |
| `src/telegram/runtime.rs` | Controller-owned Telegram worker coordination. |
| `src/telegram/tests.rs` | Telegram tests against scripted loopback Bot API servers, including real process kills. |
| `src/observability.rs` | Structured JSON logging setup and the metrics snapshot (`sq-alpha metrics`). |
| `src/retry.rs` | See above. |
| `src/scheduler.rs` | See above. |

Two deliberate absences, stated in the design document (§1) and enforced
by review: there is **no X client** anywhere in this tree (no X auth, no
posting endpoint, no compose link), and there is **no Python/Node sidecar**
— the application, scheduler, editorial pipelines, retry logic, storage
adapter, and Telegram integration are all Rust, with blocking HTTP and
ordinary standard-library threads.

## 2. Build, test, and lint commands

### 2.1 The toolchain and the isolated cargo directories

The Rust toolchain is **1.100.1** and is **not on the default PATH**.
Every documented or automated build/test command must call
`$HOME/.cargo/bin/cargo` directly (or set `PATH` for that command).
Do not assume a prior shell export persisted.

Every cargo invocation in this project uses isolated directories so
parallel lanes never share a target directory or a package cache:

```sh
env PATH="$HOME/.cargo/bin:$PATH" \
  CARGO_HOME=/home/hatch/workspace/x-build/cargo \
  CARGO_TARGET_DIR=/home/hatch/workspace/x-build/target-q \
  TMPDIR=/home/hatch/workspace/x-build/tmp-q \
  "$HOME/.cargo/bin/cargo" <subcommand> ...
```

- `CARGO_HOME=/home/hatch/workspace/x-build/cargo` — shared package
  cache (shared across lanes; a package-cache lock wait is normal).
- `CARGO_TARGET_DIR` — **per-lane**. This lane uses `target-q`. Never
  point two concurrent lanes at the same target directory, and never
  reuse another lane's target directory to get a cache hit.
- `TMPDIR=/home/hatch/workspace/x-build/tmp-q` — per-lane temp dir.
- `CARGO_BUILD_JOBS=1` was used for the heavy measured builds on the
  shared VM (~1.5 CPUs). It limits cargo concurrency; it is not a
  benchmark of default parallelism.

Verify the toolchain first when something looks wrong:

```sh
env PATH="$HOME/.cargo/bin:$PATH" \
  CARGO_HOME=/home/hatch/workspace/x-build/cargo \
  CARGO_TARGET_DIR=/home/hatch/workspace/x-build/target-q \
  TMPDIR=/home/hatch/workspace/x-build/tmp-q \
  "$HOME/.cargo/bin/cargo" --version
# expected: cargo 1.100.1 (3acc79c0c 2026-11-05)
```

### 2.2 The three gates

These three commands are the verification gate for every change
(design §16.3, gate 1). Run them from the repository directory
(`/home/hatch/workspace/x`) with the isolated environment above.
All three must pass; a change is not done until they do.

```sh
# 1. Formatting — what it enforces: rustfmt formatting, no exceptions.
"$HOME/.cargo/bin/cargo" fmt -- --check

# 2. Lint — what it enforces: clippy on all targets, warnings denied.
"$HOME/.cargo/bin/cargo" clippy --locked --all-targets -- -D warnings

# 3. Tests — what it enforces: the full suite (library + 3 integration
#    targets) against the locked dependency graph.
"$HOME/.cargo/bin/cargo" test --locked --all-targets
```

Notes on each gate:

- `fmt -- --check` only checks; it does not rewrite. Run plain
  `cargo fmt` (no `--check`) to apply formatting — but **never run a
  repo-wide `cargo fmt` while other lanes are writing concurrently**
  (see §3.3). Format only files you own, or wait until parallel work
  is done.
- `clippy --locked --all-targets -- -D warnings` treats every warning
  as an error. `--locked` pins the exact `Cargo.lock` graph; if the
  lockfile is stale the command fails instead of silently resolving.
- `test --locked --all-targets` builds the library, the binary, and
  all three integration targets (`failure_sim`, `integration`,
  `phase8`), then runs them. It makes no internet calls and needs no
  secrets. See `docs/testing.md` for per-target commands and for how
  to run a single test by name.

### 2.3 Grounded timings (Lane H perf audit, 2026-12-07)

Measured on the shared VM with `CARGO_BUILD_JOBS=1` and the isolated
directories above; full detail in
`/home/hatch/workspace/x-build/reports/perf-dep-audit.md`. Timings are
from that audit, not estimates:

| Command | Condition | Wall time |
| --- | --- | --- |
| `cargo build --locked --release --timings` | Empty release profile | **2,252.287 s** (~37.5 min) |
| `cargo build --locked --timings` | Empty debug profile | **305.831 s** (~5.1 min) |
| `cargo build --locked` after a bare `touch` of one file | Warm incremental cache | **10.978 s** |
| `cargo check --locked --all-targets` | First check-mode pass after builds | **120.156 s** (~2.0 min) |
| `cargo test --locked --all-targets` | Full suite | **several minutes** on this VM; the `failure_sim` target alone took 54.27 s in its final recorded run (48 passed, 1 ignored) and 92.54 s in the all-targets log run. Do not quote a single number as "the" test time. |
| Stripped release binary size | After `strip --strip-all` | 11,096,392 bytes (~10.6 MiB), down from 13,656,824 bytes |
| `sq-alpha --help` | Median of 10 samples | 3.108 ms |
| `sq-alpha doctor` (fresh project, no state) | Median of 10 samples | 3.023 ms, exit 3 (`NOT_READY`) |
| `sq-alpha init` (fresh project) | Median of 10 samples | 165.647 ms |
| `sq-alpha doctor` (immediately after fresh `init`) | Median of 10 samples | 8.335 ms, exit 3 (`NOT_READY`) |

Why the cold builds are slow: the two native build-script runs
(AWS-LC TLS crypto, 735.91 s in release; bundled SQLite, 127.60 s)
dominate. The practical consequence is to **preserve build artifacts**
and ship a compiled binary to the operator rather than rebuilding
cold. Do not "optimize" this by swapping the TLS backend or linking a
system SQLite without a separate, measured decision — both are
deliberate design choices (design §15).

### 2.4 The CLI surface (for contributors)

Global flags (defined in `src/app/commands.rs`, struct `Cli`):

```sh
sq-alpha --project-dir <path>     # default: "." (the project directory)
sq-alpha --settings <path>        # default: "config/settings.json"
sq-alpha --env-file <path>        # explicit .env path; default <project>/.env
sq-alpha --request-id <id>        # idempotency key for mutating commands
```

Subcommands (all verified against `src/app/commands.rs` — do not invent
flags; if a flag is not in that file, it does not exist):

```sh
sq-alpha init
sq-alpha doctor
sq-alpha run [--once]
sq-alpha draft --format short|article --lane market|opportunity [--opportunity <id>]
sq-alpha opportunities check --file <path>
sq-alpha opportunities import --file <path>
sq-alpha queue
sq-alpha show <draft-id>
sq-alpha edit <draft-id> [--revision <n>] (--file <path> | --text <text>)
sq-alpha regenerate <draft-id> [--revision <n>]
sq-alpha review <draft-id> --revision <n> (--ready | --reject [--reason <text>] | --shared [--shared-at <RFC3339>] | --edit <text> | --regenerate)
sq-alpha delivery <part-id> --resend
sq-alpha retry <job-id>
sq-alpha metrics
sq-alpha audit export --file <path>
sq-alpha export <draft-id> [--revision <n>] [--file <path>] [--editable] [--provenance-file <path>]
sq-alpha backup
sq-alpha restore --file <path>
sq-alpha generation pause | resume
sq-alpha schedule list
sq-alpha schedule set <id> --format short|article --lane market|opportunity [--opportunity <id>] --hour <0-23> --minute <0-59> --weekdays monday,tuesday,... [--offset-minutes 420]
sq-alpha schedule disable <id>
```

Exit codes (`src/domain/errors.rs`, `AppError::exit_code`): **0**
success/admitted, **2** invalid input or configuration (including
missing/invalid secrets), **3** operationally blocked/failed, **4**
version conflict. Mutating commands return the durable command ID
immediately and may poll its result for up to 5 seconds; a timeout
means "queued", not "failed". Reusing the same `--request-id` returns
the existing command result.

### 2.5 Settings (non-secret)

`config/settings.json` is versioned and typed; unknown fields,
duplicate fields, wrong types, and out-of-range values are errors.
Current defaults worth knowing when you change behavior:

- Provider: Coarena, exactly `gpt-6-luna`; no automatic model fallback.
- Market symbols: `BTCUSDT`, `ETHUSDT`, `SOLUSDT` (max 10).
- Timezone: fixed UTC+07:00, labeled WIB; all instants stored in UTC.
- Schedule: Market Short daily 09:00 and 17:00 WIB; Market Article
  Saturday 10:00 WIB.
- Model spacing ≥ 6 s between POST starts; daily cap 8 POSTs;
  output allowances 4,096 (short) / 8,192 (article) tokens;
  input cap 24,576 bytes; undecided-draft cap 20; unstarted-job cap 100.
- HTTP timeouts: connect 5 s; metadata 15 s; completion 180 s;
  market 15 s; Telegram send 10 s, setup 15 s, poll 60 s.
  Byte caps: market 1 MiB, completion 2 MiB, Telegram updates 2 MiB,
  model content 64 KiB.
- Storage soft bound 1 GiB; generation pauses at 80%.

## 3. The phase discipline

Work on this repository is split into **phases**. Each phase has:

1. **A prompt file** in `/home/hatch/workspace/x-build/prompts/`
   (for example `phase5-storage-scheduler.md`, `phase6-telegram.md`,
   `phase8-tests.md`). The prompt is the phase's specification: scope,
   hard boundaries, ownership, and the completion-block shape.
2. **A log file** in `/home/hatch/workspace/x-build/logs/`
   (for example `phase5.log`, `phase6.log`). Long-running commands are
   backgrounded to a log file there and polled; they are never left
   running in a foreground shell that can be killed by a timeout.
3. **A handoff in `NOTES.md`** at the top of the file, describing what
   was built, what was deliberately left out, dependency deviations
   (usually none), and the exact verification commands and results.
4. **A completion block** printed at the end of the phase's output,
   in the shape the prompt file requires.

### 3.1 The verification rule

**Never take another agent's word for a result — run the checks
yourself.** This applies in both directions:

- If a previous phase (or a review agent) says "all tests pass", run
  `cargo fmt -- --check`, `cargo clippy --locked --all-targets
  -- -D warnings`, and `cargo test --locked --all-targets` yourself
  before building on that claim.
- If a review agent says "this is broken", reproduce the failure
  yourself before fixing it. Several past review findings turned out
  to be stale (the code had already changed) or to describe a
  different code path than the one named.
- Spot-check the invariants, not just the green output: after a
  storage change, open the database and check the rows; after a
  validator change, feed it a known-bad plan and read the report;
  after a CLI change, run `--help` and the command against a fresh
  disposable project directory.

### 3.2 The ownership rule for parallel lanes

When several lanes run in parallel, each lane owns **exactly one file
set**, named in its prompt file. The rules:

- Touch only your own files. Never modify another lane's files, even
  to "fix" something you noticed there — report it instead.
- Never run a repo-wide `cargo fmt` while other lanes are writing;
  it rewrites files they own.
- Never run `git` commands (no status/log/add/commit/push) unless a
  prompt explicitly asks for it. Pushing or committing needs a
  separate go-ahead from the user.
- Use your own isolated `CARGO_TARGET_DIR` and `TMPDIR`
  (see §2.1). Sharing another lane's target directory causes cache
  contention and misleading timings.
- If two lanes need the same shared file (for example `NOTES.md`),
  the lane whose prompt owns it writes it; the other lane reports
  its handoff text for the owner to append.

### 3.3 How phases are verified

A phase is done when all of the following hold:

1. The prompt's scope is implemented (or the gap is explicitly
   reported as a gap, not silently dropped).
2. The three gates in §2.2 pass, run by the implementing agent.
3. The `NOTES.md` handoff is written, including the exact test
   counts and any deviations from the design document.
4. The completion block from the prompt file is printed.

A phase that "passes" only because a test was weakened or deleted is
not a pass. See `docs/testing.md` for the test-integrity rules.

## 4. Hard rules (with the reason for each)

These are not style preferences. Each has a recorded failure behind it.

1. **From zero — no earlier SQ-Alpha code.** The design document
   (§1, header) states the design does not depend on an earlier
   SQ-Alpha implementation. Do not import, copy, or "reuse" code
   from any earlier implementation of this system. Rebuilding from
   the design document is the point; carrying old code forward
   carries its unexamined assumptions too.
2. **No X client.** There is no X authentication, posting endpoint,
   browser automation, compose-intent link, publication worker, or
   scheduled publication action in this system (design §1). A human
   approval changes an internal review state only; the person copies
   the draft to X manually. Do not add any of these, even as a
   "convenience". A `shared` action records the person's own report
   of something they did themselves; the system cannot verify it.
3. **Secrets live in `.env` only — never in code, logs, docs, or
   commits.** Required names are `COARENA_API_KEY`,
   `TELEGRAM_BOT_TOKEN`, `TELEGRAM_CHAT_ID` (design §4). Read them
   from one explicit `.env` path (default `<project>/.env`) with
   `dotenvy`'s path-specific iterator; do not search parent
   directories. Never create, print, export, or commit a secret
   value. Never write a real token, chat ID, or API key into any
   file — placeholders only. `init` never creates a `.env` file.
   Diagnostics redact secrets; a redaction regression test injects
   recognizable sentinels into success and failure paths and
   searches captured logs, errors, metrics, and exports
   (design §14.1, §16.2 "Secret/log hygiene").
4. **No git / push without a separate go-ahead.** Do not run git
   commands and do not push. A commit or push is a publication
   action, not a build step, and needs the user's explicit approval
   in that moment. Past approvals do not carry forward.
5. **Neutral code-review language in prompts and file content.**
   Prompts handed to review/verification agents use plain
   code-review language. Do not embed instructions that try to steer
   a reviewer toward a verdict, and do not write content that reads
   as an attempt to influence a review outcome.
6. **Backgrounded runs only, through the approved runner.** Long
   commands are backgrounded to a log file under
   `/home/hatch/workspace/x-build/logs/` and polled; never run a
   long command in a foreground shell that a timeout can kill
   mid-write. Automated review runs go only through the approved
   runner (`/home/hatch/workspace/x-build/run-sol.py`), never by
   launching the review tool directly in a foreground shell.
7. **Do not weaken tests to make them pass.** If a test fails, the
   test is evidence. Fix the production code, fix the test's
   incorrect expectation (with a written reason), or mark the test
   `#[ignore]` with a comment stating observed vs expected and
   report it (see `docs/testing.md`). Deleting a failing test or
   loosening its assertion to get green output hides a real defect
   and has been caught in review before.
8. **Do not invent CLI flags in docs.** Every flag in documentation
   must exist in `src/app/commands.rs`. If the code and the docs
   disagree, the code is right and the docs are wrong — fix the docs.
9. **Do not relax production TLS or host restrictions to make tests
   pass.** Tests use loopback HTTP endpoints through test-only
   constructors; production endpoint configuration requires HTTPS
   and the known service hosts (design §16.1).

## 5. How to add a feature

Checklist, in order. Skip a step only if you can say why it does not
apply, in the handoff.

1. **Read the design section + the latest `NOTES.md` handoff.**
   Find the exact design section for the feature (for example §7 for
   editorial pipelines, §10 for storage, §12 for retry, §13 for
   Telegram). Read the handoff for the phase that last touched the
   modules you will change; it tells you what is already built and
   what was deliberately deferred.
2. **Write the prompt.** A phase prompt names the scope, the files
   owned, the hard boundaries, and the completion-block shape, and
   lives in `/home/hatch/workspace/x-build/prompts/`. A vague prompt
   produces vague work; the prompt is part of the deliverable.
3. **Run the implementation** (or hand the prompt to the
   implementing agent) with the isolated cargo directories from §2.1.
4. **Verify `fmt` / `clippy` / `test` yourself** (§2.2). Do not
   accept another agent's "it passes" without running the gates.
5. **Spot-check the invariants.** Read the stored state, feed a
   known-bad input, or run the CLI against a disposable project and
   confirm the behavior matches the design section — not just that
   the suite is green.
6. **Update the `NOTES.md` handoff** (if your lane owns it): what
   was built, what was left out, dependency deviations, exact
   verification results.
7. **Report** with the completion block from the prompt.

### 5.1 How to add a migration

Migrations live in `src/storage/migrations.rs` with SQL in
`src/storage/schema/NNN.sql`. The contract (design §10.1, verified
against the code):

- Migrations are **numbered** (current `VERSION = 3`) and applied in
  order, each inside its own transaction, under the process lock.
- Each migration's **SHA-256 checksum** is stored in
  `schema_migrations` (`content_hash` of the SQL bytes) and
  `PRAGMA user_version` is set to the migration version.
  `migrations::verify` rejects a database whose stored checksums do
  not match the compiled SQL, or whose version is newer than the
  binary knows. **Never edit an applied migration's SQL** — a
  checksum change turns every existing database into a startup
  error. Add a new numbered migration instead.
- **Backup before upgrade:** `Store::open` (`src/storage/sqlite.rs`)
  takes a verified pre-migration backup (via the online backup API)
  before applying migrations whenever the database already has
  tables. Upgrades preserve the scaffold installation identity.
- An unknown newer schema or a changed checksum is a startup error,
  not grounds to recreate state.
- Test a new migration with the migration fault tests in
  `tests/failure_sim.rs` (wrong checksum, unknown version, empty
  checksum) and the chaos kill test
  `chaos_kill_inside_migration_three_commit_rolls_back_rebuilt_schema_and_restarts_cleanly`
  as the pattern for kill-during-migration coverage.

### 5.2 How to add a CLI command

Commands are defined in `src/app/commands.rs`:

- The `Cli` struct holds the four global flags (`--project-dir`,
  `--settings`, `--env-file`, `--request-id`).
- The `Command` enum is the clap `Subcommand`; each variant is one
  command, with its flags as struct fields. Sub-subcommands
  (`opportunities`, `audit`, `generation`, `schedule`) are their own
  enums (`OpportunityCommand`, `AuditCommand`, `GenerationCommand`,
  `ScheduleCommand`).
- `execute(cli)` dispatches: `Init`, `Doctor`, and `Run` run
  directly; mutating commands are converted to a `StoredCommand`
  and written to the command inbox (only the inbox is writable by
  an ordinary CLI process — never drafts, jobs, review states, or
  audit history directly); read commands (`queue`, `show`,
  `metrics`, `schedule list`) use read-only connections.
- Exit codes come from `AppError::exit_code` (§2.4). A new command
  that admits work must be idempotent under a reused `--request-id`
  (return the existing command result) and must return exit 0 on
  admission, not on completion.
- Add the command to the `--help` surface and to the integration
  test `all_commands_expose_help_and_review_is_durably_admitted`
  in `tests/integration/mod.rs`, which asserts every command
  exposes `--help` successfully.
- `run --once` processes already-queued commands and due jobs/outbox
  work until no immediately executable work remains; it does not
  materialize recurring schedule slots or wait through future
  backoff. New commands that enqueue work must be processable by
  `run --once` (the integration test
  `queued_cli_work_schedule_pause_backup_metrics_and_audit_use_the_real_store`
  is the pattern).

### 5.3 How to add a validator rule

Validators are independent per format: `ShortPostValidator` in
`src/editorial/short/validate.rs`, `ArticleValidator` in
`src/editorial/article/validate.rs`. Shared scanning primitives live
in `src/editorial/primitives/` (`policy.rs`, `provenance.rs`,
`text.rs`) — a new rule should use those primitives where possible
and must not move format-specific acceptance logic into shared code.

- **Rule-ID scheme:** every violation carries a stable rule ID.
  Short rules are `SP-*`; article rules are `AR-*`. The families
  present in the code are:
  - Short: `SP-SCHEMA`, `SP-FACTS`, `SP-LENGTH`, `SP-SENTENCES`,
    `SP-CHARSET`, `SP-EMOJI`, `SP-VOICE`, `SP-NUMBERS`, `SP-LINKS`,
    `SP-CURRENT`, `SP-DUPLICATE` (11 families).
  - Article: `AR-SCHEMA`, `AR-STRUCTURE`, `AR-COVERAGE`,
    `AR-PROVENANCE`, `AR-REFERENCES`, `AR-REPETITION`, `AR-CHARSET`,
    `AR-EMOJI`, `AR-VOICE`, `AR-NUMBERS`, `AR-CURRENT`,
    `AR-DUPLICATE` (12 families).
- A new rule gets a new ID in the right family (or a new family if
  it is genuinely a new kind of check — say so in the handoff).
  Every rule is blocking unless the design document explicitly
  describes it as a human-only check (design §8).
- A validator returns a `ValidationReport`: validator name/version,
  candidate/snapshot/policy hashes, UTC check time, pass/fail,
  measured counts, and **all** violations with rule ID, severity,
  field/byte range, and an actionable explanation. Do not stop at
  the first error.
- Add tests in `src/editorial/short/tests.rs` or
  `src/editorial/article/tests.rs` that exercise the rule at its
  boundaries (accept just inside, reject just outside), and a
  property case in `tests/failure_sim.rs` if the rule has a numeric
  or length boundary. Update the coverage map in `docs/testing.md`.

## 6. What NOT to do — the trap list

| Trap | Why it hurts |
| --- | --- |
| Writing a `$`-prefixed secret or event ID through a shell command | Bash expands `$0` (and other `$...`) before the value reaches the file. A send event ID like `$0157be...` becomes `/bin/bash157be...`. Never write a `$`-prefixed value through shell; use the file tools, or single-quote it. The same applies to secrets: never pipe a secret through a shell. |
| Running a review/verification tool in the foreground | A shell timeout kills it mid-write and leaves partial state. Background it to a log file under `/home/hatch/workspace/x-build/logs/` and poll the log. Review runs go only through `/home/hatch/workspace/x-build/run-sol.py`. |
| `pkill -f opencode` (or any broad `pkill -f`) | It matches other agents' and other lanes' processes by substring and kills work that is not yours. Never use it. If a runaway process must be stopped, identify its exact PID first. |
| Repo-wide `cargo fmt` during parallel work | It rewrites files owned by other lanes and creates merge conflicts in work that is still in flight. Format only your own files, or wait. |
| Inventing CLI flags in docs | A documented flag that does not exist in `src/app/commands.rs` sends an operator into a dead end and fails the `--help` integration test's premise. Verify every flag against the code. |
| Weakening or deleting a test to make the suite pass | The test was evidence of a real behavior. See `docs/testing.md` §5 for the `#[ignore]` protocol — that is the only honest way to park a failing test. |
| Relaxing production TLS/host checks for tests | Tests use test-only loopback constructors. Production must keep HTTPS and known-host requirements (design §16.1). A test that only passes with production checks disabled is a broken test, not a broken check. |
| Editing an applied migration's SQL | Stored checksums no longer match; every existing database fails startup verification. Add a new migration. |
| Deleting `state/run.lock` to override a held lock | It is an OS lock, not a stale PID file; it releases on process death. A second controller must fail with "already running". If the lock is genuinely held by a dead process, the OS has already released it. |
| Manually removing WAL/SHM files | SQLite manages WAL checkpointing (auto-checkpoint at 1,000 pages, passive checkpoint after the daily backup). Removing the files by hand corrupts recovery. |
| Copying the live database file instead of using the backup API | Backups must use SQLite's online backup API (`sq-alpha backup`), not a file copy of the live main file — a copy alone is not a consistent snapshot (design §10.6). |
| Claiming an outcome from a log line | A logged "request sent" is never evidence of model completion, delivery acknowledgment, or human approval. Only committed database state counts (design §14.1). |
| Treating a send event / verification JSON as proof of acceptance | Only the durable job log showing completion, or the jobs list showing completed with output matching the draft, counts. A reply that lands after a job failed is not acceptance. |
| Silently changing evidence, rounding a number, or truncating copy to fit | Numeric facts come from stored evidence and deterministic rendering. If required facts do not fit, return the explicit error (`SHORT_REQUIRED_FACTS_TOO_LONG`, `INSUFFICIENT_ARTICLE_EVIDENCE`); never omit a gas cost, alter a deadline, or round a value. |
| Adding a dependency without recording it | Any new direct dependency changes `Cargo.toml` and `Cargo.lock`, needs a reason in the handoff, and must be justified against design §15 (the only planned direct crates). A dependency added "just in case" is a build-cost and audit-surface increase: the cold release build is already ~37 minutes, dominated by native TLS/SQLite compilation. |

## 7. Dependencies

Direct dependencies are fixed in `Cargo.toml` and pinned in
`Cargo.lock` (design §15). The 14 direct runtime crates and 1 direct
dev crate, with resolved versions from the Lane H audit
(2026-12-07):

| Crate | Resolved | Features | Role |
| --- | --- | --- | --- |
| `reqwest` | 0.13.5 | default off; `blocking`, `json`, `rustls` | Blocking HTTPS for market, provider, Telegram |
| `serde` | 1.0.229 | `derive` | Typed versioned structures, strict parsing |
| `serde_json` | 1.0.157 | — | JSON bodies, plans, settings, audit/export payloads |
| `clap` | 4.6.10 | `derive` | CLI |
| `chrono` | 0.4.45 | `clock`, `std`, `serde` | UTC timestamps, RFC3339, fixed-offset scheduling |
| `rusqlite` | 0.43.0 | `bundled`, `backup` | Embedded SQLite, online backups |
| `dotenvy` | 0.15.7 | — | Explicit-path `.env` reading |
| `tracing` | 0.1.44 | — | Structured events |
| `tracing-subscriber` | 0.3.23 | default off; `std`, `fmt`, `json`, `registry` | JSON log rendering |
| `thiserror` | 2.0.21 | — | Typed stable errors |
| `sha2` | 0.10.9 | — | Hashes, checksums, deterministic jitter |
| `rust_decimal` | 1.43.0 | default off; `std`, `serde` | Exact checked decimal parsing/formatting |
| `ctrlc` | 3.5.4 | `termination` | Shutdown-flag signal hook |
| `getrandom` | 0.3.4 | — | OS randomness for IDs and the review namespace |
| `tempfile` (dev) | 3.27.0 | — | Isolated on-disk databases and crash fixtures |

Rules: use `--locked` in verification/release commands. Do not add an
async runtime, a cron library, an ORM, a provider SDK, a Telegram
SDK, a regex crate, a Unicode parser, a metrics server, or a general
event-sourcing framework unless an implementation test proves it
necessary (design §15). The lockfile holds 248 package/version
records, but only 152 identities appear in the host `cargo tree`
— the rest are other-platform or lock-only entries, not active Linux
build work. Two active duplicate versions exist (`getrandom` 0.3.4 /
0.4.4, `syn` 2.0.119 / 3.0.10); see the perf audit before touching
either. No advisory check has been run (`cargo audit` is not
installed); do not claim zero advisories.
