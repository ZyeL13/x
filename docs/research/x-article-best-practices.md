# X Article and market-post writing research

Research and implementation review date: 2026-12-07.

This note supports a later editorial tuning pass for SQ-Alpha 2.0. It records
external evidence, the current implementation, and proposed editorial settings
separately. Proposed settings below are local choices for evaluation, not claims
about an X recommendation system or measured engagement gains.

## Research access and limits

Parallel MCP search was unavailable through the tools exposed to this session;
MCP resource and template discovery returned no resources. The available web
search fallback returned empty results for both targeted and broad queries.
A direct DuckDuckGo search returned a human-verification challenge. Direct URL
retrieval nevertheless supplied the seven readable sources in the register below.

**The 2025–2026 X-specific performance research is unresearched.** Neither search
route supplied usable evidence for an Article length sweet spot, completion rate,
preferred sentence count, ideal numeric density, emoji engagement effect, or
ranking benefit. X's Articles help page and organic best-practices page returned
HTTP 403. A product-blog retrieval also failed. These failed retrievals are not
citations supporting platform features or performance claims.

Accordingly, the X-specific recommendations use the repository's design and code.
The readable external research supplies broader web-reading and statistical-writing
principles, with its original publication dates disclosed. It does not establish
that those principles were experimentally verified on Indonesian crypto accounts
or X Articles in 2025–2026. There are no invented platform statistics in this note.

The following attempted URLs document the access gap only:

- <https://help.x.com/en/using-x/articles> — HTTP 403 on 2026-12-07.
- <https://business.x.com/en/basics/organic-best-practices> — HTTP 403 on 2026-12-07.
- <https://blog.x.com/en_us/topics/product/2024/introducing-articles> — transport failure on 2026-12-07.

## What this repository means by Article

Article is an editorial output format with its own plan, renderer, and validator.
The application sends a review package to Telegram; the person chooses the
available X destination and manually copies the text. The design explicitly leaves
the person's Article feature and preferred length open. It does not establish
an account entitlement, a native Article publishing integration, or a measured
audience preference (`docs/ARCHITECTURE.md:9`, `docs/ARCHITECTURE.md:847`).

The implemented main-text range is 300–700 words. Title, headings, and source
references are excluded; factual blocks are included. An authored paragraph must
be a single paragraph of at most 120 words. The title must contain 5–12
whitespace-delimited words and at most 100 characters
(`src/editorial/article/validate.rs:105`, `src/editorial/article/validate.rs:114`,
`src/editorial/article/validate.rs:151`). These are application acceptance rules,
not an externally demonstrated X length optimum.

The schema permits 2–4 sections, 1–3 prose paragraphs per section, and 0–3
factual-block IDs per section. The default market outline currently has two
sections, while the opportunity outline can add sections for verified notes
(`src/editorial/article/plan.rs:49`, `src/editorial/article/plan.rs:74`,
`src/editorial/article/plan.rs:82`, `src/editorial/article/brief.rs:32`,
`src/editorial/article/brief.rs:66`). A later tuning pass should start from this
actual shape rather than assume an unrestricted Markdown document.

## Reading long posts: relevance before length

### What the accessible research supports

Nielsen Norman Group's 2020 synthesis of eye-tracking studies describes scanning
as a persistent reading behavior. It identifies motivation, task, focus, and
personal preferences as factors affecting willingness to read. It recommends
clear headings, important information up front, and plain language.[^R2]

Its 2023 long-form study recommends planning and editing before formatting,
removing unnecessary detail, providing a useful overview, and dividing material
into digestible sections. That study defines its own long-form scope as content
exceeding 1,000 words. Its recommendations can inform our organization, but its
scope is different from this application's 300–700-word format.[^R3]

The older 1997 study reports a preference for concise, scannable, objective web
writing and describes promotional exaggeration as a burden on readers. This note
uses that finding as historical support for an editorial direction; it does not
reuse its percentages as an X engagement estimate.[^R1]

### Length sweet spots and what remains unknown

No readable source in this review establishes a universal 2025–2026 X Article
word-count sweet spot. A platform character ceiling, a writer's anecdote, and a
measured completion-rate optimum would be different kinds of evidence. None
should be substituted for the others. The 300–700-word range comes from the
design and validator, not this research (`docs/ARCHITECTURE.md:27`,
`src/editorial/article/validate.rs:151`).

