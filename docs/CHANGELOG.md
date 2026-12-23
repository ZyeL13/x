# Changelog

This file records the implementation and release notes for x-alpha.
It follows Keep a Changelog categories within the build-phase history:
Added, Changed, Fixed, and Known limitations.
The package version is taken from [Cargo.toml](../Cargo.toml).
Phase completion and verification results are taken from [NOTES.md](../NOTES.md).

## Unreleased — two-engines and audit fix rounds (2026-12-19 to 2026-12-23)

- Research + Persona two-engines direction shipped: deterministic Research
  briefs (Reddit, news RSS, manual X trends, observations, market,
  opportunities), Persona candidates with PE-* validation, advisory editorial
  memory, interactive Telegram review card (inline buttons, candidate
  carousel) alongside text commands, 4-hour review expiry, and Inferway
  (Qwen4) as second provider with a persisted local daily token budget.
  Articles parked; legacy short/article code retained for existing drafts.
- Audit HIGH fixes: market/opportunity briefs are exempt from prior-brief
  saturation as recurring sources; Persona opportunity briefs bind
  `opportunity_id` + `opportunity_version_hash` and are re-checked against
  the active catalog at delivery/promote/edit/approve (unbound pre-upgrade
  briefs fail closed); poisoned stored evidence fails only its job/draft
  (`stored_input_invalid`) instead of crash-looping the controller.
- Telegram review UX: copy part carries a mono/code entity for tap-to-copy
  (byte-identical text); bot command menu (`status`/`queue`/`cycle`/
  `cancel`) is asserted by the app at startup across default and
  all-private-chats scopes (none/id/en), with group, administrator, and
  authorized-chat lists deleted in the same languages. Coverage limit:
  language lists outside none/id/en and chat-specific lists for other
  chats cannot be enumerated through the Bot API and may survive; they
  only affect a client resolving exactly that language/chat and grant no
  authority. Menu assertion failure degrades to a recorded stale-menu
  retry (own backoff, poll-first dispatch) and never blocks
  polling/sending.
- Audit fix rounds (W1–W12, then A1–A4/B1–B2 residuals): provider cost
  signals are scanned recursively over the whole wire body — any
  charge-shaped field name, depth, array, or error object — and an
  unscannable body (truncated, duplicate keys, deep nesting) with a
  retained candidate arms the fail-closed billing block instead of
  reading as free; persisted breaker state and billing re-arm records
  require exact production shape with no duplicate keys; invalid
  enabled schedules are disabled and audited on initialize regardless
  of id/kind; research claim anchoring is clause-level with
  token-bounded, negation-aware attribution and shall/would/scheduled/
  tomorrow futures demoted; the 4-hour review gate lives inside the
  shared review-apply path for CLI and Telegram alike; research
  fetching refuses redirects and uses an honest user agent.
- Recorded deviation: PersonaPlan parsing strips a single outer markdown
  fence before strict parsing (live Qwen4 fenced a valid plan on
  2026-12-20); see ARCHITECTURE §7.5. The five-cycle live acceptance
  sample remains open.

## [0.1.0]

Release date: not recorded in the available phase handoffs.

x-alpha prepares Short Post and Article drafts from public market observations
or a manually verified opportunity catalog, validates them, and packages them
for private human review in Telegram. The operator copies approved text into X.
The application records review and self-reported sharing as local state.

### How to read the version

`x-alpha` is the project name used in the architecture and operator guide.
`0.1.0` is the Rust package version declared by the implementation.
For this project it identifies the pre-1.0 implementation checkpoint documented here.
The manifest declares a non-published package with `publish = false`.
These release notes describe the implementation supported by the recorded
handoffs; the version does not certify live integration acceptance.

The application uses Rust for the controller, scheduler, editorial pipelines,
storage adapter, retry decisions, and Telegram integration. SQLite is embedded
through the bundled database dependency. Application orchestration uses blocking
HTTP and standard-library threads and bounded channels.

Editorial format and evidence lane are independent. Short Post and Article each
have their own pipeline, renderer, plan schema, and validator. Market and
Opportunity provide the evidence for those formats. The Phase 6 handoff reports
coverage of all four complete combinations through human approval.

The latest recorded cumulative test result is **200 passed and zero failed**:
194 library tests and six integration tests at the Phase 6 checkpoint.
That suite includes earlier work. The Phase 5 checkpoint reports 171 passed,
with 166 library tests and five integration tests. These checkpoint totals
overlap and must not be added to produce a unique test count.

The Phase 2+3 and Phase 4 handoffs describe their test coverage without giving
numeric totals. Their individual test counts and their individual additions
to the cumulative suite are therefore unknown from the handoffs.
The exact verification record appears below.

Tests exercise deterministic editorial behavior, fake providers, scripted
loopback HTTP, the real local SQLite store, CLI behavior, recovery, and
child-process crash boundaries. They do not establish live Coarena account
eligibility, live Luna output quality, or live Telegram recipient acceptance.
Live readiness requires the actual integration checks and acceptance evidence.
No live dry-run result is recorded in the handoffs available for this changelog.

The architecture is a design specification. Its proposed features do not become
release claims solely because they appear in that document. A phase without
its own handoff remains pending below, including when related files already
exist in the working tree.

### Phase 2+3 — scaffold and provider foundations

