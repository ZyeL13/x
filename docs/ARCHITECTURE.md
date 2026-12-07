# SQ-Alpha 2.0 Architecture

Status: design specification; no application has been implemented or tested by this document.

Design date: 2026-12-07. This document was prepared from the supplied requirements and external documentation obtained through web search. It does not depend on an earlier SQ-Alpha implementation. All paths in the proposed module tree are future project paths, not files created during this design phase.

## 1. Purpose and binding boundaries

SQ-Alpha 2.0 prepares editorial drafts for one person. It obtains public crypto market observations or reads a file of opportunities that the person has verified, generates either a Short Post or an Article, validates the result, and delivers a review package to a private Telegram chat. The person reviews and adjusts the draft, then manually copies it into X.

There is no X client, X authentication, posting endpoint, browser automation, compose-intent link, publication worker, or scheduled publication action. A human approval changes an internal review state only. An optional “shared” action records the person's report of something they did themselves; the system cannot verify what appeared on X or edits made outside this application.

The application, scheduler, editorial pipelines, retry logic, storage adapter, and Telegram integration are Rust. SQLite is an embedded database accessed through Rust, with its native engine bundled at build time. There are no Python/Node sidecars or external queue services. Application code uses blocking HTTP and ordinary standard-library threads.

The two content dimensions are independent:

| Dimension | Values | Meaning |
| --- | --- | --- |
| Editorial format | Short Post; Article | Determines the dedicated pipeline, output type, renderer, and validator. |
| Content lane | Market; Opportunity | Determines the evidence acquisition and permissible factual material. |

All four combinations are supported. A format enum may route a job to an entry point; it must not select a mode inside one shared editorial pipeline or one shared validator.

Nonnegotiable output rules:

- Short Posts have at most 280 Unicode scalar values **and** an X character-budget upper bound of at most 280. They contain 1–3 short sentences, casual Indonesian with “gue,” and at most one allowed emoji.
- Articles use the same voice and factual discipline, with separate structure and length rules. The provisional target is 300–700 words.
- Neither format may contain hype, price predictions, financial advice, invented numbers, or claims of guaranteed eligibility, profit, or remaining supply.
- Numeric facts come from stored evidence and deterministic rendering. A model does not calculate or invent numeric literals for publication.
- Only drafts passing their own format's automated validation can enter the Telegram delivery queue. They still require human editorial review.
- Every admitted job, model attempt, received candidate, revision, validation result, delivery attempt, and review disposition has durable provenance. Unknown outcomes remain explicitly unknown.

## 2. Architecture alternatives and decisions

Three complete architecture candidates were compared. This is the number used for the phase-completion count; the decision comparisons below decompose these same three candidates.

| Candidate | Provider and editorial composition | Scheduler and execution | Queue and audit | Trade-offs |
| --- | --- | --- | --- | --- |
| A: scheduled sequential CLI | Blocking provider trait with generic/static composition; independent Short Post and Article functions in one binary. | An external cron/timer starts a single sequential run; a separate CLI polls Telegram. | JSONL event journal plus derived queue snapshots. | Few runtime parts initially, human-readable records, easy one-shot execution. Provider waits delay everything in a run. Overlapping timer invocations, the review poller, journal repair, snapshot coordination, and atomic state/audit updates require substantial custom machinery. |
| B: one controller with bounded blocking workers — **chosen** | An object-safe blocking provider trait; separate Short Post and Article modules and validators. Shared low-level evidence and transport utilities. | One process with a controller, one content I/O worker, one Telegram receiver, and one Telegram sender. A persisted in-process scheduler admits jobs. | SQLite transactions hold queue state, revisions, inbox, outbox, and append-only audit events. JSONL is an export. | Keeps provider delays away from review processing and makes crash recovery explicit without an async application or infrastructure services. Requires a few message-passing contracts and one embedded database dependency. Capacity is intentionally limited. |
| C: async services with external coordination | Async provider trait; separate editorial services implementing their own pipelines and validators. | Async workers, an external scheduler, and a message broker. | PostgreSQL for state/audit plus broker acknowledgments. | Scales to multiple users and concurrent jobs, but introduces service deployment, broker/database consistency, async supervision, and much greater operational complexity than this personal system needs. |

### 2.1 Provider abstraction

Candidate A's generic trait composition offers compile-time specialization but propagates type parameters through orchestration and makes a runtime provider selection less convenient. Candidate B's blocking trait object permits an adapter selected at startup and simple deterministic fakes without changing pipeline code. Candidate C's async interface helps high concurrency but spreads async requirements into callers and tests.

Choose B: the provider is an injected blocking trait object owned by the content worker. Wire-level OpenAI structures, HTTP statuses, Coarena quota fields, and model substitution headers stay inside the adapter. The core receives provider-neutral responses and errors. A new provider requires an adapter and composition/configuration registration, not changes to either editorial pipeline.

### 2.2 Editorial separation

Candidate A can satisfy separation with independent functions, but grows into a large module as repair, rendering, and validation evolve. Candidate B makes ownership explicit with separate typed briefs, plans, stages, renderers, and validators. Candidate C provides process-level separation but duplicates deployment and coordination.

Choose B. There is no generic `generate(format, ...)` editorial implementation and no `validate(format, ...)` validator. Shared code may parse a decimal, inspect a source reference, scan a prohibited phrase, or count a budget; it may not own the format's stage ordering or acceptance decision.

### 2.3 Scheduler

Candidate A's cron is familiar but does not by itself solve missed slots, duplicate starts, retry state, or coordination with a resident Telegram reviewer. Candidate B persists slots and due times in the same database as jobs, enabling transactional deduplication and clock-controlled tests. Candidate C adds infrastructure for distribution that is unnecessary at the stated load.

Choose B. The application supplies a scheduler; a system service may restart the application, but is not responsible for editorial timing. A one-shot mode exists for manual operation and testing.

### 2.4 Storage format

| Storage option in the candidates | Benefits | Costs and failure cases | Decision |
| --- | --- | --- | --- |
| JSONL journal with queue snapshots, A | Append-oriented, inspectable, easy to export and process. | Must handle partial trailing records, fsync boundaries, file locking, replay versions, indexes, journal growth, and crash-safe snapshots. Updating the queue file and the audit file cannot be made one ordinary file transaction. | Do not make it the source of truth. Export audit JSONL from a consistent database snapshot. |
| SQLite, B | Atomic state/audit/outbox changes, uniqueness constraints, indexed queues, embedded operation, migrations, backup API. | Requires SQL/schema discipline, an embedded native engine, and a local filesystem. WAL/checkpoint/backup behavior must be understood. Disk and power-loss guarantees depend on the host. | **Chosen**, with WAL and FULL synchronization. |
| PostgreSQL plus broker, C | Strong transactions, remote access, mature multi-writer concurrency. | Additional services, credentials, backups, broker semantics, and deployments. | Defer until actual multi-user or throughput evidence requires it. |

Plain per-draft files are useful as human exports, but do not improve the transactional queue/audit problem: a rename can publish one file atomically, not coordinate all draft, validation, retry, audit, and delivery records. They are not an additional full architecture candidate.

### 2.5 Market-source decision

The requirement permits a free keyless source such as CoinGecko; it does not require globally aggregated prices. Official CoinGecko documentation currently provides keyless access but describes its shared-IP pool as approximately five requests per minute and explicitly says it is unsuitable for production scheduled polling [S4]. Its attribution requirements also apply [S5]. Do not silently assume that “free” means dependable scheduled access or a commercial license.

Use **Binance's public market-data-only REST host** in v1 [S6, S7]. It needs no account key and exposes the small rolling-24-hour ticker request this system needs. Only its public market-data endpoints are in scope. The design has no exchange account, order, wallet, or trading functionality.

Every market fact must say that it is an observation of a named pair on Binance. USDT is labeled USDT, never substituted with USD. Volume is exchange volume, never “global volume.” Market-wide claims, market capitalization, news explanations, or cross-exchange conclusions cannot be generated from this source. A later `MarketSource` adapter can supply different evidence without changing the editorial contracts. V1 implements only this one market adapter.

## 3. Runtime and module layout

### 3.1 One process, four bounded roles

```text
                     local CLI commands
                            |
                   SQLite command inbox
                            |
Telegram getUpdates -> controller / scheduler -> content I/O worker
       receiver             |                  (market GET or model POST)
                            |
                    SQLite state + audit
                            |
                       durable outbox
                            |
                   Telegram send worker
                            |
                   private human review
                            |
              person manually copies content to X
```

The controller is the only writer of domain state. It owns a SQLite connection, scheduling, state transitions, validation, audit insertion, and metric updates. It performs no HTTP requests. In healthy operation it checks incoming events and due work at least once per second; a storage fault is an explicit degraded condition, not a guaranteed-latency case.

The content worker executes one I/O operation at a time: fetch market evidence, query provider metadata, request a completion, or create a backup during an idle content slot. A workflow's next operation is dispatched only after the preceding result has been persisted. It has no live-state write connection and holds no live transaction across HTTP. Its sole database exception is a dedicated read connection plus a backup-destination connection while running SQLite's online backup API; it cannot mutate live domain state. Both editorial pipelines run their deterministic stages under controller ownership; the worker only performs their I/O requests. There is at most one model request in flight.

The receiver performs blocking Telegram long polling and waits for a controller acknowledgment that a received batch is durably stored before advancing the server offset. The sender performs one persisted delivery-part attempt at a time. It cannot poll the database or decide what is eligible for sending.

Each worker has a bounded standard-library channel: capacity 1 for content dispatch, 1 for send dispatch, and 8 for received/result events per role. Maximum message/body sizes are checked before crossing channels. Backpressure stops admission of more work; it does not discard a result. A receiver acknowledgment is a separate bounded channel so it cannot deadlock behind work it is waiting to confirm. The controller drains events before dispatching more tasks and never blocks while filling a worker queue.

A worker result carries the job/attempt/delivery ID and the expected state version. A late result from a canceled or superseded operation is retained as an attempt outcome but cannot mutate the current draft or enqueue a new send. Any worker panic or unexpected channel disconnect stops new admission and causes a controlled process exit; the next start reconciles persisted in-flight work. A process supervisor may restart it.

Mutating CLI commands are a narrowly scoped second SQLite writer: they insert only command-inbox rows using brief transactions. They never update drafts, jobs, review states, or audit history directly. The controller consumes each command transactionally. Read commands use read-only connections. Migration, initialization, and restore commands require the same exclusive process lock as `run` and cannot execute concurrently with it.

### 3.2 Proposed modules

```text
src/
  main.rs                         CLI entry point and exit codes
  lib.rs                          application construction for tests
  config.rs                       explicit config/.env loading and bounds
  domain/
    ids.rs                        database IDs and content hashes
    evidence.rs                   immutable source and typed fact contracts
    draft.rs                      shared lifecycle metadata, no generation
    errors.rs                     stable domain error codes
  app/
    controller.rs                 event loop, dispatch, state transitions
    commands.rs                   command admission and idempotent handling
    recovery.rs                   startup and restore reconciliation
    workers.rs                    bounded channels and worker supervision
  sources/
    market.rs                     MarketSource contract
    binance.rs                    keyless public market adapter
    opportunities.rs              verified-file parsing and import
    facts.rs                      typed fact ledger and exact formatting
  providers/
    mod.rs                        ModelProvider contract and neutral DTOs
    coarena.rs                    blocking chat-completions adapter
  editorial/
    short/
      pipeline.rs                 Short Post stage ordering
      brief.rs                    short market/opportunity briefs
      prompt.rs                   versioned short instructions
      plan.rs                     strict ShortPlan parsing
      render.rs                   short fact frames and copy text
      validate.rs                 ShortPostValidator
    article/
      pipeline.rs                 Article stage ordering
      brief.rs                    article market/opportunity briefs
      prompt.rs                   versioned article instructions
      plan.rs                     strict ArticlePlan parsing
      render.rs                   article fact blocks and references
      validate.rs                 ArticleValidator
    primitives/
      policy.rs                   phrase/number-word scanning primitives
      provenance.rs               source-map and fact-reference checks
      text.rs                     allowed alphabet, URLs, budget primitives
  scheduler.rs                    UTC slots, deduplication, missed-slot rules
  retry.rs                        error classification, due times, breakers
  storage/
    mod.rs                        repository operations and transaction boundary
    sqlite.rs                     SQLite adapter and prepared statements
    migrations.rs                 numbered transactional migrations
    backup.rs                     consistent backup/restore operations
    export.rs                     JSONL audit and text/JSON draft exports
  telegram/
    client.rs                     bounded blocking Bot API calls
    receive.rs                    getUpdates handshake and authentication
    review.rs                     human commands and revision checks
    package.rs                    review cards and copy-part boundaries
    deliver.rs                    persisted send attempts and reconciliation
  observability.rs                structured events and basic metric rendering
  clock.rs                        UTC/monotonic clock contract and test clock
tests/
  integration/                    complete local HTTP and database scenarios
  fixtures/                       fake evidence, model replies, Telegram updates
docs/
  ARCHITECTURE.md
README.md                         plain-language operator guide
config/settings.json              non-secret, versioned operating settings
inputs/opportunities.json          human-maintained verified opportunities
state/                            database, lock, and backups; untracked
```

Prompt and policy text is versioned with the binary in Rust constants to avoid a template-engine dependency. No build-time code generation is needed. Future source paths in this tree are a layout specification only.

## 4. Configuration, defaults, and operator contracts

Use a versioned JSON settings file parsed into typed structures; unknown settings, duplicate fields, invalid UTF-8, wrong types, and out-of-range values are errors. Resolve relative paths against the explicit project directory, not whichever shell directory happens to launch the binary. Settings are immutable during a process run; restart to change them. Individual schedule changes can be queued through CLI commands and are versioned in SQLite.

Read secrets from one explicit `.env` path, defaulting to `<project>/.env`, with `dotenvy`'s path-specific iterator. Do not search parent directories. Required names are `COARENA_API_KEY`, `TELEGRAM_BOT_TOKEN`, and `TELEGRAM_CHAT_ID`. Environment variables already supplied by the operator take precedence; empty values are invalid. Do not create, print, export, or commit secret values. This design phase creates no `.env` file.

