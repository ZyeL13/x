# ADR 0001: SQLite owns durable state; JSONL exports audit history

## Status

Accepted — as built.

Decision and implementation review date: 2026-12-07. This record describes the
Phase 5 store with the Phase 6 schema and delivery integration. The architecture
document retains its original design-stage status; the implementation described
here is established by the cited source, not by treating that status as current
(`docs/ARCHITECTURE.md:3`, `NOTES.md:37`, `NOTES.md:75`).

## Context

SQ-Alpha must remember more than the latest generated text. A job has evidence,
attempts, received candidates, validation reports, a current revision, pending
delivery parts, and later human actions. Queue progress must agree with the
audit record after a crash. A draft that becomes current without its passing
report or delivery intent would violate the workflow even if each individual
file were valid (`docs/ARCHITECTURE.md:31`, `docs/ARCHITECTURE.md:477`).

The original comparison considered a sequential CLI with a JSONL journal and
derived queue snapshots, the selected embedded SQLite controller, and async
services with PostgreSQL and a broker. JSONL was attractive because it is
append-oriented and inspectable. Its costs were partial trailing records,
synchronization boundaries, locks, replay versions, indexes, growth, and
crash-safe snapshots. An ordinary file transaction could not commit the queue
file and audit file together (`docs/ARCHITECTURE.md:37`,
`docs/ARCHITECTURE.md:65`).

The personal deployment needs one domain-state owner, modest local capacity,
and no external database service. It also needs CLI commands to be admitted
while the controller runs and read tools to inspect history. The design therefore
chooses local transactional state rather than making the scheduler, poller, and
export files coordinate their own independent writes
(`docs/ARCHITECTURE.md:102`, `docs/ARCHITECTURE.md:112`).

Durability is meaningful only within its actual boundary. A committed intent
cannot establish whether a remote model or Telegram server finished an operation
whose acknowledgment was lost. The store must preserve that uncertainty rather
than infer success or automatically replay an ambiguous send
(`docs/ARCHITECTURE.md:539`).

## Decision

Use the SQLite database as the source of truth for jobs, evidence, attempts,
revisions, validation, inboxes, outbox state, audit events, and counters. Open
writer connections in WAL mode with FULL synchronization, foreign keys, a
five-second busy timeout, and an automatic checkpoint threshold of 1,000 pages.
The application verifies WAL, FULL, foreign keys, and busy timeout after opening
the connection (`src/storage/sqlite.rs:131`, `src/storage/sqlite.rs:139`).

The following twelve implementation claims are the review checkpoints for this
ADR. Each citation identifies the enforcing operation or schema definition.

| ID | As-built claim | Code evidence |
| --- | --- | --- |
| DB-01 | Writer construction requests WAL/FULL and verifies effective settings instead of assuming the PRAGMAs succeeded. | `src/storage/sqlite.rs:131`, `src/storage/sqlite.rs:139`. |
| DB-02 | The controller holds an OS lock on the canonical state directory; ordinary CLI mutations use a separate connection only to admit commands. | `src/storage/sqlite.rs:87`, `src/storage/repository.rs:53`. |
| DB-03 | The shared write boundary runs the state mutation, audit insertion, and audit-event counter in one immediate transaction, with bounded local busy retries. | `src/storage/sqlite.rs:169`, `src/storage/sqlite.rs:253`. |
| DB-04 | Schedule slots and command requests have unique identities; admitted jobs have unique command/slot references and bounded counters. | `src/storage/schema/001.sql:25`, `src/storage/schema/001.sql:31`, `src/storage/schema/001.sql:53`. |
| DB-05 | Current revisions require the draft's own passing report; migration 3 allows a report to belong to either a model attempt or a human submission. | `src/storage/schema/003.sql:26`, `src/storage/schema/003.sql:38`. |
| DB-06 | SQL triggers protect append-only audit history, immutable snapshots/revisions, and immutable validation reports. | `src/storage/schema/002.sql:12`, `src/storage/schema/002.sql:14`, `src/storage/schema/002.sql:18`, `src/storage/schema/003.sql:36`. |
| DB-07 | The durable outbox has unique package/part identities, requires a current revision at insertion, and prevents known-sent parts returning to another state. | `src/storage/schema/001.sql:108`, `src/storage/schema/002.sql:26`. |
| DB-08 | Received candidate bytes and neutral response metadata are saved against the durable attempt; late results are retained without advancing the current job. | `src/storage/schema/001.sql:92`, `src/storage/repository.rs:445`. |
| DB-09 | A successful revision transaction inserts its format-specific revision and report, changes the current pointer, creates the Telegram package, completes the job, and updates counters. | `src/storage/repository.rs:489`, `src/storage/repository.rs:523`, `src/storage/repository.rs:531`. |
| DB-10 | Three numbered migrations have stored SQL checksums; newer, missing, or changed migration history is rejected, and an existing store is backed up before upgrade. | `src/storage/migrations.rs:7`, `src/storage/migrations.rs:14`, `src/storage/sqlite.rs:224`. |
| DB-11 | Audit JSONL is read from one read transaction, ordered by audit ID, labeled private, and synchronized as an export file. | `src/storage/export.rs:7`, `src/storage/sqlite.rs:149`. |
| DB-12 | Database backups use SQLite's online backup API and verified finalization; startup turns interrupted sends into explicit uncertainty. | `src/storage/backup.rs:43`, `src/storage/backup.rs:79`, `src/app/recovery.rs:110`. |

