//! Domain writes and their audit/counters share one SQLite commit.
use crate::domain::errors::{AppError, ErrorCode};
use rusqlite::{params, Connection, ErrorCode as SqlCode, OpenFlags, Transaction};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    time::Duration,
};

pub const DATABASE: &str = "x-alpha.sqlite3";
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Storage operation failed; external dispatch must stop.")]
    Sql(#[from] rusqlite::Error),
    #[error("Private state I/O failed.")]
    Io(#[from] std::io::Error),
    #[error("Unknown schema version or changed migration checksum.")]
    Schema,
    #[error("Private state requires directory 0700 and files 0600.")]
    Permissions,
    #[error("State is already running in another controller.")]
    AlreadyRunning,
    #[error("State version conflict.")]
    Conflict,
    #[error("Work is blocked by a persisted prerequisite or capacity bound.")]
    Blocked,
    #[error("Queue capacity is full.")]
    QueueFull,
    #[error("Invalid bounded input.")]
    Input,
    #[error("Invalid stored versioned payload.")]
    Payload(#[from] serde_json::Error),
    #[error("Injected transaction fault.")]
    Injected,
}
impl StoreError {
    /// Stored-content errors attributable to one job/draft's persisted
    /// evidence (a poisoned/pre-canonicalization snapshot row, corrupt
    /// stored briefs/context): containment fails that job/draft
    /// terminally and the controller keeps serving. Systemic errors
    /// (Sql/Io/Conflict/Blocked/QueueFull/Permissions/AlreadyRunning/
    /// Injected) are never contained this way and still propagate.
    pub fn is_stored_input(&self) -> bool {
        matches!(self, Self::Schema | Self::Input | Self::Payload(_))
    }
}
impl From<StoreError> for AppError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::AlreadyRunning => Self::new(
                ErrorCode::AlreadyRunning,
                "State is already running in another controller.",
            ),
            StoreError::Schema => Self::new(
                ErrorCode::SchemaUnsupported,
                "Unknown schema version or changed migration checksum; use a compatible binary.",
            ),
            StoreError::Conflict => Self::new(
                ErrorCode::VersionConflict,
                "The expected state version is no longer current.",
            ),
            StoreError::QueueFull => Self::new(
                ErrorCode::QueueFull,
                "Generation admission reached its configured queue or undecided-draft bound.",
            ),
            StoreError::Input => Self::new(
                ErrorCode::ConfigInvalid,
                "Invalid bounded command or stored content input.",
            ),
            StoreError::Blocked => Self::new(
                ErrorCode::NotReady,
                "Work is blocked; inspect queue and service state.",
            ),
            _ => Self::new(
                ErrorCode::StorageFailed,
                "Local storage failed; no further external work can be dispatched.",
            ),
        }
    }
}
pub(crate) fn sql_error(error: rusqlite::Error) -> StoreError {
    StoreError::Sql(error)
}
pub fn random_hex(bytes: usize) -> Result<String, StoreError> {
    let mut random = vec![0; bytes];
    getrandom::fill(&mut random).map_err(|_| StoreError::Input)?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}
