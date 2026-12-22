# SPEC.md — x-alpha implementation contract

> **DRAFT — pending zyel's review.** This document is a draft. Nothing in it is approved until zyel says so.

## 0. How to read this doc

- `docs/ARCHITECTURE.md` is the source of truth. It holds the design decisions, the rationale for them, the system boundaries, the data flow, and the trade-offs. This document does not repeat any of that.
- This document is the execution contract: what to build, in what order, against which interfaces, with which dependencies, and how to tell when a phase is done.
- Wherever a design question arises, this doc points at the architecture instead of answering it: `[ARCH §x.y]`. If a paragraph here restates architecture reasoning, that is a defect — cut it and replace it with the reference.
- Every module, dependency, interface, and test count in this doc was verified against the real repository (`/home/hatch/workspace/x`); two-engines update 2026-12-19; fix-round alignment 2026-12-22 (saturation exemption, opportunity brief binding, stored-input containment, PersonaPlan fence deviation, interactive Telegram, M2 divergence — contracts in ARCH §5.3, §7.4–§7.6, §10.5, §13). Anything that could not be verified is marked as such.
- Status words: **done** means implemented and passing its phase verification at the time of writing; **in progress** means another lane owns it now; **open** means not started.

## 1. Module inventory

Rust source files under `src/`, including the two-engines modules. Status is **done** for every file unless noted. One-line responsibility only; design rationale lives in [ARCH §3.2].

### Top level

| File | Responsibility | Status |
| --- | --- | --- |
| `src/main.rs` | CLI entry point and exit codes | done |
| `src/lib.rs` | Application construction for tests | done |
| `src/config.rs` | Explicit config / `.env` loading and bounds | done |
| `src/clock.rs` | UTC / monotonic clock contract and test clock | done |
| `src/retry.rs` | Pure retry policy; callers persist decisions, nothing sleeps | done |
| `src/scheduler.rs` | Fixed WIB instants, durable cursors, one timely catch-up per schedule | done |
| `src/observability.rs` | Structured events, metrics, audit query, health snapshots, draft fate | done (Phase 7) |

### `src/domain/`

| File | Responsibility | Status |
| --- | --- | --- |
| `src/domain/mod.rs` | Module declarations | done |
| `src/domain/ids.rs` | Database IDs and content hashes | done |
| `src/domain/evidence.rs` | Immutable source snapshots and typed fact contracts | done |
| `src/domain/draft.rs` | Shared lifecycle metadata, editorial reports; no generation | done |
| `src/domain/errors.rs` | Stable domain error codes | done |

### `src/app/`

| File | Responsibility | Status |
| --- | --- | --- |
| `src/app/mod.rs` | Module declarations | done |
| `src/app/commands.rs` | CLI definition and command admission / idempotent handling | done; `generation reconcile` added by Lane K (D10, in progress) |
| `src/app/controller.rs` | One domain writer, deterministic editorial stages, bounded I/O dispatch | done |
| `src/app/recovery.rs` | Startup preserves unknown external outcomes, resumes saved deterministic work | done |
| `src/app/workers.rs` | Bounded blocking workers; only the controller owns live domain writes | done |
| `src/app/phase5_tests.rs` | Phase 5 controller / recovery / worker tests | done |
| `src/app/two_engines.rs` | Cycle/persona wiring helpers (context, briefs, delivered hashes, shared persona drafts) | done |
| `src/app/analytics.rs` | Read-only editorial analytics (M5); never invents engagement | done |
| `src/app/two_engines_tests.rs` | Two-engines integration tests (scripted provider, loopback RSS) | done |

### `src/sources/`

| File | Responsibility | Status |
| --- | --- | --- |
| `src/sources/mod.rs` | Module declarations | done |
| `src/sources/market.rs` | Validated observations and the single-operation blocking market-source contract | done |
| `src/sources/binance.rs` | Keyless, bounded, one-attempt Binance public market acquisition | done |
| `src/sources/facts.rs` | Checked decimals and the versioned whole-clause factual catalog | done |
| `src/sources/opportunities.rs` | Complete-file validation; callers replace an active catalog only after `Ok` | done |
| `src/sources/evidence_tests.rs` | Source snapshot tests | done |
| `src/sources/opportunity_tests.rs` | Opportunity import tests | done |

### `src/providers/`

| File | Responsibility | Status |
| --- | --- | --- |
| `src/providers/mod.rs` | `ModelProvider` contract and neutral DTOs | done |
| `src/providers/coarena.rs` | Coarena chat-completions adapter; single attempts, callers own retries | done |
| `src/providers/tests.rs` | Provider tests, incl. `InMemoryProvider` / `ScriptedProvider` fakes | done |
| `src/providers/coarena/tests.rs` | Coarena adapter tests | done |
| `src/providers/inferway.rs` | Inferway adapter; local daily token budget, never-spend guard | done |
| `src/providers/inferway/tests.rs` | Inferway adapter tests | done |

### `src/research/`

