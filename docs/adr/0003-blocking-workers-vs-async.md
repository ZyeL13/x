# ADR 0003: One controller with bounded blocking workers

## Status

Accepted — as built.

Decision and implementation review date: 2026-12-07. This record includes the
content worker implemented in Phase 5 and the independent Telegram sender and
receiver added in Phase 6 (`NOTES.md:51`, `NOTES.md:59`).

## Context

A sequential scheduled command is initially simple, but a slow model request
would delay everything else in that command. SQ-Alpha also has a resident review
loop, delivery attempts, due jobs, retry timers, and recovery. A person should
be able to review existing copy while generation waits for a provider
(`docs/ARCHITECTURE.md:39`, `docs/ARCHITECTURE.md:81`).

The intended workload is one person's bounded queue, with one model request in
flight and a local daily attempt cap. It does not require a service fleet or
unbounded concurrent generations. The design's capacity assumption is explicitly
falsifiable through queue age and expiry behavior; it is not a benchmark proving
that every larger workload will fit (`docs/ARCHITECTURE.md:205`,
`docs/ARCHITECTURE.md:776`).

The architecture compared three complete candidates: a sequential CLI with an
external timer, the selected single controller with blocking workers, and async
services with external coordination. The selected approach keeps network waits
off the domain-state owner while leaving retry and recovery state inspectable
in SQLite (`docs/ARCHITECTURE.md:37`).

The important unit of concurrency is an external operation, not an entire
editorial pipeline thread. Deterministic preparation, parsing, rendering, and
validation belong to controller-owned stages. Workers receive one I/O task and
return a result with durable operation identity
(`docs/ARCHITECTURE.md:104`, `src/app/workers.rs:50`).

## Decision

Use ordinary standard-library threads and bounded `std::sync::mpsc` channels.
Keep one domain-state controller, one content I/O worker, one Telegram sender,
and one Telegram receiver. Inject blocking market/provider adapters into the
content worker and blocking Telegram clients into their respective roles
(`src/app/controller.rs:70`, `src/app/workers.rs:147`,
`src/telegram/runtime.rs:48`).

The following twelve implementation claims are the review checkpoints for this
ADR.

| ID | As-built claim | Code evidence |
| --- | --- | --- |
| BW-01 | Dispatch queues have capacity one, result/event queues capacity eight, and the acknowledgment queue capacity one. | `src/app/workers.rs:38`. |
| BW-02 | One named content thread owns the market and provider trait objects and executes each received task serially. | `src/app/workers.rs:147`. |
| BW-03 | Content tasks cover market acquisition, completion, capabilities, quota, and backup; their results contain attempt/job/version identity. | `src/app/workers.rs:50`, `src/app/workers.rs:75`. |
| BW-04 | Content dispatch checks message bounds and uses nonblocking `try_send`; result delivery uses the bounded result channel and disconnects are surfaced. | `src/app/workers.rs:93`, `src/app/workers.rs:192`, `src/app/workers.rs:218`, `src/app/workers.rs:248`. |
| BW-05 | The controller drains available content and Telegram results before generation dispatch and performs deterministic state/evidence/editorial work itself. | `src/app/controller.rs:177`, `src/app/controller.rs:672`. |
| BW-06 | A controller flight marker permits only one outstanding content operation; the durable model reservation independently excludes another in-flight model attempt. | `src/app/controller.rs:243`, `src/app/controller.rs:335`, `src/retry.rs:509`. |
| BW-07 | Telegram sending and receiving have separate workers and independent flight markers, so content saturation does not consume their dispatch slots. | `src/telegram/runtime.rs:10`, `src/telegram/runtime.rs:48`, `src/telegram/runtime.rs:151`. |
| BW-08 | The receiver waits on a separate acknowledgment channel; the controller acknowledges only after storing the batch or read outcome. | `src/telegram/receive.rs:37`, `src/telegram/runtime.rs:98`. |
| BW-09 | Retry and spacing state are persisted as due times; the controller redispatches due work rather than sleeping a network worker through backoff. | `src/app/controller.rs:490`, `src/app/controller.rs:846`, `src/retry.rs:499`. |
| BW-10 | Worker panics become explicit results, unexpected/disconnected content results stop processing, and stale model results remain history without advancing a draft. | `src/app/workers.rs:157`, `src/app/controller.rs:902`, `src/storage/repository.rs:445`. |
| BW-11 | A signal handler sets an atomic flag; the controller stops dispatch, records stopping state, and joins the workers after the run loop. | `src/app/workers.rs:12`, `src/app/controller.rs:205`, `src/app/controller.rs:295`. |
| BW-12 | The application directly depends on blocking reqwest and ordinary support crates, with no direct Tokio runtime dependency or async test framework. | `Cargo.toml:9`, `Cargo.toml:25`; standard-library thread/channel construction at `src/app/workers.rs:32`. |

### Ownership is the primary simplification

