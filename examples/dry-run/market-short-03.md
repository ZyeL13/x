# market-short-03

Validation verdict: PASS

Status: VALIDATED

Lane: market short. Final candidate provider: scripted.

Editorial angle: Perhatikan waktu pengamatan.

## Rendered copy

````text
SOLUSDT di Binance tercatat 61.2 USDT pada 2026-12-07 13:34 UTC. Gue perhatiin waktu pencatatannya sebelum membaca konteksnya.
````

## Evidence summary

```json
{
  "adapter_cache_hit": true,
  "configured_pairs": [
    "BTCUSDT",
    "ETHUSDT",
    "SOLUSDT"
  ],
  "evidence": {
    "pairs": [
      {
        "close_time": "2026-12-07T13:34:41.009Z",
        "fields": {
          "count": 3813050,
          "high_price": "48766.96",
          "last_price": "46726.43",
          "low_price": "45552.11",
          "open_price": "46609.23",
          "price_change_percent": "0.251",
          "quote_volume": "2210370233.5432429",
          "volume": "46914.91205"
        },
        "label": "BTCUSDT",
        "open_time": "2026-12-06T13:34:41.009Z",
        "quote": "USDT",
        "symbol": "BTCUSDT"
      },
      {
        "close_time": "2026-12-07T13:34:41.011Z",
        "fields": {
          "count": 2134172,
          "high_price": "1518.35",
          "last_price": "1459.02",
          "low_price": "1407.91",
          "open_price": "1429.87",
          "price_change_percent": "2.039",
          "quote_volume": "860588308.491522",
          "volume": "589864.3808"
        },
        "label": "ETHUSDT",
        "open_time": "2026-12-06T13:34:41.011Z",
        "quote": "USDT",
        "symbol": "ETHUSDT"
      },
      {
        "close_time": "2026-12-07T13:34:40.779Z",
        "fields": {
          "count": 800413,
          "high_price": "63",
          "last_price": "61.2",
          "low_price": "60.17",
          "open_price": "61.08",
          "price_change_percent": "0.196",
          "quote_volume": "295135675.30596",
          "volume": "4783489.606"
        },
        "label": "SOLUSDT",
        "open_time": "2026-12-06T13:34:40.779Z",
        "quote": "USDT",
        "symbol": "SOLUSDT"
      }
    ],
    "scope": "Binance named pairs only; rolling 24-hour endpoint; no weekly history or market-wide evidence"
  },
  "fact_frame_version": "id-facts-v1",
  "fetched_or_imported_at": "2026-12-07T13:34:40.651643805Z",
  "normalization_version": "normalization-v1",
  "raw_sha256": "f6b1cbdc3bfa6dc69811425943881fc8986581be1ac1550811ef348dbb1f5651",
  "request_parameters": "symbols=BTCUSDT,ETHUSDT,SOLUSDT;type=FULL",
  "schema_version": 1,
  "selected_frame": "SOLUSDT.price",
  "snapshot_hash": "0e592d3f0f306a2923cf121092704bc721435fbd780d0433735f7f8fdae630af",
  "snapshot_id": "1796650480651-f6b1cbdc3bfa6dc69811425943881fc8986581be1ac1550811ef348dbb1f5651",
  "source": "Binance"
}
```

## Full rule report

### Candidate 1: PASS

Attempt: `market-short-03-operator-1-short-1`. Checked at: 2026-12-07T13:34:52.670480659+00:00.

```json
{
  "validator_name": "ShortPostValidator",
  "validator_version": "1",
  "candidate_hash": "ebc26326f6857e2f570b7dac82e785352a35865ce1d2218a3e7189660ae0c955",
  "snapshot_hash": "0e592d3f0f306a2923cf121092704bc721435fbd780d0433735f7f8fdae630af",
  "policy_hash": "832d1e5cafb6574592e3cd8dac0000d6c1744f436d23b301289161c8dd6937d5",
  "checked_at": 1796650492670,
  "passed": true,
  "measured": {
    "bytes": 126,
    "commentary_sentences": 1,
    "emoji": 0,
    "scalars": 126,
    "sentences": 2,
    "x_units": 126
  },
  "violations": []
}
```

Rule inventory:

- SP-SCHEMA: PASS
- SP-CHARSET: PASS
- SP-LENGTH: PASS
- SP-SENTENCES: PASS
- SP-VOICE: PASS
- SP-EMOJI: PASS
- SP-FACTS: PASS
- SP-NUMBERS: PASS
- SP-LINKS: PASS
- SP-CURRENT: PASS
- SP-DUPLICATE: PASS

Provenance segments:

```json
[
  {
    "bytes": {
      "start": 0,
      "end": 64
    },
    "origin": {
      "Frame": "SOLUSDT.price"
    },
    "fact_ids": [
      "SOLUSDT.label",
      "SOLUSDT.quote",
      "SOLUSDT.venue",
      "SOLUSDT.lastPrice",
      "SOLUSDT.closeTime"
    ]
  }
]
```

Unmodified candidate rendering:

````text
SOLUSDT di Binance tercatat 61.2 USDT pada 2026-12-07 13:34 UTC. Gue perhatiin waktu pencatatannya sebelum membaca konteksnya.
````

Received assistant plan, retained before parsing:

````json
{"commentary":["Gue perhatiin waktu pencatatannya sebelum membaca konteksnya."],"emoji":null,"factual_frame_id":"SOLUSDT.price","schema_version":1}
````

Received raw bytes: 147. SHA-256: `388e61dd57bba18c5208a41a9a4f58ef7effb7d5cbfed265c487370d2e01cd8c`.

## Model calls

```json
[
  {
    "source": "scripted",
    "started_at": "2026-12-07T13:34:52.670223513Z",
    "base_prompt_hash": "257b8f5ba4b1fccb87029869336ccd47c44ed505e4a0d8d6fe5d3aeafebf2ce0",
    "dispatched_prompt_hash": "0850b334038b1b8568b98109e903849b21a56242d75796d7d8d81388f973d4d3",
    "result": "complete",
    "http_status": null,
    "dispatched": true,
    "returned_model": "gpt-6-luna",
    "usage": {
      "input_tokens": null,
      "output_tokens": null,
      "total_tokens": null,
      "reasoning_tokens": null
    },
    "effective_output_tokens": 4096,
    "allowance_reduced": false,
    "elapsed_millis": 0
  }
]
```

Pipeline states: Validated.

One initial candidate is evaluated per job. Quality failures and any RepairQueued state are retained without an editorial repair in this sampling batch. Provider failures may receive one explicit replacement attempt and then scripted fallback; all candidates remain above. No draft has been delivered or human approved.