| File | Responsibility | Status |
| --- | --- | --- |
| `src/research/mod.rs` | Research Engine declarations and re-exports | done |
| `src/research/brief.rs` | `ResearchBrief`, categories, source kinds, radar entries; opportunity briefs bind `opportunity_id` + `opportunity_version_hash` (required for opportunity, forbidden otherwise) | done |
| `src/research/cycle.rs` | `run_cycle`, `default_adapters`, cycle outcome | done |
| `src/research/verify.rs` | Verification gates and rejection reason codes | done |
| `src/research/classify.rs` | Fact/speculation split, saturation (market/opportunity exempt from prior-brief check, ARCH §7.4), brief construction incl. opportunity binding | done |
| `src/research/sources.rs` | `ResearchConfig`, source candidate/adapter contracts, bounded fetch | done |
| `src/research/sources/reddit.rs` | Reddit public JSON adapter | done |
| `src/research/sources/news.rs` | News RSS adapter | done |
| `src/research/sources/x.rs` | Manual X trends intake; strict trends validation; no X client | done |
| `src/research/sources/observations.rs` | Human observations intake; strict validation | done |
| `src/research/tests.rs` | Research suite (loopback HTTP, no live network) | done |

### `src/editorial/`

| File | Responsibility | Status |
| --- | --- | --- |
| `src/editorial/mod.rs` | Module declarations | done |
| `src/editorial/journal.rs` | Persistence boundary for editorial records (`EditorialJournal`, `ModelBudget`, `MemoryJournal`) | done |
| `src/editorial/fixtures.rs` | Scripted source and plan fixtures; no source or provider I/O | done |
| `src/editorial/pipeline_tests.rs` | Pipeline tests | done |
| `src/editorial/primitives/mod.rs` | Module declarations | done |
| `src/editorial/primitives/policy.rs` | Phrase / number-word scanners return byte ranges; validators own acceptance | done |
| `src/editorial/primitives/provenance.rs` | Byte-exact source-map checks, independent of either acceptance policy | done |
| `src/editorial/primitives/text.rs` | Conservative copy alphabet and byte-aware text operations, not a full X parser | done |
| `src/editorial/primitives/tests.rs` | Primitives tests | done |
| `src/editorial/short/mod.rs` | Module declarations | done |
| `src/editorial/short/brief.rs` | `ShortBrief` construction | done |
| `src/editorial/short/prompt.rs` | Versioned short instructions | done |
| `src/editorial/short/plan.rs` | Strict `ShortPlan` parsing | done |
| `src/editorial/short/render.rs` | Short fact frames and copy text | done |
| `src/editorial/short/validate.rs` | `ShortPostValidator` | done |
| `src/editorial/short/pipeline.rs` | Short-only stage ordering and bounded repair | done |
| `src/editorial/short/tests.rs` | Short pipeline / validator tests | done |
| `src/editorial/article/mod.rs` | Module declarations | done |
| `src/editorial/article/brief.rs` | `ArticleBrief` construction and deterministic outline | done |
| `src/editorial/article/prompt.rs` | Versioned article instructions | done |
| `src/editorial/article/plan.rs` | Strict `ArticlePlan` parsing | done |
| `src/editorial/article/render.rs` | Article fact blocks and references | done |
| `src/editorial/article/validate.rs` | `ArticleValidator` | done |
| `src/editorial/article/pipeline.rs` | Article-only stage ordering and bounded repair | done |
| `src/editorial/article/tests.rs` | Article pipeline / validator tests | done |
| `src/editorial/persona/mod.rs` | Persona evaluation, re-rank, verdict correction | done |
| `src/editorial/persona/prompt.rs` | Persona prompt builder (24 KiB bound, memory summary) | done |
| `src/editorial/persona/plan.rs` | Strict `PersonaPlan` parsing (5–8 candidates + verdict) with the single outer-fence strip deviation (ARCH §7.5) | done |
| `src/editorial/persona/render.rs` | Candidate rendering (English market frames, commentary, URL) | done |
| `src/editorial/persona/validate.rs` | `PersonaValidator` PE-* rules, advisory warnings | done |
| `src/editorial/persona/verdict.rs` | Verdict checks | done |
| `src/editorial/persona/tests.rs` | Persona golden-brief suite | done |
| `src/editorial/memory.rs` | Editorial memory: shared copies, similarity, advisory warnings | done |
| `src/editorial/memory_tests.rs` | Memory suite | done |

### `src/storage/`

| File | Responsibility | Status |
| --- | --- | --- |
| `src/storage/mod.rs` | Repository operations and transaction boundary | done |
| `src/storage/sqlite.rs` | SQLite adapter and prepared statements | done; d01 regression test inside, owned by Lane O (see §4.8) |
| `src/storage/repository.rs` | Repository operations (commands, jobs, revisions, outbox) | done |
| `src/storage/migrations.rs` | Ordered transactional migrations; SQL bytes are part of the on-disk contract | done |
| `src/storage/backup.rs` | Verified SQLite online copies; replacement offline under the process lock | done |
| `src/storage/export.rs` | Private exports from a single consistent read transaction | done |
| `src/storage/journal.rs` | Durable implementation of the Phase 4 editorial checkpoint contract | done |
| `src/storage/tests.rs` | Storage tests | done |
| `src/storage/schema/001.sql` | Migration 1 (schema, service state, core tables) | done |
| `src/storage/schema/002.sql` | Migration 2 (Phase 5 tables) | done |
| `src/storage/schema/003.sql` | Migration 3 (Phase 6 Telegram fields) | done |
| `src/storage/schema/004.sql` | Migration 4 (provider token usage) — schema version 4 is current; two-engines adds no migration and no new tables | done |

