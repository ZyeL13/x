# ADR 0004: A blocking provider trait with a self-contained Luna adapter

## Status

Accepted — as built.

Decision and implementation review date: 2026-12-07. The provider-neutral trait
and Coarena adapter originated in Phase 3; the current controller, persistence,
and independent editorial formats consume that contract
(`NOTES.md:9`, `NOTES.md:17`, `NOTES.md:49`). Live free-tier metadata, Luna output
quality, and acceptance at reduced allowances remain release checks rather than
facts established by this source review.

## Context

SQ-Alpha needs a model to produce structured editorial plans, while evidence,
numeric rendering, validation, storage, retries, and human review remain local
responsibilities. Coarena exposes an OpenAI-shaped HTTP interface, but its model
identity, quota metadata, substitution headers, error envelopes, and usage fields
must not become dependencies of the editorial code
(`docs/ARCHITECTURE.md:47`, `docs/ARCHITECTURE.md:298`).

The architecture requires exactly `gpt-6-luna` initially, without automatic model
fallback. A zero catalog price does not establish current free-account
eligibility. Unknown quota fields, a changed model, a length-finished response,
or reasoning without assistant content must not become a draft
(`docs/ARCHITECTURE.md:199`, `docs/ARCHITECTURE.md:215`,
`docs/ARCHITECTURE.md:329`, `docs/ARCHITECTURE.md:333`).

The provider alternatives were generic/static blocking composition, an object-safe
blocking trait selected at application construction, and an async interface as
part of the larger async-services candidate. The chosen trait supports startup
composition and deterministic fakes without spreading provider wire types or
async requirements through the callers (`docs/ARCHITECTURE.md:43`).

The design also requires a clear division of responsibility: an adapter makes
one bounded attempt; the controller owns durable intent, local quota reservations,
retry timing, and whether an editorial candidate may advance. Moving all of those
responsibilities into an HTTP adapter would make attempted effects and repairs
harder to account for (`docs/ARCHITECTURE.md:309`, `NOTES.md:11`).

## Decision

Use the object-safe blocking `ModelProvider: Send` trait. Its methods are local
`identity`, metadata `capabilities` and `quota_status`, and one-attempt `complete`.
Inputs and outputs are provider-neutral data structures. None exposes a Coarena
HTTP client, JSON completion wire type, future, callback, or storage connection
(`src/providers/mod.rs:10`).

Implement Coarena as the adapter that owns its HTTP contract and maps it into
those neutral types. Keep the HTTP transport private to that module. Production
composition currently constructs this adapter directly and passes it as a boxed
trait object to the content worker (`src/providers/coarena.rs:39`,
`src/app/commands.rs:558`, `src/app/workers.rs:147`).

The following twelve implementation claims are the review checkpoints for this
ADR.

| ID | As-built claim | Code evidence |
| --- | --- | --- |
| LP-01 | `ModelProvider` is a blocking, object-safe, `Send` trait with no generic methods or associated provider wire types. | `src/providers/mod.rs:10`. |
| LP-02 | Capabilities, quota, request/schema, response/usage, and typed errors are neutral structures; unknown usage/limits remain optional rather than fabricated zero. | `src/providers/mod.rs:35`, `src/providers/mod.rs:51`, `src/providers/mod.rs:124`, `src/providers/mod.rs:194`, `src/providers/mod.rs:303`. |
| LP-03 | Production composition boxes Coarena behind the trait, and the serial content worker owns that object rather than the editorial modules. | `src/app/commands.rs:558`, `src/app/workers.rs:147`. |
| LP-04 | The adapter fixes the initial base/model and sends one non-streaming completion request with two messages and explicit `max_tokens`. | `src/providers/coarena.rs:16`, `src/providers/coarena.rs:551`. |
| LP-05 | Private transport owns Bearer authentication, separate blocking clients, timeout/body bounds, relevant headers, disabled redirects, and disabled implicit retries. | `src/providers/coarena.rs:43`, `src/providers/coarena.rs:74`. |
| LP-06 | Metadata has a fifteen-minute cache and ten-second start spacing; `quota_status` performs at most one GET per invocation while collecting `/key` and `/limits`. | `src/providers/coarena.rs:18`, `src/providers/coarena.rs:216`, `src/providers/coarena.rs:402`. |
| LP-07 | Account fields become neutral eligibility and limits; missing or invalid critical information blocks readiness, while positive funded balance or disabled free-tier access is ineligible. | `src/providers/coarena.rs:250`, `src/providers/coarena.rs:615`, `src/providers/mod.rs:86`. |
| LP-08 | Daily quota and ordinary rate limits are distinct categories; a completion quota rejection invalidates cached account/limits data without making a hidden metadata request. | `src/providers/coarena.rs:735`, `src/providers/coarena.rs:567`. |
| LP-09 | Effective output allowance is capped against known model/account limits and checked with a conservative prompt-byte context estimate; the response records the effective value and reduction flag. | `src/providers/coarena.rs:523`, `src/providers/coarena.rs:889`. |
| LP-10 | Body model and normalized substitution headers are checked; substitution in an otherwise acceptable HTTP response returns `MODEL_SUBSTITUTED` with its received candidate retained. | `src/providers/coarena.rs:901`, `src/providers/coarena.rs:1016`, `src/providers/coarena.rs:1060`. |
| LP-11 | Completion parsing requires one usable assistant choice and an acceptable finish; length, null/empty/reasoning-only, tool, refusal, malformed, and incomplete outcomes are rejected and retained. | `src/providers/coarena.rs:963`, `src/providers/coarena.rs:1030`, `src/providers/coarena.rs:1060`. |
| LP-12 | Core accounting and acceptance consume neutral results: reservations precede dispatch, candidates precede validation, substitution blocks advancement, and retries are decided outside the adapter. | `src/app/controller.rs:637`, `src/storage/repository.rs:445`, `src/app/controller.rs:769`, `src/app/controller.rs:846`. |