### WAL and FULL are part of the persistence contract

WAL permits readers to see a consistent committed snapshot while the controller
writes. SQLite still has one writer at a time. FULL synchronizes the WAL at
transaction commit, while NORMAL has a different power-loss durability trade-off.
These are SQLite's documented behaviors, not a throughput measurement of this
installation.[^SQLITE-WAL]

The code requests the intended settings on every writer connection, including
the narrow CLI admission connection. It also checks database integrity and foreign
keys when opening the store. The process lock protects controller ownership;
SQLite transactions handle contention with brief command-inbox writes
(`src/storage/sqlite.rs:131`, `src/storage/sqlite.rs:159`,
`src/storage/repository.rs:69`).

`Store::write` retries only local busy/locked transactions, at most three
transaction attempts with short waits after the first two. No HTTP operation
belongs in that closure. A remote operation is reserved before dispatch and its
result is committed later; keeping an SQL transaction open throughout a model
request would defeat this ownership and contention model
(`src/storage/sqlite.rs:252`, `src/retry.rs:499`,
`src/app/controller.rs:637`).

### Schema constraints carry workflow invariants

Migration 1 defines the domain entities and their relationships, including the
independent job, draft-review, and delivery states. Their separate columns avoid
using a delivery acknowledgment as a proxy for human review
(`src/storage/schema/001.sql:53`, `src/storage/schema/001.sql:68`,
`src/storage/schema/001.sql:108`).

Migration 2 adds due-work/hash indexes and protective triggers. In particular,
audit events cannot be updated or deleted through ordinary SQL operations, and
a sent part cannot be made pending again. These guards prevent accidental history
mutation and automatic replay; they do not make a database file tamper-proof
against its owner (`src/storage/schema/002.sql:1`,
`src/storage/schema/002.sql:12`, `src/storage/schema/002.sql:27`,
`docs/ARCHITECTURE.md:535`).

Migration 3 preserves earlier migration bytes and extends review history for
human edits. A validation report has exactly one attempt or submission owner.
The replacement current-revision trigger checks draft, revision, format, validity,
and a passing report without requiring a fabricated model attempt for a human
edit (`src/storage/schema/003.sql:10`, `src/storage/schema/003.sql:26`,
`src/storage/schema/003.sql:38`). Documenting only migrations 1 and 2 would miss
the current revision-acceptance contract.

### JSONL remains a projection for inspection and export

`storage::export::audit` opens a read-only connection, begins a read transaction,
selects audit events in ID order, and writes one serialized JSON object plus LF
per row. The output includes `private: true` and a schema version. The file is
created through the private-file helper and synchronized before success returns
(`src/storage/export.rs:7`, `src/storage/sqlite.rs:119`).

This split is safe for live correctness because queue progress never depends on
writing that second file. The database already contains the committed event and
state. The design explicitly excludes audit/queue exports as live reconstruction
inputs; recovery reads database rows instead
(`docs/ARCHITECTURE.md:537`, `src/app/recovery.rs:14`).

An interrupted export can still be incomplete. The implementation truncates the
destination and writes it directly; it does not stage a temporary export and
atomically rename it. The consistent read transaction guarantees a coherent
database view, not atomic replacement of the export artifact. Consumers must
require successful export completion; the database remains authoritative if
exporting fails (`src/storage/export.rs:9`). JSONL is also not a complete backup
of every related table or every raw candidate referenced by an audit event.

## Alternatives considered

### JSONL journal plus queue snapshots

This was candidate A's real storage alternative. Its inspectability remains
valuable, which is why JSONL survives as an export. It was rejected as the live
store because matching the chosen transaction boundary would require custom
locking, replay, fsync, indexing, snapshot publication, and repair machinery.
Appending an audit line and renaming a queue snapshot are separate external
filesystem effects (`docs/ARCHITECTURE.md:39`, `docs/ARCHITECTURE.md:65`).