V1 supports one private human chat. `TELEGRAM_CHAT_ID` must be a positive signed 64-bit integer. Startup verifies `getMe` and that `getChat` reports a private chat; inbound actions must have both this chat ID and this same private user's `from.id`. Groups, channels, multiple reviewers, and anonymous admins are outside v1. The human must start the bot in Telegram before it can deliver messages.

Provisional defaults, all configurable within bounded ranges:

| Setting | Default and meaning |
| --- | --- |
| Provider/model | Coarena, exactly `gpt-6-luna`; no automatic model fallback. |
| Market symbols | BTCUSDT, ETHUSDT, SOLUSDT; a maximum of 10 explicitly configured pairs. |
| Display/schedule timezone | Fixed UTC+07:00, labeled WIB; store all instants in UTC. No named-timezone/DST support in v1. |
| Market Short Post slots | Daily 09:00 and 17:00 WIB. Each slot admits one draft, not one per symbol. |
| Market Article slot | Saturday 10:00 WIB; one article using the fetched snapshot. |
| Opportunity generation | Manual enqueue of a selected imported opportunity; no implicit generation on import and no discovery. A schedule may explicitly name an existing opportunity ID. |
| Model request spacing | At least 6 seconds between model POST starts; one concurrent POST; obey stricter live limits. |
| Local model-attempt budget | At most 8 completion POST attempts per UTC day across all jobs, including repair, failed, and outcome-unknown attempts. Metadata GETs are separately rate limited. |
| Short/Article requested output allowance | 4,096 / 8,192 tokens, explicitly sent; subject to advertised model/account caps. |
| Input prompt bounds | At most 24 KiB of UTF-8 after construction; no conversation history or unrelated drafts. |
| Undecided valid drafts | At most 20 across queued delivery, uncertain delivery, awaiting review, and ready states; pause new generation at this bound. |
| Unstarted jobs | At most 100; further admissions fail with `QUEUE_FULL`. |
| HTTP response bounds | Market 1 MiB; completion 2 MiB; Telegram updates 2 MiB per batch; individual model content 64 KiB. |
| Opportunity file bounds | 128 KiB, at most 100 entries. |
| Database soft bound | 1 GiB across database and WAL; pause new generation at 80% and report it. Continue review/delivery when storage is writable. |

No code automatically purchases credits, requests higher provider limits, enrolls in another plan, or switches to a paid model. Free eligibility is an account fact, not inferred from a zero catalog price. The live account must remain a free account without a funded credit balance; if the service offers no enforceable free-only request option, the client cannot guarantee a free charge on a paid account. Startup diagnostics must explain that boundary and refuse a known paid-only or ineligible configuration.

CLI behavior to implement:

| Command contract | Effect |
| --- | --- |
| `sq-alpha init` | Create project-local state, database schema, installation/review namespace, and non-secret configuration skeleton. Never populate secrets. |
| `sq-alpha doctor` | Read local settings and inspect enabled integrations; report readiness, model availability/limits, storage health, and webhook conflicts with redacted diagnostics. It does not generate a completion. |
| `sq-alpha run` | Reconcile durable state, start workers, process human commands, and admit scheduled generation. |
| `sq-alpha run --once` | Process already queued commands and due jobs/outbox work until no immediately executable work remains; do not materialize recurring schedule slots or wait through future backoff. Report blocked/pending work. |
| `sq-alpha draft --format short\|article --lane market` | Enqueue one explicitly requested market draft with a unique command ID. |
| `sq-alpha opportunities check --file <path>` | Validate the complete file without changing the active catalog or contacting its URLs. |
| `sq-alpha opportunities import --file <path>` | Enqueue an authoritative, atomic replacement of the verified opportunity catalog. |
| `sq-alpha draft --format short\|article --lane opportunity --opportunity <id>` | Enqueue for that active opportunity only. |
| `sq-alpha queue` / `sq-alpha show <draft-id>` | Show current state, due times, copy text, sources, revision, and blockers in plain language. |
| `sq-alpha edit <draft-id> --revision <n> --file <path>` | Submit a human replacement revision with an expected-version check; run its own format validator before delivery. |
| `sq-alpha regenerate <draft-id> --revision <n>` | Create a linked new generation job; keep previous candidates and provenance. This consumes the same model budget as any request. |
| `sq-alpha review <draft-id> --revision <n> --ready\|--reject\|--shared` | Record a human review action. Ready includes the displayed editorial checklist assertion; ordinary shared reporting requires ready. Historical reporting uses explicit `--shared-at <RFC3339>` as defined in section 10. It never contacts X. |
| `sq-alpha delivery <part-id> --resend` | Explicitly requeue an uncertain part after showing the possibility of a duplicate. Preserve the original attempt. |
| `sq-alpha retry <job-id>` | Create a linked replacement job for a terminal failure after its cause is fixed, rechecking evidence freshness and quotas. Retain the original job/attempt counters and daily usage; never regenerate a successfully delivered draft through this command. |
| `sq-alpha metrics` | Read and print basic metrics in Prometheus text format; no metrics server is required. |
| `sq-alpha audit export --file <path>` | Export ordered audit JSONL from a consistent snapshot. |
| `sq-alpha export <draft-id> --revision <n> --file <path>` | Export exact copy text and optionally a separate provenance JSON file; `--editable` emits the Article edit-file envelope from section 9. |
| `sq-alpha backup` / `sq-alpha restore --file <path>` | Create a consistent backup / perform offline, explicit restore and recovery reconciliation. |
| `sq-alpha generation pause` / `sq-alpha generation resume` | Persist a generation-only pause/resume request. Resume reevaluates clock, source, quota, storage, and restore blockers; it cannot override a failed prerequisite. |
| `sq-alpha schedule list` / `sq-alpha schedule set <id> ...` / `sq-alpha schedule disable <id>` | Inspect or version schedules using the format/lane/time/weekday/offset fields defined above. No arbitrary cron expression is accepted. |

Mutating commands return the durable command ID immediately, then may poll its result for up to 5 seconds. A timeout means “queued,” not “failed.” Reusing the same supplied `--request-id` returns the existing command result. A stopped daemon can still receive queued commands; `run` or `run --once` processes them later. CLI exit codes: 0 success/admitted, 2 invalid input/configuration, 3 operationally blocked/failed, 4 version conflict. `queue` distinguishes admission from completion.

When `run` is active, `doctor` and `backup` request their I/O through the command inbox so rate limits and workers stay coordinated. When it is stopped, `doctor` can take the controller lock and perform bounded read-only diagnostics without starting schedules; offline backup also takes that lock. Replacing a configured bot or destination never retargets an existing delivery silently: mark it blocked, retain the original destination fingerprint, and require a new explicitly requested delivery after the new chat is verified.

## 5. Evidence and factual contracts

### 5.1 Immutable source snapshots

An evidence snapshot has a database ID, schema version, lane, source name, canonical non-secret request parameters or imported-file hash, fetched/imported UTC time, source timestamps, normalized typed data, raw response/file bytes, SHA-256 hash, and normalization version. Raw API bodies are bounded before storage. Source acquisition errors are records of failed attempts, not empty successful snapshots.

Each generation attempt is bound to an immutable snapshot and fact ledger. Refreshing evidence creates another snapshot and another attempt; it must never silently change the evidence under an existing candidate. Content hashes serialize typed fields in a specified field order with normalized decimal strings and UTC timestamps; do not hash arbitrary JSON object iteration order.

A `Fact` contains a stable ID within the snapshot, subject/entity, field/kind, exact value or explicit unknown, unit, time/window, source field path, evidence URL if supplied, and permitted render frames. Numeric values use checked decimals or integers, never binary floating point. A rendered segment carries its originating fact IDs and byte offsets in the final text. Trusted display names containing digits also retain their evidence origin.

The renderer owns complete factual clauses or sentences, including subject, unit, sign, time, and venue. It does not merely insert any allowed number into arbitrary model prose. This prevents a BTC number being passed as an ETH number or USDT being changed to USD while still passing a numeric whitelist.

### 5.2 Market acquisition

Use HTTPS `GET https://data-api.binance.vision/api/v3/ticker/24hr`, with an explicitly JSON-encoded `symbols` query parameter for the configured pairs and `type=FULL`. Never omit symbols and request the whole exchange. The documented 1–20-symbol request has weight 2 [S7]. Do not add authentication headers or call account/trading endpoints.

Use a reusable blocking client with a 5-second connect and 15-second overall timeout, redirects disabled, and automatic transport-level retries disabled. Apply the same no-hidden-retry rule to provider and Telegram clients; every actual application dispatch must have its own persisted attempt. Bounded reads enforce the application byte cap even when a server omits or misstates Content-Length.

Persist and normalize these fields per pair: `symbol`, `lastPrice`, `priceChangePercent`, `volume`, `quoteVolume`, `openTime`, `closeTime`, `highPrice`, `lowPrice`, `openPrice`, and `count`. Only the subset selected as publishable facts is exposed to generation. Ignore unknown additive response fields; reject missing required fields, duplicate symbols, an error envelope in an HTTP 200, missing requested pairs, and an unexpected top-level shape. Do not replace missing values with zero.

Use configured trusted pair labels rather than deriving arbitrary assets from a symbol string. Parse decimal strings with checked precision and bounds. Require positive prices, nonnegative volumes, a nonzero trade count, ordered low/high bounds containing last price, and an opening timestamp before closing. The rolling window must be within ten minutes of 24 hours. Reject unparseable, overflowing, NaN/infinity-like, negative-price, or inconsistent values. These are input-quality decisions, not market predictions.

Reject source close times older than 15 minutes at generation admission or more than five minutes in the future. Store the observation time in every factual frame, not just the review card. Cache a validated response for 60 seconds for identical symbol requests; reuse only if all freshness checks still pass. There is no continuous market polling. Fetch only when a generation job requires it, at most one market GET start per minute, including retries and diagnostics.

Only deterministic exact formatting is allowed in v1: preserve the source decimal value, remove insignificant trailing zeros, retain the sign where meaningful, and do not abbreviate to k/m/b or recalculate percentages. This removes rounding ambiguity. If values make a short fact frame too long, choose fewer permitted facts; do not silently round, truncate the completed post, or invent a shorter value.

### 5.3 Verified opportunity file

The file is UTF-8 JSON with root fields `schema_version` equal to 1 and `opportunities` as an array. Parse directly into typed structures so duplicate known fields and unknown user-input fields are rejected. Reject the complete import on any invalid entry; a malformed or half-written file must not erase a valid catalog. Operators should save then run `check`, then `import`.

| Entry field | Contract |
| --- | --- |
| `id` | Required stable ASCII slug, 1–64 characters; unique within the file. |
| `project` | Required human-verified display name, 1–80 characters. |
| `display_name_ascii` | Required only when the project name is outside the v1 copy alphabet; a human-supplied faithful label, never machine transliteration. |
| `kind` | Exactly `airdrop` or `free_mint`. |
| `what_is_free` | Required factual description, 1–160 characters, such as which claim or mint fee is waived. |
| `deadline` | RFC3339 timestamp with explicit offset, or explicit null for genuinely unknown. Never infer an end-of-day timezone. |
| `supply` | Nonnegative base-10 integer string bounded by u64, or null. Describes total announced supply, not remaining supply. Zero makes the entry ineligible. |
| `costs` | Exactly `fully_free` or `gas_only`; uncertainty about what costs money blocks admission. A gas-only item must state that gas is still paid by the user. |
| `official_url` | Required absolute HTTPS URL, at most 512 ASCII-encoded bytes; no credentials or control characters. This is displayed, never automatically followed. |
| `verification_url` | Required HTTPS source of the verified statement, subject to the same checks. |
| `verified_at` | Required RFC3339 timestamp; no more than five minutes in the future and no older than 24 hours when generating or approving. |
| `verified_by` | Required local human label, not sent to the model. |
| `verified_notes` | Optional list of up to 10 sourced factual notes, each at most 240 characters; optional extra material for articles. |

All fields intended for literal insertion into copy, including free-item descriptions and verified notes, must satisfy the copy alphabet and size rules; report an actionable input error instead of silently changing text. Original project names may remain Unicode in metadata when an ASCII display name is provided. Require the normalized display name to be nonempty and free of URL-like internal dots and sentence terminators. Source URLs and trusted numeric expressions are separate typed spans.

The import is authoritative: missing IDs revoke previously active opportunities; changed entries create immutable versions; byte-equivalent normalized entries do not create new versions. Pending jobs resolve the active version when preparing evidence. Before delivery and human-ready actions, compare the bound version to the active catalog again. Revocation, source edits, expired verification, or a passed deadline prevent a draft being presented as current. Record the reason and mark affected copies stale. A change committed after a send was dispatched cannot recall that message; queue a status-card correction and retain both facts in the audit.

Do not fetch opportunity URLs, discover new items, query contracts, connect wallets, sign, mint, or estimate remaining supply. Verification is the person's assertion with a source and timestamp, not an automated safety certification. No deadlines, token rewards, eligibility, allocation, or profit may be inferred beyond the file. Unknown deadlines and supplies stay unknown. Airdrops with possible future rewards cannot be described as guaranteed allocations.

## 6. Provider interface and Coarena adapter

### 6.1 Provider-neutral trait contract

The trait is named `ModelProvider`. The following is an interface specification, not Rust implementation code.

| Method | Input | Return | Required semantics |
| --- | --- | --- | --- |
| `identity` | None | Provider name and adapter version | Local, no I/O; safe for logging. |
| `capabilities` | Selected model ID | `ProviderCapabilities` or `ProviderError` | May perform metadata GETs; report known context/output limits, structured-output support, and model availability. Unknown values remain unknown. |
| `quota_status` | None | `QuotaStatus` or `ProviderError` | Report eligibility, usage, reset time and limits if supported. An unsupported provider returns explicit unknown/unsupported fields rather than fabricating zero. |
| `complete` | Immutable `CompletionRequest` | `CompletionResponse` or `ProviderError` | Exactly one bounded blocking completion attempt. No retries, storage writes, Telegram calls, or editorial decisions inside the adapter. |

