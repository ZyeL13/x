# AGENT_RULES.md — x-alpha agent working rules

> **DRAFT — pending zyel's review.** This document is a draft. Nothing in it is approved until zyel says so.

These rules bind every agent working on the x-alpha repository (`/home/hatch/workspace/x`). They are working rules, not design decisions — design decisions live in `docs/ARCHITECTURE.md` and the implementation contract lives in `docs/SPEC.md`.

## 1. Scope: what an agent may touch

- Work only under `/home/hatch/workspace/x/` (the repo) and `/home/hatch/workspace/x-build/` (lanes, prompts, logs, isolated cargo dirs). Do not read any other file on the machine. In particular, do not open `AGENTS.md`, `MEMORY.md`, any `.env` file, or any key / credential file anywhere. Do not search the wider workspace.
- Each lane owns exactly the files its brief names. Do not touch files owned by another lane, even to fix something you noticed — report it instead.
- Do not modify any file you do not own. In particular: never edit `docs/ARCHITECTURE.md` (see §2), never edit `Cargo.toml` / `Cargo.lock` except when your brief explicitly says so, and never edit another lane's in-progress files.

## 2. Off-limits

- **Never read or copy the old sq-alpha implementation code** — local or on the VPS. This repo is a fresh implementation; the old code is not a source.
- **Never touch `.env` secrets.** Never create a real `.env` file with secrets. Never write a token, chat ID, or API key into any file. Placeholders only (for example `<token>`, `TEST_TOKEN`, synthetic IDs in tests).
- **Never run git or push** without zyel's separate explicit go-ahead for that exact action. A brief that says "build" or "write" does not authorize a push.
- **Never run repo-wide `cargo fmt`** while other lanes are writing concurrently. Format only files you own (`$HOME/.cargo/bin/rustfmt --check --edition 2021 <your file>`).
- **Never claim a live check passed** unless it actually ran against the live service. Fixtures, loopback servers, and scripted providers are not live evidence.
- **Never silently drop a failure.** A failed validation, a blocked admission, or a failing test is recorded with its reason, not deleted or edited to pass.

## 3. Architecture freeze

