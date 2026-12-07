CREATE INDEX jobs_due ON jobs(stage,not_before,id);
CREATE INDEX parts_due ON outbox_parts(state,not_before,id);
CREATE INDEX drafts_undecided ON drafts(lifecycle,created_at);
CREATE INDEX commands_pending ON command_inbox(status,id);
CREATE INDEX inbox_pending ON telegram_inbox(handled_at,id);
CREATE INDEX snapshots_hash ON source_snapshots(normalized_hash);
CREATE INDEX snapshots_content ON source_snapshots(content_hash);
CREATE INDEX short_hash ON short_revisions(content_hash);
CREATE INDEX article_hash ON article_revisions(content_hash);
CREATE INDEX audit_entity_time ON audit_events(entity_id,at_utc,id);
CREATE INDEX attempts_day ON attempts(operation,utc_day);
CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit_events BEGIN SELECT RAISE(ABORT,'audit is append-only'); END;
CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit_events BEGIN SELECT RAISE(ABORT,'audit is append-only'); END;
CREATE TRIGGER snapshots_no_update BEFORE UPDATE ON source_snapshots BEGIN SELECT RAISE(ABORT,'snapshot is immutable'); END;
CREATE TRIGGER snapshots_no_delete BEFORE DELETE ON source_snapshots BEGIN SELECT RAISE(ABORT,'snapshot is immutable'); END;
CREATE TRIGGER short_format BEFORE INSERT ON short_revisions WHEN (SELECT format FROM drafts WHERE id=NEW.draft_id)!='short' BEGIN SELECT RAISE(ABORT,'wrong revision format'); END;
CREATE TRIGGER article_format BEFORE INSERT ON article_revisions WHEN (SELECT format FROM drafts WHERE id=NEW.draft_id)!='article' BEGIN SELECT RAISE(ABORT,'wrong revision format'); END;
CREATE TRIGGER short_no_update BEFORE UPDATE ON short_revisions BEGIN SELECT RAISE(ABORT,'revision is immutable'); END;
CREATE TRIGGER article_no_update BEFORE UPDATE ON article_revisions BEGIN SELECT RAISE(ABORT,'revision is immutable'); END;
CREATE TRIGGER draft_format_immutable BEFORE UPDATE OF format,lane,job_id ON drafts BEGIN SELECT RAISE(ABORT,'draft identity is immutable'); END;
CREATE TRIGGER draft_current_valid BEFORE UPDATE OF current_revision ON drafts WHEN NEW.current_revision IS NOT NULL AND NOT (
 (NEW.format='short' AND EXISTS(SELECT 1 FROM short_revisions r JOIN validation_reports v ON v.attempt_id=r.attempt_id WHERE r.draft_id=NEW.id AND r.revision=NEW.current_revision AND r.valid=1 AND v.passed=1 AND v.draft_id=NEW.id AND v.revision=NEW.current_revision)) OR
 (NEW.format='article' AND EXISTS(SELECT 1 FROM article_revisions r JOIN validation_reports v ON v.attempt_id=r.attempt_id WHERE r.draft_id=NEW.id AND r.revision=NEW.current_revision AND r.valid=1 AND v.passed=1 AND v.draft_id=NEW.id AND v.revision=NEW.current_revision))
) BEGIN SELECT RAISE(ABORT,'current revision requires own passing validation'); END;
CREATE TRIGGER draft_insert_current BEFORE INSERT ON drafts WHEN NEW.current_revision IS NOT NULL BEGIN SELECT RAISE(ABORT,'insert draft before its revision'); END;
CREATE TRIGGER outbox_passing BEFORE INSERT ON outbox_deliveries WHEN NOT EXISTS(SELECT 1 FROM drafts WHERE id=NEW.draft_id AND current_revision=NEW.revision) BEGIN SELECT RAISE(ABORT,'outbox requires current passing revision'); END;
CREATE TRIGGER sent_no_replay BEFORE UPDATE OF state ON outbox_parts WHEN OLD.state='sent' AND NEW.state!='sent' BEGIN SELECT RAISE(ABORT,'known sent cannot replay'); END;
CREATE TRIGGER validation_no_update BEFORE UPDATE ON validation_reports BEGIN SELECT RAISE(ABORT,'validation is immutable'); END;
CREATE TRIGGER validation_no_delete BEFORE DELETE ON validation_reports BEGIN SELECT RAISE(ABORT,'validation is immutable'); END;
CREATE TRIGGER short_no_delete BEFORE DELETE ON short_revisions BEGIN SELECT RAISE(ABORT,'revision is immutable'); END;
CREATE TRIGGER article_no_delete BEFORE DELETE ON article_revisions BEGIN SELECT RAISE(ABORT,'revision is immutable'); END;