`CompletionRequest` contains an internal attempt ID, selected model, system instruction text, user evidence/brief text, expected logical output schema/version, requested maximum output tokens, and a deadline. Format-specific prompt builders construct it; the provider does not know Short Post/Article domain types. No tools, browsing, files, or conversation state are included.

`CompletionResponse` contains the raw bounded response, assistant content, returned model, provider request ID if available, finish category (`complete`, `length`, `filtered`, `tool_request`, `unknown`), token usage including reasoning when available, reported cost/estimate when available, elapsed time, relevant normalized quota metadata, and substitution/dropped-parameter metadata. Token counts or cost may be absent; absent is not zero. The adapter never substitutes reasoning text for assistant content.

`ProviderError` has a stable category, sanitized code, HTTP status if any, provider request ID if available, optional retry-after/reset time, delivery certainty (`not_dispatched`, `response_received`, `outcome_unknown`), and bounded raw diagnostic material for local persistence after redaction. Categories include transport, timeout, transient service, rate limit, daily quota, authentication, unavailable/unsupported model, invalid request, malformed response, filtering, and unsupported capability. Retry decisions belong to `retry.rs`.

The trait is object safe and blocking. It has no Coarena-specific public types, runtime dependency, callback into the database, or default implicit retries. Tests inject an in-memory deterministic adapter. A second fake with different response/error behavior must work through both pipelines with unchanged editorial modules.

### 6.2 Coarena wire contract

Use HTTPS base `https://coarena.ai/api/v1`; POST `/chat/completions`, with Bearer authentication and JSON `model`, two messages (`system`, `user`), `stream=false`, and explicit `max_tokens`. The required model is `gpt-6-luna` [S1–S3]. Do not send both `max_tokens` and `max_completion_tokens`. Do not send unsupported sampling, tool, web-search, or reasoning-control fields by default.

Use strict JSON instructions and a known logical schema in the prompt. When supported, `response_format` may request JSON output, but correctness must not depend on provider-side schema enforcement: Coarena documents that schema support may be instruction-based [S3]. Unsupported optional response-format configuration is detected by diagnostics and removed from subsequent newly constructed requests; it is not repeatedly retried as a transient failure. The local parsers always enforce the schema.

Discover capabilities through public `/models` and authenticated `/key` and `/limits` metadata, with a 15-minute cache and conservative fallback request spacing. `/key`'s documented `data.is_free_tier`, `limits`, `usage_today`, and switches are useful checks; account metadata is parsed in the adapter into neutral types. The `/limits` presentation may evolve: fixtures must pin fields used by the implemented adapter, allow unrelated additive fields, and reject unknown shapes for budget-critical fields. A fresh undocumented response must produce “quota unknown,” not “unlimited.” No design-time assertion is made about the user's actual account.

Official docs currently describe approximately 30 requests/minute and 2 concurrent requests, but account limits and free allowance can change [S1–S3]. Use the lower of configured and observed limits. Do not hard-code catalog model counts, assume a specific Luna maximum output/context limit, infer free eligibility from pricing, or assume the entire free allowance is available to this application. A missing Luna model or known free-tier ineligibility pauses generation.

Requested output allowances are capped by advertised model/account ceilings. If an allowance must be reduced, record the effective value and require that the corresponding live acceptance sample still passes. Never silently change to another model. Persist the actual returned model and substitution headers. A substituted model produces `MODEL_SUBSTITUTED`, stores any received candidate, and cannot enter the delivery queue.

The adapter must also check the known context ceiling against its conservative input-token estimate plus the effective output allowance. If the provider cannot estimate tokens locally, use UTF-8 prompt bytes as a deliberately pessimistic estimate for this adapter and let a server context-length rejection remain a permanent request error, never an automatic truncation of evidence. A provider with a different tokenizer implements its own estimation rule. The 24 KiB input cap is a memory/complexity bound, not a universal claim about tokens.

Only a response with one usable assistant choice, nonempty string content, the selected model identity, and finish category `complete` can reach editorial parsing. A length finish, null content, reasoning-only output, tool call, refusal, unknown finish reason, incomplete HTTP body, or an error object after an HTTP 200 is not a usable draft. Coarena may pad long non-streaming responses with whitespace [S3]; the JSON parser may accept whitespace, but the overall byte bound and deadline still apply. Do not salvage truncated JSON or accept a trailing partial article.

Metadata uses a 5-second connect and 15-second overall timeout. Completions use a 5-second connect and 180-second overall timeout. Disable redirects so credentials cannot move to another host. Do not log a generic HTTP error's URL: Telegram tokens are in URL paths, and errors must be normalized before logging.

Coarena says prompts and responses are stored regardless of a client store flag [S1, S3]. Send only the bounded publishable evidence and editorial instructions. Exclude API keys, chat IDs, operator labels, local paths, unrelated audit history, and review messages. The application must not claim provider-side deletion or stateless retention.

## 7. Separate editorial pipelines

### 7.1 Shared factual building blocks, separate compositions

Models produce **plans**, not unchecked publishable text. Each plan combines model-written commentary with references to complete factual frames. References resolve only against the attempt's fact ledger. Commentary cannot contain numeric literals, dates, currency/percentage expressions, standalone number words, or a URL. The renderer inserts exact facts, trusted labels, approved timestamps, and approved links, then emits a segment source map. Both format validators independently check the rendered result and its provenance.

Free text is not trusted merely because it contains a valid fact ID. It may not attach a new subject, unit, prediction, causal explanation, or guarantee to a factual frame. Factual frames are whole sentences/paragraphs, not numeric placeholders inside an unconstrained sentence. Unknown or unused declared references are schema/validation errors.

The exact plan envelopes are specified below. All listed fields are required; explicitly nullable values must still be present. Reject unknown fields, duplicate fields, trailing data, and any nonconforming type. Limits apply before rendering as well as to the final output.

| Plan | Fields and types |
| --- | --- |
| `ShortPlan` version 1 | `schema_version`: integer 1; `factual_frame_id`: a known ID string up to 128 bytes; `commentary`: array of 0–2 nonempty sentence strings, each at most 512 bytes, with the zero-item exception defined below; `emoji`: null or one identifier from `thinking`, `eyes`, `note`, `search`, `seedling`, `smile`. The renderer maps the identifier to its corresponding allowlisted character. |
| `ArticlePlan` version 1 | `schema_version`: integer 1; `title`: nonempty string at most 200 bytes; `lead`: nonempty paragraph at most 2 KiB; `sections`: array of 2–4 section objects; `closing`: nonempty paragraph at most 2 KiB. |
| Article section | `heading`: nonempty string at most 160 bytes; `paragraphs`: array of 1–3 nonempty strings, each at most 2 KiB; `fact_block_ids`: array of 0–3 distinct known ID strings, each at most 128 bytes. Across the whole article, IDs are unique and meet the lane's coverage rules. |

For deterministic Article rendering, emit title, lead, then each section's heading, authored paragraphs in order, and selected factual blocks in order; finish with closing and generated source references. Use a single blank line between blocks, LF line endings, and no trailing whitespace or final extra blank line. Short rendering emits its factual sentence first, followed by commentary sentences separated by one space; an optional emoji follows the last commentary sentence, and the official opportunity URL appears on its own final line. Model prose may not independently include an emoji when the ShortPlan emoji field is used. Article prose may contain one allowlisted emoji under its own validator.

Version the renderer's Indonesian fact-frame catalog. At minimum, it includes a market price sentence naming pair, last price, quote unit, Binance, and close time; a rolling-change sentence naming pair, signed source percentage, 24-hour endpoint window and close time; a quote-volume sentence with its exchange/window/unit; an opportunity summary naming project, free item, cost qualifier and deadline status; and separate Article blocks for opportunity supply/unknown supply and verified notes. Render timestamps as `YYYY-MM-DD HH:mm UTC`. Durations and null-field descriptions are ledger-backed metadata from the documented endpoint or explicit input, not model arithmetic. Ensure the short factual frame itself has at most 32 words and one terminal full stop; descriptions that cannot be framed that way fail short preparation rather than changing the source. Template changes require new renderer/policy versions and golden provenance fixtures.

### 7.2 Short Post pipeline

Entry points are `ShortPostPipeline.run_market` and `ShortPostPipeline.run_opportunity`. Its stages, checkpoints, and types are independent of Article:

1. **Admit:** record the request and expected draft version; apply queue/budget bounds and select the short policy version.
2. **Prepare short evidence:** market selects one configured pair and a compact factual frame from a fresh snapshot; opportunity selects one active verified opportunity and builds its summary frame, free-cost qualifier, deadline status, and official link. Prefer the pair least recently used in delivered short drafts, with lexical pair order as a tie breaker. No random market narrative is inferred.
3. **Build `ShortBrief`:** selected entity, permitted frame IDs, exact required qualifications, snapshot ID, concise angle, and length target. Model target: no more than 220 budget units before final factual/link expansion; the hard final bound remains 280.
4. **Construct the short prompt and call the provider:** one `ShortPlan` request. A plan has schema version, one selected factual-frame ID, one or two commentary sentence strings, and an optional allowed emoji identifier. Commentary can be empty only if the factual frame itself contains the required casual first-person phrasing. The final sentence count remains 1–3.
5. **Persist and parse:** save the raw response/candidate before parsing; reject extra fields, wrong types, extra JSON values, Markdown fences, and missing fields.
6. **Render short copy:** expand one complete factual frame; insert commentary, at most one emoji, and the opportunity's exact official URL when relevant. Market copy identifies Binance, quote unit, and observation time. Review metadata is separate from copy text.
7. **Run `ShortPostValidator`:** persist a complete report with rule IDs and measured lengths.
8. **One bounded repair:** for repairable schema/style/length failures only, construct one new short prompt with rule errors, the same immutable evidence, and the same short policy. Persist the failed candidate first. Never repair source invalidity, authentication, unavailable models, or quota errors by prompting. There are at most two candidate-producing completions per job; all transport retry attempts count separately toward the job POST and daily bounds in section 12.
9. **Commit a validated revision and its Telegram outbox package in one transaction:** else end the job as a visible blocked/quality-failed result. Do not send the invalid candidate as a normal draft.

An opportunity summary may combine project, what is free, cost qualifier, deadline, and optionally total supply in one controlled sentence. If required fields/link cannot fit, return `SHORT_REQUIRED_FACTS_TOO_LONG`; the person can supply a faithful shorter display name or choose Article. Do not silently omit a gas cost or alter a deadline.

### 7.3 Article pipeline

Entry points are `ArticlePipeline.run_market` and `ArticlePipeline.run_opportunity`. It does not call the Short Post pipeline or validator:

1. **Admit:** record a distinct Article job, article policy, and expected version.
2. **Prepare article evidence:** market requires at least two configured pairs and enough valid fields for three different factual blocks. Opportunity builds project/free-cost/deadline/supply/verification facts and any verified notes. Unknown fields are explicit. An insufficient evidence set ends with `INSUFFICIENT_ARTICLE_EVIDENCE`.
3. **Build `ArticleBrief` and a deterministic outline:** define title/lead, 2–4 section purposes, the applicable caveat, and closing reflection. This is a local planning stage, not a second model call. Market sections discuss observations and their limits, not causal news explanations. Opportunity sections explain what is free, known conditions, deadline/supply status, and what remains unknown; they do not invent claiming steps.
4. **Construct the article prompt and call the provider:** request `ArticlePlan` with schema version, title, lead paragraph, 2–4 sections (heading, prose paragraphs, selected factual-block IDs), and a closing paragraph. No arbitrary Markdown, raw numbers, raw URLs, or separate fabricated sources list.
5. **Persist and parse:** store the raw response first; parse using the dedicated Article schema. This parser cannot deserialize a `ShortPlan` as an article.
6. **Render article copy:** assemble title, lead, section headings/paragraphs, complete factual blocks, closing, and deterministic source references. Include the observation/verification timestamp and the appropriate source limitations. Build a byte-offset provenance map for all factual material.
7. **Run `ArticleValidator`:** check structure, word/paragraph bounds, coverage, independent voice rules, provenance, and references.
8. **One bounded article repair:** use article-specific errors and the same evidence. Preserve each failed candidate. Never “make it longer” by inventing facts. If 300 words cannot be supported without padding/unsupported claims, end as quality failed and explain that more verified material is needed.
9. **Commit the Article revision and complete Telegram package transactionally:** the package may span several copy messages. Validation is against the full article before splitting.

References and review metadata do not count toward the article word target. A factual block may appear only once unless an explicitly different frame adds information. V1 is an observational article generator, not a news reporter or research discovery agent.

## 8. Validators and precise acceptance rules

Each validator returns a `ValidationReport`: validator name/version, candidate/snapshot/policy hashes, UTC time, pass/fail, measured counts, and all violations with stable rule ID, severity, field/byte range, and an actionable explanation. Do not stop at the first error. Every rule below is blocking unless explicitly described as a human-only check.

### 8.1 Text and character policy

To keep v1 entirely Rust with mainstream dependencies, do not add an unmaintained full twitter-text port or run JavaScript to count length. Adopt a deliberately conservative accepted alphabet:

- Model prose uses printable ASCII plus spaces; Short Post commentary sentences contain no newlines. Articles permit newlines between rendered blocks.
- The only emoji sequences allowed in generated copy are the exact single-scalar characters 🙂, 🤔, 👀, 📝, 🔎, and 🌱. All are charged two X budget units. Zero-width joiners, variation selectors, skin-tone modifiers, flags, keycaps, and all other non-ASCII copy are rejected. At most one allowed emoji is present in the entire output.
- Project labels must have a human-supplied ASCII copy form when necessary. A rejected accented/Unicode label is not silently transliterated. Original labels remain in source metadata.
- Prohibit control characters, bidi overrides, hidden characters, raw HTML/Markdown formatting, mentions, and hashtags in model commentary. Rendered section headings are plain text. Input URLs are canonical ASCII-encoded HTTPS URLs and are inserted by the renderer only.
- Reject tokens resembling links or email addresses outside renderer-owned URL spans, including `://`, `www.`, `@`, a dot adjacent to letters on both sides, and dotted address-like tokens. Apply this to model text **and** literal source labels/descriptions/notes before insertion. Sentence-final punctuation and a single decimal point inside a typed numeric fact are handled separately; arbitrary multi-dot numeric-looking text is not a typed decimal exemption. There are no unrecognized embedded URLs that might expand under X's t.co rules.

