# Extended dry-run report

Completed at: 2026-12-07T13:36:46.794682917+00:00.

Requested slots: 33. Saved records: 33. Records with rendered candidates: 22. Missing-evidence or admission records: 11.

This is an operator batch calling ShortPostPipeline and ArticlePipeline directly with injected per-draft test ModelBudget values. It bypasses the controller's daily cap of eight, while retaining at least six seconds between sequential model starts and at most three calls per slot. Reports use the real renderers and validators whenever a candidate can be admitted. Admission failures explicitly identify validators that did not run. MemoryJournal is an in-memory export boundary.

Model calls: 22 total; 0 live Luna trait calls (0 dispatched POST attempts), 22 scripted. Quota/402/429 incidents: 0 model, 0 metadata. Metadata operations: 3. Trial calls from a separate --trial invocation are excluded from these batch totals.

| Lane | Requested | PASS | FAIL | Rendered | Blocked before candidate |
| --- | ---: | ---: | ---: | ---: | ---: |
| market short | 20 | 20 | 0 | 20 | 0 |
| mint short | 10 | 0 | 10 | 0 | 10 |
| article | 3 | 2 | 1 | 2 | 1 |

## Evidence and operating notes

- Catalog contains 0 entries; 0 are currently usable. Ten mint short slots cycle these entries with different angles when any are available. An empty usable set blocks all mint slots.
- Market short preparation currently selects price frames only. Pair rotation and distinct commentary angles are used; live rolling-day windows refresh through the adapter's one-minute cache. No historical window is invented.
- The weekly-style article uses a current rolling-day snapshot, not a weekly time series. The deep dive focuses on the first configured pair and includes another pair to satisfy the real ArticleValidator. Opportunity articles currently bind a single catalog entry, so a multi-project roundup is not supported by that API.
- Live Coarena preflight blocked: METADATA_UNKNOWN: the real adapter could not establish its required quota contract. Remaining candidates use the scripted provider.

## Per-draft verdicts

- [market-short-01](market-short-01.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-02](market-short-02.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-03](market-short-03.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-04](market-short-04.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-05](market-short-05.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-06](market-short-06.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-07](market-short-07.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-08](market-short-08.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-09](market-short-09.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-10](market-short-10.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-11](market-short-11.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-12](market-short-12.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-13](market-short-13.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-14](market-short-14.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-15](market-short-15.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-16](market-short-16.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-17](market-short-17.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-18](market-short-18.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-19](market-short-19.md): PASS; scripted; 1 candidate(s); no violations.
- [market-short-20](market-short-20.md): PASS; scripted; 1 candidate(s); no violations.
- [mint-short-01](mint-short-01.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-02](mint-short-02.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-03](mint-short-03.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-04](mint-short-04.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-05](mint-short-05.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-06](mint-short-06.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-07](mint-short-07.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-08](mint-short-08.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-09](mint-short-09.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [mint-short-10](mint-short-10.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [article-01](article-01.md): PASS; scripted; 1 candidate(s); no violations.
- [article-02](article-02.md): FAIL; no model call; 0 candidate(s); DR-EVIDENCE.
- [article-03](article-03.md): PASS; scripted; 1 candidate(s); no violations.

## Three most interesting failures

- mint-short-01: DR-EVIDENCE. No current verified opportunity exists in inputs/opportunities.json; mint generation cannot be admitted.

Only 1 distinct failure pattern(s) occurred; no additional failures were manufactured.

## Quota incidents

```json
[]
```

Metadata quota incidents:

```json
[]
```

## Live preflight reports

```json
[
  {
    "attempt": 1,
    "checked_at": "2026-12-07T13:34:15.994634297Z",
    "operation": "capabilities",
    "result": {
      "available": true,
      "context_tokens": 1050000,
      "max_output_tokens": null,
      "model": "gpt-6-luna",
      "structured_output": "Unknown"
    }
  },
  {
    "attempt": 1,
    "checked_at": "2026-12-07T13:34:25.248791401Z",
    "operation": "quota_status",
    "result": {
      "concurrent_requests": null,
      "cost_used_today_usd": null,
      "credit_balance": null,
      "daily_cost_usd": null,
      "daily_requests": null,
      "free_eligibility": "Unknown",
      "fresh": false,
      "max_output_tokens": null,
      "next_refresh_at": 1796650474872,
      "requests_per_minute": null,
      "requests_used_today": null,
      "reset_at": null,
      "support": "Unknown"
    }
  },
  {
    "attempt": 1,
    "checked_at": "2026-12-07T13:34:39.123148694Z",
    "operation": "quota_status",
    "result": {
      "concurrent_requests": null,
      "cost_used_today_usd": null,
      "credit_balance": null,
      "daily_cost_usd": null,
      "daily_requests": null,
      "free_eligibility": "Unknown",
      "fresh": false,
      "max_output_tokens": null,
      "next_refresh_at": 1796650484877,
      "requests_per_minute": null,
      "requests_used_today": null,
      "reset_at": null,
      "support": "Unknown"
    }
  }
]
```

## Verification and unresolved blockers

- Owned-file formatting: `$HOME/.cargo/bin/rustfmt --check --edition 2021 examples/dry_run.rs` passed.
- `$HOME/.cargo/bin/cargo check --locked --example dry_run` passed with the Lane E Cargo directories.
- The actual generation command completed all 33 requested record slots. Its log is `/home/hatch/workspace/x-build/logs/lane-e-dryrun.log`.
- Independent export verification confirmed exactly 33 records plus SUMMARY.md, all verdict/report markers, 22 distinct rendered copies, matching candidate and snapshot hashes, and 11 explicit input-admission failures. Pair selection was BTCUSDT seven times, ETHUSDT seven times, and SOLUSDT six times, using two live snapshots. Minimum observed model-call start spacing was 6.000741 seconds.
- `$HOME/.cargo/bin/cargo test --locked --all-targets` failed with 248 passed and two failed. After a wait exceeding two minutes, the single full retry reproduced the same two failures. The 203 library tests passed on both attempts; `tests/failure_sim.rs` had 45 passed and two failed.
- The remaining targets, skipped when the full command stopped at failure_sim, were checked separately with `$HOME/.cargo/bin/cargo test --locked --test integration --example dry_run`: six integration tests passed and the example target completed with zero tests. Aggregate results across all targets are **254 passed, two failed**.
- The unresolved tests are `chaos_kill_inside_migration_three_commit_rolls_back_rebuilt_schema_and_restarts_cleanly` (missing migration child checkpoint) and `chaos_kill_between_confirmed_article_copy_and_next_part_resumes_without_replay` (fewer than two copy parts). Both failures are in `tests/failure_sim.rs`, outside Lane E ownership. The retry log is `/home/hatch/workspace/x-build/logs/lane-e-tests-retry.log`; remaining-target results are in `/home/hatch/workspace/x-build/logs/lane-e-remaining-tests.log`.
- The separate end-to-end trial used live Binance evidence and one scripted completion after the same Coarena preflight blocker. Session totals including that trial are 23 scripted completions and zero live Luna POSTs. The earlier launcher syntax failure made no model call.
- All eleven mint records require current human-verified catalog evidence. Live Luna generation also requires the existing Coarena adapter to establish its quota metadata contract. A complete set of 33 rendered live drafts and a passing full suite remain blocked by those conditions and the unowned test failures above.
