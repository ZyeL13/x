# article-02

Validation verdict: FAIL

Status: FAILED

Lane: article. Final candidate provider: no model call.

Editorial angle: Mint catalog roundup focused on the selected verified entry. The current ArticlePipeline binds one opportunity per article; do not invent other projects or claiming steps.

## Rendered copy

Unavailable: evidence admission or provider/schema parsing prevented a rendering. No copy was invented.

## Evidence summary

```json
{
  "catalog_entries": 0,
  "catalog_file": "inputs/opportunities.json",
  "catalog_file_hash": "5ec827043366d110e26e2b829222726970fdc126070b900b549580780b65a23f",
  "catalog_normalized_hash": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
  "configured_pairs": [
    "BTCUSDT",
    "ETHUSDT",
    "SOLUSDT"
  ],
  "opportunity_version": null,
  "snapshot": null,
  "usable_opportunities": 0
}
```

## Full rule report

Format validator: NOT RUN. This is an operator admission report; no candidate exists.

```json
{
  "candidate_hash": null,
  "catalog_file_hash": "5ec827043366d110e26e2b829222726970fdc126070b900b549580780b65a23f",
  "checked_at": "2026-12-07T13:36:40.810888164Z",
  "measured": {
    "catalog_entries": 0,
    "usable_opportunities": 0
  },
  "not_evaluated": [
    "AR-SCHEMA",
    "AR-STRUCTURE",
    "AR-VOICE",
    "AR-CHARSET",
    "AR-EMOJI",
    "AR-COVERAGE",
    "AR-PROVENANCE",
    "AR-NUMBERS",
    "AR-REFERENCES",
    "AR-CURRENT",
    "AR-REPETITION",
    "AR-DUPLICATE"
  ],
  "passed": false,
  "policy_hash": "037b504eef89161114f8fcbfbf8a3282ccce8d458a2ef30a46605540078ac6e4",
  "report_type": "operator input admission; format validator not run",
  "rule_id": "DR-EVIDENCE",
  "snapshot_hash": null,
  "validator_name": "DryRunAdmission",
  "validator_version": "1",
  "violations": [
    {
      "byte_range": null,
      "explanation": "No current verified opportunity exists in inputs/opportunities.json; mint generation cannot be admitted.",
      "field": "evidence",
      "rule_id": "DR-EVIDENCE",
      "severity": "Blocking"
    }
  ]
}
```

## Model calls

```json
[]
```

Pipeline states: InputFailed; no provider dispatch.

One initial candidate is evaluated per job. Quality failures and any RepairQueued state are retained without an editorial repair in this sampling batch. Provider failures may receive one explicit replacement attempt and then scripted fallback; all candidates remain above. No draft has been delivered or human approved.
