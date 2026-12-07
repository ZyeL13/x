These are synthetic wire-contract fixtures for the Phase 3 adapter. They contain no live account metadata or generated acceptance samples. The malformed text fixture deliberately contains truncated JSON.

The adapter reads the model list's `data` array and the account endpoints' `data` objects. Model context/output limits are positive integers when supplied. Account money fields are nonnegative exact decimal strings; daily allowances must be positive. Budget-critical fields with unfamiliar types invalidate the snapshot. Unrelated additive fields are ignored. An undocumented shape produces unknown quota and blocks generation.

The metadata contract and free Luna eligibility still require an opt-in live diagnostic in a later phase. Catalog prices never establish free eligibility.