**Proposed local setting:** begin with a 330–450-word main-text target for the
default market outline. Use more of the allowed range only when additional
verified material adds a distinct point. This creates room above the hard minimum
without treating the upper bound as a quota to fill. The rationale combines the
repository's evidence restrictions with the external recommendation to cut
unnecessary material (`docs/ARCHITECTURE.md:386`).[^R3]

Measure the final rendering. A model's prose-word estimate omits fact expansion,
while a full-copy count includes headings and references that this validator
excludes. The stored `main_words` and `max_paragraph_words` measurements are the
relevant existing observations (`src/editorial/article/validate.rs:117`,
`src/editorial/article/validate.rs:142`).

### Hooks that state the value of reading

The scientific-writing usability study recommends accurate, succinct titles and
a short summary near the top. It warns that a flashy title unsupported by the
findings loses credibility, and explains how a summary helps readers decide
whether to read further.[^R4] The broader reading research likewise recommends
putting important information up front.[^R2]

**Proposed local hook pattern:** identify what the note examines, name its source
scope, and say what the reader can understand from it. For this application,
the hook can explain the reading task without inventing a directional market
conclusion. The model cannot put a fresh percentage, date, ranking, or price
comparison in the lead; authored numeric expressions are rejected
(`src/editorial/article/validate.rs:164`).

An illustrative authored lead opening is: “Gue baca catatan ini sebagai potret
pasangan di Binance, dengan batas sumber yang perlu tetap kelihatan.” This is
an editorial example, not a live market statement or a complete passing Article.
It offers a reading lens without claiming a rally, a cause, or a trading signal.
Naturalness and usefulness still need human review
(`docs/ARCHITECTURE.md:451`).

Avoid openings such as “Pasar kasih sinyal besar” unless the evidence contract
can support the meaning. A numeric-free sentence can still imply unsupported
market breadth or predictive authority. The current scanner catches known phrases
and punctuation; it does not prove the meaning of every paraphrase
(`src/editorial/article/validate.rs:164`, `docs/ARCHITECTURE.md:451`).

### Sectioning and what gets skipped

The accessible reading studies describe non-linear reading and recommend
meaningful headings, concise summaries, and content organized around the reader's
task.[^R2][^R4] The long-form study also shows why a sequence of large, poorly
formatted paragraphs can remain difficult to scan even when presented as a list.
Formatting alone does not supply useful structure.[^R3]

**Proposed local setting:** give each section a different question to answer.
For market copy, the first question is what was observed for the named pairs;
the second is how to read the rolling window and what it leaves unknown. For
opportunity copy, the questions are what is free and what the supplied record
does or does not establish. These purposes already match the deterministic
outline (`src/editorial/article/brief.rs:32`,
`src/editorial/article/brief.rs:66`).

Place concise explanatory paragraphs before the factual blocks they introduce.
That ordering is already fixed by the renderer: all section prose precedes all
selected fact blocks in that section. Interleaving prose, fact, prose, fact would
require a new rendering contract, not just revised prompt wording
(`src/editorial/article/render.rs:54`).

Use descriptive plain headings, such as “Potret pasangan di Binance” and “Batas
pembacaan jendela pengamatan.” Avoid a heading that repeats the title without
helping someone choose where to read. Exact and normalized repeated headings or
paragraphs are blocked; loosely paraphrased padding still requires editorial
judgment (`src/editorial/article/validate.rs:70`,
`src/editorial/article/validate.rs:347`).[^R2]

### Media: informative material needs actual evidence

The 2023 long-form study distinguishes informational visuals that help explain
content from decorative visuals that can lengthen the page without adding useful
information. It recommends relevant visuals and restraint with decoration.[^R3]
The scientific-writing study reports that figures can help its expert audience
assess findings, while also warning against excessive visual polish.[^R4]

**Proposed local setting:** treat a figure as optional and require it to answer a
question that text handles poorly. A future figure must retain source, venue,
unit, observation/window, and transformation information. This is a proposal
derived from the application's provenance boundary and statistical transparency
guidance, not an implemented media feature
(`docs/ARCHITECTURE.md:254`).[^R5]

