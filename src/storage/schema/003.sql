ALTER TABLE service_state ADD COLUMN telegram_json TEXT NOT NULL DEFAULT '{"schema_version":1}' CHECK(json_valid(telegram_json));
ALTER TABLE outbox_deliveries ADD COLUMN state_version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE outbox_parts ADD COLUMN edit_message_id INTEGER;
ALTER TABLE outbox_parts ADD COLUMN resend_generation INTEGER NOT NULL DEFAULT 0;
CREATE TABLE telegram_read_failures(
 id INTEGER PRIMARY KEY, at_utc INTEGER NOT NULL, operation TEXT NOT NULL, code TEXT NOT NULL,
 http_status INTEGER, raw BLOB NOT NULL CHECK(length(raw)<=2097152), body_complete INTEGER NOT NULL,
 bytes_observed INTEGER NOT NULL
);
CREATE TABLE human_submissions(
 id INTEGER PRIMARY KEY, draft_id INTEGER NOT NULL REFERENCES drafts(id), revision INTEGER NOT NULL,
 parent_revision INTEGER NOT NULL, actor TEXT NOT NULL, raw TEXT NOT NULL CHECK(length(CAST(raw AS BLOB))<=65536),
 created_at INTEGER NOT NULL, UNIQUE(draft_id,revision)
);
CREATE TRIGGER human_submission_no_update BEFORE UPDATE ON human_submissions BEGIN SELECT RAISE(ABORT,'submission is immutable'); END;
CREATE TRIGGER human_submission_no_delete BEFORE DELETE ON human_submissions BEGIN SELECT RAISE(ABORT,'submission is immutable'); END;
CREATE TABLE review_actions(
 id INTEGER PRIMARY KEY, namespace TEXT NOT NULL, draft_id INTEGER NOT NULL REFERENCES drafts(id), revision INTEGER NOT NULL,
 action TEXT NOT NULL, request_id TEXT NOT NULL, actor TEXT NOT NULL, result TEXT NOT NULL CHECK(json_valid(result)), at_utc INTEGER NOT NULL,
 UNIQUE(namespace,draft_id,revision,action,request_id)
);
DROP TRIGGER draft_current_valid;
DROP TRIGGER validation_no_update;
DROP TRIGGER validation_no_delete;
ALTER TABLE validation_reports RENAME TO validation_reports_previous;
CREATE TABLE validation_reports(
 id INTEGER PRIMARY KEY, job_id INTEGER NOT NULL REFERENCES jobs(id), attempt_id INTEGER UNIQUE REFERENCES attempts(id),
 format TEXT NOT NULL CHECK(format IN('short','article')), draft_id INTEGER REFERENCES drafts(id), revision INTEGER CHECK(revision BETWEEN 1 AND 2147483647),
 schema_version INTEGER NOT NULL CHECK(schema_version=1), policy_hash TEXT NOT NULL,
 passed INTEGER NOT NULL CHECK(passed IN(0,1)), report_json TEXT NOT NULL CHECK(json_valid(report_json)), checked_at INTEGER NOT NULL,
 submission_id INTEGER UNIQUE REFERENCES human_submissions(id), CHECK((attempt_id IS NOT NULL)!=(submission_id IS NOT NULL))
);
INSERT INTO validation_reports(id,job_id,attempt_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at)
 SELECT id,job_id,attempt_id,format,draft_id,revision,schema_version,policy_hash,passed,report_json,checked_at FROM validation_reports_previous;
DROP TABLE validation_reports_previous;
CREATE TRIGGER validation_no_update BEFORE UPDATE ON validation_reports BEGIN SELECT RAISE(ABORT,'validation is immutable'); END;
CREATE TRIGGER validation_no_delete BEFORE DELETE ON validation_reports BEGIN SELECT RAISE(ABORT,'validation is immutable'); END;
CREATE TRIGGER draft_current_valid BEFORE UPDATE OF current_revision ON drafts WHEN NEW.current_revision IS NOT NULL AND NOT (
 (NEW.format='short' AND EXISTS(SELECT 1 FROM short_revisions r JOIN validation_reports v ON v.draft_id=r.draft_id AND v.revision=r.revision AND v.format='short' WHERE r.draft_id=NEW.id AND r.revision=NEW.current_revision AND r.valid=1 AND v.passed=1)) OR
 (NEW.format='article' AND EXISTS(SELECT 1 FROM article_revisions r JOIN validation_reports v ON v.draft_id=r.draft_id AND v.revision=r.revision AND v.format='article' WHERE r.draft_id=NEW.id AND r.revision=NEW.current_revision AND r.valid=1 AND v.passed=1))
) BEGIN SELECT RAISE(ABORT,'current revision requires own passing validation'); END;
UPDATE service_state SET schema_version=3;