pub struct StateLock {
    _file: File,
    pub directory: PathBuf,
}
impl StateLock {
    pub fn acquire(directory: &Path) -> Result<Self, AppError> {
        Self::lock(directory).map_err(Into::into)
    }
    pub(crate) fn lock(directory: &Path) -> Result<Self, StoreError> {
        let directory = directory.canonicalize()?;
        check_mode(&directory, 0o700)?;
        for name in [
            DATABASE,
            "x-alpha.sqlite3-wal",
            "x-alpha.sqlite3-shm",
            "run.lock",
            "maintenance.lock",
        ] {
            reject_file_alias(&directory.join(name))?;
        }
        let file = private_file(&directory.join("run.lock"))?;
        // Bounded retry on WouldBlock only: flock locks ride the open
        // file description, so a child forked by any thread between
        // open and exec briefly holds this lock even after the owner
        // dropped it (the AlreadyRunning reopen flake under parallel
        // test load, where sibling tests spawn crash-child processes).
        // A genuine second instance still gets AlreadyRunning, at
        // most ~500ms later; other lock errors fail immediately.
        let mut attempt = 0;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if attempt < 50 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => return Err(StoreError::AlreadyRunning),
            }
        }
        reject_file_alias(&directory.join("run.lock"))?;
        Ok(Self {
            _file: file,
            directory,
        })
    }
}
/// Shared/exclusive maintenance gate (D09): inbox writers hold the shared
/// side across their check-then-commit window; restore holds the exclusive
/// side across copy, inventory, and rename. A writer that arrives during
/// restore is rejected (`Blocked`), never silently lost, and a restore that
/// arrives while a writer is mid-commit is likewise rejected for retry.
/// This is deliberately separate from `StateLock`, which the controller
/// holds for its whole lifetime and CLI writers must not need.
pub struct MaintenanceGate {
    _file: File,
}
impl MaintenanceGate {
    fn open(directory: &Path) -> Result<File, StoreError> {
        let path = directory.join("maintenance.lock");
        reject_file_alias(&path)?;
        let file = private_file(&path)?;
        reject_file_alias(&path)?;
        Ok(file)
    }
    pub(crate) fn shared(directory: &Path) -> Result<Self, StoreError> {
        let file = Self::open(directory)?;
        file.try_lock_shared().map_err(|_| StoreError::Blocked)?;
        Ok(Self { _file: file })
    }
    pub(crate) fn exclusive(directory: &Path) -> Result<Self, StoreError> {
        let file = Self::open(directory)?;
        file.try_lock().map_err(|_| StoreError::Blocked)?;
        Ok(Self { _file: file })
    }
}
/// Live database and recovery files must have one canonical filesystem identity.
/// Directory aliases are resolved above; file aliases are rejected before SQLite opens.
fn reject_file_alias(path: &Path) -> Result<(), StoreError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() {
        return Err(StoreError::Permissions);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(StoreError::Permissions);
        }
    }
    Ok(())
}
pub(crate) fn check_mode(path: &Path, mode: u32) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path)?.permissions().mode() & 0o777 != mode {
            return Err(StoreError::Permissions);
        }
    }
    Ok(())
}
pub fn private_directory(path: &Path) -> Result<(), StoreError> {
    // Create missing components one at a time and stamp each newly created
    // directory 0700 explicitly: the creation mode alone is masked by the
    // ambient umask, so `init` under a restrictive umask would otherwise
    // produce a state directory its own mode check then rejects. Existing
    // directories are never silently chmodded; they must already be 0700.
    let mut missing = Vec::new();
    let mut cursor = Some(path);
    while let Some(component) = cursor {
        if component.as_os_str().is_empty() || component.exists() {
            break;
        }
        missing.push(component.to_path_buf());
        cursor = component.parent();
    }
    for component in missing.iter().rev() {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(component) {
            Ok(()) => set_exact_mode(component, 0o700)?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    check_mode(path, 0o700)
}
#[cfg(unix)]
fn set_exact_mode(path: &Path, mode: u32) -> Result<(), StoreError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}
#[cfg(not(unix))]
fn set_exact_mode(_path: &Path, _mode: u32) -> Result<(), StoreError> {
    Ok(())
}
pub(crate) fn private_file(path: &Path) -> Result<File, StoreError> {
    let existed = fs::symlink_metadata(path).is_ok();
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        // Never follow a symlink into a private state/export file: a planted
        // link must fail here, not truncate its target.
        #[cfg(target_os = "linux")]
        options.custom_flags(0o400000); // O_NOFOLLOW
        #[cfg(target_os = "macos")]
        options.custom_flags(0x0100); // O_NOFOLLOW
    }
    let file = options.open(path)?;
    if !existed {
        // Creation mode is umask-masked; stamp newly created files exactly.
        set_exact_mode(path, 0o600)?;
    }
    check_mode(path, 0o600)?;
    Ok(file)
}
/// Open a database file whose schema is not trusted (backup/restore/read
/// paths): `trusted_schema=OFF` so stored schema objects cannot invoke
/// application functions, set before any schema-touching query.
pub(crate) fn open_untrusted(path: &Path, read_only: bool) -> Result<Connection, StoreError> {
    let connection = if read_only {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?
    } else {
        Connection::open(path)?
    };
    connection.execute_batch("PRAGMA trusted_schema=OFF;")?;
    Ok(connection)
}
pub(crate) fn writer(path: &Path) -> Result<Connection, StoreError> {
    private_file(path)?;
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA wal_autocheckpoint=1000;")?;
    verify_settings(&connection)?;
    Ok(connection)
}
pub fn verify_settings(c: &Connection) -> Result<(), StoreError> {
    let journal: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    let sync: i64 = c.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
    let foreign: i64 = c.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
    let busy: i64 = c.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
    if journal != "wal" || sync != 2 || foreign != 1 || busy != 5000 {
        return Err(StoreError::Schema);
    }
    Ok(())
}
pub fn reader(directory: &Path) -> Result<Connection, StoreError> {
    check_mode(directory, 0o700)?;
    check_mode(&directory.join(DATABASE), 0o600)?;
    let c =
        Connection::open_with_flags(directory.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    c.busy_timeout(Duration::from_secs(5))?;
    c.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA foreign_keys=ON;")?;
    super::migrations::verify(&c)?;
    Ok(c)
}
pub fn integrity(c: &Connection) -> Result<(), StoreError> {
    let result: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if result != "ok" {
        return Err(StoreError::Schema);
    }
    if c.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(StoreError::Schema);
    }
    Ok(())
}
pub(crate) fn event(
    tx: &Transaction<'_>,
    now: i64,
    kind: &str,
    entity: Option<i64>,
    details: &Value,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO audit_events(at_utc,event_type,entity_id,details,state_before,state_after,reason_code,snapshot_id,draft_id,attempt_id,delivery_id,content_hash,prompt_hash,policy_hash,actor,revision) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
        params![
            now,
            kind,
            entity,
            serde_json::to_string(&json!({"schema_version":1,"data":details}))?,
            details.get("before").map(Value::to_string),details.get("after").map(Value::to_string),details["reason"].as_str(),details["snapshot"].as_i64(),details["draft"].as_i64(),details["attempt"].as_i64(),details["delivery"].as_i64(),details["content_hash"].as_str(),details["prompt_hash"].as_str(),details["policy_hash"].as_str(),details["actor"].as_str().unwrap_or("controller"),details["revision"].as_i64()
        ],
    )?;
    counter(tx, "x_alpha_events_total", &format!("event=\"{kind}\""), 1)?;
    Ok(())
}
pub(crate) fn counter(
    tx: &Transaction<'_>,
    name: &str,
    labels: &str,
    increment: i64,
) -> Result<(), StoreError> {
    tx.execute("INSERT INTO metric_totals(name,labels,value) VALUES(?1,?2,?3) ON CONFLICT(name,labels) DO UPDATE SET value=min(9223372036854775807-value,excluded.value)+value",params![name,labels,increment])?;
    Ok(())
}
#[derive(Debug, Clone, Copy, Default)]
pub enum CommitFault {
    #[default]
    None,
    Before,
    After,
}
pub struct Store {
    pub(crate) connection: Connection,
    pub(crate) lock: StateLock,
    pub fault: CommitFault,
    #[cfg(test)]
    pub(crate) pause: Option<(&'static str, bool)>,
    #[cfg(test)]
    pub(crate) retry_waits: Vec<u64>,
}
impl Store {
    pub fn open(directory: &Path, now: i64) -> Result<Self, StoreError> {
        private_directory(directory)?;
        let lock = StateLock::lock(directory)?;
        if lock.directory.join("restore.pending").exists() {
            return Err(StoreError::Blocked);
        }
        let mut connection = writer(&lock.directory.join(DATABASE))?;
        integrity(&connection)?;
        let version = super::migrations::verify(&connection)?;
        if version < super::migrations::VERSION {
            let tables: i64 = connection.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table'",
                [],
                |r| r.get(0),
            )?;
            if tables > 0 {
                super::backup::create(&lock.directory, "pre-migration", now)?;
            }
            super::migrations::apply(&mut connection, now)?;
        }
        integrity(&connection)?;
        Ok(Self {
            connection,
            lock,
            fault: CommitFault::None,
            #[cfg(test)]
            pause: None,
            #[cfg(test)]
            retry_waits: Vec::new(),
        })
    }
    pub fn directory(&self) -> &Path {
        &self.lock.directory
    }
    pub fn read(&self) -> &Connection {
        &self.connection
    }
    /// Locally counted provider tokens for one WIB day. This is the
    /// enforcement record for providers without a metadata proof; it counts
    /// reported usage, plus a worst-case estimate for dispatched attempts
    /// whose outcome carried no usage (see `save_completion_result`).
    pub fn provider_tokens_today(&self, provider: &str, day_wib: &str) -> Result<u64, StoreError> {
        use rusqlite::OptionalExtension;
        let tokens: Option<i64> = self
            .connection
            .query_row(
                "SELECT tokens FROM provider_token_usage WHERE day_wib=?1 AND provider=?2",
                params![day_wib, provider],
                |r| r.get(0),
            )
            .optional()?;
        Ok(tokens.unwrap_or(0).max(0) as u64)
    }
    /// Persisted billing signal for re-arming a provider adapter after
    /// restart: the latest completed model attempt for `model` (bounded
    /// scan of the newest 50 completed attempts, so a provider/model
    /// switch does not inherit another model's signal) either errored
    /// FREE_TIER_INELIGIBLE or reported a positive cost. A later free
    /// attempt for the same model clears the signal, which is the only
    /// recovery path; an unparseable latest record fails closed.
    pub fn provider_billing_blocked(&self, model: &str) -> Result<bool, StoreError> {
        use crate::{editorial::journal::ReceivedAttempt, providers::ProviderCode};
        let rows: Vec<(String, String)> = self
            .connection
            .prepare(
                "SELECT request_json, response_json FROM attempts \
                 WHERE operation='model' AND response_json IS NOT NULL \
                 ORDER BY id DESC LIMIT 50",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (request_json, response_json) in rows {
            // W3/A4: an unparseable record (e.g. 200-deep nesting past
            // serde_json's recursion limit) must fail closed as
            // blocked, never propagate Payload into a startup crash
            // loop. Only a request in the exact production shape
            // (schema_version 1 plus a non-empty string
            // request.selected_model, no duplicate keys anywhere)
            // for another model is skipped without parsing its
            // response; every other shape — null/array/missing/
            // mistyped/case-changed selected_model, wrong or missing
            // schema_version, duplicate keys — cannot prove it
            // belongs to another model, so it blocks.
            if crate::json_guard::has_duplicate_or_unscannable(request_json.as_bytes()) {
                return Ok(true);
            }
            let Ok(request) = serde_json::from_str::<Value>(&request_json) else {
                return Ok(true);
            };
            let selected_model = request["request"]["selected_model"]
                .as_str()
                .filter(|selected| !selected.trim().is_empty());
            if request["schema_version"].as_u64() != Some(1) || selected_model.is_none() {
                return Ok(true);
            }
            if selected_model != Some(model) {
                continue;
            }
            // Duplicate keys in the response wrapper could hide an
            // earlier FREE_TIER_INELIGIBLE/positive-cost record
            // behind a clean last value (Value dedups): fail closed.
            if crate::json_guard::has_duplicate_or_unscannable(response_json.as_bytes()) {
                return Ok(true);
            }
            let Ok(value) = serde_json::from_str::<Value>(&response_json) else {
                return Ok(true);
            };
            if value["schema_version"].as_u64() != Some(1) {
                // Not the wrapper production writes: untrustworthy
                // latest record, fail closed. (Extra keys are fine:
                // validation_checkpoint is json_set into this wrapper.)
                return Ok(true);
            }
            let Ok(received) = serde_json::from_value::<ReceivedAttempt>(value["received"].clone())
            else {
                // Latest record for this model cannot be read: fail
                // closed rather than assume eligibility.
                return Ok(true);
            };
            let positive_cost = received
                .response()
                .and_then(|response| response.reported_cost_usd)
                .is_some_and(|cost| cost > rust_decimal::Decimal::ZERO);
            let ineligible = matches!(
                &received,
                ReceivedAttempt::Error(error) if error.code == ProviderCode::FreeTierIneligible
            );
            return Ok(ineligible || positive_cost);
        }
        Ok(false)
    }
    /// Test convenience wrapper; production passes the adapter
    /// ceiling via `save_completion_result_with_ceiling`.
    #[cfg(test)]
    pub(crate) fn save_completion_result(
        &mut self,
        job: &super::repository::Job,
        attempt: i64,
        received: &crate::editorial::journal::ReceivedAttempt,
        provider: &str,
        now: i64,
    ) -> Result<bool, StoreError> {
        self.save_completion_result_with_ceiling(job, attempt, received, provider, now, None)
    }
    /// `output_ceiling` is the adapter ceiling the dispatch guard clamped
    /// its estimate with (`Settings.provider.max_output_tokens()`); the
    /// unknown-outcome estimate below must clamp identically or it charges
    /// a different worst case than the guard admitted. `None` falls back
    /// to the default ceiling, which matches an unconfigured guard.
    pub(crate) fn save_completion_result_with_ceiling(
        &mut self,
        job: &super::repository::Job,
        attempt: i64,
        received: &crate::editorial::journal::ReceivedAttempt,
        provider: &str,
        now: i64,
        output_ceiling: Option<u32>,
    ) -> Result<bool, StoreError> {
        use crate::{
            editorial::journal::ReceivedAttempt,
            providers::{DeliveryCertainty, ProviderCode},
        };
        if received.raw().len() > 2_097_152 || received.content().is_some_and(|c| c.len() > 65_536)
        {
            return Err(StoreError::Input);
        }
        // A retained HTTP envelope is provenance, not proof of an editorial candidate.
        let counted = match received {
            ReceivedAttempt::Response(_) => true,
            ReceivedAttempt::Error(error) => {
                error.certainty == DeliveryCertainty::ResponseReceived
                    && error
                        .http_status
                        .is_none_or(|status| (200..300).contains(&status))
                    && matches!(
                        error.code,
                        ProviderCode::NullContent
                            | ProviderCode::EmptyContent
                            | ProviderCode::MalformedResponse
                            | ProviderCode::LengthFinish
                            | ProviderCode::Filtered
                            | ProviderCode::Refusal
                            | ProviderCode::ToolRequest
                            | ProviderCode::UnknownFinish
                            | ProviderCode::ReasoningOnly
                            | ProviderCode::ContentTooLarge
                            | ProviderCode::ModelSubstituted
                    )
            }
        };
        let certainty = match received {
            ReceivedAttempt::Error(error) => error.certainty,
            ReceivedAttempt::Response(_) => DeliveryCertainty::ResponseReceived,
        };
        self.write(now, "candidate_saved", Some(job.id), json!({"attempt":attempt,"raw_hash":crate::domain::ids::content_hash(received.raw())}), |tx| {
            let (expected, started_at): (i64, i64) = tx.query_row("SELECT expected_version,started_at FROM attempts WHERE id=?1 AND job_id=?2", params![attempt, job.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            // Charge the WIB day the attempt was dispatched (the day the
            // budget guard admitted it against), not the completion day:
            // a 23:59 dispatch completing after WIB midnight must not
            // pre-spend the next day's budget.
            let day_wib = crate::clock::wib_day(started_at)
                .unwrap_or_else(|| crate::clock::wib_day(now).unwrap_or_default());
            let current: i64 = tx.query_row("SELECT state_version FROM jobs WHERE id=?1", [job.id], |r| r.get(0))?;
            let response = received.response();
            let certainty_name = match certainty { DeliveryCertainty::NotDispatched => "not_dispatched", DeliveryCertainty::OutcomeUnknown => "outcome_unknown", DeliveryCertainty::ResponseReceived => "response_received" };
            let updated = tx.execute("UPDATE attempts SET finished_at=?1,outcome='received',certainty=?2,raw=?3,candidate=?4,response_json=?5,returned_model=?6,finish_category=?7,effective_limits=?8,provider_request_id=?9,candidate_counted=?10,utc_day=CASE WHEN ?2='not_dispatched' THEN NULL ELSE utc_day END WHERE id=?11 AND outcome='in_flight'", params![now, certainty_name, received.raw(), received.content(), serde_json::to_string(&json!({"schema_version":1,"received":received}))?, response.map(|r|r.returned_model.as_str()), response.map(|r|format!("{:?}",r.finish)), response.map(|r|r.effective_output_tokens.to_string()), response.and_then(|r|r.provider_request_id.as_deref()), counted, attempt])? == 1;
            if updated {
                if certainty == DeliveryCertainty::NotDispatched {
                    tx.execute("UPDATE jobs SET attempts_used=max(0,attempts_used-1) WHERE id=?1", [job.id])?;
                }
                if let ReceivedAttempt::Error(error) = received {
                    tx.execute("UPDATE attempts SET http_status=?1,retry_classification=?2 WHERE id=?3", params![error.http_status, format!("{:?}",crate::retry::classify(crate::retry::Operation::ModelPost, crate::retry::Failure::from(error))), attempt])?;
                }
                if let Some(response) = response {
                    for (label,value) in [("input",response.usage.input_tokens),("output",response.usage.output_tokens),("reasoning",response.usage.reasoning_tokens)] {
                        if let Some(value) = value { counter(tx,"x_alpha_provider_tokens_total",&format!("kind=\"{label}\""),value.min(i64::MAX as u64) as i64)?; }
                    }
                    if response.reported_cost_usd.is_none() { counter(tx,"x_alpha_provider_unknown_cost_total","",1)?; }
                    for bound in [1000_u128,5000,15000,60000,180000] {
                        if response.elapsed.as_millis() <= bound { counter(tx,"x_alpha_provider_duration_milliseconds_bucket",&format!("le=\"{bound}\""),1)?; }
                    }
                    counter(tx,"x_alpha_provider_duration_milliseconds_bucket","le=\"+Inf\"",1)?;
                }
                // Daily token accounting for the local budget guard. Reported
                // usage wins; a dispatched attempt without usage counts a
                // worst-case estimate from its persisted request on every
                // dispatched outcome -- including non-2xx, where generation
                // may still have run -- mirroring the adapter's own
                // counting so the persisted seed cannot under-count the
                // in-memory guard after a restart. Only a not-dispatched
                // attempt (never sent) counts zero.
                let counted_tokens = response.and_then(|r| {
                    let parts = r
                        .usage
                        .input_tokens
                        .unwrap_or(0)
                        .saturating_add(r.usage.output_tokens.unwrap_or(0));
                    let total = r.usage.total_tokens.unwrap_or(0);
                    (parts > 0 || total > 0).then(|| parts.max(total))
                });
                let estimate_unknown = certainty != DeliveryCertainty::NotDispatched;
                let counted_tokens = match counted_tokens {
                    Some(tokens) => Some(tokens),
                    None if estimate_unknown => {
                        let request_json: String = tx.query_row(
                            "SELECT request_json FROM attempts WHERE id=?1",
                            params![attempt],
                            |r| r.get(0),
                        )?;
                        let value: Value = serde_json::from_str(&request_json)?;
                        let request: Option<crate::providers::CompletionRequest> =
                            serde_json::from_value(value["request"].clone()).ok();
                        Some(request.map_or(0, |request| {
                            // Clamp exactly as the dispatch guard did:
                            // min(request ceiling, adapter ceiling). The
                            // persisted request carries the unclamped
                            // prompt ceiling (8192 for Persona), which
                            // would overcharge vs the admitted estimate.
                            let ceiling = output_ceiling.unwrap_or(
                                if provider == crate::config::ProviderName::Inferway.as_str() {
                                    crate::config::DEFAULT_PROVIDER_MAX_OUTPUT_TOKENS
                                } else {
                                    u32::MAX
                                },
                            );
                            (request.system_instruction.len()
                                + request.user_evidence.len()) as u64
                                + u64::from(request.max_output_tokens.min(ceiling))
                        }))
                    }
                    None => None,
                };
                if let Some(tokens) = counted_tokens.filter(|tokens| *tokens > 0) {
                    // Saturating addition: a huge reported usage must pin
                    // the counter at i64::MAX, not overflow SQLite integer
                    // arithmetic and fail the whole completion save.
                    tx.execute(
                        "INSERT INTO provider_token_usage(day_wib,provider,tokens) VALUES(?1,?2,?3) ON CONFLICT(day_wib,provider) DO UPDATE SET tokens=CASE WHEN tokens>9223372036854775807-excluded.tokens THEN 9223372036854775807 ELSE tokens+excluded.tokens END",
                        params![day_wib, provider, tokens.min(i64::MAX as u64) as i64],
                    )?;
                }
            }
            let active = updated && current == expected && job.version == expected && job.expires > now && job.stage == "generating";
            if active { tx.execute("UPDATE jobs SET stage='candidate_saved',candidates_used=candidates_used+?1 WHERE id=?2", params![counted,job.id])?; }
            counter(tx,"x_alpha_model_results_total",if active {"outcome=\"received\""} else {"outcome=\"late\""},1)?;
            Ok(active)
        })
    }
    /// Retries only the local transaction. No HTTP operation is allowed in this closure.
    pub(crate) fn write<T>(
        &mut self,
        now: i64,
        kind: &'static str,
        entity: Option<i64>,
        details: Value,
        mut action: impl FnMut(&Transaction<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        for index in 0..3 {
            let result = (|| {
                let tx = self
                    .connection
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                // Retry admission and supersession are one storage invariant. The
                // command repository supplies the replacement in this transaction.
                if kind == "command_processed" && details["command"] == "retry" {
                    let superseded: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM jobs WHERE id=(SELECT json_extract(payload,'$.command.job') FROM command_inbox WHERE id=?1) AND terminal_reason='superseded_by_retry')", [entity], |r|r.get(0))?;
                    if superseded {
                        return Err(StoreError::Blocked);
                    }
                }
                let value = action(&tx)?;
                if kind == "command_processed" && details["command"] == "retry" {
                    let changed = tx.execute("UPDATE jobs SET stage='canceled',resume_stage=NULL,state_version=state_version+1,terminal_reason='superseded_by_retry' WHERE stage='blocked' AND id=(SELECT parent_job FROM jobs WHERE command_id=?1)", [entity])?;
                    if changed > 0 {
                        event(
                            &tx,
                            now,
                            "job_superseded",
                            None,
                            &json!({"command":entity,"reason":"superseded_by_retry"}),
                        )?;
                    }
                }
                let ignored_ingress = kind == "telegram_batch_stored"
                    && details["ingress_policy"] == true
                    && details["authorized_updates"] == 0
                    || kind == "telegram_inbox_handled" && details["ignored_ingress"] == true;
                if !ignored_ingress {
                    event(&tx, now, kind, entity, &details)?;
                }
                #[cfg(test)]
                if self.pause == Some((kind, false)) {
                    test_checkpoint();
                }
                if matches!(self.fault, CommitFault::Before) {
                    return Err(StoreError::Injected);
                }
                tx.commit()?;
                #[cfg(test)]
                if self.pause == Some((kind, true)) {
                    test_checkpoint();
                }
                if matches!(self.fault, CommitFault::After) {
                    return Err(StoreError::Injected);
                }
                Ok(value)
            })();
            if matches!(&result,Err(StoreError::Sql(rusqlite::Error::SqliteFailure(e,_))) if matches!(e.code,SqlCode::DatabaseBusy|SqlCode::DatabaseLocked))
                && index < 2
            {
                #[cfg(not(test))]
                std::thread::sleep(Duration::from_millis([100, 300][index]));
                #[cfg(test)]
                self.retry_waits.push([100, 300][index]);
            } else {
                return result;
            }
        }
        unreachable!()
    }
}
#[cfg(test)]
pub(crate) fn test_checkpoint() {
    use std::io::Write;
    println!("checkpoint");
    std::io::stdout().flush().unwrap();
    loop {
        std::thread::park();
    }
}
pub fn initialize(directory: &Path) -> Result<(), AppError> {
    Store::open(directory, chrono::Utc::now().timestamp_millis())
        .map(|_| ())
        .map_err(Into::into)
}
pub fn inspect(directory: &Path) -> Result<(), AppError> {
    integrity(&reader(directory)?).map_err(Into::into)
}

#[cfg(test)]
pub(crate) mod medium_tests {
    use super::*;
    use crate::{editorial::journal::ReceivedAttempt, providers::*, retry::Operation};

    #[test]
    fn d02_known_local_rejection_releases_only_the_undispatched_reservation() {
        let root = tempfile::tempdir().unwrap();
        let now = 1_796_601_600_000;
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        let job = store
            .write(now, "test_job", None, json!({}), |tx| {
                super::super::repository::admit(tx, now, "short", "market", None, None, None)
            })
            .unwrap();
        for index in 0..9 {
            let at = now + index * 60_000;
            let current = store.job(job).unwrap();
            let attempt = store
                .reserve_operation(Some(&current), Operation::ModelPost, json!({}), at, 8, 6000)
                .unwrap();
            let current = store.job(job).unwrap();
            let error = ProviderError::new(
                ProviderCategory::RateLimit,
                ProviderCode::RequestSpacing,
                DeliveryCertainty::NotDispatched,
            );
            assert!(store
                .save_completion_result(
                    &current,
                    attempt,
                    &ReceivedAttempt::Error(error),
                    "coarena",
                    at
                )
                .unwrap());
            assert_eq!(store.job(job).unwrap().attempts, 0);
        }
        let charged: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE operation='model' AND utc_day IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(charged, 0);
        let retained: i64 = store
            .read()
            .query_row(
                "SELECT count(*) FROM attempts WHERE certainty='not_dispatched'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(retained, 9);
    }

    #[test]
    fn d01_received_service_bodies_preserve_the_candidate_budget() {
        let directory = tempfile::tempdir().unwrap();
        let now = 1_796_601_600_000;
        let mut store = Store::open(&directory.path().join("state"), now).unwrap();
        let job = store
            .write(now, "test_job", None, json!({}), |tx| {
                super::super::repository::admit(tx, now, "short", "market", None, None, None)
            })
            .unwrap();
        let mut error = ProviderError::new(
            ProviderCategory::TransientService,
            ProviderCode::TransientService,
            DeliveryCertainty::ResponseReceived,
        );
        error.http_status = Some(503);
        error.received = Some(Box::new(CompletionResponse {
            raw_response: PrivateBytes::new(
                br#"{"error":{"message":"temporarily unavailable"}}"#.to_vec(),
            ),
            assistant_content: String::new(),
            returned_model: String::new(),
            provider_request_id: None,
            finish: FinishCategory::Unknown,
            usage: TokenUsage::default(),
            reported_cost_usd: None,
            estimated_cost_usd: None,
            elapsed: Duration::ZERO,
            effective_output_tokens: 4096,
            allowance_reduced: false,
            metadata: ResponseMetadata::default(),
        }));
        for index in 0..2 {
            let at = now + index * 60_000;
            let current = store.job(job).unwrap();
            let attempt = store
                .reserve_operation(Some(&current), Operation::ModelPost, json!({}), at, 8, 6000)
                .unwrap();
            let current = store.job(job).unwrap();
            assert!(store
                .save_completion_result(
                    &current,
                    attempt,
                    &ReceivedAttempt::Error(error.clone()),
                    "coarena",
                    at,
                )
                .unwrap());
            assert_eq!(store.job(job).unwrap().candidates, 0);
            let retained = store.received(attempt).unwrap();
            assert_eq!(
                retained.raw(),
                error.received.as_ref().unwrap().raw_response.as_bytes()
            );
        }
        let current = store.job(job).unwrap();
        assert_eq!(current.attempts, 2);
        assert!(store
            .reserve_operation(
                Some(&current),
                Operation::ModelPost,
                json!({}),
                now + 120_000,
                8,
                6000
            )
            .is_ok());
        assert_eq!(store.job(job).unwrap().attempts, 3);
    }

    #[test]
    fn provider_token_usage_counts_reported_estimated_and_refused_attempts() {
        let root = tempfile::tempdir().unwrap();
        // 2026-12-16T03:00:00Z is 10:00 WIB the same day.
        let now = 1_797_390_000_000;
        let day = crate::clock::wib_day(now).unwrap();
        assert_eq!(day, "2026-12-16");
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        let job = store
            .write(now, "test_job", None, json!({}), |tx| {
                super::super::repository::admit(tx, now, "short", "market", None, None, None)
            })
            .unwrap();
        let response = |usage: TokenUsage| CompletionResponse {
            raw_response: PrivateBytes::new(b"{}".to_vec()),
            assistant_content: "{}".into(),
            returned_model: "qwen/qwen4-35b-a3b-uncensored".into(),
            provider_request_id: None,
            finish: FinishCategory::Complete,
            usage,
            reported_cost_usd: None,
            estimated_cost_usd: None,
            elapsed: Duration::ZERO,
            effective_output_tokens: 4000,
            allowance_reduced: false,
            metadata: ResponseMetadata::default(),
        };
        // Reported usage counts max(total, input+output). The
        // request carries selected_model like production (A4: a
        // model attempt without it is a wrong-shape record).
        let current = store.job(job).unwrap();
        let attempt = store
            .reserve_operation(
                Some(&current),
                Operation::ModelPost,
                json!({"selected_model":"qwen/qwen4-35b-a3b-uncensored"}),
                now,
                8,
                6000,
            )
            .unwrap();
        let current = store.job(job).unwrap();
        assert!(store
            .save_completion_result(
                &current,
                attempt,
                &ReceivedAttempt::Response(Box::new(response(TokenUsage {
                    input_tokens: Some(235),
                    output_tokens: Some(1617),
                    total_tokens: Some(1852),
                    reasoning_tokens: Some(1533),
                }))),
                "inferway",
                now,
            )
            .unwrap());
        assert_eq!(store.provider_tokens_today("inferway", &day).unwrap(), 1852);
        let request = CompletionRequest {
            attempt_id: "9".into(),
            selected_model: "qwen/qwen4-35b-a3b-uncensored".into(),
            system_instruction: "s".repeat(100),
            user_evidence: "e".repeat(50),
            expected_schema: LogicalSchema {
                name: "short_plan".into(),
                version: 1,
            },
            max_output_tokens: 4000,
            deadline: chrono::DateTime::from_timestamp_millis(now + 3_600_000).unwrap(),
        };
        // A non-2xx refusal without usage counts the conservative
        // estimate, mirroring the adapter: generation may still have
        // run, so the persisted seed must not under-count.
        let current = store.job(job).unwrap();
        let attempt = store
            .reserve_operation(
                Some(&current),
                Operation::ModelPost,
                serde_json::to_value(&request).unwrap(),
                now + 60_000,
                8,
                6000,
            )
            .unwrap();
        let mut refusal = ProviderError::new(
            ProviderCategory::Authentication,
            ProviderCode::FreeTierIneligible,
            DeliveryCertainty::ResponseReceived,
        );
        refusal.http_status = Some(402);
        let current = store.job(job).unwrap();
        assert!(store
            .save_completion_result(
                &current,
                attempt,
                &ReceivedAttempt::Error(refusal),
                "inferway",
                now + 60_000,
            )
            .unwrap());
        assert_eq!(
            store.provider_tokens_today("inferway", &day).unwrap(),
            1852 + 150 + 4000
        );
        // The refusal is the persisted billing signal a restart
        // re-arms from; another model does not inherit it.
        assert!(store
            .provider_billing_blocked("qwen/qwen4-35b-a3b-uncensored")
            .unwrap());
        assert!(!store.provider_billing_blocked("other/model").unwrap());
        // An unknown outcome counts the same worst-case estimate from
        // the persisted request (input bytes + output ceiling).
        let current = store.job(job).unwrap();
        let attempt = store
            .reserve_operation(
                Some(&current),
                Operation::ModelPost,
                serde_json::to_value(&request).unwrap(),
                now + 120_000,
                8,
                6000,
            )
            .unwrap();
        let unknown = ProviderError::new(
            ProviderCategory::Transport,
            ProviderCode::Transport,
            DeliveryCertainty::OutcomeUnknown,
        );
        let current = store.job(job).unwrap();
        assert!(store
            .save_completion_result(
                &current,
                attempt,
                &ReceivedAttempt::Error(unknown),
                "inferway",
                now + 120_000,
            )
            .unwrap());
        assert_eq!(
            store.provider_tokens_today("inferway", &day).unwrap(),
            1852 + 2 * (150 + 4000)
        );
        // Other providers and days are separate counters.
        assert_eq!(store.provider_tokens_today("coarena", &day).unwrap(), 0);
        assert_eq!(
            store
                .provider_tokens_today("inferway", "2026-12-17")
                .unwrap(),
            0
        );
    }

    #[test]
    fn token_charge_uses_dispatch_wib_day_and_clamped_estimate() {
        let root = tempfile::tempdir().unwrap();
        // Dispatch 2026-12-16T16:59Z = 23:59 WIB Dec 16; completion
        // 17:19Z = 00:19 WIB Dec 17. Charge must land on Dec 16.
        let dispatch = "2026-12-16T16:59:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
            .timestamp_millis();
        let completion = dispatch + 20 * 60_000;
        assert_eq!(crate::clock::wib_day(dispatch).unwrap(), "2026-12-16");
        assert_eq!(crate::clock::wib_day(completion).unwrap(), "2026-12-17");
        let mut store = Store::open(&root.path().join("state"), dispatch).unwrap();
        let job = store
            .write(dispatch, "test_job", None, json!({}), |tx| {
                super::super::repository::admit(tx, dispatch, "short", "market", None, None, None)
            })
            .unwrap();
        // Persona-shaped request: unclamped 8192 ceiling, guard clamped
        // to the 4000 default. Unknown outcome charges input + 4000.
        let request = CompletionRequest {
            attempt_id: "1".into(),
            selected_model: "qwen/qwen4-35b-a3b-uncensored".into(),
            system_instruction: "s".repeat(100),
            user_evidence: "e".repeat(50),
            expected_schema: LogicalSchema {
                name: "persona_plan".into(),
                version: 1,
            },
            max_output_tokens: 8192,
            deadline: chrono::DateTime::from_timestamp_millis(completion).unwrap(),
        };
        let current = store.job(job).unwrap();
        let attempt = store
            .reserve_operation(
                Some(&current),
                Operation::ModelPost,
                serde_json::to_value(&request).unwrap(),
                dispatch,
                8,
                6000,
            )
            .unwrap();
        let unknown = ProviderError::new(
            ProviderCategory::Transport,
            ProviderCode::Transport,
            DeliveryCertainty::OutcomeUnknown,
        );
        let current = store.job(job).unwrap();
        assert!(store
            .save_completion_result(
                &current,
                attempt,
                &ReceivedAttempt::Error(unknown),
                "inferway",
                completion,
            )
            .unwrap());
        assert_eq!(
            store
                .provider_tokens_today("inferway", "2026-12-16")
                .unwrap(),
            150 + 4000
        );
        assert_eq!(
            store
                .provider_tokens_today("inferway", "2026-12-17")
                .unwrap(),
            0
        );
    }

    #[test]
    fn token_usage_addition_saturates_instead_of_overflowing() {
        let root = tempfile::tempdir().unwrap();
        let now = 1_797_390_000_000;
        let day = crate::clock::wib_day(now).unwrap();
        let mut store = Store::open(&root.path().join("state"), now).unwrap();
        let job = store
            .write(now, "test_job", None, json!({}), |tx| {
                super::super::repository::admit(tx, now, "short", "market", None, None, None)
            })
            .unwrap();
        store
            .write(now, "test_seed", None, json!({}), |tx| {
                tx.execute(
                    "INSERT INTO provider_token_usage(day_wib,provider,tokens) VALUES(?1,'inferway',9223372036854775800)",
                    [&day],
                )?;
                Ok(())
            })
            .unwrap();
        let response = CompletionResponse {
            raw_response: PrivateBytes::new(b"{}".to_vec()),
            assistant_content: "{}".into(),
            returned_model: "qwen/qwen4-35b-a3b-uncensored".into(),
            provider_request_id: None,
            finish: FinishCategory::Complete,
            usage: TokenUsage {
                input_tokens: Some(u64::MAX),
                output_tokens: Some(u64::MAX),
                total_tokens: Some(u64::MAX),
                reasoning_tokens: None,
            },
            reported_cost_usd: None,
            estimated_cost_usd: None,
            elapsed: Duration::ZERO,
            effective_output_tokens: 4000,
            allowance_reduced: false,
            metadata: ResponseMetadata::default(),
        };
        let current = store.job(job).unwrap();
        let attempt = store
            .reserve_operation(
                Some(&current),
                Operation::ModelPost,
                json!({}),
                now,
                8,
                6000,
            )
            .unwrap();
        let current = store.job(job).unwrap();
        // Must not fail the completion save on integer overflow.
        assert!(store
            .save_completion_result(
                &current,
                attempt,
                &ReceivedAttempt::Response(Box::new(response)),
                "inferway",
                now,
            )
            .unwrap());
        assert_eq!(
            store.provider_tokens_today("inferway", &day).unwrap(),
            i64::MAX as u64
        );
    }

    #[test]
    fn w3_provider_billing_blocked_unparseable_latest_record_fails_closed() {
        // W3: a deep-nested (200-deep) response_json on the newest
        // model attempt made provider_billing_blocked return
        // Err(Payload), crash-looping startup. Unparseable latest
        // record for the model must be Ok(true) blocked.
        let root = tempfile::tempdir().unwrap();
        let now = 1_797_390_000_000;
        let store = Store::open(&root.path().join("state"), now).unwrap();
        let model = "qwen/qwen4-35b-a3b-uncensored";
        let request = |selected: &str| {
            json!({"schema_version":1,"request":{"selected_model":selected}}).to_string()
        };
        let free = serde_json::to_string(&json!({
            "schema_version": 1,
            "received": ReceivedAttempt::Error(ProviderError::new(
                ProviderCategory::TransientService,
                ProviderCode::TransientService,
                DeliveryCertainty::ResponseReceived,
            )),
        }))
        .unwrap();
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        let insert = |request_json: &str, response_json: &str| {
            store
                .read()
                .execute(
                    "INSERT INTO attempts(operation,expected_version,request_hash,request_json,started_at,outcome,response_json) VALUES('model',1,'hash',?1,?2,'received',?3)",
                    params![request_json, now, response_json],
                )
                .unwrap();
        };
        // Control: latest free record for the model clears the block.
        insert(&request(model), &free);
        assert!(!store.provider_billing_blocked(model).unwrap());
        // Another model's deep-nested record is skipped, not parsed.
        insert(&request("other/model"), &deep);
        assert!(!store.provider_billing_blocked(model).unwrap());
        // Deep-nested latest record for the model: blocked, no error.
        insert(&request(model), &deep);
        assert!(store.provider_billing_blocked(model).unwrap());
        // Unparseable request_json cannot prove it is another model's
        // record, so it also fails closed instead of erroring.
        insert(&deep, &free);
        assert!(store.provider_billing_blocked(model).unwrap());
    }

    #[test]
    fn a4_wrong_shape_request_record_blocks_instead_of_skipping() {
        // A4: only a well-formed other-model request (schema_version
        // 1 + string selected_model, no duplicate keys) is skipped.
        // Every wrong shape blocks, because it cannot prove the
        // billing response belongs to another model.
        let root = tempfile::tempdir().unwrap();
        let now = 1_797_390_000_000;
        let store = Store::open(&root.path().join("state"), now).unwrap();
        let model = "qwen/qwen4-35b-a3b-uncensored";
        let free = serde_json::to_string(&json!({
            "schema_version": 1,
            "received": ReceivedAttempt::Error(ProviderError::new(
                ProviderCategory::TransientService,
                ProviderCode::TransientService,
                DeliveryCertainty::ResponseReceived,
            )),
        }))
        .unwrap();
        let insert = |request_json: &str, response_json: &str| {
            store
                .read()
                .execute(
                    "INSERT INTO attempts(operation,expected_version,request_hash,request_json,started_at,outcome,response_json) VALUES('model',1,'hash',?1,?2,'received',?3)",
                    params![request_json, now, response_json],
                )
                .unwrap();
        };
        // Control: well-formed other-model record is skipped, the
        // free record for this model underneath clears the block.
        insert(
            &json!({"schema_version":1,"request":{"selected_model":model}}).to_string(),
            &free,
        );
        insert(
            &json!({"schema_version":1,"request":{"selected_model":"other/model"}}).to_string(),
            &free,
        );
        assert!(!store.provider_billing_blocked(model).unwrap());
        for wrong in [
            "null",
            "[]",
            "{}",
            "42",
            r#"{"request":{"selected_model":"other/model"}}"#,
            r#"{"schema_version":2,"request":{"selected_model":"other/model"}}"#,
            r#"{"schema_version":"1","request":{"selected_model":"other/model"}}"#,
            r#"{"schema_version":1,"request":null}"#,
            r#"{"schema_version":1,"request":{}}"#,
            r#"{"schema_version":1,"request":{"selected_model":null}}"#,
            r#"{"schema_version":1,"request":{"selected_model":42}}"#,
            r#"{"schema_version":1,"request":{"selected_model":""}}"#,
            r#"{"schema_version":1,"request":{"selected_model":"  "}}"#,
            r#"{"schema_version":1,"request":{"Selected_Model":"other/model"}}"#,
            r#"{"schema_version":1,"request":{"selected_model":"other/model","selected_model":"other/model"}}"#,
            r#"{"schema_version":999,"schema_version":1,"request":{"selected_model":"other/model"}}"#,
        ] {
            insert(wrong, &free);
            assert!(
                store.provider_billing_blocked(model).unwrap(),
                "wrong-shape request must block: {wrong}"
            );
            // Remove the wrong-shape row so the next case is latest.
            store
                .read()
                .execute(
                    "DELETE FROM attempts WHERE id=(SELECT max(id) FROM attempts)",
                    [],
                )
                .unwrap();
        }
        // Duplicate keys in the response wrapper block too.
        insert(
            &json!({"schema_version":1,"request":{"selected_model":model}}).to_string(),
            &format!("{{\"schema_version\":999,{}", &free[1..]),
        );
        assert!(store.provider_billing_blocked(model).unwrap());
    }
}
