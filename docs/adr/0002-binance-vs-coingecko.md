# ADR 0002: Binance public market data is the initial market source

## Status

Accepted — as built.

Decision and implementation review date: 2026-12-07. This record describes the
Phase 5 Binance adapter and the factual contracts used by the current editorial
and storage code (`NOTES.md:45`). It records one implemented market source and
an explicit extension boundary, not an already available second-source failover.

## Context

The application needs a small amount of fresh public crypto market evidence for
scheduled and manually requested drafts. It does not require a global benchmark,
market-cap coverage, continuous streaming, an exchange account, or trading
functionality. The design permits a free keyless source such as CoinGecko but
does not require that particular vendor (`docs/ARCHITECTURE.md:71`).

CoinGecko's keyless documentation describes an IP-shared pool of approximately
five requests per minute, dynamically affected by server load, and explicitly
says that keyless access is unsuitable for production workloads, scheduled
polling, and high-frequency updates. It also requires attribution.[^COINGECKO]
This is a reason to reject that access mode for the scheduled application; it
is not a claim that all CoinGecko plans share those limits.

The application's sparse cadence is lower than that nominal rate. The decision
therefore should not be explained as a demonstrated arithmetic inability to fit
our requests into five calls per minute. The relevant problem is the shared pool,
variable service allowance, and the vendor's explicit scheduled-production
limitation (`docs/ARCHITECTURE.md:73`).[^COINGECKO]

Binance documents a public-data-only host that requires no authentication and
supports the selected rolling ticker endpoint.[^BINANCE-PUBLIC] That is sufficient
for exchange-scoped observations, provided the evidence, copy, and references
continue to name the actual venue and quote unit. Choosing that source trades
away market-wide scope rather than quietly presenting one exchange as the whole
market (`docs/ARCHITECTURE.md:75`, `docs/ARCHITECTURE.md:77`).

## Decision

Use the fixed HTTPS endpoint
`https://data-api.binance.vision/api/v3/ticker/24hr` through the blocking Binance
adapter. Requests explicitly select configured symbols and `type=FULL`. No
account credential or authentication header is added to this request path
(`src/sources/facts.rs:9`, `src/sources/binance.rs:188`,
`src/sources/binance.rs:203`).

The following twelve implementation claims are the review checkpoints for this
ADR.

| ID | As-built claim | Code evidence |
| --- | --- | --- |
| MD-01 | The production URL comes from the fixed `MARKET_URL` constant, and the production Binance constructor uses it. | `src/sources/facts.rs:9`, `src/sources/binance.rs:122`. |
| MD-02 | A request must contain 1–10 configured pairs; it sends an explicit JSON symbols array plus `type=FULL`, never an omitted-symbol exchange-wide request. | `src/sources/binance.rs:154`, `src/sources/binance.rs:188`, `src/sources/binance.rs:205`. |
| MD-03 | Production HTTP uses a reusable blocking client, five-second connect and fifteen-second overall limits, no redirects, and no transport retries. | `src/sources/binance.rs:125`. |
| MD-04 | Acquisition is one unauthenticated GET with a bounded body capture; failed/incomplete/oversize responses retain diagnostic bytes and server retry information. | `src/sources/binance.rs:209`, `src/sources/binance.rs:221`. |
| MD-05 | Decoding requires all ticker fields and the requested pair set, rejects duplicates/unexpected/missing pairs, and parses decimals without binary floating point. | `src/sources/binance.rs:23`, `src/sources/binance.rs:39`, `src/sources/facts.rs:22`. |
| MD-06 | Typed observations require the exact USDT quote, consistent positive prices, nonnegative volumes, nonzero trades, and an approximately daily ordered window. | `src/sources/market.rs:61`, `src/sources/market.rs:76`. |
| MD-07 | Source close times must be within fifteen minutes of now and no more than five minutes ahead; cache reuse rechecks freshness. | `src/sources/binance.rs:92`, `src/sources/binance.rs:161`, `src/sources/binance.rs:265`. |
| MD-08 | Identical pair sets can reuse a validated snapshot for less than sixty seconds; GET starts, including failed calls, have a sixty-second minimum spacing. | `src/sources/binance.rs:161`, `src/sources/binance.rs:178`, `src/sources/binance.rs:208`. |
| MD-09 | Publishable frames preserve pair, Binance venue, exact value/unit, and observation or interval times; references disclaim whole-market and causal conclusions. | `src/sources/facts.rs:355`, `src/sources/facts.rs:379`. |
| MD-10 | The controller persists acquisition intent and result, checks source currentness, and schedules failures through service-specific retry state. | `src/app/controller.rs:553`, `src/app/controller.rs:466`, `src/app/controller.rs:920`, `src/app/controller.rs:846`. |
| MD-11 | Market 403/418/451 responses block the source; transient market failures are classified separately from permanent invalid input, and attempts are durably bounded. | `src/retry.rs:121`, `src/retry.rs:502`, `src/retry.rs:505`. |
| MD-12 | `MarketSource` is an injection boundary, but production snapshots and durable decoding currently remain Binance-specific. | `src/sources/market.rs:37`, `src/domain/evidence.rs:38`, `src/storage/repository.rs:206`. |

