# market-short-10

Validation verdict: PASS

Status: VALIDATED

Lane: market short. Final candidate provider: scripted.

Editorial angle: Bedakan informasi tercatat dan hal yang belum jelas.

## Rendered copy

````text
BTCUSDT di Binance tercatat 46726.43 USDT pada 2026-12-07 13:34 UTC. Gue bedain catatan yang jelas dari hal yang masih terbuka.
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
  "selected_frame": "BTCUSDT.price",
  "snapshot_hash": "0e592d3f0f306a2923cf121092704bc721435fbd780d0433735f7f8fdae630af",
  "snapshot_id": "1796650480651-f6b1cbdc3bfa6dc69811425943881fc8986581be1ac1550811ef348dbb1f5651",
  "source": "Binance"
}
```

## Full rule report

### Candidate 1: PASS

Attempt: `market-short-10-operator-1-short-1`. Checked at: 2026-12-07T13:35:34.690103484+00:00.

```json
{
  "validator_name": "ShortPostValidator",
  "validator_version": "1",
  "candidate_hash": "c39ccd69301c2195641986d5f0922fd31f8efa10b4a0e7ab26c56c9e6c5b8920",
  "snapshot_hash": "0e592d3f0f306a2923cf121092704bc721435fbd780d0433735f7f8fdae630af",
  "policy_hash": "832d1e5cafb6574592e3cd8dac0000d6c1744f436d23b301289161c8dd6937d5",
  "checked_at": 1796650534690,
  "passed": true,
  "measured": {
    "bytes": 127,
    "commentary_sentences": 1,
    "emoji": 0,
    "scalars": 127,
    "sentences": 2,
    "x_units": 127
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
      "end": 68
    },
    "origin": {
      "Frame": "BTCUSDT.price"
    },
    "fact_ids": [
      "BTCUSDT.label",
      "BTCUSDT.quote",
      "BTCUSDT.venue",
      "BTCUSDT.lastPrice",
      "BTCUSDT.closeTime"
    ]
  }
]
```

Unmodified candidate rendering:

````text
BTCUSDT di Binance tercatat 46726.43 USDT pada 2026-12-07 13:34 UTC. Gue bedain catatan yang jelas dari hal yang masih terbuka.
````

Received assistant plan, retained before parsing:

````json
{"commentary":["Gue bedain catatan yang jelas dari hal yang masih terbuka."],"emoji":null,"factual_frame_id":"BTCUSDT.price","schema_version":1}
````

Received raw bytes: 144. SHA-256: `fb4e9ec6b96124e97ec6d615eea76c90bd3a1219684573c88f1afe05d55fe378`.

## Model calls

```json
[
  {
    "source": "scripted",
    "started_at": "2026-12-07T13:35:34.689799418Z",
    "base_prompt_hash": "8c65677bc9b52e3a11a36afdb924a5e73c0a6ab819008d7fc41cb846035461a1",
    "dispatched_prompt_hash": "7d2616a4421c2fec6fc5e9c18b51fc58aafd8d5a24811b5b0d4628a046acc158",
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