Source: [Phase 2 and Phase 3 handoff](../NOTES.md#phase-2-and-phase-3-implementation-notes),
with the public contracts checked against `src/providers/mod.rs`,
`src/providers/coarena.rs`, `src/config.rs`, and `src/clock.rs`.

#### Added

- Added the application scaffold, typed settings, explicit project paths,
  stable operator error codes, and binary/library module wiring.
  The initial database has an explicit scaffold marker.
  The handoff distinguishes that marker from a completed domain schema.
- Added offline `doctor` checks for settings, credential presence, and scaffold
  storage. Live model eligibility, quota, private recipient, and webhook state
  remain unverified at this checkpoint, and `doctor` returns `NOT_READY`.
- Added a shared clock contract with UTC instants and monotonic elapsed time.
  The injected `TestClock` supports independent wall-clock movement for
  deterministic deadline and cache behavior.
- Added the object-safe, blocking `ModelProvider` interface with `identity`,
  `capabilities`, `quota_status`, and `complete` operations.
  Coarena wire types remain inside the adapter.
- Added provider-neutral requests, responses, capability and quota records,
  logical schema identifiers, finish categories, token-usage fields, and
  explicit delivery-certainty classifications.
  Unknown metadata remains unknown in these contracts.
- Added the Coarena adapter for the configured `gpt-6-luna` model.
  Completion requests contain the system and user messages, an explicit output
  allowance, and a non-streaming request body.
  The adapter makes one completion POST or returns a pre-dispatch error.
- Added explicit provider metadata operations and bounded HTTP handling.
  Redirects and transport-level implicit retries are disabled.
  Adapter calls do not sleep while waiting for another metadata slot.
- Added admission checks for model identity, fresh capabilities, quota
  readiness, free eligibility, account credit balance, request spacing,
  context allowance, and bounded prompt/output data.
  The effective output allowance and any reduction are retained.
- Added typed rejection of unusable completion envelopes, including incomplete
  bodies, model substitution, truncated output, missing assistant content,
  reasoning-only content, tool requests, and unsupported finish categories.
  Received response material can remain available for restricted persistence.
- Added redacted diagnostic formatting for private payloads and credentials.
  Routine request/response debug output avoids exposing the private text.
- Added the distinct `InMemoryProvider` and `ScriptedProvider` fakes.
  The handoff records neutral trait-object use with both logical schemas
  and different success/error behavior.

#### Changed

- No dependency-series or feature deviation was recorded for this checkpoint.
  The handoff states that the direct dependencies match architecture section 15
  and that the resolved graph is retained in `Cargo.lock`.
- `run --once` reports missing durable processing components at this stage.
  It does not present the scaffold as a functioning durable controller.
- Daily-quota responses invalidate cached account usage without silently
  starting another metadata request.
  Callers own subsequent metadata scheduling and retry decisions.

#### Fixed

- The handoff does not identify a separate defect-fix list for these phases.
  The provider rejection and cache-invalidation behavior above are recorded
  as implemented contracts, without inventing an earlier failing behavior.

#### Files added or expanded

- Scaffold and configuration file groups include `Cargo.toml`,
  `config/settings.json`, `src/main.rs`, `src/lib.rs`, and `src/config.rs`.
- Shared foundations include `src/clock.rs`, `src/domain/`, and the explicit
  module boundaries for later storage, editorial, scheduling, and Telegram work.
- Provider work is grouped under `src/providers/`, including the neutral
  interface, Coarena adapter, provider fakes, and provider transport fixtures.
- These summaries identify the phase's file responsibilities. They are not
  a claim that every currently populated module was complete at this checkpoint.

#### Verification and handoff boundaries

- Test count: **unknown; no numeric total is stated in this handoff**.
- Coarena fixtures are synthetic contracts and are not observations of a live
  account. Ordinary tests require no provider or Telegram credentials.
- The fake-provider checks establish the abstraction boundary. Complete
  editorial format/lane execution is deferred to the later phases.
- At this handoff, domain storage, evidence/plan contracts, editorial pipelines,
  validators, scheduler execution, controller orchestration, and Telegram
  remain future work. Subsequent sections record their implementation.
- Installation-wide reservations, durable attempt history, failed-candidate
  retention, and enforcement of job/day bounds belong to the later controller.

### Phase 4 — editorial engine

Source: [Phase 4 handoff](../NOTES.md#phase-4-editorial-engine).

#### Added

- Added independent Short Post and Article briefs, prompts, strict plans,
  renderers, validators, and pipeline stage ordering.
  Each format owns admission through its validated-revision decision.
- Added the `ShortPostPipeline.run_market/run_opportunity` and
  `ArticlePipeline.run_market/run_opportunity` entry points.
  The format modules share low-level primitives and persistence contracts.
- Added immutable evidence snapshots with ordered typed hashes and bounded
  retained raw evidence in `src/domain/evidence.rs`.
- Added checked exact decimal values, fact identifiers, deterministic
  references, and a versioned Indonesian whole-clause fact catalog in
  `src/sources/facts.rs`.
  Market observations are injected typed fixtures at this checkpoint.
- Added independent provenance verification that re-renders source segments.
  It rejects altered subjects, units, values, signs, time windows, source
  references, and attribution lists.
- Added complete-file opportunity parsing into `ValidatedCatalog`.
  Unknown or duplicate fields and IDs, incomplete JSON, wrong types, invalid
  labels or URLs, invalid timestamps, supply, and costs reject the whole file.
- Added checks that an opportunity snapshot's version belongs to the validated
  raw file. Explicit unknown deadline and supply values remain unknown.
  Zero supply and stale verification can remain in source history while
  blocking generation.
- Added format-specific validation reports with stable rule IDs, blocking
  severity, field and byte ranges, measured counts, candidate/snapshot/policy
  hashes, and the UTC check time.
  Reports collect every evaluable violation from the parsed plan and rendering.
- Added separate currentness checks for generation, delivery, and human-ready
  decisions. A later stage does not inherit an earlier freshness assertion.
- Added schema reports for unusable provider envelopes and unparseable plans.
  The original response is retained; partial provider text is not salvaged
  into a draft.
- Added bounded editorial repair through `RepairQueued(due)` and
  `resume_repair`. An initial run makes at most one completion call; the
  repair can make the single remaining candidate-producing call when due.
- Added repair admission checks for evidence currentness, active opportunity
  version, job expiry, and budget while retaining the bound evidence/policy.
  Repair due times and provider-error classification come from `retry.rs`.
- Added local deterministic Article outline construction.
  The outline does not require a separate model request.
- Added the `EditorialJournal` effect boundary: acknowledge intent before
  dispatch, retain the raw response before parsing, and record the report
  before committing the revision.
- Added `MemoryJournal` fixtures and injected `ModelBudget` reservations and
  monotonic spacing. A journal failure stops the next workflow effect.
- Added `AutomatedState::Validated` as the automated success state.
  The revision carries the four human assertions in `ReviewChecklist`;
  automated validation does not assert human approval.

#### Changed

- Replaced the format scaffold boundaries with independently composed
  editorial implementations. Shared code provides byte, phrase, numeric,
  provenance, journal, and budget primitives.
- Opportunity validation produces a replacement value only after the complete
  file succeeds. The parser itself never mutates the active catalog.
- Repairs use the same immutable evidence and policy. Transport failures,
  authentication, quota, unavailable models, and invalid sources are not
  repaired by prompting.
- Dependency deviations: **none**. The handoff records no new crate, feature
  change, or design-contract deviation in this phase.

#### Fixed

- Added rejection paths for factual drift, invalid whole-file imports,
  schema failures, and persistence rejection before the next effect.
  The handoff describes these as editorial protections and does not name
  an additional historical defect-fix list.
- Enforced the bounded repair path without hidden transport retries,
  real backoff sleeps, or a third candidate-producing call.

#### Files added or expanded

- The Short Post file group is `src/editorial/short/`: briefs, prompts, plans,
  rendering, validation, pipeline orchestration, and format tests.
- The Article file group is `src/editorial/article/` with its separate
  brief, prompt, plan, renderer, validator, pipeline, and tests.
- Shared editorial work is in `src/editorial/primitives/` and
  `src/editorial/journal.rs`, with cross-pipeline fixtures/tests.
- Evidence and source work is in `src/domain/evidence.rs`,
  `src/sources/facts.rs`, and `src/sources/opportunities.rs`.

#### Verification and handoff boundaries

- Test count: **unknown; no numeric total is stated in this handoff**.
- Recorded coverage includes every SP and AR rule family, strict schemas,
  exact rendering/source maps, decimal precision, URL/emoji/length boundaries,
  phrase and bilingual numeric scanning, import rejection, currentness,
  deduplication, persistence failures, and bounded repair.
- Both original fake providers are reused for equivalent successful and failed
  content through both pipelines and all four content paths.
- New editorial tests use in-memory evidence/providers and `TestClock`.
  Existing provider transport tests continue to use scripted loopback servers.
- Durable installation-wide reservations, day rollover, transport retry
  scheduling, crash recovery, live market evidence, Telegram packaging,
  and controller wiring remain later work at this checkpoint.
- `MemoryJournal` is an offline fixture implementation. The later durable
  adapter must commit a revision/report together with audit and delivery intent.

### Phase 5 — storage, scheduler, controller, and recovery

Source: [Phase 5 handoff](../NOTES.md#phase-5-storage-scheduler-controller-recovery).

#### Added

- Added the durable SQLite store and schema version 2 through two ordered
  transactional migrations. The schema covers evidence/catalog history,
  jobs/attempts, format-specific revisions, validation reports, schedules/slots,
  command inbox, Telegram inbox/outbox, audit, metrics, and restore reconciliation.
- Added SHA-256 migration checksums and `user_version` verification.
  Missing or modified migrations and newer unsupported schemas are rejected.
  Upgrades preserve the scaffold installation identity and take a verified
  pre-migration backup.
- Added startup integrity and foreign-key checks.
  Writer connections verify WAL, `synchronous=FULL`, foreign keys, and a
  five-second busy timeout.
- Added private state permissions: directory mode 0700 and file mode 0600.
  A lock in the canonical state directory excludes overlapping controllers,
  initialization, and restore, including through path aliases.
- Added bounded command-inbox admission with unique request IDs.
  Mutating CLI commands enqueue requests; the controller applies domain effects.
  Read commands use read-only connections.
- Added repository transactions that commit state, audit, metrics, and required
  outbox rows together, using expected-version checks and bounded busy retries.
- Added atomic commit of a passing format revision, report, current-revision
  pointer, completed job, and review-package intent.
  The intent is `blocked_package` until Phase 6 supplies packaging/addressing.
- Added durable request intent before external dispatch and retained candidate
  bytes before parsing or validation. Failed reports and late results remain
  in history. HTTP operations do not run inside database transactions.
- Added online backups with bounded page steps and a five-minute limit,
  integrity verification, SHA-256 receipts, synchronized files, and atomic rename.
- Added daily backup priority in an idle content slot, one catch-up, and one
  retry. Retention keeps seven daily snapshots and one pre-migration snapshot.
- Added offline restore under the process lock, backup verification, incident
  preservation of the previous database/WAL/SHM, review-namespace rotation,
  and a persistent generation pause.
- Added restore-reconciliation records for uncertain post-backup outcomes,
  including entities absent from the restored snapshot.
  Unresolved reconciliation prevents generation resume.
- Added consistent-snapshot audit JSONL export and validated copy/provenance
  export to private synchronized files.
- Added the keyless Binance market adapter with explicitly bounded
  multi-symbol ticker requests and checked exact decimals.
  Missing, duplicate, unexpected, malformed, or inconsistent tickers fail.
- Added validation of required prices, volume, trade count, quote unit, and
  rolling-day timestamps without floating-point conversion.
- Added reuse of a validated identical-symbol response for 60 seconds and
  market GET spacing of at least one minute, including failed attempts.
  Cache hits still require source close time within 15 minutes of the past
  and no more than five minutes ahead.
- Added persisted WIB schedule definitions, weekdays, versions, activation
  times, monotonic cursors, and unique absolute UTC slots.
- Added catch-up of only the latest missed slot per schedule within a
  30-minute cutoff. Queue, undecided-draft, or daily-budget pressure leaves
  one durable `deferred_capacity` slot until admission or cutoff.
  Schedule edits do not replay past slots.
- Added wall-clock checks against monotonic elapsed time.
  Jumps exceeding five minutes and persisted backward-clock anomalies block
  admission and freshness decisions until the operator resumes generation.
- Added durable retry reservations for intent, request spacing, UTC-day
  accounting, and half-open breaker acquisition before external dispatch.
- Added installation-wide limits of eight model POSTs per UTC day,
  three POSTs per job, two candidate-producing responses, one editorial repair,
  and one model request in flight. Failed and outcome-unknown attempts retain
  their reservations.
- Added retry due times that preserve server minimums, request spacing, and
  job expiry while releasing the worker during backoff.
- Added market/provider circuit breakers after three consecutive transient
  failures: five minutes open, one half-open probe, and ten then thirty minutes
  open after failed probes. Authentication and quota are separate blockers.
- Added explicit provider capability/quota preflight work under controller
  coordination. The adapter's metadata calls remain explicit operations.
- Added the controller and bounded content I/O worker with backpressure and
  payload limits. Source, provider, metadata, and backup I/O run in the worker.
  The controller owns domain writes and drains results before more dispatch.
- Added startup recovery for saved candidates, uncertain external outcomes,
  interrupted sends, job deadlines, and opportunity revocation/currentness.
  Worker panic and storage failure stop further external dispatch.
- Added shutdown that stops dispatch, persists the active result, and joins
  the worker. `run --once` processes immediately executable work without
  admitting recurring slots or waiting for future retry deadlines.
- Added real-store operation for `init`, `run`, `draft`, opportunity
  check/import, `queue`, `show`, `metrics`, audit export, validated export,
  backup/restore, generation pause/resume, and schedule list/set/disable.

#### Changed

- Added the `serde` features to **`chrono` and `rust_decimal`** for durable
  recovery payloads. No new dependency crate was added.
- Replaced offline-only journal/controller boundaries with durable
  state transitions, recovery, request reservations, and catalog history.
- Queued mutation admission and completed domain effects are separate states.
  A controller must process the command before its effects are complete.
- `doctor` now verifies settings and real-store checks, while live integration
  readiness remains unverified and returns `NOT_READY` at this handoff.

#### Fixed

- Fixed the CLI review argument-group bug by skipping clap's generated
  all-fields group while keeping the explicit exclusive disposition group.
  A valid `review 1 --revision 1 --ready` can reach its command handler.
- At the Phase 5 checkpoint that valid invocation reaches the intended
  Phase 6 `NOT_IMPLEMENTED` response. Phase 6 subsequently enables the action.
  Current `ReviewArgs` retains `#[group(skip)]` and the explicit
  `disposition` group in `src/app/commands.rs`.

#### Files added or expanded

- Durable storage work is grouped under `src/storage/`: migrations, SQLite
  setup/locking, repository operations, journal adapter, backup, and export.
- Controller work is grouped under `src/app/`: commands, controller,
  recovery, worker coordination, and Phase 5 tests.
- Scheduling and durable retry work are in `src/scheduler.rs` and `src/retry.rs`.
- Live market acquisition is in `src/sources/binance.rs` and its source contracts.
- `Cargo.toml` and `Cargo.lock` are recorded as changing for serialization
  features; the runtime crate set does not grow.

#### Verification and handoff boundaries

- Exact recorded result: **166 library tests and five integration tests,
  171 passed and zero failed**.
- The handoff reports formatting verification, locked all-target Clippy with
  warnings denied, and locked all-target tests passing.
  These are historical verification results reported by the phase.
- The first verification test run hit the daily-backup worker's three-second
  receive timeout. The isolated test and the complete unchanged rerun passed.
  The handoff says no test was weakened or deleted; it does not claim that
  an implementation change fixed this timeout.
- Review, edit, regenerate, explicit resend, retry, and editable export remain
  blocked for Phase 6 at this checkpoint.
- Telegram delivery uncertainty/reconciliation contracts exist, but complete
  package rendering, authorization, and sender/receiver roles are later work.
- Restore reconciliation blocks resume; an operator completion CLI is not
  supplied by this handoff. The current release limitation is listed below.

### Phase 6 — Telegram integration and human review

Source: [Phase 6 handoff](../NOTES.md#phase-6-telegram-integration).

#### Added

- Added the raw blocking Telegram Bot API client for `getMe`, `getChat`,
  `getWebhookInfo`, `getUpdates`, `sendMessage`, and `editMessageText`.
  Production uses the fixed HTTPS Telegram host with bounded reads,
  disabled redirects, and disabled implicit transport retries.
- Added separate Telegram sender and receiver coordination while retaining
  the separate content worker. Domain writes remain controller-owned;
  the controller performs no HTTP.
- Added sender dispatch capacity one, result-channel capacity eight, and a
  separate capacity-one durable acknowledgment channel for the receiver.
  Shutdown drains in-flight results and joins both Telegram roles.
- Added Telegram credential loading independently of provider credentials,
  using the explicit environment-file path and environment precedence.
  Missing or invalid Telegram configuration reports `NOT_READY` while
  local commands, valid drafts, and saved candidates remain processable.
- Added the non-secret `telegram.authorized_user_id` setting with default
  `null`. It must match the configured private recipient.
  Diagnostics redact credential values, token URLs, and bounded error bodies.
- Added complete review cards, ordered copy envelopes, final checklist controls,
  exact payload hashes, copy byte ranges, and audit records in the revision
  transaction. Legacy package intents are rendered during startup.
- Added the 16-hex-character review namespace, draft/revision identity, and
  part index/total on every envelope. Review cards also carry delivery/part
  IDs, evidence times, source scope, and the delivery currentness limit.
- Added package bounds of 3,500 UTF-16 units and 4,096 Unicode scalar values
  per envelope. Splits prefer paragraph, sentence, then whitespace boundaries.
  URL and number tokens are indivisible; an overlong token is a packaging error.
- Added stored full-copy byte ranges whose concatenation exactly reproduces
  the revision copy, despite the separate review headers.
- Added persisted send intent, one global send flight, a persisted one-second
  chat interval, and confirmation of each preceding part before the next send.
- Added strict confirmation requiring a complete `ok=true` response with the
  expected destination/text and valid message identifiers.
  Ambiguous sends, malformed successes, truncated bodies, and service failures
  become uncertain and remain uncertain after restart.
- Added flood-control retry using the larger valid server minimum plus one
  second. Terminal authentication/forbidden errors block the sender separately
  from receiving. Confirmed message IDs and old attempts remain in history.
- Added explicit resend with a duplicate-delivery warning and authorized
  `/found <part-id>` acknowledgment requiring the saved payload and bot identity.
  Destination changes require an explicitly requested new delivery.
- Added status edits against the same message ID, successful treatment of an
  unchanged-message result, and one tracked replacement-status send when the
  old card is uneditable.
- Added transactional deduplicated `(bot_id, update_id)` inbox insertion and
  next-cursor storage before acknowledging a received batch.
  Replayed older batches cannot rewind an active cursor.
- Added idle cursor reset: after at least 24 hours without updates, omit the
  cursor until a nonempty committed batch establishes the next value,
  including a lower randomly selected update ID.
- Added retained cursor state, bounded redacted diagnostics, and clock-driven
  persisted backoff for malformed, incomplete, or failed reads.
  Unauthorized and irrelevant updates are recorded as ignored.
  A configured webhook blocks polling and is never removed automatically.
- Added authorized reply-based `approve`, `reject <reason>`, `edit` with
  replacement text, and `regenerate`. Slash forms also name draft/revision.
  Replies must match a saved bot message and the configured private actor/chat.
- Added namespace and expected-revision checks for review.
  Unknown replies, stale revisions, and old namespaces cannot change a draft.
  Review effects, request idempotency, inbox disposition, audit, metrics, and
  response/status intents commit in the controller transaction.
- Added explicit human approval after complete delivery and a current
  validation/freshness check. Approval asserts the displayed four-item checklist.
  Successful delivery alone leaves human approval unset.
- Added immutable numbered human-edit proposals with actor, parent revision,
  raw text, and a complete report, including failed submissions.
  Human validation reports do not fabricate model attempts or spend quota.
- Added Short Post edit reconstruction from the exact factual frame and
  official URL. Article edits use `#` title, `##` sections, and `## Penutup`,
  recognize byte-exact fact paragraphs, and regenerate references.
- Added format validation at delivery currentness for human edits.
  A clock blocker prevents freshness assertions. Failed edits retain the
  current revision; passing edits reset assertions and create a new package.
- Added cancellation of unsent older parts and supersession status corrections
  while preserving confirmed or in-flight old messages.
  Late results attach to their original revision and cannot approve its replacement.
- Added linked regeneration jobs using the original immutable evidence and
  existing freshness, admission, POST/candidate/repair, and daily budget rules.
  Queuing regeneration itself spends no model attempt.
- Added supersession only after a different valid replacement commits while
  the requested revision is still current and undecided.
  Ready/shared history remains intact; identical delivered copy is deduplicated.
- Added terminal-job retry as a linked replacement that preserves original
  counters and daily reservations. Completed delivery is not regenerated by retry.
- Added migration 3 while preserving the SQL and checksums of migrations 1
  and 2. New state covers diagnostics, destination/send versions, human
  submissions, review idempotency, and read-failure history.
- Added current-revision triggers verifying draft, format, revision, validity,
  and the revision's own passing report. Append-only history and sent-part
  replay protection remain in place.
- Enabled real-store `review`, `edit --text`/`--file`, `regenerate`,
  `delivery <part-id> --resend`, `retry <job-id>`, and `export --editable`.
  Optional edit/regenerate/export revisions resolve before admission and
  remain subject to the controller's expected-revision check.
- Added durable results when a processed request ID is reused.
  Editable export can write a private file or the exact envelope to stdout.
- Added redacted `doctor` reporting of authorized-reviewer setup and stored
  poll/send outcomes. Live reachability stays unverified until a real
  successful poll or send is stored; provider checks remain independently required.

#### Changed

- Mutation commands continue to write only the command inbox.
  Exit 0 means success/admission; invalid input is 2, processed operational
  blockers/failures are 3, and processed revision conflicts are 4.
- Updated earlier tests for schema version 3 and materialized package parts,
  including restore reconciliation and interrupted-send assertions.
- Dependency deviations: **none**. The handoff records unchanged
  `Cargo.toml` and `Cargo.lock` for this phase.
- Recorded polling deviation: long polling defaults to **50 seconds**, with
  a **60-second overall timeout**, replacing the design's **10/20 seconds**.
  The overall timeout is also present in `config/settings.json`.
- Recorded review-header deviation: every copy message, including Short Post,
  has a separated header carrying namespace/revision/part identity.
  Exact copy ranges and editable export preserve the body text.
- Recorded control deviation: review uses the requested plain-text replies
  rather than inline callback buttons. Callback-only API methods are therefore
  not part of this implementation.
- The handoff corrects the review-contract reference: the architecture has no
  section 6.5; the relevant design contracts are in sections 8.4, 9, 10, and 13.

#### Fixed

- Completed the previously blocked review/edit/regenerate/resend/retry and
  editable-export paths against the real store.
- Materialized the legacy `blocked_package` intents left by Phase 5 during
  startup so they can enter the complete Telegram packaging workflow.
- Added the recorded handling for replayed batches, malformed reads, stale
  review replies, late send results, and failed human edits while preserving
  durable uncertainty and revision ownership.
  The handoff does not identify additional named historical lint fixes.

#### Files added or expanded

- The Telegram client/package/delivery file group is
  `src/telegram/client.rs`, `package.rs`, and `deliver.rs`.
- Receiving and review are in `src/telegram/receive.rs` and `review.rs`.
  `edit.rs` reconstructs human input and `runtime.rs` coordinates worker roles.
- Storage migrations/repository/journal, controller commands/recovery, and
  configuration are expanded for durable Telegram and human-review state.
- Telegram tests and CLI integration scenarios cover the real local store,
  scripted Bot API behavior, and process-crash boundaries.

#### Verification and handoff boundaries

- Exact recorded result: **194 library tests and six integration tests,
  200 passed and zero failed**.
- The handoff reports formatting verification, locked all-target Clippy with
  warnings denied, and locked all-target tests passing in isolated build paths.
- Recorded coverage includes all four complete controller/worker content
  paths through human approval and unauthorized, stale, and duplicate reviews.
- Recorded edit coverage includes valid/invalid proposals, Article envelope
  round trips, atomic edit commits, late results, and expiry during a package.
- Recorded delivery coverage includes retry minima, uncertainty, confirmed-part
  resume, explicit reconciliation/resend, and destination changes.
- Recorded receiver coverage includes outages, malformed/truncated responses,
  idle cursor reset, and durable inbox behavior.
- Child processes are actually killed around send, inbox, and review commit
  boundaries. Retry tests advance fake time instead of waiting through backoff.
- Bot API tests use scripted loopback servers. The handoff explicitly leaves
  live Telegram account/recipient acceptance unverified.
- This handoff adds no Phase 7 dashboard, README rewrite, or dry-run sample.
  Those later phase claims require their own recorded handoff.

### Phase 7 — observability — pending — handoff not yet recorded

### Phase 8 — test proof — pending — handoff not yet recorded

### Phase 9 — README and dry-run — pending — handoff not yet recorded

### Adversarial-fix lane — pending — handoff not yet recorded

### Known limitations

These are current boundaries or open items supported by the recorded handoffs,
the operator README, and the explicitly inspected code. Earlier phase-only
limitations are described at their historical checkpoint above.

1. **Publishing to X remains manual.** There is no X posting integration.
   Approval changes the local review state, and `shared` records the operator's
   report. The system cannot verify text or edits published outside it.
   Sources: architecture section 1; README sections 5 and 10.

2. **Live Telegram acceptance is unverified.** The recorded tests use scripted
   loopback Bot API servers. Private-recipient setup, real bot reachability,
   and real recipient delivery/review acceptance require live evidence.
   A stored successful poll/send can improve local readiness reporting but
   does not turn the loopback test record into live acceptance.
   Sources: Phase 6 handoff; README sections 1 and 2.

3. **Live Luna eligibility and output acceptance remain unverified until a
   recorded live dry-run.** Provider metadata fixtures are synthetic.
   Actual metadata shapes, free eligibility, limits, and output quality must
   be checked against the live account. Reduced output allowances need passing
   acceptance samples. Catalog pricing alone does not prove free eligibility.
   Sources: Phase 2+3 handoff; README section 1.

4. **Opportunities require manual verification and import.** The operator
   supplies the authoritative file and explicitly requests generation.
   Import does not discover opportunities, visit URLs, inspect contracts,
   connect wallets, mint, or generate drafts automatically.
   Unknown supply/deadline values stay unknown.
   Sources: Phase 4 handoff; README section 4.

5. **No CLI command completes post-restore reconciliation in the recorded
   implementation.** Restore pauses generation and retains uncertain
   post-backup outcomes. `generation resume` remains blocked while
   `restore_reconciliation` is unresolved. The README directs the integrator
   to inspect state. Telegram `/found` acknowledgment and explicit part resend
   do not establish that a restore-reconciliation completion command exists.
   Sources: Phase 5/6 handoffs; README section 7; current CLI command enum.

6. **The README capacity wording is inconsistent with admission code.**
   README section 3 says **"100 job belum mulai"**. The setting is named
   `unstarted_job_cap`, but `src/storage/repository.rs::capacity()` counts
   unresolved jobs in `queued`, `preparing`, `fetching`, `evidence_ready`,
   `generating`, `candidate_saved`, `validating`, `repair_queued`, `retry_wait`,
   and `blocked`. The bound includes started and blocked work.
   The configured default is 100. This records the documentation inconsistency;
   the README is not changed by this release-note lane.
   Sources: README section 3; `capacity()`; `config/settings.json`.

7. **Market copy is limited to the evidence source's scope.** Binance pair
   observations use USDT and exchange-specific prices/volume at the stored
   observation time. They do not establish USD values, global volume,
   market-wide conclusions, or external news explanations.
   Sources: Phase 4/5 handoffs; README section 10.

8. **Telegram review is for the configured private operator.** Review requires
   the authorized actor/chat, a saved bot message, the current namespace, and
   the expected revision. The configured reviewer starts as `null` and must
   be set before Telegram review can operate.
   Sources: Phase 6 handoff; README section 1; `config/settings.json`.

9. **Scheduling uses fixed WIB.** The implementation validates a fixed
   UTC+07:00 offset labeled WIB. It does not supply named-zone or daylight-saving
   scheduling. Stored instants and local model-day accounting use UTC.
   Sources: Phase 5 handoff; README section 3; `src/config.rs`.

10. **An uncertain delivery can require explicit operator action.** A restart
    preserves uncertainty and confirmed message IDs. An authorized exact-payload
    `/found` reply can acknowledge a visible part; explicit resend may create a
    duplicate. These recovery records do not imply exactly-once external delivery.
    Sources: Phase 6 handoff; README section 6.

### Verification record and test-count interpretation

| Handoff checkpoint | Library tests | Integration tests | Passed | Failed | Scope of the reported number |
| --- | --- | --- | --- | --- | --- |
| Phase 2+3 | Unknown | Unknown | Unknown | Unknown | The handoff describes provider/fake coverage without a count. |
| Phase 4 | Unknown | Unknown | Unknown | Unknown | The handoff describes editorial/source coverage without a count. |
| Phase 5 | 166 | five | 171 | zero | Cumulative suite at that checkpoint. |
| Phase 6 | 194 | six | 200 | zero | Latest recorded cumulative suite, including earlier work. |

The latest supported total across the recorded implementation phases is 200.
There is no handoff basis for adding the Phase 5 and Phase 6 totals, assigning
each existing test to a unique phase, or reporting counts for pending phases.
The handoffs do not give a separate total of newly added tests per phase.

Formatting and Clippy results are recorded only where the handoff explicitly
reports them. These notes do not replace the underlying command output or
establish that the commands were rerun while writing the changelog.
No tests, builds, or live-service calls were run for this documentation lane.

The named CLI argument-group fix has a handoff and a corresponding current
code shape. The available handoffs do **not** record a `collapsible_if` fix or
the type-complexity tuple refactor. Their completion and phase attribution
remain unverified in this release record. They cannot be credited to the
pending adversarial-fix lane without its handoff.

### Numeric cross-check against phase handoffs

Each row is one grouped numeric check. Related values are kept together when
the handoff records them as one contract or one verification result.
Configuration defaults and dependency versions are checked separately below.

| Check | Recorded values retained in this changelog | Handoff source |
| --- | --- | --- |
| H01 | 166 library; five integration; 171 passed; zero failed. | Phase 5 final verification. |
| H02 | 194 library; six integration; 200 passed; zero failed. | Phase 6 final verification. |
| H03 | Schema version 2; two ordered transactional migrations. | Phase 5 storage. |
| H04 | Migration/schema 3; migration 1 and 2 SQL/checksums preserved. | Phase 6 migration. |
| H05 | Five-second SQLite busy timeout. | Phase 5 writer settings. |
| H06 | Directory mode 0700; file mode 0600. | Phase 5 private state. |
| H07 | Five-minute backup limit. | Phase 5 backup. |
| H08 | One daily backup catch-up; one retry. | Phase 5 backup scheduling. |
| H09 | Seven daily snapshots; one pre-migration snapshot. | Phase 5 retention. |
| H10 | 60-second market cache; at least one minute between GET starts. | Phase 5 Binance adapter. |
| H11 | Source close time at most 15 minutes old or five minutes ahead. | Phase 5 Binance freshness. |
| H12 | Latest missed slot only; 30-minute cutoff; one deferred slot. | Phase 5 scheduler. |
| H13 | Clock jumps exceeding five minutes block admission/freshness. | Phase 5 clock handling. |
| H14 | Eight POSTs/day; three/job; two candidates; one repair; one in flight. | Phase 5 durable reservations. |
| H15 | Three transient failures; five-minute open; one probe; ten/thirty-minute reopen. | Phase 5 breakers. |
| H16 | Three-second daily-backup receive timeout in the initial test run. | Phase 5 verification note. |
| H17 | One completion POST or a pre-dispatch error per adapter call. | Phase 2+3 provider boundary. |
| H18 | Two fake providers; both logical schemas; four later content paths. | Phase 2+3 fake-provider boundary. |
| H19 | One initial completion call; one remaining repair call; no third candidate call. | Phase 4 bounded repair. |
| H20 | Four human review assertions. | Phase 4 checklist and Phase 6 approval. |
| H21 | Sender dispatch one; result channels eight; receiver acknowledgment one. | Phase 6 role coordination. |
| H22 | 16 hexadecimal characters in the review namespace. | Phase 6 packaging. |
| H23 | 3,500 UTF-16 units and 4,096 Unicode scalar values per envelope. | Phase 6 package bounds. |
| H24 | One global send flight; one-second persisted chat interval. | Phase 6 sender. |
| H25 | Flood retry uses the larger valid server minimum plus one second. | Phase 6 flood-control handling. |
| H26 | One tracked replacement-status send for an uneditable card. | Phase 6 status edits. |
| H27 | At least 24 hours without updates before cursor omission. | Phase 6 receiver. |
| H28 | Exit codes 0 admission/success, 2 invalid input, 3 blocked/failed, 4 conflict. | Phase 6 CLI. |
| H29 | Polling 50/60 seconds; design comparison 10/20 seconds. | Phase 6 intentional deviations. |
| H30 | All four complete controller/worker content paths through approval. | Phase 6 verification. |

These checks preserve both the values and their conditions. For example,
the market cache does not bypass freshness, the daily cap includes failed
and unknown attempts, and the Telegram package limit applies to envelopes.

### Shipped non-secret defaults

Source: [config/settings.json](../config/settings.json), checked against the
typed validation in `src/config.rs`. Values here are defaults, with their
units preserved; they are not observations of provider or Telegram limits.

| Setting | Default | Release meaning |
| --- | --- | --- |
| Settings schema | 1 | Versioned JSON settings contract; separate from database schema. |
| Provider | `coarena` | Configured provider adapter. |
| Model | `gpt-6-luna` | Selected model identity; no automatic fallback. |
| Provider metadata cache | 900 seconds | Configured freshness interval for provider metadata. |
| Market symbols | `BTCUSDT`, `ETHUSDT`, `SOLUSDT` | Explicit pair list for market evidence. |
| Display/schedule offset | 420 minutes; `WIB` | Fixed UTC+07:00. |
| Market Short Post schedule | 09:00 and 17:00 WIB | Initial recurring market-short slots. |
| Market Article schedule | Saturday 10:00 WIB | Initial weekly article slot. |
| Model request spacing | 6 seconds | Minimum configured spacing; stricter observed limits still apply. |
| Daily model attempt cap | 8 | Completion POST attempts per UTC day, including failed/unknown attempts. |
| Short Post output request | 4096 tokens | Requested allowance; actual metadata ceilings can reduce it. |
| Article output request | 8192 tokens | Requested allowance with the same live-acceptance condition. |
| Input bound | 24576 bytes | UTF-8 prompt/evidence input cap. |
| Undecided draft cap | 20 | Admission pressure from unresolved draft lifecycles. |
| Job-cap setting | 100 | `unstarted_job_cap`; current admission counts unresolved job stages. |
| HTTP connect timeout | 5 seconds | Common configured connection timeout. |
| Metadata timeout | 15 seconds | Overall metadata-call timeout. |
| Completion timeout | 180 seconds | Overall completion timeout. |
| Market timeout | 15 seconds | Overall market-call timeout. |
| Telegram send timeout | 10 seconds | Overall send/edit timeout. |
| Telegram setup timeout | 15 seconds | Overall setup-call timeout. |
| Telegram poll timeout | 60 seconds | Overall HTTP poll timeout; the Phase 6 long poll is 50 seconds. |
| Market response bound | 1048576 bytes | Maximum market response bytes. |
| Completion response bound | 2097152 bytes | Maximum completion response bytes. |
| Telegram updates bound | 2097152 bytes | Maximum updates response bytes. |
| Model content bound | 65536 bytes | Maximum individual assistant-content bytes. |
| Opportunity input path | `inputs/opportunities.json` | Explicit human-maintained catalog input. |
| Opportunity file bound | 131072 bytes | Maximum file bytes. |
| Opportunity catalog bound | 100 entries | Maximum entries accepted by settings. |
| State directory | `state` | Project-relative durable state location. |
| Storage soft bound | 1073741824 bytes | Combined database/WAL pressure threshold basis. |
| Storage pause percentage | 80 | Percentage of the soft bound at which new generation pauses. |
| Authorized Telegram user | `null` | Operator configuration is required for private review. |

Initialization seeds the recurring schedules. The operator README explains
that existing persisted schedules are changed through schedule commands;
editing the JSON alone does not rewrite database schedules.
Admission and local diagnostics remain distinguishable from integration
readiness and completed external delivery.

### Direct dependencies and build contract

Source: [Cargo.toml](../Cargo.toml), compared with
[architecture section 15](ARCHITECTURE.md#15-dependency-choices-and-build-contract).
The versions below are the manifest's declared series/requirements.
They are not a claim about exact resolved patch versions.
The handoffs identify `Cargo.lock` as the resolved dependency record.

Package metadata declares Rust edition **2021**, minimum Rust **1.100.1**,
package name `x-alpha`, and package version **0.1.0**.
Bundled SQLite still requires the native build tools described by the README.

| Direct runtime dependency | Version in Cargo.toml | Declared feature choices | Purpose |
| --- | --- | --- | --- |
| `reqwest` | `0.13` | Defaults off; `blocking`, `json`, `rustls`. | Reusable blocking HTTPS clients for market data, provider, and Telegram with controlled transport behavior. |
| `serde` | `1` | `derive`. | Typed serialization/deserialization for settings, contracts, requests, and durable payloads. |
| `serde_json` | `1` | Default feature selection. | JSON settings, provider/Bot API bodies, strict plans, and persisted/exported records. |
| `clap` | `4` | `derive`. | Typed CLI parsing, help, constraints, and exclusive review actions. |
| `chrono` | `0.4` | `clock`, `std`, `serde`. | UTC/fixed-offset time, scheduling, timestamps, and serializable recovery data. |
| `rusqlite` | `0.43` | `bundled`, `backup`. | Embedded SQLite transactions, schema/state access, and online backup. |
| `dotenvy` | `0.15` | Default feature selection. | Explicit-path environment-file parsing for integration configuration. |
| `tracing` | `0.1` | Default feature selection. | Structured application events and contextual identifiers. |
| `tracing-subscriber` | `0.3` | Defaults off; `std`, `fmt`, `json`, `registry`. | JSON event rendering and subscriber registration. |
| `thiserror` | `2` | Default feature selection. | Typed domain and adapter errors with stable safe display. |
| `sha2` | `0.10` | Default feature selection. | SHA-256 evidence/content/package hashes and backup/export integrity records. |
| `rust_decimal` | `1` | Defaults off; `std`, `serde`. | Checked exact decimal market facts and serializable durable values. |
| `ctrlc` | `3` | `termination`. | Signal-triggered controller shutdown handling. |
| `getrandom` | `0.3` | Default feature selection. | OS randomness for local identifiers and review namespaces. |

| Direct development dependency | Version in Cargo.toml | Purpose |
| --- | --- | --- |
| `tempfile` | `3` | Isolated local files/directories for storage, locking, backup, and crash fixtures. |

The recorded dependency change is confined to Phase 5 enabling `serde` on
`chrono` and `rust_decimal`. Phase 2+3 records no dependency deviation;
Phase 4 records no new crate or feature change; Phase 6 records no manifest
or lockfile change. Pending phases have no dependency-change claim here.

The manifest has no direct async runtime, ORM, cron, provider SDK, Telegram SDK,
metrics server, or template-engine dependency. The architecture's use of
standard-library threads/channels and local storage remains the build model.
Dependencies may contain their own transitive runtime machinery.

### Source and release-evidence record

- [NOTES.md](../NOTES.md) is the source for phase status, handoff-specific
  test totals, dependency deviations, and named fixes.
- [README.md](../README.md) is the source for the current operator workflow,
  manual publication/import boundaries, live-readiness guidance, restore gap,
  and the capacity wording recorded as inconsistent above.
- [ARCHITECTURE.md section 1](ARCHITECTURE.md#1-purpose-and-binding-boundaries)
  defines the application purpose and output/publication boundaries.
- [ARCHITECTURE.md section 15](ARCHITECTURE.md#15-dependency-choices-and-build-contract)
  provides the dependency/build design used for comparison with the manifest.
- [Cargo.toml](../Cargo.toml) is authoritative for package metadata,
  direct dependency requirements, and explicit feature selection.
- [config/settings.json](../config/settings.json) is authoritative for the
  shipped non-secret defaults tabulated above.
- Inspected provider/configuration/clock source supports the scaffold contract;
  `src/app/commands.rs` supports the review group and current CLI inventory;
  `src/storage/repository.rs::capacity()` supports the admission wording note;
  `src/scheduler.rs` supports the fixed-offset persisted schedule description.

No release date, live-service success, unrecorded test count, or pending-phase
feature is inferred from the project name, a proposed architecture path,
or the existence of a related source file.