The current Article plan contains text and fact references, with no image, chart,
caption, upload, or alt-text field (`src/editorial/article/plan.rs:7`). A single
ticker snapshot also supplies no time series from which to draw a candlestick or
historical trend chart (`src/sources/binance.rs:25`). A later media extension would
need its own evidence and accessibility contract. This note does not recommend
inventing a chart or adding decorative market imagery to the current pipeline.

## Credible market notes: select numbers without changing their meaning

### Lead with a bounded observation

Government Analysis Function guidance says producers should explain sources,
coverage, uncertainty, and limitations, and put quality information that affects
interpretation prominently alongside the findings. Its social-media section says
the phrasing should preserve the strengths and limitations despite limited space.
The guidance is dated 2018 and currently marked as under review; it is useful
communication guidance rather than an X performance study.[^R5]

For SQ-Alpha, a market observation is a named pair on Binance with an exact USDT
quote and an observation time. The official market-data-only documentation
confirms that the selected host serves public market data without authentication;
it does not turn a venue-specific observation into a global benchmark.[^R6]
The local ledger explicitly binds venue, quote, field, and rolling window
(`src/sources/facts.rs:152`).

**Proposed note sequence:** state the scope, show a small set of exact observations,
explain how their fields should be read, state the source limitation, and close
with a personal reflection about that limitation. This is an editorial choice
compatible with the current outline, not a market-analysis methodology claiming
predictive power (`src/editorial/article/brief.rs:32`).[^R5]

### What to show

For each selected numeric observation, preserve its subject, measurement, unit,
venue, and time. Those properties are already included in deterministic price,
rolling-change, and quote-volume frames. The renderer inserts complete sentences;
the model does not receive permission to put an approved value into an arbitrary
new clause (`src/sources/facts.rs:355`, `docs/ARCHITECTURE.md:256`).

The current market Article needs at least three distinct blocks over at least
two pairs and at least one price or quote-volume block. The default outline
suggests a price block for each of its first two pairs and a volume block for
the first pair. A tuning pass can select permitted blocks differently without
pretending those suggestions are a hard validator requirement
(`src/editorial/article/validate.rs:252`, `src/editorial/article/brief.rs:32`).

Preserve the rolling interval and its endpoints when a change or volume frame
contains them. “Today” is not a faithful replacement for the stored interval.
Use the renderer's UTC time rather than a model-written relative time such as
“barusan” (`src/sources/facts.rs:89`, `src/sources/facts.rs:363`). This applies the
general guidance to explain definitions and place limitations where they affect
interpretation.[^R5]

### What to omit

**Proposed selection policy:** omit redundant price recitations, unused high/low
values, raw trade counts, and field lists that do not answer the section's question.
The adapter stores more fields than the ledger publishes. The current publishable
market catalog offers price, change, and quote volume; adding another quantity
requires a deliberate fact-frame change (`src/sources/binance.rs:25`,
`src/sources/facts.rs:147`). Selecting fewer useful facts follows the long-form
guidance to remove unnecessary detail.[^R3]

Omit claims about global volume, market capitalization, flows, news causes,
liquidations, cross-exchange consensus, and future prices when the bound evidence
contains none of them. This is a source-contract restriction, not a claim that
those subjects are never useful in market analysis
(`docs/ARCHITECTURE.md:77`, `src/sources/facts.rs:379`).

Do not improve readability by rounding, using k/m/b abbreviations, calculating a
fresh ratio, or turning a price difference into a new percentage. Exact decimals
normalize insignificant trailing zeros but retain the source value and meaningful
sign. Article authored fields reject numeric expressions even when expressed as
number words (`src/sources/facts.rs:22`, `src/sources/facts.rs:60`,
`src/editorial/article/validate.rs:177`).

### Number budgets are about decisions, not digit counts

**Proposed local budget:** use three market measurement blocks in the default
Article, distributed as two in the observation section and one in the window/
limitations section. Expand to four only when the extra block supports a distinct
question and the final main-text budget still works. These are proposed editorial
settings; the schema's upper bound remains three IDs per section
(`src/editorial/article/plan.rs:82`).

Count a measurement block separately from its timestamp and window labels. A
single rolling-change block necessarily includes a percentage, a duration, and
endpoint dates. A raw “no more than several digit tokens” rule would penalize the
very context required to interpret it. The current rule is provenance of every
numeric expression, not a maximum number of digits
(`src/sources/facts.rs:363`, `src/editorial/article/validate.rs:307`).