`Controller` owns `Store`. `ContentWorker::start` receives only the market and
provider objects, not a live-state connection. The worker returns observations,
provider responses/errors, or backup receipts; the controller commits their
meaning (`src/app/controller.rs:70`, `src/app/workers.rs:147`,
`src/app/controller.rs:902`).

Backup is the deliberate database-related exception: the content task invokes
the online backup implementation, which opens a read-only source and separate
destination. It does not mutate live domain state. Backups occupy an idle content
slot and can delay another generation while Telegram roles remain separate
(`src/app/workers.rs:183`, `src/storage/backup.rs:43`,
`src/app/controller.rs:243`).

The claim “one writer” refers to domain-state ownership, not the absence of every
other SQLite connection. CLI mutation admission opens a narrow writer to insert
the command inbox. Read commands and backups have separate read paths
(`src/storage/repository.rs:53`, `src/storage/sqlite.rs:149`).

### Bound work before handing it to a worker

Channel capacity alone would bound message count but not memory. Content
dispatch additionally bounds combined prompt bytes, identifier lengths, pair
count, and pair label sizes. Received provider content and raw bodies are
bounded before crossing the result channel, with incomplete-prefix metadata on
an oversize capture (`src/app/workers.rs:93`,
`src/app/workers.rs:218`). The sender also validates its envelope before
`try_send` (`src/telegram/deliver.rs:269`).

The controller's content flight marker is stricter than a capacity-one queue:
it does not keep feeding a second pending operation while another is active.
The store additionally rejects a second in-flight model reservation. Taken
together, this bounds content I/O to one active operation and model POSTs to one
flight (`src/app/controller.rs:243`, `src/retry.rs:511`).

There may independently be one Telegram send and one Telegram poll. This is
intentional concurrency with three distinct service responsibilities, not three
parallel model jobs (`src/telegram/runtime.rs:151`). The application-level role
count is not a promise of exactly four OS threads: blocking HTTP dependencies
may use internal machinery. The design explicitly distinguishes reqwest's
internals from application orchestration (`docs/ARCHITECTURE.md:698`).

### Backpressure does not discard a completed result

Dispatch uses `try_send`, so the controller does not wait while filling a worker
queue. A full or disconnected channel becomes an explicit error/returned task,
not a successful dispatch. Result sending uses the bounded channel and can wait
for the controller to drain it; this applies backpressure rather than deliberately
dropping an outcome (`src/app/workers.rs:192`,
`src/app/workers.rs:238`).

The receiver's acknowledgment is a separate channel because it waits for the
controller's durable receipt. The controller writes Telegram inbox rows and the
new cursor in one transaction, then acknowledges the receiver. That order keeps
transport progress from acknowledging updates that were never saved
(`src/telegram/receive.rs:111`, `src/telegram/runtime.rs:113`).

The main loop drains ready events first and uses a receive wait of at most one
second when work is in flight. It does not await a model call on the controller
thread (`src/app/controller.rs:180`, `src/app/controller.rs:302`).

### Cancellation is a durable-state decision

There is no hard cancellation operation on a running blocking completion or
Telegram request. Request deadlines and HTTP timeouts bound ordinary waits.
A canceled/superseded job may still receive a late result. Its attempt remains
recorded, but expected-version, stage, and expiry checks prevent that result
from creating a current revision (`src/storage/repository.rs:455`).

Shutdown similarly stops new dispatch and allows existing bounded I/O to return
before joining workers. A forced process termination instead relies on durable
intent and startup reconciliation. A model operation left in flight becomes
unknown with its reservation retained; a send left in flight becomes uncertain
(`src/app/controller.rs:205`, `src/app/recovery.rs:56`,
`src/app/recovery.rs:110`).

Phase 6 intentionally changed Telegram polling from the design's original
10-second long poll/20-second overall limit to a default 50/60-second arrangement.
The actual request derives a long-poll timeout from the configured overall limit,
capped at 50 seconds. Do not reuse the older 20-second shutdown bound when
describing the current receiver (`NOTES.md:79`,
`src/telegram/client.rs:369`).

## Alternatives considered

### Sequential scheduled CLI

Candidate A is attractive for one-shot execution and an initially small runtime.
It was rejected as the overall architecture because waiting on a provider delays
the rest of a run, while overlapping timer starts, a resident review poller,
deduplication, retry state, and journal/snapshot coordination would still need
custom machinery (`docs/ARCHITECTURE.md:39`,
`docs/ARCHITECTURE.md:57`).

The selected controller retains a one-shot mode, but it uses the same workers
and persistent state. `run --once` processes immediately available work without
materializing recurring schedule slots or waiting through future backoff. It is
an operating mode of this design, not a return to an external cron-driven state
machine (`src/app/controller.rs:235`, `src/app/controller.rs:295`).

### Async runtime inside one process

An async application could multiplex more concurrent I/O, coordinate readiness
through runtime facilities, and represent cancellable waiting tasks. Those would
be meaningful benefits if concurrency or latency requirements grew. At the
chosen one-content-operation limit, they do not remove the need for persistence,
bounded dispatch, quotas, or separate review processing
(`docs/ARCHITECTURE.md:45`, `docs/ARCHITECTURE.md:104`).