### Make the source's scope part of every factual claim

The fact ledger publishes a deliberately smaller set of values than the adapter
stores: last price, source change percentage, and quote volume, with labels,
venue, unit, and source timestamps. Stored high/low/open prices, base volume,
and trade count are useful for input consistency without automatically becoming
new kinds of publishable prose (`src/sources/binance.rs:65`,
`src/sources/facts.rs:147`).

The exact-decimal layer rejects exponent notation, whitespace, invalid precision,
and out-of-range values. Rendering removes insignificant trailing zeros while
preserving the decimal value and meaningful sign. It does not calculate a new
percentage or abbreviate a quantity to make the copy shorter
(`src/sources/facts.rs:22`, `src/sources/facts.rs:60`).

Price frames say the named pair was observed on Binance at a stored UTC time.
Change and volume frames include the rolling duration and both endpoints. USDT
is retained as USDT. The references explicitly state that the exchange data does
not represent the whole market or explain price changes
(`src/sources/facts.rs:359`, `src/sources/facts.rs:363`,
`src/sources/facts.rs:379`).

This is why the source choice reaches the editorial contract. A numerically
accurate price can still be a false claim if its venue, subject, quote unit, or
time window changes. Whole frames and independent provenance checks protect
that association (`docs/ARCHITECTURE.md:254`,
`src/editorial/article/validate.rs:290`).

### Fetch only when work needs evidence

The controller first considers a recently stored market snapshot with the same
pair set and current source times. Otherwise it reserves an explicit market
operation and dispatches it to the content worker. The adapter also maintains
its own short process-local cache. Neither mechanism is a background continuous
price poller (`src/app/controller.rs:536`,
`src/app/controller.rs:553`, `src/sources/binance.rs:161`).

The durable reservation checks market start spacing and the job's acquisition
attempt count. Adapter spacing independently protects calls within the worker's
lifetime. This layered accounting keeps retries visible and prevents a restart
from erasing the controller's last persisted start
(`src/retry.rs:499`, `src/sources/binance.rs:178`).

## Alternatives considered

### CoinGecko keyless access

This was the explicit alternative discussed in the design. It offers useful
public endpoints, but the keyless service's shared-IP behavior and documented
unsuitability for scheduled production polling conflict with this application's
operating pattern (`docs/ARCHITECTURE.md:73`).[^COINGECKO]

The rejection applies to keyless access. Moving to a keyed Demo or paid plan
would introduce a different quota, credential, and usage contract requiring a
new decision. The chosen implementation contains no CoinGecko adapter or
automatic account-plan change; production composition constructs Binance
(`src/app/commands.rs:575`).

### A general authenticated exchange API

The design deliberately chose the public-data-only host rather than using
account/trading endpoints for market observations. The selected host provides
the needed public route without an exchange key.[^BINANCE-PUBLIC] The request
implementation contains a GET and query parameters only; it has no account,
wallet, order, or signing operation (`docs/ARCHITECTURE.md:75`,
`src/sources/binance.rs:203`).

This is a boundary choice within the Binance option, not evidence that an
authenticated endpoint would yield better editorial facts. A credential adds
no required capability for the current ticker request.

### Multi-source aggregation or automatic failover

The architecture defers additional sources until a later source decision. There
is no requirement for globally aggregated prices, and no implemented normalization
contract for merging venues (`docs/ARCHITECTURE.md:77`). Such a system would need
explicit source identities, quote semantics, time alignment, licensing, and a
definition of which observation the draft represents.

Automatic failover was not chosen because it could silently change the meaning
of the evidence. The current typed snapshot identifies Binance and the durable
loader replays Binance decoding. Returning a different provider's values through
the same shape would incorrectly retain those labels
(`src/domain/evidence.rs:62`, `src/storage/repository.rs:209`).

### Stale cached data during an outage

This is not an accepted fallback. The cache only returns a snapshot that passes
the same freshness check. A previously true price remains historical evidence,
but cannot become a fresh generation input by changing its fetched time or
removing its source timestamp (`src/sources/binance.rs:161`,
`src/app/controller.rs:575`, `docs/ARCHITECTURE.md:521`).

## Consequences

### Benefits visible in the implementation

Market acquisition requires no exchange-account setup and sends one bounded
request for a small explicit symbol set. Failed acquisitions do not masquerade
as empty successful snapshots. The raw response remains available for local
inspection and normalized values are reconstructed when evidence is loaded
(`src/sources/binance.rs:209`, `src/sources/binance.rs:258`,
`src/storage/repository.rs:206`).