For accepted Short Post copy, compute both the Unicode scalar count of the actual full copy and an X-budget upper bound. Every non-URL ASCII character costs one, each allowed emoji costs two, and each renderer-owned URL span costs the greater of 23 and its actual scalar count. Charge spaces and line breaks normally. Require both totals to be at most 280. This is conservative: long links may be rejected even though X would shorten them. It safely handles short links that become 23 units. All accepted text is NFC by construction; no runtime Unicode normalizer is necessary.

Do not call this a full X parser. X's official Unicode, URL, emoji, and normalization rules are documented in [S8]. The implementation's acceptance corpus must establish that no accepted string exceeds the official budget. Supporting arbitrary Unicode or arbitrary model-written URLs later requires a revised design and conformance-tested parser.

### 8.2 ShortPostValidator

| Rule IDs | Exact checks |
| --- | --- |
| SP-SCHEMA | Dedicated ShortPlan schema/version; one known factual frame; no extra/unresolved placeholders, fences, null body, or additional candidates. |
| SP-CHARSET / SP-LENGTH | Accepted alphabet above; final body is nonempty; actual scalar count ≤280 and conservative X budget ≤280, including official link and all whitespace. Review cards are excluded. |
| SP-SENTENCES | Rendered body has 1–3 sentences. The frame is a known sentence; each commentary item has exactly one terminal `.`, `?`, or `!`, no other unprotected sentence boundary, and at most 32 whitespace-delimited words. Protect numeric decimal spans and renderer URLs when checking punctuation. Prohibit exclamation marks under the voice policy. A standalone official-link line does not create a sentence. |
| SP-VOICE | At least one case-insensitive standalone `gue`; reject formal first-person `saya`/`kami`, marketing imperatives, all-uppercase prose tokens over four letters (trusted asset symbols excepted), repeated punctuation, and the prohibited-phrase policy below. |
| SP-EMOJI | Zero or one emoji, from the exact allowlist; its location must be outside factual numeric tokens and URLs. |
| SP-FACTS | Factual frame belongs to the bound evidence; subject/unit/sign/time/venue remain exact; required gas/free/deadline qualifications remain present. A market quote is labeled USDT and Binance; opportunity supply is never called remaining stock. |
| SP-NUMBERS | No digits or number-like/number-word expressions in model commentary. Every digit, decimal, percentage, currency value, date, duration, and digit-bearing project label in rendered copy maps to a trusted fact/frame segment. Verify rendered bytes against independently re-rendered fact frames, not a model-supplied attribution list. |
| SP-LINKS | Only the exact stored official URL can appear in opportunity copy. No new domains, referrals, invented contract addresses, or model sources. Market source URLs are review metadata unless a specific renderer frame includes them. |
| SP-CURRENT | Snapshot age, active opportunity version, verification age, and deadline meet the stage-specific currentness rules in section 10. |
| SP-DUPLICATE | A copy hash already delivered for this format/lane is not sent again automatically. Return a deduplicated outcome referencing that revision. Explicit human resend is a separate audited action. |

### 8.3 ArticleValidator

| Rule IDs | Exact checks |
| --- | --- |
| AR-SCHEMA | Dedicated ArticlePlan schema/version and required fields; 2–4 sections, each with a distinct nonempty heading and 1–3 prose paragraphs; no unresolved references or arbitrary source list. |
| AR-STRUCTURE | Title 5–12 whitespace-delimited words and at most 100 characters; one lead paragraph; sections in the planned order; one closing paragraph; 300–700 words in the main text including factual blocks, excluding title/headings/source references. Count words as nonempty ASCII-whitespace-delimited tokens containing at least one letter or digit. No prose paragraph exceeds 120 words. |
| AR-VOICE | At least one standalone `gue` in lead or closing; apply the article's own first-person/phrase/punctuation checks to all authored text. Plain Indonesian prose, no promotional headline, unsupported authority, or first-person invented experience. |
| AR-CHARSET / AR-EMOJI | Apply the accepted alphabet to the full article; at most one allowed emoji, outside title, source URLs, and fact tokens. There is no 280-character article limit. |
| AR-COVERAGE | Market: at least three distinct factual blocks covering at least two pairs, with an explicit exchange/quote/time scope and no market-wide extrapolation. Opportunity: include what is free, costs, deadline or explicit unknown, total supply or explicit unknown, and verification/source limitations. |
| AR-PROVENANCE | Every block and reference resolves to the bound ledger; full factual sentences are reproduced exactly. Subject/unit/window/sign/source must match; reject invented reasons for price moves and claiming steps absent from verified notes. |
| AR-NUMBERS | Independently scan the title, prose, headings, and closing for forbidden numeric expressions; after rendering, every numeric span has a valid source map. No new ratios, comparisons, rounded quantities, countdowns, or forecasts. |
| AR-REFERENCES | Deterministic source section contains the actual provider/data URL or verified official/evidence URLs, the observation/verification timestamp, and no fabricated source. Links are not fetched. |
| AR-CURRENT | Article-specific delivery/review age bounds and the same active-opportunity checks apply. |
| AR-REPETITION | Reject exact duplicate headings, factual blocks, or prose paragraphs; reject a paragraph repeated after ASCII case/whitespace normalization. Do not accept a padded repetition to meet 300 words. |
| AR-DUPLICATE | Previously delivered full-article copy hash is deduplicated for this format/lane; splitting it differently does not create a new article. |

### 8.4 Phrase policy and the human semantic gate

The initial versioned prohibited phrase set covers, case-insensitively with word boundaries and normalized whitespace:

- Hype and guaranteed returns: `to the moon`, `moonshot`, `100x`, `cuan pasti`, `pasti cuan`, `profit dijamin`, `dijamin profit`, `auto cuan`, `kesempatan emas`, `jangan sampai ketinggalan`, `buruan`, `wajib ikutan`, and `pasti dapet`.
- Price forecasts: `bakal naik`, `akan naik`, `pasti naik`, `bakal turun`, `akan turun`, `target harga`, `prediksi harga`, and `harga berikutnya`.
- Financial instructions: `beli sekarang`, `jual sekarang`, `serok`, `all in`, `all-in`, `entry sekarang`, `buy the dip`, and `financial advice` presented as an instruction. A disclaimer is not an exemption for advice elsewhere.
- Unsupported causality/authority: `karena berita`, `menurut analis`, `confirmed profit`, and invented personal actions such as `gue udah beli` or `gue sudah klaim`.

The numeric-expression scanner rejects raw digits in authored prose and standalone Indonesian/English cardinal, ordinal, scale, fraction, and count words, including zero/nol, satu through sembilan, puluh, belas, ratus, ribu, juta, miliar, triliun, pertama/kedua-style ordinals, setengah, seperempat, sepasang, and common numeric slang such as cepek/goceng. Compound words and spelled-out English numbers are covered by explicit test fixtures. Digit-bearing verified names are inserted as trusted entity segments, not accepted as an excuse to write digits in commentary.

These deterministic checks can prove byte/length/schema/provenance properties. They cannot prove that every paraphrase is Indonesian, natural, non-hyped, non-advisory, or semantically true. The review card therefore requires the human to assert: the voice sounds like them, the factual meaning matches the sources, no hype/prediction/advice slipped through, and the draft is still timely. Automated passing state is `validated`, never `human_approved`. Semantic failures found by the human are rejected or edited and expand the policy corpus. This limitation is part of the acceptance tests, not a promise of automatic semantic perfection.

## 9. Human adjustments and revision semantics

The person can reply to the review card with `/edit <draft-id> <revision>` followed by the replacement text. Short edits fit one Telegram message. Articles can be edited through the CLI using a local UTF-8 file; no document-download handler is needed in v1. `/regenerate <id> <revision>` requests a new model attempt instead of a manual edit.

Human replacement text goes through the same format's dedicated validator and the original evidence ledger. Parse it into the corresponding output structure, recognize exact renderer-owned factual sentences/paragraphs, and reconstruct the source map. Unrecognized factual/numeric material fails validation. The person may adjust commentary and organization; changing a numeric fact requires corrected verified input or a fresh market snapshot. Explain the offending span and known source values rather than silently rewriting it. Edits made directly in X remain outside the application's knowledge.

Revisions are immutable and numbered per draft. A proposed human edit is stored with author kind `human`, actor ID, parent revision, raw submitted bytes, and its validation report even when it fails. Only a passing edit becomes the current revision and gets a new delivery package. A failed edit leaves the previous current revision intact.

Every review action names the draft and expected revision and uses a compare-and-swap on the stored state version. A stale button/edit cannot approve another revision. On a passing edit, cancel unsent parts for the old revision, preserve sent messages, and queue an idempotent status-card update marking the old copy superseded. An already-dispatched send may still land; its result is attached to its original revision and never treated as current approval.

Regeneration creates a linked new draft/job and retains the old one. It does not remove a ready or shared draft, or silently inherit its approval. Mark an old undecided draft superseded only when the replacement validates and the requested old revision is still current and undecided; otherwise keep both and record the conflict. An invalid replacement does not destroy a useful earlier draft.

For an editable Article export, use a deliberately small line-based input format: one `# ` title line, a lead paragraph, 2–4 `## ` section heading lines with their paragraphs, then a required `## Penutup` closing section. An optional `## Sumber` block is ignored as editorial input and regenerated from the ledger. These markers are an edit-file envelope; the copy renderer removes them. Factual paragraphs must remain byte-exact. `export --editable` emits this template. No Markdown parser is used, and Markdown inside prose remains prohibited. Short edits are plain copy text with an optional trailing official-link line; the parser protects known fact and URL spans before splitting commentary sentences.

## 10. SQLite, lifecycle, audit, and recovery

### 10.1 Database and transaction rules

Use `state/sq-alpha.sqlite3` on a durable local disk, with `journal_mode=WAL`, `synchronous=FULL`, `foreign_keys=ON`, and a 5-second busy timeout on each writer connection. Verify that the requested settings took effect. SQLite's WAL mode and FULL synchronization provide the required commit behavior when the local storage honors synchronization [S9]. Do not place the live database on NFS, a synchronized cloud folder, a temporary filesystem, or a multi-host shared volume.

On Linux create the state/backup directory with mode 0700 and secret/state/backup/export files with mode 0600; report incompatible permissions without printing contents. Public source code/settings can remain readable normally. A canonical private audit export may contain draft text and actor/chat data and must be labeled private; a diagnostic export is separately redacted. Reading user-supplied content for a command happens before inbox insertion, and the bounded bytes are stored in that command: the controller never later reopens a path whose contents could have changed.

Hold a standard-library exclusive file lock on `state/run.lock` for the controller's lifetime. A second controller fails immediately with a readable “already running” error. This is an operating-system lock, not an untrusted stale PID file; never delete it to override a held lock. The lock releases on process death. Canonicalize the state path before locking so two spellings of the same directory do not start two owners. Initialization/migration/restore acquire this lock; ordinary command insertion relies on SQLite transactions.

All domain state changes use repository operations that commit the state mutation, necessary audit event, metric counter changes, and any new outbox rows in **one** transaction. Do not open transactions across HTTP calls. Store IDs as signed 64-bit SQLite integers, revision numbers as bounded positive integers, timestamps as UTC epoch milliseconds, decimals as canonical text, and structured payloads as versioned UTF-8 JSON or raw bytes. Date/string conversion occurs at the adapter boundary.

Schema migrations have increasing integer versions and a stored checksum; apply them in order inside transactions under the process lock. Take a backup before an upgrade. An unknown newer schema or changed checksum is a startup error, not grounds to recreate state. Parameterize SQL. Disable arbitrary extension loading.

### 10.2 Logical schema

The following table defines required entities and critical fields/constraints. The implementer may add indexes and mechanically necessary fields, but must preserve these transaction and uniqueness boundaries.

| Entity | Required records and invariants |
| --- | --- |
| `service_state` | Schema/installation ID, review namespace, Telegram bot ID and next offset, configuration/policy versions, last healthy tick, restore epoch, active catalog snapshot, service breakers and pause reasons. Secret values are never stored here. |
| `schedules` | ID, enabled flag, version, format, lane, optional opportunity ID, local hour/minute, allowed weekdays, fixed offset, activation time and evaluation cursor. |
| `schedule_slots` | Schedule ID/version, scheduled UTC instant, disposition, job ID or skip reason. Unique `(schedule_id, scheduled_at_utc)` across schedule versions so editing a schedule cannot rerun an already consumed instant. |
| `command_inbox` | Request ID, command schema/type, bounded payload, submitted/processed times, expected revision, status/result, and actor kind. Unique request ID. Only this table is writable by ordinary mutating CLI processes. |
| `jobs` | ID, format, lane, origin command/slot, parent replacement job if any, bound snapshot, stage, expected state version, attempts used, candidate completions used, not-before time, absolute expiry, current attempt, and terminal reason. Unique admitted command/slot reference. |
| `source_snapshots` | Immutable raw/normalized evidence and fact ledger, lane, source, schema/normalization versions, timestamps, non-secret request fields, hashes. Deduplicate identical normalized content without discarding observation/fetch metadata. |
| `opportunities` | Stable external opportunity ID, current immutable source version, active/revoked flag, catalog import ID and version hash. Source snapshots retain every historical version. |
| `drafts` | Stable ID, format/lane, originating job, current validated revision reference, lifecycle state and state version, parent/replacement references, created/expiry times, deduplication reference if any. Format is immutable. |
| `short_revisions` | Draft ID/revision, candidate/plan/raw submission, rendered copy, segment source map, evidence and prompt/validator/policy versions, content hash, author kind, validity and timestamps. Unique `(draft_id, revision)`; only for Short Post drafts. |
| `article_revisions` | The corresponding independently typed Article fields, full article and references, structural plan, word counts and source map. Unique `(draft_id, revision)`; only for Article drafts. |
| `attempts` | Stage/operation ID, job or outbox owner, request/prompt hash and bounded non-secret prompt, started/finished times, outcome and certainty, effective limits, HTTP/provider request IDs, returned model, finish category, raw response/candidate, usage/cost if supplied, retry classification. Every dispatched operation first gets a committed intent. |
| `validation_reports` | Owner format/revision/attempt, schema/policy versions, full rule results and measured values; never overwrite a failed report with a repaired pass. |
| `outbox_deliveries` | Draft/revision, package hash, destination installation/chat fingerprint, state, current ordered part and expiry. Unique `(draft_id, revision, package_purpose)` for ordinary delivery. Explicit resends have a new resend generation and actor reference. |
| `outbox_parts` | Delivery ID/sequence, purpose, exact bounded payload, copy-body byte range if applicable, payload hash, pending/sending/sent/uncertain/failed/canceled state, not-before, attempts, Telegram message ID and acknowledgment source. Unique `(delivery_id, sequence)`; known-sent parts cannot return to pending automatically. |
| `telegram_inbox` | Bot/update ID, raw bounded update, received time, command parsing result, actor/draft/revision, handled/discarded outcome. Unique `(bot_id, update_id)`. Processing and any resulting state/outbox changes commit together. |
| `audit_events` | Monotonic event ID, UTC time, event schema/type, actor, entity references, state before/after, reason code, snapshot/revision/attempt/delivery references, content/prompt/policy hashes, and bounded structured details. Append-only in application operations. |
| `metric_totals` | Durable bounded-label counters and latency buckets; update with the related outcome transaction. Gauges derive from state queries. |