### The trait isolates provider mechanics, not editorial policy

`CompletionRequest` carries an attempt ID, selected model, system instructions,
bounded user evidence, logical schema name/version, requested output tokens,
and a deadline. The Article prompt constructs an `ArticlePlan` request; the
adapter only sees the neutral envelope. It does not need an ArticleBrief,
ShortBrief, or a format-selection branch
(`src/providers/mod.rs:124`, `src/editorial/article/prompt.rs:37`).

`CompletionResponse` retains raw response bytes, assistant content, returned model,
request identity, finish category, optional usage/cost, elapsed time, effective
allowance, and normalized metadata. Reasoning token counts can be recorded, but
reasoning text is not substituted for assistant content
(`src/providers/mod.rs:158`, `src/providers/mod.rs:194`,
`src/providers/coarena.rs:940`, `src/providers/coarena.rs:988`).

Errors have a stable category/code, certainty, optional HTTP status/request ID,
retry/reset information, and restricted diagnostic bytes. An unusable response
can be attached to the error for durable candidate history. Routine `Debug`
output exposes bounded operational metadata rather than prompts, response bodies,
or credential values (`src/providers/mod.rs:303`,
`src/providers/mod.rs:338`, `src/providers/mod.rs:118`).

### Coarena owns the wire contract

The adapter's private transport constructs routes, applies authentication to
authenticated calls, bounds the body, and selects a small header allowlist.
`/models` is public; account metadata and completions use authentication. The
completion body contains `model`, `messages`, `stream=false`, and `max_tokens`.
It does not send both token-limit field names or add tools, browsing, history,
or unsupported sampling fields (`src/providers/coarena.rs:74`,
`src/providers/coarena.rs:104`, `src/providers/coarena.rs:551`).

The current implementation does not send `response_format`. Correctness rests
on prompt instructions plus local strict plan parsing. The design permits an
optional provider-side JSON request when supported, but no automatic optional-
parameter negotiation should be claimed from the current minimal request body
(`docs/ARCHITECTURE.md:323`, `src/providers/coarena.rs:551`,
`src/editorial/article/plan.rs:22`).

Transport failures are converted into stable categories and dispatch certainty.
The adapter keeps sanitized request IDs and redacts diagnostic scalar values;
it does not pass a generic HTTP error display into routine observability
(`src/providers/coarena.rs:87`, `src/providers/coarena.rs:316`,
`src/providers/coarena.rs:347`, `src/providers/coarena.rs:774`).

### Quota interpretation belongs to the adapter; quota policy has a core owner

Coarena-specific `/key` and `/limits` structures are private deserialization
types. The adapter combines available ceilings conservatively, distinguishes
eligible/ineligible/unknown free access, and returns neutral `QuotaStatus`.
Unknown or malformed budget-critical data cannot mean unlimited usage
(`src/providers/coarena.rs:250`, `src/providers/coarena.rs:615`,
`src/providers/coarena.rs:655`).

`QuotaStatus::generation_ready` is a provider-neutral readiness predicate: fresh
supported quota, free eligibility, zero funded balance, positive operational
ceilings, and known usage for the advertised daily budget. It does not inspect
Coarena JSON (`src/providers/mod.rs:86`). The controller additionally requires
fresh available capabilities and schedules explicit metadata operations
(`src/app/controller.rs:56`, `src/app/controller.rs:400`).

