CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, checksum TEXT NOT NULL, applied_at INTEGER NOT NULL);
CREATE TABLE service_state(
 id INTEGER PRIMARY KEY CHECK(id=1), schema_version INTEGER NOT NULL,
 installation_id TEXT NOT NULL, review_namespace TEXT NOT NULL CHECK(length(review_namespace)=16),
 bot_id INTEGER, telegram_offset INTEGER, last_nonempty_batch INTEGER,
 config_version INTEGER NOT NULL DEFAULT 1, policy_version INTEGER NOT NULL DEFAULT 1,
 last_healthy_tick INTEGER NOT NULL, restore_epoch INTEGER NOT NULL DEFAULT 0,
 active_catalog_snapshot INTEGER, generation_paused INTEGER NOT NULL DEFAULT 0 CHECK(generation_paused IN(0,1)),
 pause_reason TEXT, clock_blocked INTEGER NOT NULL DEFAULT 0, stopping INTEGER NOT NULL DEFAULT 0,
 last_market_start INTEGER, last_model_start INTEGER, last_metadata_start INTEGER,
 daily_backup_day TEXT, backup_day TEXT, backup_due INTEGER, backup_attempts INTEGER NOT NULL DEFAULT 0,
 metadata_json TEXT NOT NULL DEFAULT '{"schema_version":1}', metadata_due INTEGER NOT NULL DEFAULT 0,
 metadata_attempts INTEGER NOT NULL DEFAULT 0, blockers_json TEXT NOT NULL DEFAULT '{"schema_version":1}',
 breakers_json TEXT NOT NULL DEFAULT '{"schema_version":1}'
);
CREATE TABLE schedules(
 id INTEGER PRIMARY KEY, external_id TEXT NOT NULL UNIQUE, enabled INTEGER NOT NULL CHECK(enabled IN(0,1)),
 version INTEGER NOT NULL CHECK(version BETWEEN 1 AND 2147483647),
 format TEXT NOT NULL CHECK(format IN('short','article')), lane TEXT NOT NULL CHECK(lane IN('market','opportunity')),
 opportunity_id TEXT, hour INTEGER NOT NULL CHECK(hour BETWEEN 0 AND 23), minute INTEGER NOT NULL CHECK(minute BETWEEN 0 AND 59),
 weekdays INTEGER NOT NULL CHECK(weekdays BETWEEN 1 AND 127), offset_minutes INTEGER NOT NULL CHECK(offset_minutes=420),
 activation_at INTEGER NOT NULL, cursor INTEGER NOT NULL, definition_json TEXT NOT NULL CHECK(json_valid(definition_json)),
 CHECK((lane='opportunity')=(opportunity_id IS NOT NULL))
);
CREATE TABLE schedule_slots(
 id INTEGER PRIMARY KEY, schedule_id INTEGER NOT NULL REFERENCES schedules(id), schedule_version INTEGER NOT NULL,
 scheduled_at_utc INTEGER NOT NULL, disposition TEXT NOT NULL CHECK(disposition IN('admitted','skipped_missed','deferred_capacity')),
 job_id INTEGER REFERENCES jobs(id), reason TEXT, definition_json TEXT NOT NULL CHECK(json_valid(definition_json)),
 UNIQUE(schedule_id,scheduled_at_utc)
);
CREATE TABLE command_inbox(
 id INTEGER PRIMARY KEY, request_id TEXT NOT NULL UNIQUE CHECK(length(request_id) BETWEEN 1 AND 128),
 schema_version INTEGER NOT NULL CHECK(schema_version=1), command_type TEXT NOT NULL,
 payload TEXT NOT NULL CHECK(json_valid(payload) AND length(CAST(payload AS BLOB))<=524288),
 submitted_at INTEGER NOT NULL, processed_at INTEGER, expected_revision INTEGER CHECK(expected_revision BETWEEN 1 AND 2147483647),
 status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN('pending','processed','rejected','conflict')),
 result TEXT, actor_kind TEXT NOT NULL CHECK(actor_kind IN('cli','system'))
);
CREATE TABLE source_snapshots(
 id INTEGER PRIMARY KEY, snapshot_key TEXT NOT NULL UNIQUE, schema_version INTEGER NOT NULL CHECK(schema_version=1),
 normalization_version TEXT NOT NULL, lane TEXT NOT NULL CHECK(lane IN('market','opportunity','catalog')),
 source TEXT NOT NULL, parameters TEXT NOT NULL, fetched_at INTEGER NOT NULL,
 source_open INTEGER, source_close INTEGER, normalized_json TEXT NOT NULL CHECK(json_valid(normalized_json)),
 ledger_json TEXT NOT NULL CHECK(json_valid(ledger_json)), raw BLOB NOT NULL CHECK(length(raw)<=1048576),
 raw_hash TEXT NOT NULL, content_hash TEXT NOT NULL, normalized_hash TEXT NOT NULL,
 equivalent_to INTEGER REFERENCES source_snapshots(id)
);
CREATE TABLE opportunities(
 id INTEGER PRIMARY KEY, external_id TEXT NOT NULL UNIQUE, snapshot_id INTEGER NOT NULL REFERENCES source_snapshots(id),
 active INTEGER NOT NULL CHECK(active IN(0,1)), catalog_snapshot INTEGER NOT NULL REFERENCES source_snapshots(id),
 version_hash TEXT NOT NULL
);
CREATE TABLE jobs(
 id INTEGER PRIMARY KEY, format TEXT NOT NULL CHECK(format IN('short','article')), lane TEXT NOT NULL CHECK(lane IN('market','opportunity')),
 command_id INTEGER UNIQUE REFERENCES command_inbox(id), slot_id INTEGER UNIQUE REFERENCES schedule_slots(id),
 parent_job INTEGER REFERENCES jobs(id), opportunity_id TEXT, snapshot_id INTEGER REFERENCES source_snapshots(id),
 stage TEXT NOT NULL CHECK(stage IN('queued','preparing','fetching','evidence_ready','generating','candidate_saved','validating','validated','repair_queued','retry_wait','blocked','quality_failed','input_failed','expired','canceled','deduplicated','complete')),
 resume_stage TEXT, state_version INTEGER NOT NULL DEFAULT 1 CHECK(state_version BETWEEN 1 AND 2147483647),
 attempts_used INTEGER NOT NULL DEFAULT 0 CHECK(attempts_used BETWEEN 0 AND 3),
 market_attempts INTEGER NOT NULL DEFAULT 0 CHECK(market_attempts BETWEEN 0 AND 3),
 candidates_used INTEGER NOT NULL DEFAULT 0 CHECK(candidates_used BETWEEN 0 AND 2),
 repairs_used INTEGER NOT NULL DEFAULT 0 CHECK(repairs_used BETWEEN 0 AND 1),
 not_before INTEGER NOT NULL, expires_at INTEGER NOT NULL, created_at INTEGER NOT NULL,
 current_attempt INTEGER REFERENCES attempts(id), terminal_reason TEXT,
 context_json TEXT NOT NULL DEFAULT '{"schema_version":1}' CHECK(json_valid(context_json)),
 CHECK(command_id IS NULL OR slot_id IS NULL)
);
CREATE TABLE drafts(
 id INTEGER PRIMARY KEY, format TEXT NOT NULL CHECK(format IN('short','article')), lane TEXT NOT NULL CHECK(lane IN('market','opportunity')),
 job_id INTEGER NOT NULL UNIQUE REFERENCES jobs(id), current_revision INTEGER CHECK(current_revision BETWEEN 1 AND 2147483647),
 lifecycle TEXT NOT NULL CHECK(lifecycle IN('working','awaiting_delivery','awaiting_review','ready','shared_reported','blocked','delivery_uncertain','rejected','expired','superseded')),
 state_version INTEGER NOT NULL DEFAULT 1 CHECK(state_version BETWEEN 1 AND 2147483647),
 parent_draft INTEGER REFERENCES drafts(id), replacement_draft INTEGER REFERENCES drafts(id),
 created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, deduplication_ref INTEGER REFERENCES drafts(id), reconciliation_required INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE short_revisions(
 id INTEGER PRIMARY KEY, draft_id INTEGER NOT NULL REFERENCES drafts(id), revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 2147483647),
 attempt_id INTEGER NOT NULL REFERENCES attempts(id), snapshot_id INTEGER NOT NULL REFERENCES source_snapshots(id),
 candidate TEXT NOT NULL, plan_json TEXT NOT NULL CHECK(json_valid(plan_json)), copy TEXT NOT NULL,
 source_map TEXT NOT NULL CHECK(json_valid(source_map)), prompt_hash TEXT NOT NULL, renderer_version TEXT NOT NULL,
 validator_version TEXT NOT NULL, policy_hash TEXT NOT NULL, content_hash TEXT NOT NULL, author_kind TEXT NOT NULL,
 valid INTEGER NOT NULL CHECK(valid IN(0,1)), created_at INTEGER NOT NULL, UNIQUE(draft_id,revision)
);
CREATE TABLE article_revisions(
 id INTEGER PRIMARY KEY, draft_id INTEGER NOT NULL REFERENCES drafts(id), revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 2147483647),
 attempt_id INTEGER NOT NULL REFERENCES attempts(id), snapshot_id INTEGER NOT NULL REFERENCES source_snapshots(id),
 candidate TEXT NOT NULL, plan_json TEXT NOT NULL CHECK(json_valid(plan_json)), copy TEXT NOT NULL,
 source_map TEXT NOT NULL CHECK(json_valid(source_map)), prompt_hash TEXT NOT NULL, renderer_version TEXT NOT NULL,
 validator_version TEXT NOT NULL, policy_hash TEXT NOT NULL, content_hash TEXT NOT NULL, author_kind TEXT NOT NULL,
 valid INTEGER NOT NULL CHECK(valid IN(0,1)), created_at INTEGER NOT NULL, word_count INTEGER NOT NULL, references_json TEXT NOT NULL CHECK(json_valid(references_json)), UNIQUE(draft_id,revision)
);
CREATE TABLE attempts(
 id INTEGER PRIMARY KEY, operation TEXT NOT NULL CHECK(operation IN('market','model','metadata','backup','send')),
 job_id INTEGER REFERENCES jobs(id), part_id INTEGER REFERENCES outbox_parts(id), command_id INTEGER REFERENCES command_inbox(id),
 expected_version INTEGER NOT NULL, request_hash TEXT NOT NULL, request_json TEXT NOT NULL CHECK(json_valid(request_json)),
 started_at INTEGER NOT NULL, finished_at INTEGER, outcome TEXT NOT NULL DEFAULT 'in_flight', certainty TEXT NOT NULL DEFAULT 'outcome_unknown',
 effective_limits TEXT, http_status INTEGER, provider_request_id TEXT, returned_model TEXT, finish_category TEXT,
 raw BLOB CHECK(length(raw)<=2097152), candidate TEXT CHECK(length(CAST(candidate AS BLOB))<=65536),
 response_json TEXT CHECK(response_json IS NULL OR json_valid(response_json)), retry_classification TEXT,
 not_before INTEGER, utc_day TEXT, candidate_counted INTEGER NOT NULL DEFAULT 0 CHECK(candidate_counted IN(0,1))
);
CREATE TABLE validation_reports(
 id INTEGER PRIMARY KEY, job_id INTEGER NOT NULL REFERENCES jobs(id), attempt_id INTEGER NOT NULL UNIQUE REFERENCES attempts(id),
 format TEXT NOT NULL CHECK(format IN('short','article')), draft_id INTEGER REFERENCES drafts(id), revision INTEGER CHECK(revision BETWEEN 1 AND 2147483647),
 schema_version INTEGER NOT NULL CHECK(schema_version=1), policy_hash TEXT NOT NULL,
 passed INTEGER NOT NULL CHECK(passed IN(0,1)), report_json TEXT NOT NULL CHECK(json_valid(report_json)), checked_at INTEGER NOT NULL
);
CREATE TABLE outbox_deliveries(
 id INTEGER PRIMARY KEY, draft_id INTEGER NOT NULL REFERENCES drafts(id), revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 2147483647),
 package_purpose TEXT NOT NULL, resend_generation INTEGER NOT NULL DEFAULT 0, actor_ref TEXT,
 package_hash TEXT NOT NULL, destination_fingerprint TEXT NOT NULL, state TEXT NOT NULL,
 current_part INTEGER NOT NULL DEFAULT 0, expires_at INTEGER NOT NULL, reconciliation_required INTEGER NOT NULL DEFAULT 0,
 UNIQUE(draft_id,revision,package_purpose,resend_generation)
);
CREATE TABLE outbox_parts(
 id INTEGER PRIMARY KEY, delivery_id INTEGER NOT NULL REFERENCES outbox_deliveries(id), sequence INTEGER NOT NULL,
 purpose TEXT NOT NULL, payload TEXT NOT NULL CHECK(length(CAST(payload AS BLOB))<=16384), body_start INTEGER, body_end INTEGER,
 payload_hash TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN('pending','sending','sent','uncertain','failed','canceled')),
 not_before INTEGER NOT NULL, attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts BETWEEN 0 AND 5),
 telegram_message_id INTEGER, acknowledgment_source TEXT, UNIQUE(delivery_id,sequence)
);
CREATE TABLE telegram_inbox(
 id INTEGER PRIMARY KEY, bot_id INTEGER NOT NULL, update_id INTEGER NOT NULL, raw BLOB NOT NULL CHECK(length(raw)<=2097152),
 received_at INTEGER NOT NULL, parsing_result TEXT, actor_id INTEGER, draft_id INTEGER REFERENCES drafts(id), revision INTEGER,
 handled_at INTEGER, outcome TEXT, UNIQUE(bot_id,update_id)
);
CREATE TABLE audit_events(
 id INTEGER PRIMARY KEY AUTOINCREMENT, at_utc INTEGER NOT NULL, schema_version INTEGER NOT NULL DEFAULT 1 CHECK(schema_version=1),
 event_type TEXT NOT NULL, actor TEXT NOT NULL DEFAULT 'controller', entity_id INTEGER,
 state_before TEXT, state_after TEXT, reason_code TEXT, snapshot_id INTEGER REFERENCES source_snapshots(id),
 draft_id INTEGER REFERENCES drafts(id), revision INTEGER, attempt_id INTEGER REFERENCES attempts(id), delivery_id INTEGER REFERENCES outbox_deliveries(id),
 content_hash TEXT, prompt_hash TEXT, policy_hash TEXT, details TEXT NOT NULL CHECK(json_valid(details) AND length(CAST(details AS BLOB))<=524288)
);
CREATE TABLE metric_totals(name TEXT NOT NULL, labels TEXT NOT NULL DEFAULT '', value INTEGER NOT NULL CHECK(value>=0), PRIMARY KEY(name,labels));
CREATE TABLE restore_reconciliation(
 id INTEGER PRIMARY KEY, restore_epoch INTEGER NOT NULL, entity_type TEXT NOT NULL, entity_id INTEGER NOT NULL,
 backup_state TEXT, incident_state TEXT, reason TEXT NOT NULL, resolved_at INTEGER,
 UNIQUE(restore_epoch,entity_type,entity_id)
);