Indexes cover due jobs `(stage, not_before)`, due outbox parts `(state, not_before)`, current undecided drafts, unprocessed command/inbox rows, evidence hashes, content hashes, and audit entity/time. Cross-table revision references must be checked by the repository transaction and tested; a draft may reference only its own format table and a passing revision. Use database constraints/triggers where possible and do not rely solely on deserialization.

Raw responses are kept before validation, including malformed/partial bodies actually received within bounds. Oversize bodies have an explicit rejected-body record with limit, bytes observed, and a hash of the bounded captured prefix; do not claim it contains the complete response. The audit references all candidate records. Failed parsing and failed edits are part of history, not files to delete.

### 10.3 Distinct work, review, and delivery states

Keep these state machines separate; a Telegram acknowledgment is not human approval.

| Machine | States and normal transitions |
| --- | --- |
| Generation job | `queued` → `preparing` → `fetching` when needed → `evidence_ready` → `generating` → `candidate_saved` → `validating` → `validated` or `repair_queued` → another `generating`; terminal `quality_failed`, `input_failed`, `expired`, `canceled`, `deduplicated`, or `complete`. `retry_wait` and `blocked` retain the exact resume stage. `complete` means a passing revision/outbox is committed, not delivered or approved. |
| Draft review | `working` → `awaiting_delivery` → `awaiting_review` → `ready` → `shared_reported`. Other explicit states: `blocked`, `delivery_uncertain`, `rejected`, `expired`, and `superseded`. A failed edit does not move a passing current revision. A new passing revision resets prior ready assertions and returns to delivery/review. |
| Delivery package | `pending` → ordered `sending`/`sent` parts → `delivered`; branches `retry_wait`, `uncertain`, `failed`, `expired`, `canceled`. Only all acknowledged parts make the package delivered. |

Human rejection is terminal for that revision's review. A later regenerate action creates a linked new draft. `shared_reported` is a human assertion with actor/time and optional supplied public URL stored as text; the application never fetches X to confirm it. Drafts never implicitly become shared because enough time passed, a button was shown, or a send succeeded.

Currentness rules are deliberately different from historical truth:

| Content | At generation | Before copy delivery | Before ready assertion |
| --- | --- | --- | --- |
| Market Short Post | Source close time ≤15 minutes old. | Source close time ≤30 minutes old. | Source close time ≤2 hours old. |
| Market Article | Source close time ≤15 minutes old. | Source close time ≤6 hours old. | Source close time ≤24 hours old. |
| Opportunity, both formats | Active matching source version; verified within 24 hours; deadline still future if known. | The same checks again. | The same checks again. |

Check deadlines/currentness before every unsent copy part and before the final review-controls message. If an article becomes stale after partial delivery, cancel the rest and mark the package incomplete/expired with a status correction; do not show actionable ready controls. Historical facts remain archived. Sharing can be recorded after expiry through CLI `--shared-at <RFC3339>` or Telegram `/shared <draft-id> <revision> <RFC3339>` when the person reports an earlier manual action. Require a stored passing revision and an asserted time between that revision's creation and now; record the supplied time, receipt time, actor, and whether prior ready review existed. The audit marks it a historical self-report, without asserting contemporaneous approval or reviving an expired draft as current. A timestamp-free shared action still requires the current ready state.

### 10.4 Audit events and retention

At minimum record: configuration/schedule activation, command admission/rejection, catalog import/revocation, slot admission/skip, source request/result, evidence binding, model attempt start/result/unknown, candidate saved, validation failed/passed, repair requested, revision proposed/current/superseded, deduplicated draft, outbox enqueue, each send start/result/unknown, retry scheduled/exhausted, quota/breaker changes, review ready/reject/edit, human shared report, expiry/cancellation, startup reconciliation, migration, backup, and restore.

For each generated draft, an operator can answer: what evidence was used, exactly what prompt/model answered, all candidate outputs received, why each failed or passed, what revision was sent where, whether delivery is proven or uncertain, who reviewed it, and its last known fate. Full raw prompts and candidates stay in restricted local storage; routine logs contain references and hashes. Audit tables reject application-level update/delete through triggers; this is accidental-mutation protection, not tamper-proof storage against someone who controls the database file.

Do not automatically purge canonical draft/candidate/audit history in v1. Keep the full history until the person explicitly exports/archives an installation. Backups retain the latest seven successful daily snapshots plus one pre-migration snapshot. Audit/queue JSONL and text files are exports, never inputs to live-state reconstruction. Log retention belongs to the operator's journal/log collector, independent of durable audit retention.

### 10.5 Crash and ambiguity recovery

Startup acquires the lock, checks schema and SQLite `quick_check`, verifies installation/bot identity, and records a startup event. A failed integrity check opens no writable worker loop; report the backup/restore path. Reconcile before admitting new scheduled work:

1. Reprocess unhandled CLI/Telegram inbox rows idempotently. Resume deterministic stages from saved evidence/candidates. Do not regenerate an already stored response merely because validation had not finished.
2. A market GET left in flight is safe to retry under freshness, budget, and backoff rules. Preserve the original unknown request record.
3. A model POST left in flight becomes `outcome_unknown`; count its reserved local attempt budget as spent. If the candidate was persisted, resume parsing/validation. Otherwise a bounded new attempt may run after cooldown and within all caps, with a distinct attempt ID. Do not pretend it is the same generated text or that the first request was free.
4. A Telegram part left `sending` becomes `uncertain` even if it might never have left the machine. Do not automatically replay it. Known-sent parts retain their message IDs; still-pending parts can resume after the uncertain predecessor is reconciled.
5. Reevaluate evidence currentness, opportunity revocations, job expiries, and draft review expiries. Never restore a stale ready state as current.
6. Resume persisted retry/breaker due times and quotas. Rebuild gauges from rows. Ensure a replayed slot or command cannot create a second job/outbox.

There are unavoidable external-effect boundaries: a provider can finish before a response is durably received, and Telegram can accept a message before its acknowledgment is committed. The application guarantees committed intent and an explicit unknown outcome for these windows. It cannot guarantee recovery of bytes never saved or exactly-once remote delivery without remote idempotency. It must not claim otherwise. No draft is shown, exported as accepted, or sent before its candidate and passing validation are committed.

If a result cannot be committed because storage becomes full/read-only, stop new external dispatch immediately. Keep the current response in bounded memory while attempting the configured local storage retry; after a fatal exit, the persisted intent remains unknown. Do not send an unrecorded draft or report successful audit persistence.

### 10.6 Backup and restore

Create backups with SQLite's online backup API, not by copying only the live main file [S10]. The controller commits a backup intent and dispatches it to the content worker in an idle content slot. Using its dedicated backup connections, the worker copies into a new temporary backup database in the state backup directory in bounded page steps, finishes the API operation, runs integrity verification, fsyncs the result, atomically renames it, and syncs the directory. It reports the checksum, schema version, snapshot/start and completion times; the controller records the result in an audit event. The controller and Telegram workers remain available during the copy. Backups have a five-minute operation timeout and may be attempted once more on the next idle slot; persistent failure is visible. A backup failure does not destroy the previous valid backup. Only clean up excess old backups after the new one verifies.

Admit one maintenance backup daily at 00:15 UTC, catching up once after downtime. It has priority over another generation dispatch once due; an already-running network operation finishes first. Do not take a backup every tick during a failure. Manual backups and pre-migration offline backups use the same verified-copy procedure. This is maintenance scheduling, separate from editorial slots and their draft freshness windows.

Checkpoints use SQLite's normal WAL auto-checkpoint at 1,000 pages, with a passive checkpoint after the daily backup; a busy reader defers it. Do not remove WAL/SHM files manually. A large WAL/slow checkpoint appears in metrics.

Restore is offline under the process lock. Preserve the current database and its recovery files as an incident snapshot; verify the backup before replacing state. Rotate an 8-byte random review namespace, pause generation, and mark all deliveries/reviews that could have changed since the backup as requiring reconciliation. Do not automatically resend messages or accept old Telegram buttons. The operator reconciles visible messages and any self-reported sharing, then explicitly resumes generation. New review cards use the new namespace. Restore cannot recover review events never included in a backup; record that gap rather than inventing fates. Test restore using an actual backup, not just opening the original database again.

## 11. Scheduler specification

Schedules admit generation jobs only. They never approve drafts or trigger X actions. Persist schedules and their evaluated slots in SQLite; a restart reads them instead of resetting daily counters.

The main loop calculates due instants from local fixed-offset hours/weekdays, then converts to UTC. Store each slot's absolute UTC instant. Compare wall-clock movement against monotonic elapsed time; a jump of more than five minutes pauses new schedule admission and source-currentness decisions until the next healthy diagnostic or explicit operator resume. Continue receiving review messages and recording historical dispositions, but do not claim fresh evidence during clock uncertainty.

On a normal tick or restart:

1. Find unevaluated slots after a schedule's activation/evaluation cursor and at or before now. Schedules do not backfill dates before their activation.
2. Within a single transaction, insert the unique slot disposition and either its job or a skip/defer reason. Advance the cursor only in that transaction.
3. Catch up only the latest missed slot per schedule, and only if no more than 30 minutes late. Older missed slots become `skipped_missed`; do not generate an old day's market commentary in a burst. Schedule evaluation may summarize skipped ranges in audit details while still ensuring the evaluation cursor prevents replay.
4. If the queue/budget/undecided cap is reached, persist `deferred_capacity` for that slot, with the same 30-minute admission cutoff; recheck it without creating a second slot. When the cutoff passes, mark it skipped with the actual reason. It is not a new slot on every tick.
5. Dispatch admitted jobs by not-before time and stable job ID, with review/delivery processing ahead of generation admission. A retry does not reserve the content worker while waiting.

Persist a deadline for every admitted job. Market Short Post preparation has a 30-minute total job lifetime; Market Article has 6 hours. Opportunity jobs expire at the earlier of 6 hours after admission, verification expiry, or known deadline. A daily provider reset later than a job's lifetime expires the job; the next day's schedule requests fresh content. On-demand work follows the same evidence/deadline bounds.

After each controller turn, process up to 100 inbox/command events and at most one dispatch per worker, then yield to a bounded wait of at most one second. Expiry and retry scans happen each second; health metrics/logs update each minute. Network stalls cannot block the scheduler thread. Worker saturation delays work and is measured rather than spawning more threads.

Schedule edits increment the version and affect only future unconsumed instants. Disable/enable actions are audited. A manual draft command has its own idempotency ID and never mutates a recurring slot's identity.

## 12. Retry, deadlines, and resource bounds

Persist attempt counts and `not_before` timestamps before releasing work. Workers make one attempt and return; no worker sleeps through backoff. Jitter is deterministic for a given persisted operation/attempt using a SHA-256-derived fraction so restart does not continually select a shorter delay. Separate services have separate breaker states.

| Operation/error | Retry policy and bound |
| --- | --- |
| Market GET: timeout, connection failure, 408, 429, 5xx | At most 3 dispatched attempts per acquisition. Delays after failures are 60 and 120 seconds plus 0–20% jitter. Honor a larger valid Retry-After. Preserve one-request/minute spacing. Never continue past job expiry or use invalid stale data as a success. |
| Market GET: 400, invalid symbol/schema, wrong units/data | Permanent input/configuration failure. Fix configuration or wait for a new request after a deliberate source fix; no blind retries of a malformed payload. |
| Market 418 ban / 403 or 451 restriction | Respect ban Retry-After, or block the source and surface the actual reason. Do not evade restrictions with alternate hosts/proxies. No automatic change of evidence source. |
| Model POST: transient transport, timeout, 408, ordinary rate-limit 429, 5xx | At most 3 dispatched completion POSTs for the entire job, including its possible repair. Backoff is 15 then 45 seconds plus 0–20% jitter, bounded below by request spacing, Retry-After and any breaker. Unknown outcomes count as dispatched attempts. |
| Model response parsed, but editorial/schema failure | At most one content repair and at most two candidate-producing responses. A schema-bad or length-finished response is recorded as a candidate-producing response for this bound. A transport failure is not an additional editorial repair. Total POST bound 3 and daily bound 8 still win. |
| Model daily quota exhausted | Persist account reset time if known; otherwise wait until the next UTC day plus five minutes. No immediate quota retry, model swap, or quota-increase request. Expire jobs that cannot remain timely. |
| Model 401/403, paid/ineligible 402, unavailable model, unsupported required capability, substituted model | Block generation until the cause is corrected. Retain the credential reference and diagnostic, never the secret. Content/model configuration changes require a new attempt, not transient retry classification. |
| Telegram explicit flood-control rejection | Retry the same unsent part after `parameters.retry_after`, or HTTP Retry-After if larger, plus 1 second. At most 5 known-rejected send attempts for a part, within expiry. |
| Telegram definite pre-dispatch failure | Retry at 5, 20, 60, then 120 seconds plus 0–20% jitter, at most 5 total attempts. “Definite” means dispatch did not begin; do not guess this from a generic socket timeout. |
| Telegram send with timeout/reset, malformed success, HTTP 5xx, or crash after dispatch | Mark the part `uncertain`; no automatic resend. Human reconciliation or explicit resend is required. A returned `ok=false` error can be classified as definitely rejected only when the parsed error is a documented rejection. |
| Telegram 400 bad payload / 401 bot token / 403 forbidden or blocked | Terminal delivery/configuration blocker. No repeated content regeneration. The stored valid draft remains available locally. |
| Telegram getUpdates transport/5xx | Safe read retries at 5, 15, then 60 seconds, capped at 60 seconds, with 0–20% jitter. Continue indefinitely while running; retain the durable offset. Auth errors or webhook conflicts block this receiver until corrected. |
| SQLite busy/locked | Let the 5-second busy timeout finish; retry the local transaction up to 3 times with waits of 100 and 300 ms. No remote dispatch until the intent/result transaction succeeds. Other database I/O/integrity/full errors stop external dispatch. |