The implemented revision transaction demonstrates the coordination that would
otherwise have to be recreated: separate format revision, passing report, current
pointer, ordered package, job completion, and counters are one commit. JSONL's
serialization simplicity does not remove those invariants
(`src/storage/repository.rs:513`).

### One file per draft

The design considered per-draft files as human exports rather than an additional
complete architecture. An atomic rename can publish a draft, but it does not
jointly commit validation, retries, audit events, all delivery parts, and review
state. The same coordination problem remains
(`docs/ARCHITECTURE.md:69`, `src/storage/schema/001.sql:92`).

### PostgreSQL with a broker

Candidate C offered remote access and multi-writer capacity, with additional
services, credentials, backups, deployment, and broker/database consistency
semantics. The personal single-controller workload did not justify that cost.
The rejection is about operational scope, not a finding that PostgreSQL cannot
provide the required transactions (`docs/ARCHITECTURE.md:41`,
`docs/ARCHITECTURE.md:67`).

## Consequences

### Benefits visible in the implementation

Admission deduplication is a stored constraint rather than a best-effort in-memory
check. Revision acceptance and package creation cannot be separated by a normal
crash between two application commits. Failed reports, earlier candidates, and
late results remain inspectable in the same store
(`src/storage/schema/001.sql:29`, `src/storage/repository.rs:445`,
`src/storage/repository.rs:513`).

Read commands and audit export can inspect a coherent view without becoming new
domain writers. Online backups use a dedicated source connection and destination
database, step through bounded page copies, verify the result, synchronize it,
and finalize it by rename. This is materially different from exporting audit
lines or copying only the main database file
(`src/storage/sqlite.rs:149`, `src/storage/backup.rs:43`,
`src/storage/backup.rs:79`).

### Costs and limits visible in the implementation

SQL schema discipline, migration checksums, foreign keys, immutable-history
triggers, and format-specific revision handling are ongoing maintenance costs.
Migration 3's report-table rebuild is a concrete example of that cost
(`src/storage/schema/003.sql:22`). The direct database dependency bundles the
native SQLite engine and enables online backup support (`Cargo.toml:15`).

The controller can still wait on disk synchronization, the busy timeout, and
bounded transaction retries. Its one-second event-loop wait is not a hard
latency guarantee during a storage fault (`src/storage/sqlite.rs:134`,
`src/storage/sqlite.rs:285`, `docs/ARCHITECTURE.md:102`). Long read snapshots can
also delay WAL checkpoint progress under SQLite's documented behavior.[^SQLITE-WAL]

State must live on a suitable durable local filesystem. WAL/FULL depends on the
host honoring synchronization; this review did not perform a power-loss test.
The architecture explicitly treats process-kill evidence and power-loss evidence
as different release checks (`docs/ARCHITECTURE.md:471`,
`docs/ARCHITECTURE.md:780`).

SQLite does not close remote acknowledgment gaps. Recovery retains model budget
reservations for unknown attempts and marks in-flight sends uncertain. That is
the implemented outcome model, not exactly-once remote delivery
(`src/app/recovery.rs:56`, `src/app/recovery.rs:110`).

The Phase 5 and Phase 6 handoffs report storage/recovery verification, but this
ADR is a source review. No test, live database inspection, or runtime durability
experiment was run for this documentation lane (`NOTES.md:55`, `NOTES.md:81`).

## What would change this decision

- A measured requirement for multiple active controllers or hosts would require
  revisiting ownership, coordination, and probably a server database. It cannot
  be met by placing the existing WAL database on a shared network volume
  (`docs/ARCHITECTURE.md:67`, `docs/ARCHITECTURE.md:471`).
- Sustained queue age or write contention under otherwise healthy dependencies
  would justify measuring transaction size, checkpoint behavior, and storage
  capacity before choosing a different store (`docs/ARCHITECTURE.md:776`).
- A failed durable-storage assumption would require changing the deployment
  storage or reducing the durability claim explicitly; exporting more JSONL would
  not repair the live commit guarantee (`docs/ARCHITECTURE.md:780`).
- Canonical-history growth beyond the local capacity would require an explicit
  archive/retention decision that preserves provenance. The current decision
  deliberately does not silently delete old candidates to reclaim space
  (`docs/ARCHITECTURE.md:537`, `docs/ARCHITECTURE.md:803`).
- A future requirement to restore from JSONL would require a separately specified
  complete export/replay protocol, versioning, and consistency rules. The current
  audit export is not that protocol (`src/storage/export.rs:7`).

[^SQLITE-WAL]: SQLite, “Write-Ahead Logging.” <https://sqlite.org/wal.html>. Accessed 2026-12-07. Sections on concurrency, commit synchronization, checkpoints, and local-host constraints support the engine-level statements. Deployment-specific durability remains an acceptance check.