- The decisions in `docs/ARCHITECTURE.md` are frozen. A deviation needs zyel's explicit approval first — before the code is written, not after.
- Record every approved deviation in `NOTES.md` (or in the lane's handoff if the brief says so), with the date, the decision, and why. Known deviations already on record: long polling defaults 50 s server timeout / 60 s overall (now also stated in ARCH §13.2); every copy message carries a separated review header; review offers both inline callback buttons (interactive card with candidate carousel) and plain-text reply commands over the same state machine; `chrono` and `rust_decimal` gained `serde` features in Phase 5 with no new crate added; two-engines cycle jobs reuse the `format='short'`/`lane='market'` storage shape with cycle state in `jobs.context_json` (no migration, schema stays v4); non-market briefs are commentary-only and market frames render in English; market commentary PE-CURRENT uses the cycle window (brief deadline + 24h) while market-frame candidates keep stage windows; legacy short/article generation code is retained for in-flight jobs and existing drafts until legacy schedule slots are disabled on the deployed database; PersonaPlan parsing strips a single outer markdown fence (empty or `json` tag) before the strict parse because live Qwen4 wrapped a complete valid plan in one on 2026-12-20 — bounds, probe evidence, and the pass-rate accounting rule are in ARCH §7.5, formal approval still pending zyel, and Short/Article plans still reject fences; market/opportunity candidates are exempt from prior-brief saturation as recurring sources (ARCH §7.4).
- If the architecture and the code disagree, stop and report it. Do not silently "fix" the architecture to match the code, and do not silently change the code to match the architecture when the change is a design decision. The disagreement itself is the finding.
- `docs/SPEC.md` is the implementation contract. If SPEC and ARCHITECTURE disagree, ARCHITECTURE wins and SPEC must be corrected — never the other way around.

## 4. Verification before reporting "done"

Run all three, with cargo at `$HOME/.cargo/bin/cargo` (it is not on default PATH). Use `--locked` for build / test commands.

```sh
$HOME/.cargo/bin/cargo fmt -- --check
$HOME/.cargo/bin/cargo clippy --locked --all-targets -- -D warnings
$HOME/.cargo/bin/cargo test --locked --all-targets
```

- If you run cargo, use isolated directories so concurrent lanes do not share a target dir: `CARGO_HOME=<lane cargo dir>`, `CARGO_TARGET_DIR=<lane target dir>`, `TMPDIR=<lane tmp dir>` under `/home/hatch/workspace/x-build/`.
- **Failure simulations must actually run.** A kill / restart / outage / restore claim is verified by executing the scenario (temp on-disk store, loopback HTTP, fake clock, real child-process kill where the scenario requires it), not by reading the code and asserting it would work. No real backoff sleeps in ordinary tests.
- **Verify independently, never trust a worker's claim.** A handoff that says "done" or "passing" is a claim, not evidence. Re-run the verification commands yourself (or check the exact log output) before repeating the claim upward. A verification JSON plus a send event does not prove acceptance; a test count in a handoff does not prove the suite is green.
- Test counts: report the count the test run actually printed, and name the target. Do not carry a count forward from an earlier phase's handoff without re-running.
- If a command exceeds the 60-second shell-tool timeout, background it to a log file under `/home/hatch/workspace/x-build/logs/` and poll that log. Do not kill a backgrounded run to start a duplicate.

## 5. Reporting format

Every lane completion block reports, in this order:

1. What was built (files created / changed, with line counts).
2. Test results with numbers (which command, how many passed, how many failed — exact figures, not "all good").
3. What remains (open items, known failures, deferred findings with reasons).
4. `READY TO PUSH` status — `yes` only when the verification in §4 passed on the current tree and nothing is deferred; otherwise `no` with the blocker named.

Keep reports short and direct. Name the file and line for every claim that can be checked. If you could not verify something, say so explicitly instead of filling the gap with a guess.

## 6. Sol operating rules

- Sol sessions run backgrounded through `/home/hatch/workspace/x-build/run-sol.py` only, with the repo as workdir passed explicitly, stdin from `/dev/null`, model `-m xingchi/gpt-6.1-sol`. Never run `opencode run` in the foreground. Never `pkill -f opencode`.
- A fresh surrogate credential is minted per run by `run-sol.py`. Never print it. Never write a `$`-prefixed secret or ID through a shell command (the shell expands `$0`); use file tools for such values.
- Use neutral code-review language in all prompts, file content, and commands.
- Known failure mode: recent Sol sessions die at their first repo read with an `external_directory` auto-reject, even though the workdir is the repo. If that happens, do not retry the same launch and do not report failure — gather the facts with your own direct reads, write them to a facts pack under `/home/hatch/workspace/x-build/`, launch Sol once with the facts embedded in the prompt text (never instruct Sol to read `x-build` paths), and if Sol still cannot read or write, write the deliverable yourself from your own verified reads. Accuracy is the deliverable; the Sol session is secondary.

## 7. Burn-session rules (while burn is active)

- Burn workers work only in `~/workspace/x-build/burn/`. They never write to the repo.
- Burn workers never run `cargo build` (or any cargo command that writes to a shared target dir).
- Burn output is research notes only. Nothing a burn worker writes is a deliverable until a build lane adopts it.

## 8. Two-engines rules

- Research makes zero model calls and never writes copy; Persona never fetches or verifies sources. The only object crossing the boundary is `ResearchBrief`. A wrong fact names Research; a wrong voice/category/score/verdict names Persona.
- No X client, X auth, or x.com scraping anywhere. X trends enter only through the human-attested trends file; observations through the human-attested observations file/CLI. Example intake files are EXAMPLE-marked and must never be installed as real entries; a missing trends file means zero candidates by design.
- No schema migration and no new tables for two-engines work without zyel's explicit approval; schema version stays 4. Briefs live in audit events, cycle state in job context, shared URLs in review-action results.
- Articles are parked: code retained, never scheduled, manual article drafts blocked. Do not delete the article/short modules; legacy drafts must keep reviewing/editing/exporting.
- Human-in-the-loop is unchanged: approval changes internal state only, the person copies to X manually, and engagement metrics are never invented (analytics reports only recorded facts).
- Advisory repetition warnings never block a candidate. Similarity is not a duplicate outcome; exact delivered-copy duplication is.
- Live Qwen4 PersonaPlan conformance is acceptance-sample territory (five real cycles). Scripted plans and loopback fixtures prove wiring and validation, not live model conformance — never report them as live evidence. A fenced-but-valid PersonaPlan is tolerated input, not conforming output: count it separately from first-attempt conformance (ARCH §7.5).
- Saturation targets repeated topics. Market and opportunity candidates are exempt from the prior-brief check (recurring-source identity, ARCH §7.4); within-cycle dedup and verify/freshness gates still apply to them. Do not "fix" the exemption away, and do not widen it to topic kinds.
- Opportunity briefs bind `opportunity_id` + `opportunity_version_hash` at emission and are re-checked against the active catalog at delivery, promote, edit, and approve (ARCH §5.3). A brief without a binding fails closed. Never backfill a binding from a brief's own contents or build a test/example active-catalog map by copying the brief's binding — that is self-attestation; construct the catalog independently.
- One job's/draft's poisoned stored evidence fails only that job/draft (`stored_input_invalid`); systemic storage errors still propagate (ARCH §10.5). Do not widen containment to swallow systemic failures, and do not narrow it back to a single stage.
- The shipped controller flow diverges from the tested pipeline types (ARCH §7.6, M2): pipeline tests are contract evidence only. Behavior changes in the controller need shipped-path tests (`two_engines_tests.rs`, `phase5_tests.rs`, `interactive_tests.rs`, failure-sim/phase8 targets), not only pipeline tests.

## 9. Secrets and hygiene

- Secrets live in `.env` (untracked) and in the secure credential flow. They are never pasted into chat, files, prompts, logs, or test fixtures. Test fixtures use placeholder values (`TEST_TOKEN`, synthetic IDs) and redacted diagnostics.
- Logs, metrics, and diagnostic exports must not contain API keys, token URLs, raw chat IDs, prompts, or copy bodies. Chat destinations are referenced by a short SHA-256 fingerprint. A redaction regression test with recognizable secret sentinels guards this; if a sentinel escapes, that blocks release.
- The database, state directory, backups, and exports are private: state directory mode 0700, state / backup / export files mode 0600. Do not place the live database on NFS, a synced cloud folder, a temporary filesystem, or a multi-host shared volume.