### `src/telegram/`

| File | Responsibility | Status |
| --- | --- | --- |
| `src/telegram/mod.rs` | Module declarations | done |
| `src/telegram/client.rs` | Bounded blocking Bot API calls | done |
| `src/telegram/package.rs` | Review cards and copy-part boundaries | done |
| `src/telegram/deliver.rs` | Persisted send attempts and reconciliation | done |
| `src/telegram/receive.rs` | `getUpdates` handshake and authentication | done |
| `src/telegram/review.rs` | Human commands and revision checks | done |
| `src/telegram/edit.rs` | Reconstructing human input (short / article / editable export) | done |
| `src/telegram/runtime.rs` | Controller-owned worker coordination | done |
| `src/telegram/interactive.rs` | Inline-button review card: callback auth, candidate carousel, pending reject/edit prompts | done |
| `src/telegram/interactive_tests.rs` | Interactive callback/prompts tests | done |
| `src/telegram/tests.rs` | Telegram tests | done |

Test targets outside `src/` (for the acceptance counts in §4): `tests/integration/mod.rs` + `tests/integration/telegram_cli.rs`, `tests/phase8.rs`, `tests/failure_sim.rs`, `tests/medium_fixes.rs`.

## 2. Approved dependencies

Exact resolved versions from `Cargo.lock`. No other direct dependency may be added without approval. See [ARCH §15] for the dependency contract; the table below is the contract, not the reasoning.

| Crate | Resolved version | Features (from `Cargo.toml`) | Used for |
| --- | --- | --- | --- |
| `reqwest` | 0.13.5 | default-features off; `blocking`, `json`, `rustls` | Blocking HTTPS for Binance, Coarena, Inferway, Telegram, research feeds |
| `serde` | 1.0.229 | `derive` | Typed versioned structures, strict parsing |
| `serde_json` | 1.0.157 | — | JSON API bodies, strict plan parsing, settings / opportunity input, audit / export payloads |
| `clap` | 4.6.10 | `derive` | Typed CLI |
| `chrono` | 0.4.45 | `clock`, `std`, `serde` | UTC timestamps, RFC3339, fixed-offset scheduling, HTTP-date parsing |
| `rusqlite` | 0.43.0 | `bundled`, `backup` | Embedded transactional state / audit / inbox / outbox; online backups |
| `dotenvy` | 0.15.7 | — | Read a specified `.env` file without ancestor searching |
| `tracing` | 0.1.44 | — | Structured application events |
| `tracing-subscriber` | 0.3.23 | default-features off; `std`, `fmt`, `json`, `registry` | JSON log rendering |
| `thiserror` | 2.0.21 | — | Typed stable domain / adapter errors |
| `sha2` | 0.10.9 | — | Evidence / prompt / content / package hashes, export checksums, deterministic jitter, destination fingerprints |
| `rust_decimal` | 1.43.0 | default-features off; `std`, `serde` | Exact checked market-number parsing / formatting |
| `ctrlc` | 3.5.4 | `termination` | Signal hook setting the controller shutdown flag |
| `getrandom` | 0.3.4 | — | OS randomness for installation / run identifiers and the review namespace |

Dev dependency:

| Crate | Resolved version | Used for |
| --- | --- | --- |
| `tempfile` | 3.27.0 | Isolated on-disk databases, lock files, backups, process-crash fixtures |

Notes:

- `getrandom` also appears transitively as 0.2.17 and 0.4.4 in `Cargo.lock` (other crates' dependencies, not direct). Those are not approved direct dependencies.
- Package: `x-alpha` 0.1.0, edition 2021, `rust-version = "1.100.1"`, `publish = false`. Toolchain Rust 1.100.1; cargo is at `$HOME/.cargo/bin/cargo` (not on default PATH). Always use `--locked`.
- Recorded deviations: `chrono` and `rust_decimal` gained their `serde` features in Phase 5; no new crate was added. See [ARCH §15].

## 3. Interfaces

Precise code locations only. Full contracts live in [ARCH §6], [ARCH §7], [ARCH §8], [ARCH §10], [ARCH §13]; this section pins them to the code. Line numbers were verified against the tree at 2026-12-07 ~22:05 WIB; other lanes are editing concurrently, so re-check a line number against the file before relying on it.

### 3.1 `ModelProvider` trait — `src/providers/mod.rs:10`

```rust
fn identity(&self) -> ProviderIdentity;                                              // :11
fn capabilities(&mut self, selected_model: &str)
    -> Result<ProviderCapabilities, ProviderError>;                                    // :12-13
fn quota_status(&mut self) -> Result<QuotaStatus, ProviderError>;                     // :14
fn complete(&mut self, request: &CompletionRequest)
    -> Result<CompletionResponse, ProviderError>;                                      // :15-19
```

Supporting types in `src/providers/mod.rs`: `ProviderIdentity` :22, `Support` :28, `ProviderCapabilities` :35 (`structured_output` :40), `FreeEligibility` :44, `QuotaStatus` :51 (`unknown()` :69, `generation_ready()` :86), `PrivateBytes` :109, `CompletionRequest` :125, `LogicalSchema` :144, `FinishCategory` :150, `TokenUsage` :159, `ResponseMetadata` :167, `BodyCapture` :187, `CompletionResponse` :195, `ProviderCategory` :221, `DeliveryCertainty` :235, `ProviderCode` :242, `ProviderError` :303.

`CompletionRequest` fields (:125): `attempt_id`, `selected_model`, `system_instruction`, `user_evidence`, `expected_schema` (`LogicalSchema`, name + version), `max_output_tokens: u32`, `deadline: DateTime<Utc>`. See [ARCH §6.1] for semantics and [ARCH §6.2] for the Coarena wire contract (model `gpt-6-luna`, base `https://coarena.ai/api/v1`). Inferway is the second adapter (`src/providers/inferway.rs`, Qwen4) with a persisted local daily token budget; Persona is the only `complete()` caller.

### 3.2 Plan schemas

**`PersonaPlan`** — `src/editorial/persona/plan.rs` (`#[serde(deny_unknown_fields)]`): `schema_version` 1; `cycle_id`; `candidates` 5–8 (`candidate_id`, `brief_id`, `category` A–D, `factual_frame_id` or null, `commentary` 1–2 sentences, `emoji`, `angle_explanation`, `scores` relevance/originality/personality/entertainment/context 1–10, `metaphor`, `writing_pattern`); `verdict` (`best_candidate_id`, `reason`, `rejected` covering every other candidate). The whole plan is stored in the revision `plan_json`; alternates are promotable. Human edits store a `{"human_edit": true, "candidate": ...}` wrapper. Parse deviation: one outer markdown fence (empty or `json` tag) is stripped before the strict parse because live Qwen4 fenced a complete valid plan on 2026-12-20; everything else fenced/prose-wrapped still fails, Short/Article still reject fences, and fenced plans count separately in acceptance pass rates — full record in [ARCH §7.5].

**`ShortPlan`** — `src/editorial/short/plan.rs:31` (`#[serde(deny_unknown_fields)]`):

- `schema_version: u32` — must be 1.
- `factual_frame_id: String` — nonempty, ≤128 bytes, must be a known frame ID.
- `commentary: Vec<String>` — 0–2 items, each ≤512 bytes.
- `emoji: Option<ShortEmoji>` — `Thinking` / `Eyes` / `Note` / `Search` / `Seedling` / `Smile`, mapped to 🤔 / 👀 / 📝 / 🔎 / 🌱 / 🙂 by `ShortEmoji::scalar()` (:14).
- `ShortPlan::parse()` :39 (64 KiB cap, strict JSON); `schema_errors()` :52.

**`ArticlePlan`** — `src/editorial/article/plan.rs:14` (`#[serde(deny_unknown_fields)]`); `ArticleSection` :7:

- `schema_version: u32` — must be 1.
- `title: String` — nonempty, ≤200 bytes, single paragraph.
- `lead: String` — nonempty, ≤2 KiB, single paragraph.
- `sections: Vec<ArticleSection>` — 2–4 sections; each `heading` nonempty ≤160 bytes, `paragraphs` 1–3 items each ≤2 KiB, `fact_block_ids` 0–3 distinct known IDs ≤128 bytes each.
- `closing: String` — nonempty, ≤2 KiB, single paragraph.
- `ArticlePlan::parse()` :22 (64 KiB cap, strict JSON); `schema_errors()` :35.

Plan envelopes and field rules: [ARCH §7.1]. Pipeline entry points: `ShortPostPipeline::run_market` `src/editorial/short/pipeline.rs:109`, `run_opportunity` :119, `resume_repair` :206; `ArticlePipeline::run_market` `src/editorial/article/pipeline.rs:109`, `run_opportunity` :118, `resume_repair` :201. See [ARCH §7.2] / [ARCH §7.3]. **M2 divergence:** those entry points and `SqliteJournal` have no production caller (pipeline tests + `examples/dry_run.rs` only); the shipped controller re-implements admission/budget/repair/commit, inlines research/persona evaluation, and calls only `evaluate_saved` for legacy candidates. Pipeline tests are contract evidence, not shipped-flow evidence — shipped paths are covered by `two_engines_tests.rs`, `phase5_tests.rs`, `interactive_tests.rs`, and the failure-sim/phase8/medium-fixes targets. Full note: [ARCH §7.6].

### 3.3 Validators and rule IDs

- `ShortPostValidator` — `src/editorial/short/validate.rs:17`; `validate()` :42. Rule IDs, all present in code: `SP-SCHEMA`, `SP-CHARSET`, `SP-LENGTH`, `SP-SENTENCES`, `SP-VOICE`, `SP-EMOJI`, `SP-FACTS`, `SP-NUMBERS`, `SP-LINKS`, `SP-CURRENT`, `SP-DUPLICATE`.
- `ArticleValidator` — `src/editorial/article/validate.rs:18`; `validate()` :43. Rule IDs, all present in code: `AR-SCHEMA`, `AR-STRUCTURE`, `AR-VOICE`, `AR-CHARSET`, `AR-EMOJI`, `AR-COVERAGE`, `AR-PROVENANCE`, `AR-NUMBERS`, `AR-REFERENCES`, `AR-CURRENT`, `AR-REPETITION`, `AR-DUPLICATE`.
- `PersonaValidator` — `src/editorial/persona/validate.rs`. Rule IDs: `PE-SCHEMA`, `PE-CHARSET`, `PE-LENGTH`, `PE-SENTENCES`, `PE-VOICE` (phrase-v2), `PE-FACTS`, `PE-NUMBERS`, `PE-LINKS`, `PE-CURRENT`, `PE-DUPLICATE`, `PE-CATEGORY`, `PE-CONTEXT`, `PE-ORIGINALITY`, `PE-VERDICT`. Advisory repetition warnings are non-blocking report `warnings`.
- `ValidationReport` — `src/domain/draft.rs:19` (now with non-blocking `warnings`); `AutomatedState` :95; `ReviewChecklist` :104 (the four human assertions).
- Exact checks per rule: [ARCH §8.2] (short), [ARCH §8.3] (article), [ARCH §8.1] (text policy), [ARCH §8.4] (phrase policy and the human semantic gate).

### 3.4 Storage / repository

`src/storage/repository.rs`: `Command` enum :21, `enqueue` :53, `utc` :99, `load_snapshot` :206, `Job` :295, `process_commands` :313, `job()` :403, `due_jobs` :410, `transition` :413, `bind_evidence` :425, `received` :436, `save_candidate` :445, `save_failed_report` :478, `commit_revision` :489.

`src/storage/sqlite.rs`: `StoreError` :13, `StateLock::acquire` :84, `verify_settings` :159, `integrity` :179, `Store` :225, `Store::open` :235, `read` :269, `initialize` :384, `inspect` :389.

Schema: migrations 1–4 in `src/storage/schema/001.sql`–`004.sql`; schema version 4 is current. Two-engines reuses existing tables: briefs in `audit_events`, cycle state in `jobs.context_json` under `format='short'`/`lane='market'`, shared URL in `review_actions.result.url`. Stored-input containment: `StoreError::is_stored_input()` (`Schema|Input|Payload`) fails/expires only the affected job/draft with `stored_input_invalid`; systemic errors propagate. Transaction and lifecycle rules: [ARCH §10.1]–[ARCH §10.6].

### 3.5 Telegram package / review protocol

- `package::build` — `src/telegram/package.rs:88`; `split_copy` :29 (envelope ≤3,500 UTF-16 units; Telegram cap 4,096); `header` :23; `bounded` :16.
- Review processing: `process_telegram` — `src/telegram/review.rs:482`.
- Client: `TelegramClient::setup` `src/telegram/client.rs:276`, `send` :315, `edit` :318, `poll` :373.
- Sender: `deliver::reserve_send` `src/telegram/deliver.rs:329`, `finish_send` :387; state query `deliver::state` :47.
- Receiver: `receive::telegram_batch` `src/telegram/receive.rs:112`, `telegram_cursor` :143.
- Edit reconstruction: `edit::short` `src/telegram/edit.rs:34`, `edit::article` :107, `edit::editable` :229.
- Runtime: `runtime::start` `src/telegram/runtime.rs:22`, `drain` :62.
- Review is interactive Telegram plus plain-text replies over one state machine: inline buttons (Approve/Reject/Edit/Regenerate, candidate carousel with Promote on alternates, pending reject/edit prompts) in `src/telegram/interactive.rs`, and text replies `approve`, `reject <reason>`, `edit` + replacement text, `regenerate`, `promote <candidate-id>`, `shared [RFC3339] [https-url]` (slash forms name draft + revision). Persona review cards carry radar, verdict, category/scores/alternates, and warning lines via package extra lines. A delivered draft is approvable for 4 hours from delivery completion (`REVIEW_WINDOW_MS`); opportunity revocation/version change and deadline/verification expiry stay hard inside that window, including on the Persona path via the brief binding. Review namespace: 8-byte random, rendered as 16 hex characters; old namespaces are rejected. Contract: [ARCH §13].
- Delivery / review rules: [ARCH §13.1]–[ARCH §13.3]. Human adjustment and revision semantics: [ARCH §9].

### 3.6 CLI commands — `src/app/commands.rs`

`Cli` :19, `Command` enum :33, `ReviewArgs` :136 (disposition group), `GenerationCommand` :163, `ScheduleCommand` :183. `execute()` :217.

| Command | Effect (contract in [ARCH §4]) |
| --- | --- |
| `init` | Create private local state, schema, installation / review namespace, non-secret settings skeleton |
| `doctor` | Inspect settings and integration readiness; no generation |
| `run [--once]` | Run the durable controller; `--once` processes queued / due work only |
| `research cycle` | Enqueue one research cycle (briefs → Persona candidates → review) |
| `research show <cycle-id>` | Radar, briefs, rejections, source errors from audit |
| `research import --file <path>` | Strictly validate and atomically install the trends intake |
| `research observe --text <text> [--observed-at <RFC3339>]` | Append a human-attested observation |
| `analytics` | Read-only editorial analytics; engagement never estimated |
| `promote <draft-id> <candidate-id> [--revision <n>]` | Promote a PersonaPlan alternate after its own validation |
| `draft --format short\|article ...` | Retired: short superseded by `research cycle`; article parked (clear error) |
| `opportunities check --file <path>` | Validate the complete file without changing the active catalog |
| `opportunities import --file <path>` | Enqueue an authoritative atomic catalog replacement |
| `queue` / `show <draft-id>` | Show current state, due times, copy, sources, revision, blockers; Persona topic/category/scores/alternates/warnings |
| `edit <draft-id> [--revision <n>] --file <path> \| --text <text>` | Submit a human replacement revision with expected-version check |
| `regenerate <draft-id> [--revision <n>]` | Create a linked new generation job |
| `review <draft-id> --revision <n> --ready \| --reject [--reason] \| --shared [--shared-at] [--url <https-url>] \| --edit <text> \| --regenerate` | Record a human review action (exactly one disposition); shared URL stored in result |
| `delivery <part-id> --resend` | Explicitly requeue an uncertain part |
| `retry <job-id>` | Create a linked replacement job for a terminal failure |
| `metrics` | Print basic metrics in Prometheus text format |
| `audit export --file <path>` | Export ordered audit JSONL from a consistent snapshot |
| `export <draft-id> [--revision <n>] [--file <path>] [--editable] [--provenance-file <path>]` | Export exact copy text and optionally provenance JSON |
| `backup` / `restore --file <path>` | Create a consistent backup / offline explicit restore |
| `generation pause \| resume \| reconcile [--confirm-sent <id> \| --confirm-unsent <id> \| --requeue <id> \| --discard <id>]` | Pause / resume generation; `reconcile` lists and resolves restore items (Lane K, D10) |
| `schedule list \| set <id> --kind legacy\|research_cycle ... \| disable <id>` | Inspect or version schedules (fixed WIB offset 420 minutes); research_cycle requires short/market |

Exit codes: 0 success / admitted, 2 invalid input / configuration, 3 operationally blocked / failed, 4 version conflict. Global flags: `--project-dir` (default `.`), `--settings` (default `config/settings.json`), `--env-file`, `--request-id`.

Settings: `schedule.research_cycle` (default daily 09:00 WIB) replaces `market_short`/`market_article` for seeding; legacy fields still parse. `research.*` (freshness hours, briefs bounds, saturation days, Reddit subs, news feeds, intake files) and `persona.*` (candidates 5–8, context gate, similarity threshold, memory posts/enabled) are serde-defaulted and bounded-validated, so old settings files parse. Fresh databases seed only `research-cycle`; existing databases need the README schedule migration.

### 3.7 Observability — `src/observability.rs`

`init_json` :15, `fingerprint` :30, `ContentCounts` :42, `DailyPostUsage` :55 (`remaining` :62), `QueueDepths` :68, `RetryCounts` :84, `MetricTotal` :95, `MetricsSnapshot` :102 (`read` :113), `AuditEvent` :203, `AuditQuery` :253, `AuditSnapshot` :261 (`execute` :267), `DraftFate` :351 (`read` :361), `ServiceHealth` :393, `BreakerHealth` :405, `PersistentBlocker` :417, `WorkerActivity` :429, `HealthSnapshot` :439 (`read` :454). Observability rules: [ARCH §14].

### 3.8 Scheduler / retry

- `scheduler.rs`: `ScheduleDefinition` :17 (`validate` :29), `ClockWatch` :67 (`observe` :71), `initialize_schedules` :84, `tick_schedules` :139. Scheduler rules: [ARCH §11].
- `retry.rs`: `Failure` :42, `classify` :94, `RetryContext` :166, `decide` :190, `next_daily_reset` :299, `parse_retry_after` :320, `CircuitBreaker` :355 (`try_acquire` :370, `transient_failure` :381, `success` :399), `Services` :416 (`reserve_operation` :451, `service_outcome` :539). Retry / bounds rules: [ARCH §12].
- Market source: `MarketObservation` / `MarketFields` `src/sources/market.rs:16–28`; `binance::decode` `src/sources/binance.rs:39`, `binance::fresh` :92. Evidence rules: [ARCH §5].
- Editorial journal boundary: `EditorialJournal` trait `src/editorial/journal.rs:209`; `MemoryJournal` :214; `ModelBudget` :32; `prompt_hash` :232.

## 4. Acceptance criteria

Verification commands for every phase (cargo at `$HOME/.cargo/bin/cargo`):

```sh
$HOME/.cargo/bin/cargo fmt -- --check
$HOME/.cargo/bin/cargo clippy --locked --all-targets -- -D warnings
$HOME/.cargo/bin/cargo test --locked --all-targets
```

Never run repo-wide `cargo fmt` while other lanes are writing concurrently; format only owned files. Test counts below are the counts recorded in `NOTES.md` phase handoffs, cross-checked by grep where noted. A phase is done only when all three commands pass and its gate below holds.

### 4.1 Phase 2–3 — scaffold and provider foundations (done)

- Gate: 44 tests passing. `doctor` reports live model / free eligibility / quota / Telegram recipient / webhook state as unverified and returns `NOT_READY`; `run --once` reports the missing durable components. Coarena fixtures are synthetic contracts, not live-account observations. See `NOTES.md` ("Phase 2 and Phase 3 implementation notes").

### 4.2 Phase 4 — editorial engine (done)

- Gate: 138 tests passing. Both pipelines (`ShortPostPipeline`, `ArticlePipeline`) cover all four format/lane paths against both fake providers with unchanged editorial modules. Every SP and AR rule family is exercised; strict schemas reject extra / duplicate / trailing data; one bounded repair only; no third candidate-producing call. See `NOTES.md` ("Phase 4 editorial engine").

### 4.3 Phase 5 — storage, scheduler, controller, recovery (done)

- Gate: 171 tests passing (166 library + 5 integration). Schema version 2 at this phase; migrations checksummed and transactional; WAL + `synchronous=FULL` + foreign keys verified; state directory 0700, files 0600; one controller via process lock; command-inbox idempotency; backup / restore with verified receipts; breakers and retry reservations persisted. See `NOTES.md` ("Phase 5 storage, scheduler, controller, recovery").

### 4.4 Phase 6 — Telegram integration (done)

- Gate: 200 tests passing (194 library + 6 integration). Schema version 3. All four content paths run through human approval against loopback Bot API servers; unauthorized / stale / duplicate reviews rejected; edits and regeneration preserve revision semantics; uncertain sends are never auto-replayed; `/found` reconciliation works. Deviations recorded at the time: long polling 50 s / 60 s; every copy message carries a separated review header; review was plain-text only. Superseded since: inline callback buttons shipped (`src/telegram/interactive.rs`) alongside text commands, and ARCH §13.2 now states the shipped polling timeouts. See `NOTES.md` ("Phase 6 Telegram integration").

### 4.5 Phase 7 — observability (done)

- Gate: 9 observability tests passing (`src/observability.rs`, verified by grep). Metrics, audit query, health snapshots, and draft fate are read-side only over the existing store API — no new tables, no schema changes, no writes except through existing repository methods in tests. Rules: [ARCH §14].

### 4.6 Phase 8 — test proof (done)

- Gate: `tests/phase8.rs` contains 22 `#[test]` functions (verified by grep). The file's own header states it adds comparisons of approved bytes and persisted evidence and follows failures through restart, on-disk stores, loopback HTTP, and a fake clock. **Unverifiable item:** the brief for this lane stated "+29 tests"; the file contains 22. Do not cite 29 unless a full `cargo test` run proves a larger Phase 8 total. No production code was changed by Phase 8; any exposed production bug was to be marked `#[ignore]` with a comment, not fixed.

### 4.7 Phase 9 — operator README (done)

- Gate: `README.md` (245 lines) rewritten for a reader who knows no Rust, covering the workflow in [ARCH §18]: install, Coarena free key + Luna, Telegram bot + private chat ID, `.env` with placeholders only, Short Post vs Article, Market vs Opportunity, opportunity-file example (fictional), default WIB schedule, Telegram review walkthrough, recovery examples, `doctor` / `metrics` / audit export / backup, verification commands, and known v1 limits.

### 4.8 Cross-phase gates (still open, not yet demonstrated)

These are required by [ARCH §16.3] and have not been met yet. Do not report them as done.

1. **Acceptance sample (two-engines):** 5 research cycles over ≥5 days, 3–6 briefs and 5–8 candidates per cycle; zero unverified briefs reach Persona; ≥90% first-attempt PE pass and ≥95% within repair; every delivered candidate passes; memory retrieval every cycle, warnings advisory-only; human review finds no provenance violations, fabricated trends, or accepted generic voice; budgets respected. The scripted dry run (`examples/two-engines-dry-run.md`) is evidence for the Persona path only — live Qwen4 PersonaPlan conformance is part of this sample. Partial evidence only — see §4.9.
2. **Outage / kill / restore demos:** one provider outage, one Telegram outage / ambiguous send, one forced process kill, and one independent backup restore, demonstrated end to end; the review loop resumes and no stale / unknown outcome is falsely labeled completed.
3. **Beginner walkthrough:** a person who knows no Rust follows the README from setup through opportunity import, generation, Telegram edit / reject / ready, manual copy to X, optional shared reporting, and recovery, without editing Rust source.
4. **d01 regression test (Lane O):** `src/storage/sqlite.rs:422`, `d01_received_service_bodies_preserve_the_candidate_budget` — transport failures must not consume the candidate budget. **Verified passing** 2026-12-07 ~22:10 WIB by direct run: `cargo test --locked --lib storage::sqlite::medium_tests::d01_received_service_bodies_preserve_the_candidate_budget` (isolated `CARGO_TARGET_DIR`, 1 passed, 0 failed). The brief for this lane stated it was failing; that is no longer true at the time of writing. Caveat: Lane O is editing `src/storage/sqlite.rs` concurrently (the file grew ~20 lines during this lane), so re-run before citing this again. The test lives in `mod medium_tests` (`src/storage/sqlite.rs:394`), not `mod tests`.

### 4.9 Lane E dry-run (evidence, not a gate pass)

`examples/dry-run/SUMMARY.md`, completed 2026-12-07T13:36:46Z. Recorded honestly:

| Lane | Requested | PASS | FAIL | Rendered | Blocked before candidate |
| --- | --- | --- | --- | --- | --- |
| market short | 20 | 20 | 0 | 20 | 0 |
| mint short | 10 | 0 | 0 | 0 | 10 |
| article | 3 | 2 | 1 | 2 | 1 |
| **Total** | **33** | **22** | **1** | **22** | **11** |

- Model calls: 22 total; **0 live Luna** (0 dispatched POST attempts), 22 scripted. Quota / 402 / 429 incidents: 0.
- The 10 mint-short slots were blocked because the catalog contains 0 usable entries — they never produced a candidate. They are not validation failures.
- Live Coarena preflight blocked: `METADATA_UNKNOWN` — the real adapter could not establish its required quota contract. This dry-run is not a live acceptance sample.

## 5. Work sequence

Phases in order. A phase's dependencies are the phases it builds on; do not start a phase's implementation before its dependencies are done.

| Phase | Builds on | Status |
| --- | --- | --- |
| 2–3 Scaffold + provider foundations | Phase 1 design ([ARCH] as written) | done |
| 4 Editorial engine | 2–3 (provider trait, domain contracts) | done |
| 5 Storage, scheduler, controller, recovery | 4 (pipeline / journal contracts) | done |
| 6 Telegram integration | 5 (store, inbox / outbox, revision, recovery contracts) | done |
| 7 Observability | 5–6 (stored Telegram readiness / outcomes, inbox / outbox, review history, audit references, counters) | done |
| 8 Test proof | 5–6 (failure / recovery behavior to prove); tests only, no production fixes | done |
| 9 Operator README | 2–6 (real CLI surface, real commands) | done |
| Two-engines Phase A/B | Research/Persona/memory modules, wiring, CLI, Telegram card, analytics, docs, integration tests, dry-run artifact | done locally 2026-12-19: 381 tests passing all-targets (286 lib + 51 failure_sim + 7 integration + 6 medium_fixes + 31 phase8), fmt and clippy clean; one pre-existing flake (`daily_model_reservations...AlreadyRunning`) confirmed by isolated rerun. Push/deploy and schedule migration are operator steps |
| Cross-phase gates (§4.8) | 7–9 + live credentials and a private test chat | open |

In-flight work at the time of writing (not phases; lanes own these):

- **Lane K — D07–D10 fixes (in progress):** D10 code drafted — `generation reconcile` exists in `src/app/commands.rs:163` and is documented in `docs/runbook/quick-reference.md:47` and `docs/faq.md:725`. D07 (export destination guard), D08 (restore must not refund daily reservations), D09 (acknowledged commands preserved across restore) are part of the same lane.
- **Lane O — D01–D03, D05, D06, D12–D19, D26, D28, D30 (in progress):** owns the d01 regression test (§4.8.4), which was verified passing at 2026-12-07 ~22:10 WIB (1 passed, 0 failed) despite the brief stating it was failing. Note: an existing test outside this lane treats `ketiganya` as nonnumeric, which conflicts with the D05 fix; if D05 cannot be fixed without touching that test, Lane O defers D05 with the reason recorded.
- **Lane J — installation + deployment guide (open, stalled):** `docs/runbook/installation.md` and `docs/runbook/systemd-and-backups.md` do not exist; `docs/runbook/` currently contains only `operator-runbook.md`, `quick-reference.md`, and `recovery-playbook.md`. Stalled on environment failures, not yet written.

### 5.1 What blocks what (current)

- The live quality sample (§4.8.1) is still open. Provider is selectable in settings (repo default Coarena `gpt-6-luna`; Inferway Qwen4 with a persisted local daily token budget is the second adapter, and a live Qwen4 trial on 2026-12-20 produced a complete plan wrapped in a markdown fence — the origin of the ARCH §7.5 fence deviation). One live trial is not the five-cycle acceptance sample and does not prove live conformance; generation stays paused whenever the selected provider's free/budget contract cannot be established. See [ARCH §6], [ARCH §12], [ARCH §16.3].
- The mint-short lane of any future dry-run is blocked on a non-empty usable opportunity catalog (0 usable entries at Lane E time).
- `generation resume` stays refused while unresolved restore-reconciliation entities remain (Lane K, D10).
- No phase may add a dependency (see §2). No phase may change an architecture decision without zyel's explicit approval (see `docs/AGENT_RULES.md`).