The design rejected propagating async interfaces through orchestration and tests
for this workload. It favors blocking trait objects, explicit channel contracts,
and deterministic fakes (`docs/ARCHITECTURE.md:45`,
`docs/ARCHITECTURE.md:317`). There is no measured compile-time or memory comparison
in this ADR. The concrete dependency consequence is avoiding a direct application
runtime and async-specific testing/supervision layer; reqwest can still have
transitive async dependencies (`Cargo.toml:9`,
`docs/ARCHITECTURE.md:698`).

Async cancellation would also need a precise external-effect contract. Dropping
a waiting future cannot prove that the remote server did not accept a request.
The already specified intent/unknown-result boundaries would remain necessary
(`docs/ARCHITECTURE.md:550`). The blocking design makes its current limitation
explicit through versioned late results and timeout-bounded shutdown.

### Async services with external coordination

Candidate C combines async workers with an external scheduler, broker, and
PostgreSQL. It offers capacity and distributed operation at the cost of service
deployment, broker/database consistency, async supervision, and substantially
more operational work (`docs/ARCHITECTURE.md:41`).

That complete candidate was rejected for personal-system scope. Those infrastructure
costs should not be attributed to every possible use of async Rust: a single
async process is a separate, smaller alternative. The current decision is based
on the workload and ownership model, not a claim that async inherently requires
multiple services.

## Consequences

### Benefits visible in the implementation

Provider waits, polling waits, and sends have distinct workers, so one network
operation does not execute on the controller or occupy another role's slot.
Both editorial formats continue to use synchronous provider-neutral contracts
and controller-owned validation (`src/app/workers.rs:157`,
`src/telegram/runtime.rs:151`, `src/app/controller.rs:672`).

Persisted due times release the content worker during retries and quota waits.
The controller can process human commands and delivery results while a generation
job remains due in the future. Restart reads the saved state rather than
reconstructing timing from sleeping threads (`src/app/controller.rs:221`,
`src/app/controller.rs:490`, `src/app/controller.rs:897`).

Tests can inject a clock, market source, and model provider without an async
executor. The handoffs describe fake-clock and loopback/crash scenarios for
these contracts. Those are existing reported checks; no tests were run in this
documentation lane (`src/app/controller.rs:90`, `NOTES.md:55`, `NOTES.md:81`).

### Costs and limits visible in the implementation

One content worker intentionally serializes metadata, market fetches, completions,
and backups. A long completion or backup can delay another job even while review
remains available. Adding more channel capacity would not change the durable
one-model-flight rule (`src/app/workers.rs:50`, `src/retry.rs:511`).

Controller-owned deterministic work and SQLite operations still take time.
Storage contention, synchronization, a large bounded candidate, or validation
work can delay a turn. Worker isolation is not a hard real-time guarantee, and
this ADR does not assert an observed review-latency benchmark
(`src/storage/sqlite.rs:134`, `src/app/controller.rs:672`,
`docs/ARCHITECTURE.md:102`).

Shutdown can wait for the configured network timeout or backup step loop. There
is no immediate cancellation API for a running operation. Worker panic,
unexpected identity, channel failure, and storage failure intentionally stop
further processing rather than creating another unsupervised worker
(`src/app/controller.rs:295`, `src/app/controller.rs:902`,
`src/storage/backup.rs:53`).

The message contracts and flight markers are code that must stay coordinated.
The design avoids an async supervisor, but it still has supervision obligations:
drain outcomes, preserve intent, detect panic/disconnection, stop dispatch, and
recover unknown operations on the next start
(`src/app/workers.rs:248`, `src/app/recovery.rs:14`).

## What would change this decision

- Measured sustained queue age or expiry with healthy services and available
  quota would falsify the capacity assumption. First review cadence, long
  operations, and backpressure; increasing concurrency also requires revisiting
  provider accounting and ordered stage persistence
  (`docs/ARCHITECTURE.md:776`, `src/retry.rs:509`).
- A real requirement for many concurrent sockets, multiple users, or independent
  content jobs could justify a single-process async runtime. Keep one clear
  domain-state owner and the durable external-effect model unless a new decision
  explicitly replaces them (`docs/ARCHITECTURE.md:41`).
- A tighter shutdown requirement would require reconsidering request deadlines,
  backup scheduling, and cancellation semantics. An async rewrite alone would
  not establish that an interrupted remote request had no effect
  (`docs/ARCHITECTURE.md:550`).
- A measured controller-latency problem caused by deterministic CPU work or disk
  contention would require isolating or reducing that work; making HTTP async
  would not address the identified blocking operation
  (`src/app/controller.rs:672`, `src/storage/sqlite.rs:253`).
- Multiple active processes or hosts would require a broader ownership and
  coordination ADR. Standard channels and the local file lock deliberately
  describe one local controller (`src/storage/sqlite.rs:87`).