The narrow source makes the acceptable claim easy to state: a particular Binance
pair in USDT at a particular time. The deterministic source references and
whole factual sentences preserve that scope across Article rendering and review
(`src/sources/facts.rs:355`, `src/sources/facts.rs:379`).

The source has its own breaker/blocker state. A network outage on Binance does
not intrinsically require disabling stored-draft review or verified-file
opportunity work, provided their provider, storage, and Telegram prerequisites
remain healthy (`src/retry.rs:430`, `src/app/controller.rs:197`,
`src/app/controller.rs:500`).

### What breaks when Binance is unavailable

Fresh market generation cannot acquire a valid snapshot. Transport errors,
timeouts, rate limits, and applicable service errors follow bounded acquisition
retry policy; malformed/inconsistent source data fails input validation. Market
403, 418, or 451 responses produce a source blocker rather than an alternate-host
request (`src/retry.rs:121`, `src/app/controller.rs:930`).

Jobs retain their deadlines and attempt history, so a long outage can leave work
blocked, exhausted, or expired. It does not trigger a fabricated price or a model
request to guess missing data. A saved candidate or draft can still proceed only
if its own bound evidence satisfies the relevant currentness window
(`src/app/controller.rs:575`, `src/app/controller.rs:888`,
`src/app/recovery.rs:127`).

Already generated market copy is historical truth with a separate usefulness
limit: Short Post and Article delivery/ready windows differ. Outage recovery does
not relabel the old snapshot as current or automatically regenerate a successfully
stored draft (`src/app/recovery.rs:143`,
`src/editorial/article/validate.rs:263`).

No live availability guarantee follows from the chosen URL. The design requires
a deployment-host availability soak, including regional/IP restrictions; that
assumption remains a live acceptance matter. This lane performed source review
and public documentation retrieval, not market requests or the soak
(`docs/ARCHITECTURE.md:790`).

### What the actual fallback would require

Immediate operation uses the persisted blocker/retry behavior and continues
other eligible work. The replacement path is an explicit follow-up source
decision choosing a documented free source whose access, use terms, availability,
and data scope fit the workload (`docs/ARCHITECTURE.md:849`).

`MarketSource` is the transport injection point, but a genuinely different source
needs more than a new HTTP implementation today. Source identity in
`EvidenceSnapshot::market`, Binance decoding in `load_snapshot`, ledger venue/
URL fields, and deterministic frames/references would need a versioned extension.
An aggregate USD quote cannot be passed off as a Binance USDT observation
(`src/sources/market.rs:37`, `src/domain/evidence.rs:62`,
`src/storage/repository.rs:211`, `src/sources/facts.rs:155`).

That work can preserve the editorial principle of typed evidence and referenced
whole blocks, but it must revise the source contract and relevant provenance
rules deliberately. The current trait should not be documented as proof of
fully interchangeable source semantics.

## What would change this decision

- Persistent regional restrictions, low deployment-host availability, or repeated
  failure to obtain fresh valid evidence within job lifetimes would falsify the
  chosen source's suitability (`docs/ARCHITECTURE.md:790`).
- A requirement for aggregate market prices, fiat USD, market capitalization,
  cross-exchange comparisons, or another quote unit would exceed the current
  evidence and rendering contract (`docs/ARCHITECTURE.md:77`).
- A documented free CoinGecko access mode with suitable scheduled-use permission,
  dependable quota, and a compatible attribution/use contract could reopen the
  comparison. Its semantics would still need an explicit source migration.
  The current keyless documentation does not establish those conditions.[^COINGECKO]
- Verified input-quality problems or a source schema change would require revising
  the adapter and fact normalization before admitting new evidence. Missing fields
  must continue to fail instead of becoming zeros (`src/sources/binance.rs:39`).
- A deliberate multi-source requirement would call for a new ADR covering identity,
  normalization, licensing, window alignment, fallback disclosure, and durable
  decoding of older snapshots. It cannot be implemented honestly as a hidden
  endpoint switch (`src/storage/repository.rs:206`).

[^COINGECKO]: CoinGecko, “Keyless Public API.” <https://docs.coingecko.com/docs/keyless-public-api>. Accessed 2026-12-07. The readable page describes approximately five calls per minute in a dynamic shared-IP pool, required attribution, and unsuitability for production scheduled polling. The rate is approximate and applies to keyless access.
[^BINANCE-PUBLIC]: Binance, “Market Data Only URLs,” official documentation source. <https://raw.githubusercontent.com/binance/binance-spot-api-docs/master/faqs/market_data_only.md>. Accessed 2026-12-07. Confirms authentication-free `data-api.binance.vision` and support for `GET /api/v3/ticker/24hr`. It does not prove this deployment's availability or a service-level guarantee.
