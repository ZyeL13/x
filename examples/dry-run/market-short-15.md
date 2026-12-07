# market-short-15

Validation verdict: PASS

Status: VALIDATED

Lane: market short. Final candidate provider: scripted.

Editorial angle: Beri ruang untuk pertanyaan terbuka.

## Rendered copy

````text
SOLUSDT di Binance tercatat 61.23 USDT pada 2026-12-07 13:35 UTC. Gue masih nyimpen pertanyaan yang belum terjawab.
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
        "close_time": "2026-12-07T13:35:41.013Z",
        "fields": {
          "count": 3812087,
          "high_price": "48766.96",
          "last_price": "46798",
          "low_price": "45552.11",
          "open_price": "46408.38",
          "price_change_percent": "0.84",
          "quote_volume": "2208438121.9424092",
          "volume": "46873.27869"
        },
        "label": "BTCUSDT",
        "open_time": "2026-12-06T13:35:41.013Z",
        "quote": "USDT",
        "symbol": "BTCUSDT"
      },
      {
        "close_time": "2026-12-07T13:35:41.012Z",
        "fields": {
          "count": 2132969,
          "high_price": "1518.35",
          "last_price": "1460.13",
          "low_price": "1407.91",
          "open_price": "1423.99",
          "price_change_percent": "2.538",
          "quote_volume": "859565278.512794",
          "volume": "589142.7195"
        },
        "label": "ETHUSDT",
        "open_time": "2026-12-06T13:35:41.012Z",
        "quote": "USDT",
        "symbol": "ETHUSDT"
      },
      {
        "close_time": "2026-12-07T13:35:41.775Z",
        "fields": {
          "count": 798913,
          "high_price": "63",
          "last_price": "61.23",
          "low_price": "60.17",
          "open_price": "60.76",
          "price_change_percent": "0.774",
          "quote_volume": "294439551.05408",
          "volume": "4772059.87"
        },
        "label": "SOLUSDT",
        "open_time": "2026-12-06T13:35:41.775Z",
        "quote": "USDT",
        "symbol": "SOLUSDT"
      }
    ],
    "scope": "Binance named pairs only; rolling 24-hour endpoint; no weekly history or market-wide evidence"
  },
  "fact_frame_version": "id-facts-v1",
  "fetched_or_imported_at": "2026-12-07T13:35:41.048179834Z",
  "normalization_version": "normalization-v1",
  "raw_sha256": "8a724d8a5c06dd97c31ecf6990597235731e12ef2a55de8637e546508ea8ac0d",
  "request_parameters": "symbols=BTCUSDT,ETHUSDT,SOLUSDT;type=FULL",
  "schema_version": 1,
  "selected_frame": "SOLUSDT.price",
  "snapshot_hash": "decad7eb160a212a214b70a030fae7a406b242d237d35b90bb0350cdde75dced",
  "snapshot_id": "1796650541048-8a724d8a5c06dd97c31ecf6990597235731e12ef2a55de8637e546508ea8ac0d",
  "source": "Binance"
}
```

## Full rule report

### Candidate 1: PASS

Attempt: `market-short-15-operator-1-short-1`. Checked at: 2026-12-07T13:36:04.755282101+00:00.

```json
{
  "validator_name": "ShortPostValidator",
  "validator_version": "1",
  "candidate_hash": "6ab4a1a170aed8fa4d32c67b5712e113380c2db07e018ab98c36b1f36d2b5ab0",
  "snapshot_hash": "decad7eb160a212a214b70a030fae7a406b242d237d35b90bb0350cdde75dced",
  "policy_hash": "832d1e5cafb6574592e3cd8dac0000d6c1744f436d23b301289161c8dd6937d5",
  "checked_at": 1796650564755,
  "passed": true,
  "measured": {
    "bytes": 115,
    "commentary_sentences": 1,
    "emoji": 0,
    "scalars": 115,
    "sentences": 2,
    "x_units": 115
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
      "end": 65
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
SOLUSDT di Binance tercatat 61.23 USDT pada 2026-12-07 13:35 UTC. Gue masih nyimpen pertanyaan yang belum terjawab.
````

Received assistant plan, retained before parsing:

````json
{"commentary":["Gue masih nyimpen pertanyaan yang belum terjawab."],"emoji":null,"factual_frame_id":"SOLUSDT.price","schema_version":1}
````

Received raw bytes: 135. SHA-256: `f1ae734db3dab9d0aaf0b4ed4854d852f48991adafcc86e59823d11db9a01aa4`.

## Model calls

```json
[
  {
    "source": "scripted",
    "started_at": "2026-12-07T13:36:04.755037904Z",
    "base_prompt_hash": "4296dcc4b8b08c4c547847b160f82bb83b7c5555b64cefb64735fcca2fe9db77",
    "dispatched_prompt_hash": "0041ead028378454b26c3dfdc3bcbd92a5be9b3d973b4725765c459b7de17a3a",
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