**Proposed authored-number budget:** zero in the title, lead, headings, authored
paragraphs, and closing. This is already enforced by `AR-NUMBERS`, including
standalone number words. Explain the meaning of a field in ordinary prose, then
let the following renderer-owned block carry its exact value
(`src/editorial/article/validate.rs:164`).

### Source labels and credibility failures

The generated references name the Binance endpoint, each pair's observation time
and USDT scope, and the limitation that this exchange data does not represent the
whole market or explain price changes (`src/sources/facts.rs:379`). This makes
the source inspectable, consistent with the general guidance to be transparent
about data origin and the conclusions it can support.[^R5]

Reference URLs are accompanied by the immutable stored snapshot; fetching the
same endpoint later would be a new observation. The repository stores raw bytes,
normalized values, hashes, and source times, and reconstructs the bound snapshot
on load (`src/storage/schema/001.sql:39`, `src/storage/repository.rs:206`).
The public URL alone is not a permanent record of a historical price.

Common credibility mistakes for this pipeline include the following. These are
local review failure modes grounded in its source contract, with the broader
transparency rationale supplied by the statistical guidance.[^R5]

| Mistake | Why it changes the claim | Existing control |
| --- | --- | --- |
| Replacing USDT with USD | Changes the quote unit. | Whole frames and `AR-PROVENANCE`; `src/sources/facts.rs:361`. |
| Calling exchange volume global volume | Expands coverage beyond the evidence. | Exact-frame protection through `AR-PROVENANCE`, plus human review of commentary scope; `src/sources/facts.rs:369`. |
| Calling a rolling window a calendar day | Changes the measurement interval. | Endpoint-bearing frames; `src/sources/facts.rs:365`. |
| Explaining a move with an unsourced news event | Adds causal evidence that was never acquired. | Phrase rules plus human review; `src/editorial/article/validate.rs:164`. |
| Turning total opportunity supply into remaining supply | Replaces the announced quantity with an unobserved live inventory. | Exact supply block; `src/sources/facts.rs:372`. |
| Hiding material limits only at the end | Allows an overbroad reading before the qualification is seen. | Proposed early scope wording; human review remains necessary. |
| Reusing an old observation as current | Confuses historical truth with delivery freshness. | `AR-CURRENT`; `src/editorial/article/validate.rs:263`. |

CoinGecko is not a silent substitute for the selected source. Its readable
keyless documentation describes a dynamic shared-IP pool of approximately five
calls per minute and explicitly says it is unsuitable for production scheduled
polling.[^R7] More fundamentally, the current evidence and rendering name Binance;
changing the source requires a source-contract change, as explained in ADR 0002.

## Short-post craft for this market and crypto voice

### Sentence count and shape

There is no retrieved X-specific evidence for an ideal sentence count. The
application's actual contract is one factual sentence followed by commentary,
with 1–3 final sentences, at most 32 words per sentence, and dual 280-unit bounds
(`src/editorial/short/validate.rs:68`, `src/editorial/short/validate.rs:96`).

**Proposed default:** one factual sentence plus one brief personal observation.
Use an additional commentary sentence only when it supplies a distinct source
limit and still fits after complete factual and link expansion. This applies the
general preference for concise, objective copy, without claiming that two
sentences will outperform another shape on X.[^R1]

The current market ShortBrief selects a price frame. It does not create a compact
multi-indicator dashboard or automatically choose a change/volume frame. The
renderer-first contract is why a hook cannot simply be moved ahead of the factual
sentence in a prompt-only change (`src/editorial/short/brief.rs:27`,
`src/editorial/short/validate.rs:64`).

### Number density and voice

**Proposed numeric budget:** keep the one selected factual frame and add no model
numbers. Its timestamp is necessary context, not permission to add a target,
countdown, ranking, or second price. `SP-NUMBERS` already rejects numeric
commentary and checks rendered provenance
(`src/editorial/short/validate.rs:172`,
`src/editorial/short/validate.rs:231`).