`Retry-After` accepts delta seconds or an HTTP date; persist the resulting UTC time. Use the maximum of service delay, backoff, request-spacing window, and breaker-open time. A delay beyond the remaining job/delivery lifetime yields an expiry record, not an earlier request. A malformed header uses local backoff and records that parsing failed. Never cap a valid server minimum downward.

For market and provider services, three consecutive transient failures open that service's breaker for five minutes. Afterward allow one half-open operation. Success closes it; failure reopens it for ten minutes, then at most thirty minutes on repeated failed probes. Job attempt limits still apply; another eligible job can supply a half-open probe, but idle breakers do not generate extra paid/model POSTs. Authentication/daily-quota states are separate persistent blockers, not endlessly half-opened breakers. Telegram has its own receiver and send blockers so an uncertain send cannot stall incoming review actions.

The local daily model counter is reserved transactionally **before** dispatch. Do not decrement it on a lost response or failure. Read live usage/held quota when supported before the first POST and after a quota error, and at most every fifteen minutes otherwise. If current free eligibility or necessary quota fields are unknown at startup, diagnostics block generation until a valid live contract is established; review of existing drafts still works. Account traffic outside this application can exhaust its allowance, so a server rejection remains authoritative. Do not claim an exact remaining-dollar guarantee from a stale preflight read.

Count all metadata read attempts separately from completion attempts, bound them to one start per ten seconds, and apply read backoff delays of 15 and 45 seconds with at most 3 attempts per refresh. After exhaustion, wait at least 120 seconds before a newly scheduled refresh, still subject to the breaker and fifteen-minute healthy cache policy. A metadata outage never triggers a sample completion as a health probe. Telegram read-only setup methods use the receiver's read-backoff classification with at most 3 attempts per startup/doctor operation.

## 13. Telegram delivery and human review

### 13.1 Client and outbound package

Use `reqwest::blocking` directly against `https://api.telegram.org/bot<TOKEN>/<method>`, with redirects disabled. Required v1 methods are `getMe`, `getChat`, `getWebhookInfo`, `getUpdates`, `sendMessage`, `answerCallbackQuery`, `editMessageText`, and `editMessageReplyMarkup`. Do not depend on a large Telegram framework or implement inbound HTTP webhooks. A configured existing webhook is a diagnostic blocker; do not silently delete it.

Send/edit/callback requests have a 5-second connect and 10-second overall timeout; read-only setup calls have a 15-second overall timeout. All Telegram operations share the sender's one-request-per-second chat budget, except independent long polling and read-only setup. Callback acknowledgments have priority over queued copy sends and are sent through the sender, with no controller HTTP. Persist review state first; a delayed callback UI acknowledgment does not invalidate an already committed action.

`sendMessage` uses plain text, no `parse_mode`, disabled link previews, ordinary unpaid delivery, and content forwarding/copying allowed. No payment, paid broadcast, secret-bearing links, external action buttons, or X compose links are included. Parse the full Telegram response envelope: HTTP success alone is insufficient. Store returned `chat.id`, `message_id`, date, and payload hash only after `ok=true` with a valid matching message. IDs use signed 64-bit storage.

Each validated revision creates a stable ordered package:

1. **Review card:** draft ID/revision, format/lane, evidence time, currentness limit, a short provenance summary, delivery/part IDs for reconciliation, and clearly labeled review instructions. No ready button yet. It may include official/evidence links; these are outside the copy body. Reserve part IDs before finalizing the card payload in the package transaction.
2. **Copy message(s):** Short Post copy is one message containing exactly the validated body with no added label. Articles are split at paragraph boundaries, falling back to whitespace, then Unicode scalar boundaries only if necessary. Each article part has a labeled, non-copy header with draft/revision and part index. Store both envelope and exact body byte ranges.
3. **Review controls:** only after all required copy parts are acknowledged, send a final card with `Siap disalin`, `Tolak`, and `Revisi` controls, full-copy hash/counts, and the human checklist from section 8.4. Show `Sudah gue bagikan` after the ready assertion. Ready never triggers another external destination.

Telegram permits 1–4096 characters for sendMessage [S11]. Limit each envelope to 3,500 UTF-16 code units as a conservative bound, including headers, whitespace, and links. Count actual payload units, not bytes and not X budget. No UTF-8 code point or URL is split. For pathological indivisible spans that do not fit, fail packaging; do not silently truncate. Reconstructing the ordered copy-body ranges must exactly match the validated full copy hash. The Article word/structure validation runs before splitting; every part also gets an envelope/size check.

Send at most one part per second to the configured chat. A previous part must be known-sent before dispatching the next. Acknowledgment of the final controls message moves the draft to `awaiting_review`. Successful transport alone never sets `ready` or `shared_reported`.

### 13.2 Incoming updates and durable acknowledgment

The receiver calls `getUpdates` with `timeout=10`, limit 20, explicit allowed types `message` and `callback_query`, and the last **durably stored** offset. HTTP connect timeout is 5 seconds and overall timeout 20 seconds. Do not use negative offsets or discard a backlog on normal startup. Telegram confirms updates when a later offset is requested, and keeps them at most 24 hours [S12].

For every batch, the controller transactionally inserts the bounded raw updates into the deduplicated inbox and stores the next offset as highest update ID in that batch plus one. It acknowledges the receiver only after that commit. Inbox handling can happen afterward and is idempotent. Gaps in update IDs are normal; do not wait for contiguous IDs. Ignored unauthorized/irrelevant updates get a handled outcome so they cannot poison the inbox forever. On a commit failure, the receiver does not advance its offset.

Do not assume IDs increase forever: Telegram documents a randomly selected next ID after at least a week without new updates [S12]. Store the last nonempty-batch time. Once there has been no received update for 24 hours, or after a downtime exceeding retention, poll with offset omitted until a nonempty batch is durably received, then adopt that batch's next offset, even if lower than the historical cursor. Omitting offset requests the earliest unconfirmed updates and does not discard them. Continue inbox deduplication; do not take the maximum with a week-old cursor and accidentally acknowledge an unseen lower-ID update. Record this idle-cursor transition once, not every empty poll.

Only the configured private user/chat can mutate drafts. Callback payloads include the installation's random review namespace, draft ID, revision, and small action code; cap the ASCII payload to Telegram's 64-byte callback bound. Use an 8-byte random namespace rendered as 16 hex characters; the worst allowed numeric IDs/revision/action still fit. Namespace plus revision/state checks reject old-installation/old-revision buttons; authorization is still mandatory. The namespace is not treated as a credential.

Store a callback update before attempting `answerCallbackQuery`. A callback acknowledgment is UI feedback and idempotent enough to retry separately; failure to answer it must not replay the actual review transition. Handle repeated button presses and repeated update batches by inbox ID and state-version checks. Acknowledge a stale action with a short explanation and link/reference to the current local draft ID, without approving anything.

An outage longer than Telegram's retention can lose human actions. Reconnection records this exposure; unresolved drafts remain unresolved, and the human can repeat an action or use the CLI. Never infer rejection or approval from missing updates. Do not process edited user messages as new review commands: a submitted edit creates a new application revision through `/edit`.

### 13.3 Uncertain delivery and reconciliation

Telegram Bot API sendMessage has no client-provided idempotency key or general bot message-history/getMessage endpoint in the documented method [S11]. A local outbox key deduplicates local intent, but cannot close the crash window after remote acceptance. Use the explicit `uncertain` state from section 12.

The operator can reconcile a visible message by replying to that exact bot message with `/found <part-id>`. Validate the authorized user's chat, the replied-to sender's bot ID, and the replied-to text against the saved part payload hash. A match supplies positive acknowledgment and the message ID, permitting the next part. A message absent from a chat view is not positive proof that it never existed. If the person elects `/resend <part-id>` or the equivalent CLI action, record their decision and create another attempt/resend generation; warn in that concrete command response that a duplicate may appear. This is a delivery choice, not a request to approve code changes.

An explicit resend cannot inherit human approval for a newer revision. Never resend parts already known-sent just to repair another part. An incomplete article has no ready controls. Locally valid content remains available through `show`/export during a Telegram outage; it does not need to be regenerated when delivery recovers.

Status changes use edits to known card message IDs, which are idempotent targets: “message is not modified” is success. A lost edit acknowledgment may be retried against that same ID; it does not create another copy message. If a status card was deleted or is no longer editable, retain the local truth and enqueue one separately tracked replacement-status notification. Its own uncertain send follows the same reconciliation rules. Never automatically delete old copy messages or audit rows.

## 14. Observability and operational behavior

### 14.1 Structured logging

Use `tracing` and JSON `tracing-subscriber`, emitting one structured record per significant operation/state transition to stderr. Standard fields: UTC timestamp, level, event name, binary/config/policy versions, process run ID, job/draft/revision/attempt/delivery IDs, stage, lane/format, outcome/reason, elapsed milliseconds, retry count/not-before, HTTP status, sanitized provider request ID, and content hash. A minute heartbeat reports queue counts, oldest age, service breaker/worker states, and last poll/tick time.

No full prompts, copy bodies, raw updates, API keys, token URLs, environment dumps, or chat IDs in routine logs. Chat destinations use a short SHA-256 fingerprint. Raw HTTP error displays must be translated, since reqwest errors may include the request URL. Do not log headers or even a token's prefix. A redaction regression test injects recognizable secret sentinels into success and failure paths, including Telegram URLs, and searches all captured logs/errors/metrics/exports meant for diagnostics.

The database audit is authoritative when a log line is lost during a crash. A logged “request sent” is never evidence of model completion, delivery acknowledgment, or human approval. Important operator messages use stable codes and plain English; the content draft voice remains casual Indonesian.

### 14.2 Basic metrics without another service

Durable counters and fixed latency buckets are updated with related state transactions; gauges are database queries. `sq-alpha metrics` prints Prometheus text. No web server, exporter crate, distributed trace backend, or telemetry account is required.

| Metric family | Required examples |
| --- | --- |
| Work and age gauges | Pending/due/blocked jobs, undecided drafts, pending/uncertain delivery parts, oldest eligible job age, oldest review age, active worker flags. |
| Generation counters | Jobs admitted/completed/failed/expired/deduplicated by bounded format/lane/reason labels; repair requests and exhausted retries. |
| Provider counters/buckets | Requests by normalized outcome, duration buckets, tokens/reasoning tokens only when reported, local daily attempts/reservations, known reported cost with separate unknown-cost count, quota and breaker changes. |
| Source quality | Fetch/cache-hit/rejected/stale counts, source age, last successful fetch. |
| Validation | Candidates passed/failed by validator and stable rule family; scalar/X budget and article word-count observations. |
| Telegram | Poll/send attempts by normalized outcome, response latency, uncertain outcomes, duplicate inbox updates, authorized/stale/rejected review actions. |
| Recovery/storage | Reconciled in-flight operations, startup count, last tick/poll/backup timestamps, database/WAL bytes, checkpoint/backup duration and failures. |

Never use draft IDs, URLs, provider request IDs, full model messages, or unbounded error strings as metric labels. Use known enum labels; map unknown errors to an `other` label and keep details in the audit. Metric counters survive process restarts; process-uptime/worker gauges appropriately reset. Percentiles can be approximated from fixed buckets; do not average per-request percentiles.

### 14.3 Health, shutdown, and disk pressure

`doctor` distinguishes “configured,” “live reachable,” “free/model eligible,” “Telegram recipient ready,” “generation paused,” and “stored drafts still reviewable.” It must not report overall healthy just because the process exists. `run` startup can keep the review subsystem alive while a provider is blocked; it records the generation pause and exposes it through CLI/logs. Bound pending drafts so a long delivery/review outage does not create unlimited content.

Use a Ctrl-C/SIGTERM handler that only sets an atomic stop flag. Stop new admissions/dispatches, persist a stopping heartbeat, allow already-started network work to return within its configured timeout, persist results, then join workers. The receiver's at-most-20-second request bounds polling shutdown; a completion can take up to 180 seconds. A supervisor termination grace should be at least 200 seconds. A forced kill at any point must still recover correctly through stored intents; graceful shutdown is an optimization, not the durability mechanism.

Sample main/WAL file sizes each minute. At the soft database bound, pause generation and explain how to back up/export/archive to a fresh installation. A file-size bound is not a guarantee of free disk; write errors are handled as actual storage faults. Continue committed review updates if writes succeed, and never drop historical candidates to make space silently. No promise is made that a single disk survives device loss; backups provide a separate recovery artifact and should be copied to operator-controlled durable storage.

## 15. Dependency choices and build contract

The implementation must use the supplied Rust 1.100.1 toolchain. It is not on default PATH: every documented or automated build/test command must call `$HOME/.cargo/bin/cargo` directly or explicitly set PATH for that command. Do not assume a prior shell export persisted. Commit the application's eventual Cargo.lock; use `--locked` in verification/release commands. Select compatible patch releases during implementation, resolve once, and record the exact versions in that lockfile.