Daily exhaustion is distinguished from ordinary minute-level rate limiting by
the adapter's status/error-envelope normalization. On a completion daily-quota
rejection, local metadata caches are invalidated, but that completion invocation
does not add an unrecorded GET (`src/providers/coarena.rs:567`,
`src/providers/coarena.rs:742`). The controller clears its neutral metadata view
and persists the retry/blocker decision with the returned reset/server minimum
information (`src/app/controller.rs:793`, `src/app/controller.rs:846`,
`src/retry.rs:554`).

Installation-wide local reservations remain in the store: at most eight model
attempts per UTC day, at most three POST reservations per job, no more than two
candidate responses, and no second model flight. These are not replaceable by
the adapter's process-local cache or spacing checks
(`src/retry.rs:499`, `src/storage/schema/001.sql:59`).

### Model substitution is a failed contract, with the response preserved

The adapter compares the requested model with the response model and relevant
substitution/original-model metadata. It maps a substitution to
`ProviderCode::ModelSubstituted` in the unavailable-model category and attaches
the received candidate to the error (`src/providers/coarena.rs:1016`).

The worker returns that neutral result, and storage saves its raw bytes, returned
model, effective limits, and full serialized response/error before evaluation.
The result cannot become a normal current revision just because its assistant
content happens to parse as valid JSON (`src/app/workers.rs:162`,
`src/storage/repository.rs:455`, `src/app/controller.rs:775`).

The core also checks normalized model/substitution metadata defensively through
`ReceivedAttempt::problem`, then uses a stable code/failure kind to block the job.
It never parses an `x-model-*` header itself
(`src/editorial/journal.rs:98`, `src/app/controller.rs:810`,
`src/retry.rs:101`). Thus “substitution handling lives in the adapter” means
wire detection and normalization; the core still owns the resulting workflow
and no-delivery decision.

### Reduced output allowance is explicit, but not a quality certificate

The adapter takes the lower known model/account ceiling and caps the requested
allowance. It checks prompt UTF-8 bytes plus that allowance against a known
context ceiling, deliberately using a pessimistic input estimate rather than
silently truncating evidence (`src/providers/coarena.rs:523`).

Both successful responses and rejected received candidates retain
`effective_output_tokens` and `allowance_reduced`. Storage records the effective
limit and serialized response. This permits an operator to distinguish the
requested allowance from the one actually sent
(`src/providers/coarena.rs:889`, `src/providers/mod.rs:205`,
`src/storage/repository.rs:460`).

The design requires a live acceptance sample when an allowance is reduced.
The Phase 3 handoff explicitly leaves that as a release gate. The reviewed code
records the reduction; it does not contain a persisted sample-approval registry
that automatically authorizes each reduced allowance. An ADR must not describe
that unbuilt registry as existing behavior
(`docs/ARCHITECTURE.md:329`, `NOTES.md:9`).

Reduced tokens never relax envelope or editorial rules. A length-finished reply
is rejected rather than salvaged. A new bounded repair can be scheduled only
under the existing candidate/repair/attempt limits; it is a separate request,
not continuation of partial text (`src/providers/coarena.rs:982`,
`src/editorial/journal.rs:140`, `src/app/controller.rs:823`).

### Replacing a provider

A replacement adapter implements the four blocking methods, maps its wire
responses/errors into the neutral types, defines truthful capability/quota
semantics, and makes `complete` exactly one bounded attempt. It must preserve
unknown values and external-outcome certainty rather than force every vendor
into a fabricated Coarena-like account response
(`src/providers/mod.rs:10`, `src/providers/mod.rs:69`,
`docs/ARCHITECTURE.md:315`).

Application construction and configuration registration must then select that
adapter. Today production construction is explicitly Coarena-specific; this is
not a hot-pluggable provider registry. The promised isolation is that swapping
the adapter and composition/configuration wiring leaves the Short Post/Article
core, renderers, and validators unchanged
(`src/app/commands.rs:558`, `docs/ARCHITECTURE.md:47`).

The existing handoffs describe two fake providers exercising the neutral
contract and later both editorial formats. That is useful evidence of the
abstraction's intent and integration work, not proof that a second live provider
has been accepted (`NOTES.md:13`, `NOTES.md:31`).

## Alternatives considered

### Generic/static blocking composition

Candidate A could provide compile-time specialization, but the design rejected
propagating provider type parameters through orchestration and making runtime
selection less convenient. A boxed trait object permits construction-time choice
and simple fakes with the same caller shape
(`docs/ARCHITECTURE.md:45`, `src/app/workers.rs:149`).

The choice is not based on a measured dynamic-dispatch performance advantage.
Provider calls are bounded external operations and the repository emphasizes
interface isolation and maintainability, not trait-call microbenchmarks.

### Provider-specific calls from each editorial pipeline