Use “gue” to identify a personal reading of the supplied record. Avoid claiming
that the writer bought, claimed, traded, witnessed, or verified something that
the record does not establish. The current phrase list includes invented personal
actions as prohibited expressions (`src/editorial/primitives/policy.rs:35`).
This is the product's voice contract; it is not an externally measured engagement
effect of first-person Indonesian (`docs/ARCHITECTURE.md:26`).

An illustrative commentary sentence is: “Gue simpan ini sebagai catatan sumber,
dengan konteks yang tetap perlu dibaca.” Whether it adds enough value is a human
editorial decision. A sentence containing “gue” can still be vague or repetitive;
the lexical voice check does not establish usefulness
(`src/editorial/short/validate.rs:129`, `docs/ARCHITECTURE.md:451`).

### Emoji discipline and observation versus hype

There is no retrieved basis for a numerical emoji engagement recommendation.
**Proposed default:** omit emoji; allow a single relevant allowlisted character
when the reviewer prefers it. The built rule permits at most one and requires
the ShortPlan emoji identifier, outside facts and URLs
(`src/editorial/short/validate.rs:195`).

The accessible web-reading research describes promotional exaggeration as
unhelpful for credibility.[^R1] For this product, observation keeps the source,
scope, and uncertainty visible; hype adds urgency, a guaranteed outcome,
unsupported authority, or a forecast. The implemented phrase and imperative
lists reject examples such as “auto cuan,” “buruan,” and “beli sekarang”
(`src/editorial/primitives/policy.rs:5`,
`src/editorial/primitives/policy.rs:41`).

Do not replace a blocked phrase with a synonym that keeps the unsupported meaning.
“Gue yakin waktunya masuk” can still convey advice even without matching a listed
literal. Human semantic review remains necessary for both formats
(`docs/ARCHITECTURE.md:451`). Similarly, a disclaimer cannot supply evidence for
another sentence's claim (`docs/ARCHITECTURE.md:446`).

## Source register

These are seven distinct readable sources cited in this synthesis. An access
date records retrieval, not the publication date or proof of current X behavior.
Failed URLs in the access log are excluded from this count.

[^R1]: Jakob Nielsen, “How Users Read on the Web,” Nielsen Norman Group, published 1997-09-30. <https://www.nngroup.com/articles/how-users-read-on-the-web/>. Accessed 2026-12-07. Historical usability findings on scanning, objective language, promotional copy, and credibility; no X-specific experiment.
[^R2]: Kate Moran, “How People Read Online: New and Old Findings,” Nielsen Norman Group, published 2020-04-05. <https://www.nngroup.com/articles/how-people-read-online/>. Accessed 2026-12-07. Eye-tracking synthesis, non-linear reading, relevance, headings, and front-loaded information.
[^R3]: Huei-Hsin Wang and Megan Chan, “5 Formatting Techniques for Long-Form Content,” Nielsen Norman Group, published 2023-11-17. <https://www.nngroup.com/articles/formatting-long-form-content/>. Accessed 2026-12-07. Study of content exceeding 1,000 words, editing, summaries, chunking, and informational versus decorative visuals.
[^R4]: Kate Moran, “How to Present Scientific Findings Online,” Nielsen Norman Group, published 2017-08-06. <https://www.nngroup.com/articles/scientific-findings-online/>. Accessed 2026-12-07. Expert-reader usability findings on accurate titles, short summaries, headings, figures, and omitted introductory padding.
[^R5]: Government Analysis Function, Data Quality Hub, “Communicating quality, uncertainty and change,” published 2018-12-17; page marked under review when accessed. <https://analysisfunction.civilservice.gov.uk/policy-store/communicating-quality-uncertainty-and-change/>. Accessed 2026-12-07. Guidance on sources, scope, prominent limitations, statistical commentary, social media, and revisions. Guidance rather than a controlled engagement study.
[^R6]: Binance, “Market Data Only URLs,” official documentation source. <https://raw.githubusercontent.com/binance/binance-spot-api-docs/master/faqs/market_data_only.md>. Accessed 2026-12-07. Confirms authentication-free public-data host and supported ticker endpoint. Mutable documentation, not a deployment availability measurement.
[^R7]: CoinGecko, “Keyless Public API.” <https://docs.coingecko.com/docs/keyless-public-api>. Accessed 2026-12-07. Describes dynamic approximately five-call-per-minute shared-IP limits, attribution, and the explicit production/scheduled-polling limitation. This is the keyless tier, not every keyed plan.