These are the only planned direct runtime crates. Series/features are a starting compatibility target, not a claim that a build was run during this phase.

| Dependency | Planned series / features | Why it is necessary |
| --- | --- | --- |
| `reqwest` | 0.13, default features off; `blocking`, `json`, `rustls` | Mainstream blocking HTTPS for the market source, Coarena, and Telegram; reusable clients, deadlines, TLS, controlled redirects. Its internal async/transitive machinery does not make application orchestration async. Use feature names appropriate to the resolved 0.13 patch and verify them in the first build. |
| `serde` | 1, `derive` | Typed, versioned config/input/plan/API structures and strict input parsing. |
| `serde_json` | 1 | JSON API bodies, bounded strict plan parsing, settings/opportunity input, and audit/export payloads. No YAML or general template parser is needed. |
| `clap` | 4, `derive` | Consistent typed CLI arguments, help, conflicts, validation, and readable operation for a Rust beginner. |
| `chrono` | 0.4, clock/std support | UTC timestamps, explicit RFC3339 offsets, fixed-offset scheduling, HTTP-date parsing and operator display. No named timezone database is required. |
| `rusqlite` | Maintained 0.43-compatible release, `bundled`, `backup` | Embedded transactional state/audit/inbox/outbox and online backups [S13]. Bundling avoids requiring the user to install a system SQLite library; the host still needs ordinary native build tools to build SQLite. |
| `dotenvy` | 0.15 | Read a specified `.env` file without ancestor-directory searching or shell sourcing. |
| `tracing` | 0.1 | Structured application events and contextual IDs. |
| `tracing-subscriber` | 0.3; `std`, `fmt`, `json`, necessary registry support | JSON log rendering with a configured static level; no dynamic logging server or tracing backend. |
| `thiserror` | 2 | Typed stable domain/adapter errors with safe display; prevents ad hoc string-based retry classification. |
| `sha2` | 0.10-compatible maintained release | Evidence/prompt/content/package hashes, export checksums, deterministic jitter, destination fingerprints. These hashes are not used as authentication. |
| `rust_decimal` | 1, std; only needed serialization support if used | Exact checked market-number parsing/formatting with no floating-point drift or custom decimal arithmetic. Explicitly reject values outside its precision/range. |
| `ctrlc` | 3, termination support on Linux | Small cross-platform signal hook that sets the controller's shutdown flag; no unsafe signal operations in application code. |
| `getrandom` | 0.3-compatible maintained release | OS randomness for installation/run identifiers and the review namespace, particularly invalidating old buttons after restore. Avoid a general RNG or UUID dependency for this narrow need. |

One planned direct development dependency: `tempfile` 3, for isolated on-disk databases, lock files, backups, and process-crash fixtures. Use standard-library TCP listeners/threads to build scripted loopback HTTP servers, and `std::process::Command` for child-process crash tests. Do not add an async mock framework, browser, container database, or snapshot framework unless an implementation test proves it necessary.

Use standard-library functionality for bounded channels/threads, file locking (stable since Rust 1.89 [S14]), monotonic time, buffered bounded reads, file permissions, atomic rename, shutdown flags, and the controller's simple metrics counters. Use reqwest's URL type for parsing/canonicalizing the explicitly allowed URLs rather than adding a separate URL parser dependency. No direct Tokio, cron library, ORM, provider SDK, Telegram SDK, regex crate, Unicode parser, metrics server, or general event-sourcing framework is required by this design.

The future repository excludes `.env`, `state/`, local logs/exports/backups, and private opportunity data from Git by default. A README may show placeholder environment-variable names, but never actual secrets. The user-facing operator workflow uses the compiled binary; knowledge of Rust internals is unnecessary.

## 16. Test-first implementation and acceptance strategy

### 16.1 Order of implementation

Before implementing a stage's happy path, define its fixture/contract test and its relevant failure scenario. Build in this order: typed evidence/plan contracts and validators; transactional store/state transitions; scripted provider/source adapters; separate end-to-end editorial paths; scheduler/retry/recovery; Telegram inbox/outbox/review; observability and beginner README. A successful API response or compiling binary is insufficient acceptance.

Unit tests cover pure formatting/provenance, strict parsing, text/number/phrase rules, the two validators independently, source schema checks, state transition permissions, retry classification/due times, and fixed-offset slot calculations. Tests use a fake UTC/monotonic clock; no real backoff sleep is permitted in ordinary tests.

Integration tests use a temporary **on-disk** SQLite database with production PRAGMAs and scripted HTTP servers for all three external systems. In-memory SQLite alone cannot exercise WAL, process locks, interrupted writes, or real restore. Test adapter fixtures may use loopback HTTP endpoints; production endpoint configuration requires HTTPS and the known service hosts. Never relax production TLS or host restrictions to make tests pass.

### 16.2 Required integration and failure scenarios

| Scenario | Required assertion |
| --- | --- |
| Four complete content paths | Market Short, Opportunity Short, Market Article, Opportunity Article each reaches its own validator and a correctly packaged pending-review delivery. No path contacts X. |
| Provider independence | Run both editorial formats with two distinct fake `ModelProvider` adapters; provider changes do not change core pipeline code or validation results for equivalent content. |
| Provider down | Repeated timeout/503 and connection resets persist bounded attempts, open the breaker, obey due times/caps, and leave Telegram receiving responsive. No empty or reasoning-only output becomes a draft. |
| Model bad output | Empty content, null, invalid/trailing JSON, fenced JSON, wrong plan schema, hallucinated fact IDs, substituted model, length finish, wrong units, number words, unsupported Unicode/emoji, advice/hype, and overlong short copy are all retained with correct failed reports and bounded repair. |
| Provider quotas/configuration | 401/403/402 and daily-vs-minute 429 produce distinct blockers; effective output caps are recorded; unknown quota shape never means unlimited; no credit/limit/model-switch action occurs. |
| Telegram down | Explicit rejection and ambiguous timeout/5xx follow different state transitions. Valid copy remains stored; retry/resume does not regenerate it. Incoming review processing continues when only sending is blocked. |
| Lost Telegram acknowledgment | Server records acceptance then drops the response. Part becomes uncertain; restart does not duplicate it automatically. Authorized `/found` restores positive acknowledgment, or explicit resend is recorded as a separate human decision. |
| Multi-part article | Boundary sizes, non-BMP emoji, long URLs, paragraph fallback, part failure, expiry mid-package, and restart preserve exact reconstruction and order. Ready controls appear only after all required parts are acknowledged. |
| Input corruption | Duplicate fields/IDs, malformed UTF-8/JSON, file saved halfway, unsupported schema, extreme numeric strings, null fields, symbol omission, stale/future times and wrong quote units fail before model generation. Invalid imports do not erase the active catalog. |
| Opportunity changes | Revocation, deadline passage, source-version edit, gas qualifier removal, and verification expiry block stale queued copies/approvals and retain history. No missing supply becomes a remaining-supply estimate. |
| Review authorization/races | Wrong chat/user, old namespace, stale revision, repeated callback, failed edit, deleted status card, and ready action racing an edit never approve another revision or produce an implicit share. |
| Inbox crash | Kill after batch reception, after inbox commit, after effect commit, and before the next polling offset. Updates/effects are neither lost before acknowledgment nor applied twice. Simulate retention expiry and a lower random ID after a week of inactivity without losing the new update or synthesizing a review outcome. |
| Queue/audit atomicity | Inject faults before/after each transaction commit. A passing revision is either committed with validation/audit/outbox, or none of those visible effects exist. Enqueued commands/slots are idempotent. |
| Process recovery | Kill the actual child process while fetching, awaiting provider response, saving a candidate, validating, starting a send, and committing a response. Restart and assert the documented safe retry/unknown/resume behavior. |
| Disk/database faults | Busy writer, read-only database, injected I/O/full error, integrity failure, and channel/worker failure stop new unrecorded external effects and expose the exact blocker. |
| Schedule/clock | Duplicate ticks/restart, missed slots, capacity deferral, activation, schedule edit, fixed offset, midnight reset, clock reversal and forward jumps never duplicate a slot/job or bypass a freshness check. |
| Backups and schema | Create a live backup during queued work, kill during a backup/migration, restore separately, and verify content/audit invariants, namespace rotation, and unresolved post-backup outcomes. |
| Secret/log hygiene | Capture normal logs, error displays, metrics, and diagnostic exports with sentinel credentials; none may contain the key, token path, raw chat ID, prompt, or body. Canonical private audit data remains explicitly separate. |

Property-style cases can use deterministic generated loops without an extra framework: lengths 0/1/279/280/281, a short and long URL at every permitted boundary, each allowlisted emoji, numeric sign/precision extremes, and every legal/illegal state transition. Tests should assert behavior and invariants, not reproduce the implementation algorithm as a second identical function.

For Short Post compatibility, keep a dated, attributed fixture subset from official twitter-text conformance data and official X character examples [S8]. Include proof cases where this conservative policy rejects a string X would allow. Include adversarial URL-like commentary and digit-containing labels. The acceptance property is no over-budget **accepted** copy, not matching every permissive X case. Use precomputed official fixture results; tests/runtime do not require Node or an X account.

### 16.3 Live checks, release gates, and limits of evidence

Ordinary tests make no internet calls and need no secrets. Opt-in live acceptance uses operator-provided `.env` credentials later, a private test chat, and only public market requests. A provider test generates text and a Telegram test sends drafts; document these effects plainly when the person invokes the live command. Live tests never publish to X.

Required gates before calling the later implementation done:

1. All unit/integration/failure tests above pass with the actual Rust toolchain and a locked dependency graph. Run `$HOME/.cargo/bin/cargo fmt -- --check`, `$HOME/.cargo/bin/cargo clippy --locked --all-targets -- -D warnings`, and `$HOME/.cargo/bin/cargo test --locked --all-targets`.
2. The assumption checks below have recorded results. Live/power-loss checks that cannot be run must be clearly marked unverified; their affected operational claims are not declared complete.
3. An opt-in sample set of 20 Short Posts and 10 Articles, spanning both lanes over multiple free-budget days, achieves at least 90% first-candidate automated pass and at least 95% pass within the bounded repair allowance, with **every delivered sample passing** its dedicated validator. Human review must find no numeric provenance violations or accepted advice/forecasts; any such finding blocks acceptance until fixed and added to the corpus. A sample does not prove universal semantic correctness.
4. One provider outage, one Telegram outage/ambiguous send, one forced process kill, and one independent backup restore are demonstrated end to end. The review loop resumes and no stale/unknown outcome is falsely labeled completed.
5. A beginner can follow the README from setup through opportunity import, generation, Telegram edit/reject/ready, manual copy to X, optional shared reporting, and recovery without editing Rust source.

The live quality sample may require more days because of the local eight-attempt cap and shared account quota. Do not temporarily bypass caps or silently pay to make it finish. Record model/policy versions, samples, pass rates, failure reasons, and human judgments in private acceptance artifacts; leave all failed attempts in the audit.

## 17. Assumptions and falsification plan

There are **28 major assumptions**, identified A01–A28. These are hypotheses to verify during implementation/acceptance, not results from this design run. Each row specifies evidence that supports the choice and what breaks it.