This conflicts with the accepted boundary that HTTP status codes, OpenAI wire
structures, quota fields, and substitution headers remain in an adapter.
Duplicating them in both formats would make provider changes require editorial
changes and risk inconsistent rejection behavior
(`docs/ARCHITECTURE.md:47`, `src/providers/coarena.rs:817`).

The current dedicated prompt and validator modules instead consume neutral
requests and received attempts. Both can reject the same normalized substitution
or finish problem without learning Coarena header names
(`src/editorial/article/prompt.rs:37`, `src/editorial/journal.rs:98`).

### Async provider interface

Candidate C would better suit high I/O concurrency, but would spread async
requirements into callers and tests. The selected worker serializes one content
operation, so a blocking object-safe interface matches the actual execution
model without a new application runtime (`docs/ARCHITECTURE.md:45`,
`src/app/workers.rs:156`). ADR 0003 records the broader runtime decision.

### Automatic model fallback and hidden retries

These were expressly excluded, rather than implemented as alternate success
paths. Another model changes the selected-model contract; a hidden POST retry
would bypass durable attempt accounting. The adapter rejects non-Luna requests,
disables transport retries, and returns received substitutions as errors
(`docs/ARCHITECTURE.md:329`, `src/providers/coarena.rs:444`,
`src/providers/coarena.rs:56`, `src/providers/coarena.rs:1036`).

## Consequences

### Benefits visible in the implementation

Wire evolution is concentrated in one module: metadata parsing, header handling,
HTTP errors, finish reasons, optional usage, and cost conversion do not enter
format validators. The core stores and acts on stable provider-neutral results
(`src/providers/coarena.rs:735`, `src/providers/coarena.rs:880`,
`src/storage/repository.rs:445`).

Single-attempt calls let durable accounting remain honest. The controller reserves
intent before worker dispatch, and saved malformed/substituted/length-finished
candidates remain available when no revision is delivered
(`src/app/controller.rs:637`, `src/providers/coarena.rs:1060`).

Explicit allowance and uncertainty metadata make constrained or ambiguous provider
behavior visible without substituting another model or accepting partial content
(`src/providers/mod.rs:194`, `src/providers/mod.rs:303`).

### Costs and limits visible in the implementation

The adapter contains substantial private parsing and validation code. Metadata
schema drift can block generation even when the completion endpoint would accept
a request; this follows the decision to require a known free/quota contract
(`src/providers/coarena.rs:504`, `src/providers/coarena.rs:624`).

Metadata caching and account preflight cannot guarantee capacity against account
traffic outside this application. A later server rejection remains authoritative.
The design explicitly requires this boundary, and the adapter invalidates cached
usage on the relevant response (`docs/ARCHITECTURE.md:608`,
`src/providers/coarena.rs:567`).

The neutral interface still carries useful concepts such as model identity,
quotas, token ceilings, and response certainty. A new provider whose capabilities
cannot establish required readiness may stay blocked rather than fit by pretending
unknown means eligible or unlimited (`src/providers/mod.rs:69`,
`src/providers/mod.rs:86`). Provider substitution is operationally possible at
the adapter boundary, not automatically a valid product configuration.

Live account behavior and reduced-allowance output quality are unverified in this
documentation lane. Existing handoff fixture/test claims are attributed to those
handoffs; no model request, quota probe, or test run was performed here
(`NOTES.md:9`, `NOTES.md:81`).

## What would change this decision

- A second accepted live provider should be added through a new adapter and
  composition/configuration registration. If it requires editorial changes merely
  to parse its wire format, the abstraction has failed and should be repaired
  (`docs/ARCHITECTURE.md:784`).
- A requirement for streaming, tool execution, conversation state, or many
  simultaneous completions would exceed this deliberately small one-attempt
  blocking contract and require a new interface/runtime decision
  (`docs/ARCHITECTURE.md:311`, `docs/ARCHITECTURE.md:45`).
- If Luna is unavailable, paid-only, substituted, or incompatible with reliable
  quota metadata, generation remains blocked until a deliberate provider/model
  decision is made; this ADR does not authorize a fallback
  (`docs/ARCHITECTURE.md:783`, `src/providers/coarena.rs:497`).
- If accepted output quality cannot be achieved at advertised free-account caps,
  revise tested allowances or Article scope. Preserve complete-output and
  provenance requirements; do not treat recorded reduction as acceptance
  (`docs/ARCHITECTURE.md:785`, `NOTES.md:9`).
- If metadata contract changes prevent truthful readiness, revise the adapter
  fixtures/normalization and establish the live contract before enabling new
  generation. Keep installation-wide reservations and retry timing outside the
  adapter (`src/providers/coarena.rs:402`, `src/retry.rs:450`).