## What this means for our Article pipeline

### Apply a shape the existing renderer can produce

The following is a concrete proposal for a later prompt/brief tuning pass. Its
budgets are local editorial settings, not researched X optima. Keep the current
schema and measure the complete render using the existing validator.

| Component | Proposed shape and word budget | Measurement-number budget | Existing rule coverage |
| --- | --- | --- | --- |
| Title | Descriptive subject and reading lens; 5–12 words, at most 100 characters. | No authored quantities, dates, or rankings. | `AR-STRUCTURE`, `AR-NUMBERS`, `AR-VOICE`. |
| Lead | One paragraph, 45–60 words; personal observation with “gue,” source scope, and purpose. | No authored numbers; no pasted fact block in the lead. | `AR-STRUCTURE`, `AR-VOICE`, `AR-NUMBERS`. Hook usefulness is a human check. |
| Market section: observations | Two prose paragraphs totaling 90–110 words; introduce the named-pair scope and how to read the price field. Then two distinct price blocks for different pairs. | Two measurement blocks; preserve every timestamp and unit. | `AR-SCHEMA`, `AR-COVERAGE`, `AR-PROVENANCE`. |
| Market section: window and limits | Two prose paragraphs totaling 110–130 words; distinguish observation from explanation and discuss the endpoint window. Then one permitted volume block, or a change block if deliberately selected. | One additional measurement block; no computed comparison. | `AR-COVERAGE`, `AR-PROVENANCE`, `AR-NUMBERS`. |
| Closing | One paragraph, 35–50 words; explain what the observation leaves unresolved and finish the reading task. | No new numbers, targets, countdowns, or causal claims. | `AR-STRUCTURE`, `AR-VOICE`, `AR-NUMBERS`. |
| References | Renderer-owned URLs, per-pair observation times, unit/venue scope, and source limitation. Excluded from main words. | Retain metadata exactly; do not count dates against the measurement-block budget. | `AR-REFERENCES`, `AR-PROVENANCE`. |

Those prose budgets total 280–350 words before factual expansion. Add the actual
rendered blocks, then aim for 330–450 main-text words; these ranges do not replace
the hard 300–700 bound. Split prose so each paragraph stays well below 120 words.
If a brief cannot support the minimum without repetitive reflection, fail quality
and request more verified material rather than expand generic commentary
(`src/editorial/article/validate.rs:114`,
`src/editorial/article/validate.rs:151`, `docs/ARCHITECTURE.md:386`).

For opportunity Articles, keep the same lead/close discipline and use the existing
section purposes. The first section introduces the free item, cost qualifier, and
deadline status before `op.summary`. The second introduces announced supply and
the verification boundary before `op.supply` and `op.verification`. Use an optional
third or fourth section only for distinct supplied `op.note*` material, respecting
the three-ID per-section bound (`src/editorial/article/brief.rs:66`,
`src/editorial/article/plan.rs:82`).

For that opportunity shape, propose 85–110 authored words in the first section
and 100–130 in the second, split into short paragraphs, plus the same 45–60-word
lead and 35–50-word close. Count the actual mandatory blocks before deciding
whether the result reaches 300 words. Add optional notes only for information,
not length. Preserve explicit unknowns and keep each selected block unique
(`src/sources/facts.rs:371`, `src/editorial/article/validate.rs:276`).

### Keep the hook, evidence, and close contracts explicit

1. **Hook:** tell the reader the source and the question this note can answer.
   Do not assert a new “winner,” catalyst, market phase, or direction. `AR-VOICE`
   and `AR-NUMBERS` catch part of this; semantic scope still needs review
   (`src/editorial/article/validate.rs:154`).
2. **Evidence:** select complete ledger blocks. Give each section a distinct
   explanatory purpose before its blocks. Keep model-authored numbers at zero;
   use three measurement blocks as the default market budget. The implemented
   controls are `AR-COVERAGE`, `AR-PROVENANCE`, and `AR-NUMBERS`
   (`src/editorial/article/validate.rs:252`,
   `src/editorial/article/validate.rs:290`).