| ID | Assumption and design consequence | Test/experiment and pass condition | What breaks it / required response |
| --- | --- | --- | --- |
| A01 | One bounded process and one content worker are enough for a personal workload of at most 12 requested generation jobs/day; the daily model-attempt cap may intentionally defer some of them. | Replay a seven-day workload, including an eight-job burst and 180-second provider delays, under a fake clock and then a real low-load soak. Queues stay within bounds, expiries are explicit, and default schedule jobs with available budget finish within their freshness window. | Sustained age/expiry despite healthy services and available quota means revise capacity/cadence before adding parallel model workers. |
| A02 | Blocking workers isolate slow network work from review and scheduling. | Hold content HTTP for 180 seconds and send HTTP for 10 seconds. With a healthy polling service, an inbound review update is durably handled within 2 seconds after receipt by the controller; end-to-end polling/handling is within 25 seconds. | Controller performs blocking HTTP, channels deadlock, or review delay exceeds the bound; fix isolation/backpressure first. |
| A03 | The supplied Rust/toolchain and selected mainstream dependency features build without an async application. | Compile locked debug/release targets and run all required checks using explicit cargo paths on the target Linux host. Run the binary without a system SQLite installation or Rust knowledge needed by its operator. | Native build/TLS/feature incompatibility requires a supported patch/features adjustment and README prerequisite update, not a non-Rust sidecar. |
| A04 | One domain writer plus narrow CLI inbox writes is safe and simple. | Start two controllers on canonical/aliased state paths, concurrently submit 100 duplicate-ID commands, and contend with a CLI transaction. Exactly one controller runs and each request yields one domain effect/audit result. | Multiple owners or duplicated effects invalidate locking/idempotency assumptions; stop release. |
| A05 | WAL/FULL on the deployment's persistent local filesystem preserves acknowledged commits. | Verify PRAGMAs, run repeated process-kill recovery, then a controlled VM/reboot or storage power-loss test on a disposable copy. Every acknowledged transaction survives and integrity checks pass. | Process-kill testing alone does not prove power-loss durability. Failed sync/local-disk assumptions require storage changes or explicitly reduced claims before production use. |
| A06 | SQLite can atomically bind queue state, audit, validation, and outbox. | Fail at every repository transaction boundary and reopen the on-disk database. Assert all-or-none invariants and no outbox for an invalid/uncommitted revision. | Orphan revisions/events/outbox rows require correcting transaction/constraint design. |
| A07 | Numbered migrations and online backups support recoverable upgrades. | Interrupt backup/migration, keep the previous backup, restore an independently created snapshot, and compare known revision/hash/audit counts. Namespace rotates and post-backup outcomes become unresolved. | Corrupt backup, destructive upgrade, or automatic replay after restore blocks release. |
| A08 | This account can use exactly gpt-6-luna on Coarena's free tier with usable metadata. | Opt-in doctor queries `/models`, `/key`, `/limits`; live completions return Luna without substitution, and observed usage stays within free eligibility. Record dated response-contract fixtures with secrets removed. | Missing model, paid-only entitlement, schema drift or substituted output pauses generation; no model or paid fallback is presumed. |
| A09 | A neutral blocking trait can replace the provider without core edits. | Execute all four content paths against two distinct fake adapters with different wire/error behavior and equivalent neutral responses. No pipeline changes are required. | Provider-specific types, quotas or JSON parsing outside the adapter must be removed. |
| A10 | Explicit token allowances can produce complete structured Short Plans and Articles often enough. | Run the 20-short/10-article acceptance sample under real caps; meet the pass-rate gates in section 16.3. Null/length/reasoning-only replies are never delivered. | Frequent truncation or quota reservations too large for the free account require lowering article scope or revising tested allowances; never accept partial text. |
| A11 | Exact decimals and whole factual frames prevent numeric value/subject/unit substitution. | Test precision limits, signed changes, tiny prices, digit-bearing project labels, swapped subjects/units, malicious reference lists, and human edits. Every delivered numeric span reproduces its bound fact frame exactly. | A number can move to a different subject/window or appear without origin; treat as a correctness blocker and extend provenance rules. |
| A12 | Automatic structural checks plus mandatory human judgment are a workable semantic boundary. | Use a human-labeled corpus with direct and indirect hype, advice, forecasts, invented causes, numeric slang and paraphrases; then review the live sample. Hard-rule violations never pass, and every ready action explicitly asserts the displayed semantic checklist. | Semantic misses require policy/prompt updates; if unacceptable in practice, tighten the grammar or add a separately designed reviewer, without pretending regex-like rules prove meaning. |
| A13 | Separate format implementations prevent accidental Short/Article rule leakage. | Article fixtures over 280 characters pass only Article when otherwise valid; a short plan cannot parse as Article; changing one format's limits/tests does not change the other's outcomes. Verify dispatch spies call only the intended validator. | A mode flag or shared acceptance function reappears; refactor before release. |
| A14 | ASCII prose plus a small emoji set is sufficient for the user's Indonesian drafts and conservatively fits X. | Review a representative Indonesian/project-label corpus and run the official-count fixture subset with short URLs, long URLs, punctuation and emoji. No accepted short exceeds either budget; rejected unsupported labels yield actionable alias errors. | Frequent unacceptable exclusions require a conformance-tested Rust Unicode/URL design, not simply removing checks. |
| A15 | The selected keyless market-data host is reachable and adequate for sparse exchange-specific observations. | For 72 hours, fetch at the default schedule plus bounded manual cases from the deployment host. Validate requested pairs, decimal fields, timestamps/window, HTTP/weight headers and failure behavior; at least 95% of scheduled acquisition opportunities have fresh valid data within their job lifetime. | Persistent region/IP restrictions or poor availability invalidates this source choice. Keep generation paused and choose another documented free source in a follow-up source decision. |
| A16 | The different freshness windows preserve usefulness without discarding legitimate historical articles immediately. | Fake-clock tests cross every threshold/deadline at minus/plus 1 ms; live review judges representative 30-minute shorts and six-hour articles with visible timestamps. Stale delivery/approval is blocked. | Operationally stale content even within limits means shorten bounds/cadence; excessive safe expiries may justify a consciously revised policy. |
| A17 | The human-verified opportunity file is the trustworthy v1 input boundary. | Validate stale/unknown deadlines, supply zero/null, gas-only costs, source omissions, misleading notes, and prompt-injection strings. Ineligible inputs cause no generation, and the human can trace every retained fact to their dated entry. | A file cannot establish independent truth/safety. Bad human verification requires correcting/revoking the entry; do not claim automated certification. |
| A18 | Authoritative imports and version checks prevent continued use of revoked opportunities. | Import a valid catalog, then corrupt a replacement, remove an ID, change its costs, and change it during a dispatched send. Invalid imports are no-ops; valid changes block unsent/approval actions and annotate any already in-flight copy. | Silent stale sends after committed revocation outside the documented dispatch race require fixing version gates. |
| A19 | Fixed-offset persisted slots and bounded catch-up satisfy the scheduling requirement. | Simulate WIB/UTC midnight, weekday transitions, restart, schedule edits, duplicate ticks, deferral, and ±clock jumps. Every slot has one disposition/job and no pre-activation/backfill burst occurs. | DST/named timezone requirements or multiple owners require a revised schedule contract; default code cannot guess a user's timezone rules. |
| A20 | Persistent caps, backoff and breakers prevent retry storms and unbounded free-tier use. | Simulate a full day of 429/503/reset responses and restarts. Observe at most 8 model POST dispatches/UTC day, 3/job, one concurrent, server delays honored, and no busy waits/model probes. | Any restart resets budgets or a worker hides retries; move accounting before dispatch and remove implicit retries. |
| A21 | Explicit uncertain delivery is preferable to pretending Telegram sends are exactly once. | Accept a fake send remotely, lose its response, kill/restart the process, then exercise `/found` and explicit resend separately. No automatic duplicate occurs and each chosen outcome is auditable. | A send is replayed without evidence/operator choice, or a lost acknowledgment is called proven failure; fix before use. |
| A22 | Plain-text, UTF-16-bounded parts preserve long articles on Telegram. | Exercise every boundary around 3,500/4,096 units, the allowed emoji, long URL indivisibility, part order and expiry. Reconstruction exactly matches the original copy hash and no incomplete package exposes ready controls. | Truncation, broken UTF-8/URL, or missing parts requires packaging changes. |
| A23 | Durable polling acknowledgment and deduplicated inbox avoid lost/doubled review effects within Telegram retention. | Crash around inbox/offset/effect commits and replay identical batches. Each authorized action applies once. Simulate >24-hour downtime and a lower random ID after a week of inactivity; new updates are accepted while missing history stays unresolved. | Offset advances before storage, an old cursor loses a new update, or action loss is silently interpreted as approval; reject the implementation. |
| A24 | One private reviewer, expected revisions, and a changing review namespace make review actions unambiguous. | Inject other users/chats, stale IDs/revisions/namespaces, callback replays and an edit/ready race. Only the authorized current revision changes; approval never sends to X. | Multi-reviewer needs or stale approval bugs require a new authorization/workflow design. |
| A25 | Immutable revisions/content deduplication separate regeneration, delivery retry, and human edits. | Replay imports/slots/results, fail an edit, regenerate a ready draft, and recover a delivery. Same content is not automatically resent, failures preserve the current revision, and delivery recovery makes no new model POST. | Mutation of old bodies or accidental regeneration on Telegram failure breaks auditability. |
| A26 | Secrets can stay out of ordinary observability and committed artifacts. | Inject key/token/chat-ID sentinels through HTTP errors, URLs, configuration errors, logs, metrics and diagnostics; scan captured outputs and eventual repository contents. No sentinel escapes its intended private secret/state boundary. | Any leak blocks release and requires fixing the serialization/redaction boundary; tests should include the original leak case. |
| A27 | SQLite-backed basic metrics and JSON logs are sufficient without a metrics server. | Kill/restart during known operations and compare counters, gauges and audit outcomes; bucket totals match request outcomes, labels stay bounded and `doctor` distinguishes subsystem blockers. | Unexplainable counts or important invisible failures require instrumentation fixes; an exporter is optional only after correct local metrics exist. |
| A28 | Retaining full provenance is practical within a bounded personal installation. | Measure average/max snapshot, prompt, candidate, audit and WAL growth over 1,000 synthetic jobs plus the live sample; project one year's bytes using measured daily volume. Exercise the 80% soft bound and real storage-fault simulation. | Growth exceeds the chosen disk budget or writes fail without a controlled pause; reduce retained redundant raw data only through a documented archive policy preserving every draft's audit, or provision durable capacity. |

## 18. README requirements for a person who knows no Rust

The later implementation's README is part of acceptance. Start with the workflow: “data or verified file → draft → Telegram review → you copy to X.” Explain in ordinary language that the provider writes wording, the validators check it, SQLite remembers progress, and the Telegram bot brings drafts to the reviewer. Explain that a ready button records review and sends nothing to X.

It must include:

1. What to install, including native build tools if building locally, and the exact explicit-path cargo build command. Give a compiled-binary invocation for daily use and explain which commands only need to run once.
2. How to obtain a Coarena free key, choose Luna, create/start a Telegram bot, determine the private chat ID, and place the three secret values in an untracked `.env`. Use placeholders only. Explain that the Coarena free allowance is shared/limited and that the application does not purchase anything.
3. A diagram-free plain-language explanation of Short Post vs Article and Market vs Opportunity, including Binance exchange/USDT scope and why verified opportunities are entered by the human.
4. A small fake opportunity-file example clearly marked fictional, every field's meaning, explicit timezone/gas/unknown-supply handling, and `check`/`import` commands. Do not present example numbers as a real opportunity.
5. The default WIB schedule and how to change/disable it; how to request a single draft, read queue state, and see a source/validation error. Explain the difference between queued, generated, delivered, ready, and self-reported shared.
6. A Telegram walkthrough for reviewing sources, editing, rejecting, asserting ready, manually copying the body/parts, and optionally reporting that sharing happened. Explain Article edit-file markers and that edited factual numbers must match verified input.
7. Plain-language recovery examples: provider quota resets, bad input, Telegram unavailable, uncertain send with `/found` or explicit resend, restarting after a crash, and restoring a backup with unknown later activity. Include where private state/backups live and how to keep them durable.
8. What `doctor`, `metrics`, audit export, and backup do, what may contain private content, and what must stay out of Git. Explain expected waiting from deadlines/backoff without Rust terminology.
9. The exact standard verification commands, opt-in live-test effects, and known v1 limits: one reviewer, conservative text alphabet, no opportunity discovery, bounded daily attempts, and external-service outages/retention.

## 19. External references and research status

References below were examined through web-search excerpts on 2026-12-07. No authenticated API experiments, live model completions, Telegram sends, external API curl/fetch calls, or implementation tests were performed during this design run. Dynamic limits and account behavior require the assumption checks above. Source excerpts support contract design; they do not establish this deployment's live availability.

| Ref | Source | Relevant evidence |
| --- | --- | --- |
| S1 | [Coarena Model API documentation](https://coarena.ai/docs) | OpenAI-compatible base and completions route, Luna listing, free models/account limits, error envelope, metadata endpoints. |
| S2 | [Coarena developer reference](https://coarena.ai/developers) | Authentication/scopes, daily and concurrency limits, output limits, request duration and stored prompts/replies. |
| S3 | [Coarena published OpenAPI](https://coarena.ai/api/openapi.json) | Completion fields/errors, whitespace-padded responses, substitution headers, schema enforcement caveat, `/key` metadata and `/limits` operation. |
| S4 | [CoinGecko keyless API](https://docs.coingecko.com/docs/keyless-public-api) | Keyless availability, shared-IP rate pool, explicit scheduled-production limitation. |
| S5 | [CoinGecko attribution guide](https://brand.coingecko.com/resources/attribution-guide) and [API terms](https://www.coingecko.com/en/api_terms) | Attribution and usage scope; do not assume an unqualified commercial free-source guarantee. |
| S6 | [Binance market-data-only URLs](https://developers.binance.com/docs/binance-spot-api-docs/faqs/market_data_only) | Authentication-free public-data host and permitted market endpoints. |
| S7 | [Binance market endpoints](https://developers.binance.com/docs/binance-spot-api-docs/rest-api/market-data-endpoints) and [limits](https://developers.binance.com/docs/binance-spot-api-docs/rest-api/limits) | Rolling ticker fields, symbol selection/weights, IP limits and Retry-After. |
| S8 | [X character counting](https://docs.x.com/fundamentals/counting-characters) and [twitter-text conformance fixtures](https://github.com/twitter/twitter-text/blob/master/conformance/validate.yml) | Weighted Unicode, 23-unit URLs, emoji/NFC rules and reference examples. Used only for text validation, with no X integration. |
| S9 | [SQLite WAL](https://sqlite.org/wal.html) and [synchronous PRAGMA](https://sqlite.org/pragma.html#pragma_synchronous) | Local-host WAL behavior, FULL synchronization, durability/checkpoint considerations. |
| S10 | [SQLite online backup](https://sqlite.org/backup.html) and [corruption/backup cautions](https://sqlite.org/howtocorrupt.html) | Consistent live backup and the danger of copying only a main database file during use. |
| S11 | [Telegram sendMessage](https://core.telegram.org/bots/api/methods/sendMessage) and [Bot API](https://core.telegram.org/bots/api) | Message limits, response IDs, formatting, callback behavior, flood-control parameters; no send idempotency key in the documented method. |
| S12 | [Telegram getUpdates](https://core.telegram.org/bots/api/methods/getUpdates), [Update type](https://core.telegram.org/bots/api/types/update), and [Bot FAQ](https://core.telegram.org/bots/faq) | Offset acknowledgment, long polling/webhook exclusion, update retention, random ID selection after a week of inactivity. |
| S13 | [rusqlite](https://github.com/rusqlite/rusqlite) and [backup support](https://docs.rs/rusqlite/latest/rusqlite/backup/struct.Backup.html) | Bundled engine and backup feature. |
| S14 | [Rust File locking](https://doc.rust-lang.org/stable/std/fs/struct.File.html), [reqwest](https://docs.rs/reqwest/latest/reqwest/), and [JSON tracing formatter](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/fmt/format/struct.Json.html) | Standard-library locking and the selected blocking HTTP/structured logging capabilities. |

## Open questions

There are **4 open questions**; the provisional choices above make implementation possible while these are answered.

1. What posting-draft cadence and timezone does the person actually prefer? Default: two market shorts/day, one market article/week, WIB fixed offset, and opportunity drafts on explicit request.
2. What length and manual destination does “Article” mean for this user's X account? Default: 300–700 words as a complete editable article; the person chooses the available X feature and copies it manually.
3. What are the account's current free Luna eligibility, metadata shape, effective token limits, and observed complete-output quality? These cannot be established without the later opt-in authenticated diagnostics and acceptance sample; generation stays paused if necessary account facts are unknown.
4. Does the chosen keyless market source meet the deployment's availability and the user's intended data-use scope? The sparse-fetch soak and a review of the actual intended use must establish that before claiming reliable operation; v1 otherwise remains capable of verified opportunity drafts while a replacement free source is selected.