3. **Close:** identify the remaining limit without restating all the figures or
   telling the reader to trade, join, or claim. `AR-REPETITION` detects literal
   and normalized duplication; it cannot judge every paraphrased repetition
   (`src/editorial/article/validate.rs:347`).

### Know what each AR rule already enforces

| Rule | Implemented behavior and code | Editorial work left for tuning/review |
| --- | --- | --- |
| `AR-SCHEMA` | Dedicated strict plan, known IDs, section/paragraph/ID bounds; `src/editorial/article/validate.rs:52`, `src/editorial/article/plan.rs:22`. | Choose useful section purposes; a structurally valid section can still be vague. |
| `AR-STRUCTURE` | Title bounds, exact render order, 300–700 main words, authored paragraphs at most 120 words; `src/editorial/article/validate.rs:95`. | The proposed narrower target, early relevance, and shorter paragraphs are not separately enforced. |
| `AR-VOICE` | “Gue” in lead or closing; known phrase, imperative, case, and punctuation checks; `src/editorial/article/validate.rs:154`. | Natural Indonesian, implied advice, and unsupported authority require judgment. |
| `AR-CHARSET` | Plain accepted alphabet, markup rejection, LF and whitespace rules; `src/editorial/article/validate.rs:183`. | Use clear headings and spacing within the existing plain-text format. |
| `AR-EMOJI` | At most one allowed emoji in authored body prose, outside headings/title/facts/sources; `src/editorial/article/validate.rs:217`. | Whether an emoji fits the tone remains optional; no engagement benefit is established. |
| `AR-COVERAGE` | Market: three blocks, two pairs, quote-bearing coverage. Opportunity: summary, supply, verification; `src/editorial/article/validate.rs:252`. | Minimum coverage does not choose the best facts or justify a global conclusion. |
| `AR-PROVENANCE` | Independent exact segment verification and selected-block presence; `src/editorial/article/validate.rs:290`. | Review qualitative implications as well as unchanged numeric bytes. |
| `AR-NUMBERS` | Rejects authored numeric expressions and unbound rendered numbers; `src/editorial/article/validate.rs:177`, `src/editorial/article/validate.rs:307`. | The proposed measurement-block budget is editorial guidance, not a digit-count rule. |
| `AR-REFERENCES` | Exact generated references and permitted URLs; `src/editorial/article/validate.rs:315`. | Put the essential source scope in the lead as well as the generated end matter. |
| `AR-CURRENT` | Generation, delivery, ready windows and active opportunity checks; `src/editorial/article/validate.rs:263`. | A still-valid timestamp does not prove that the topic remains interesting. |
| `AR-REPETITION` | Repeated IDs, normalized headings, and paragraphs are rejected; `src/editorial/article/validate.rs:70`, `src/editorial/article/validate.rs:347`. | Remove semantic padding that does not repeat the same string. |
| `AR-DUPLICATE` | Checks delivered full-copy hashes for this format/lane; `src/editorial/article/validate.rs:381`. | A fresh hash alone does not establish a fresh angle or useful analysis. |

`AR-STRUCTURE` verifies order against the supplied plan's deterministic render;
it does not independently compare each heading to the brief's suggested section
purpose. The outline order is currently prompt guidance. A future tuning pass
should not describe semantic outline compliance as an existing validator proof
(`src/editorial/article/prompt.rs:10`,
`src/editorial/article/validate.rs:95`).

### Evaluation for the later tuning pass

Keep the research gaps visible: no X completion-rate optimum, native Article
feature entitlement, current media-ranking effect, or crypto-specific sentence/
emoji effect was established. Resolve these through accessible dated platform
documentation or an explicitly designed audience study; do not infer them from
this application's automated pass rate.

For a later authorized sample, compare the current prompt with this proposed
shape using the same evidence and record final main words, selected block IDs,
maximum paragraph words, every AR failure, repair use, and the reviewer's notes
on relevance, padding, voice, and scope. These are proposed evaluation fields;
the current validator already records the structural counts
(`src/editorial/article/validate.rs:142`).

Apply the existing human checklist after automated validation. A successful
structural pass establishes neither reader completion nor the absence of every
semantic error. Keep quality sampling and reduced-token acceptance within the
release gates already described in the design and Phase 3 handoff
(`docs/ARCHITECTURE.md:764`, `NOTES.md:9`).
