use crate::{
    config::{ProjectPaths, Secrets, Settings, DEFAULT_SETTINGS},
    domain::errors::{AppError, ErrorCode},
    storage::{
        self,
        repository::{self, Command as StoredCommand},
        sqlite::{self, Store, StoreError},
    },
};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::{fs, io::Write, path::PathBuf};

#[derive(Debug, Parser)]
#[command(
    name = "x-alpha",
    version,
    about = "Prepare editorial drafts for private human review"
)]
pub struct Cli {
    #[arg(long, global = true, default_value = ".")]
    pub project_dir: PathBuf,
    #[arg(long, global = true, default_value = "config/settings.json")]
    pub settings: PathBuf,
    #[arg(long, global = true)]
    pub env_file: Option<PathBuf>,
    #[arg(long, global = true)]
    pub request_id: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create private local state and non-secret settings.
    Init,
    /// Inspect settings and integration readiness without generating text.
    Doctor,
    /// Run the durable controller and bounded content worker.
    Run {
        #[arg(long)]
        once: bool,
    },
    Draft {
        #[arg(long, value_enum)]
        format: Format,
        #[arg(long, value_enum)]
        lane: Lane,
        #[arg(long, required_if_eq("lane", "opportunity"))]
        opportunity: Option<String>,
    },
    Opportunities {
        #[command(subcommand)]
        command: OpportunityCommand,
    },
    Queue,
    Show {
        draft_id: i64,
    },
    Edit {
        draft_id: i64,
        #[arg(long)]
        revision: Option<u32>,
        #[arg(long, required_unless_present = "text", conflicts_with = "text")]
        file: Option<PathBuf>,
        #[arg(long, required_unless_present = "file", conflicts_with = "file")]
        text: Option<String>,
    },
    Regenerate {
        draft_id: i64,
        #[arg(long)]
        revision: Option<u32>,
    },
    Review(ReviewArgs),
    Delivery {
        part_id: i64,
        #[arg(long, required = true)]
        resend: bool,
    },
    Retry {
        job_id: i64,
    },
    Metrics,
    Audit {
        #[command(subcommand)]
        command: AuditCommand,
    },
    Export {
        draft_id: i64,
        #[arg(long)]
        revision: Option<u32>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        editable: bool,
        #[arg(long)]
        provenance_file: Option<PathBuf>,
    },
    Backup,
    Restore {
        #[arg(long)]
        file: PathBuf,
    },
    Generation {
        #[command(subcommand)]
        command: GenerationCommand,
    },
    Schedule {
        #[command(subcommand)]
        command: ScheduleCommand,
    },
    /// Research Engine: run a cycle now, inspect a cycle, or feed the
    /// manual intake files (X trends, everyday observations).
    Research {
        #[command(subcommand)]
        command: ResearchCommand,
    },
    /// Read-only editorial analytics (never invents engagement).
    Analytics,
    /// Promote a stored PersonaPlan alternate to the current revision.
    Promote {
        draft_id: i64,
        candidate_id: String,
        #[arg(long)]
        revision: Option<u32>,
    },
}
#[derive(Debug, Subcommand)]
pub enum ResearchCommand {
    /// Enqueue a research cycle now (briefs -> Persona candidates -> review).
    Cycle,
    /// Show one cycle's radar, briefs, and rejections from the audit log.
    Show { cycle_id: String },
    /// Validate a trends file strictly and install it atomically as the
    /// configured trends intake (inputs/trends.json by default).
    Import {
        #[arg(long)]
        file: PathBuf,
    },
    /// Append a human-attested everyday observation.
    Observe {
        #[arg(long)]
        text: String,
        #[arg(long)]
        observed_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    },
}
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Format {
    Short,
    Article,
}
#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum Lane {
    Market,
    Opportunity,
}
#[derive(Debug, Subcommand)]
pub enum OpportunityCommand {
    Check {
        #[arg(long)]
        file: PathBuf,
    },
    Import {
        #[arg(long)]
        file: PathBuf,
    },
}
#[derive(Debug, Args)]
#[group(skip)]
#[command(group(clap::ArgGroup::new("disposition").required(true).multiple(false).args(["ready", "reject", "shared", "edit", "regenerate"])))]
pub struct ReviewArgs {
    pub draft_id: i64,
    #[arg(long)]
    pub revision: u32,
    #[arg(long)]
    pub ready: bool,
    #[arg(long)]
    pub reject: bool,
    #[arg(long)]
    pub shared: bool,
    #[arg(long)]
    pub edit: Option<String>,
    #[arg(long)]
    pub regenerate: bool,
    #[arg(long, requires = "reject")]
    pub reason: Option<String>,
    #[arg(long, requires = "shared")]
    pub shared_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    /// Published-post URL recorded with the shared report (HTTPS).
    #[arg(long, requires = "shared")]
    pub url: Option<String>,
}
#[derive(Debug, Subcommand)]
pub enum AuditCommand {
    Export {
        #[arg(long)]
        file: PathBuf,
    },
}
#[derive(Debug, Subcommand)]
pub enum GenerationCommand {
    Pause,
    Resume,
    /// List restore items or explicitly resolve one (offline, under the controller lock).
    Reconcile {
        /// Reconciliation item ID whose message/package is confirmed delivered.
        #[arg(long, conflicts_with_all = ["confirm_unsent", "requeue", "discard"])]
        confirm_sent: Option<i64>,
        /// Reconciliation item ID confirmed unsent; archive it without sending.
        #[arg(long, conflicts_with_all = ["confirm_sent", "requeue", "discard"])]
        confirm_unsent: Option<i64>,
        /// Reconciliation item ID explicitly selected for a fresh review package or command.
        #[arg(long, conflicts_with_all = ["confirm_sent", "confirm_unsent", "discard"])]
        requeue: Option<i64>,
        /// Acknowledged command item ID deliberately discarded by the operator.
        #[arg(long, conflicts_with_all = ["confirm_sent", "confirm_unsent", "requeue"])]
        discard: Option<i64>,
    },
}
#[derive(Debug, Subcommand)]
pub enum ScheduleCommand {
    List,
    Set {
        id: String,
        /// legacy (old short/article generation) or research_cycle
        /// (two-engines; requires --format short --lane market).
        #[arg(long, value_enum, default_value_t = ScheduleKind::Legacy)]
        kind: ScheduleKind,
        #[arg(long, value_enum)]
        format: Format,
        #[arg(long, value_enum)]
        lane: Lane,
        #[arg(long, required_if_eq("lane", "opportunity"))]
        opportunity: Option<String>,
        #[arg(long, value_parser = clap::value_parser!(u8).range(0..=23))]
        hour: u8,
        #[arg(long, value_parser = clap::value_parser!(u8).range(0..=59))]
        minute: u8,
        #[arg(long, value_delimiter = ',', value_enum)]
        weekdays: Vec<ScheduleWeekday>,
        #[arg(long, default_value_t = 420, value_parser = clap::value_parser!(i32).range(420..=420))]
        offset_minutes: i32,
    },
    Disable {
        id: String,
    },
}
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ScheduleKind {
    Legacy,
    ResearchCycle,
}
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ScheduleWeekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

pub fn execute(cli: Cli) -> Result<(), AppError> {
    if let Command::Draft {
        lane: Lane::Market,
        opportunity: Some(_),
        ..
    }
    | Command::Schedule {
        command:
            ScheduleCommand::Set {
                lane: Lane::Market,
                opportunity: Some(_),
                ..
            },
    } = &cli.command
    {
        return Err(AppError::new(
            ErrorCode::ConfigInvalid,
            "An opportunity ID requires the opportunity lane.",
        ));
    }
    let paths = ProjectPaths::new(&cli.project_dir, &cli.settings, cli.env_file.as_deref())?;
    let request_id = cli.request_id.unwrap_or(sqlite::random_hex(16)?);
    match cli.command {
        Command::Init => initialize(&paths),
        Command::Doctor => doctor(&paths),
        Command::Run { once } => run(&paths, once),
        command => execute_stored(&paths, &request_id, command),
    }
}
fn format_name(format: Format) -> String {
    match format {
        Format::Short => "short",
        Format::Article => "article",
    }
    .into()
}
fn lane_name(lane: Lane) -> String {
    match lane {
        Lane::Market => "market",
        Lane::Opportunity => "opportunity",
    }
    .into()
}
fn bounded_input(path: &std::path::Path, limit: usize) -> Result<Vec<u8>, AppError> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| AppError::new(ErrorCode::IoFailed, "Cannot read the explicit input file."))?;
    if bytes.len() > limit {
        return Err(AppError::new(
            ErrorCode::ConfigInvalid,
            "The input exceeds its byte bound.",
        ));
    }
    Ok(bytes)
}
/// The cycle_id already stored under this request_id, if the queued
/// command is a research cycle. `None` for a fresh request (or no
/// readable store yet, where enqueue owns the error).
fn existing_cycle_id(directory: &std::path::Path, request_id: &str) -> Option<String> {
    use rusqlite::OptionalExtension;
    let connection = sqlite::reader(directory).ok()?;
    let payload: Option<String> = connection
        .query_row(
            "SELECT payload FROM command_inbox WHERE request_id=?1",
            [request_id],
            |row| row.get(0),
        )
        .optional()
        .ok()?;
    let value: serde_json::Value = serde_json::from_str(&payload?).ok()?;
    value["command"]["cycle_id"].as_str().map(str::to_string)
}
fn execute_stored(
    paths: &ProjectPaths,
    request_id: &str,
    command: Command,
) -> Result<(), AppError> {
    use serde_json::json;
    let settings = Settings::load(&paths.settings)?;
    let directory = paths.resolve(&settings.storage.directory);
    let now = chrono::Utc::now().timestamp_millis();
    let pending = match command {
        Command::Draft { format, .. } => {
            // Two-engines retirement: new drafts come from research
            // cycles. The article pipeline is parked (code retained,
            // never scheduled; existing article drafts still reviewable).
            return Err(AppError::new(
                ErrorCode::NotReady,
                match format {
                    Format::Article => "The article pipeline is parked: articles are never scheduled and manual article drafts are blocked. Existing article drafts can still be reviewed and edited. Use `research cycle` for new drafts.",
                    Format::Short => "Manual short drafts are superseded by the two-engines research cycle. Run `research cycle` instead: it researches briefs and generates Persona candidates for human review.",
                },
            ));
        }
        Command::Review(args) => Some(review_command(
            &directory,
            args.draft_id,
            Some(args.revision),
            if args.ready {
                crate::telegram::review::Action::Approve
            } else if args.reject {
                crate::telegram::review::Action::Reject {
                    reason: args
                        .reason
                        .unwrap_or_else(|| "Rejected by human review.".into()),
                }
            } else if let Some(text) = args.edit {
                crate::telegram::review::Action::Edit { text }
            } else if args.regenerate {
                crate::telegram::review::Action::Regenerate
            } else {
                crate::telegram::review::Action::Shared {
                    at: args.shared_at.map(|at| at.timestamp_millis()),
                    url: match args.url {
                        Some(url) if super::two_engines::valid_shared_url(&url) => Some(url),
                        Some(_) => {
                            return Err(AppError::new(
                                ErrorCode::ConfigInvalid,
                                "The shared URL must be an HTTPS URL of at most 512 bytes.",
                            ))
                        }
                        None => None,
                    },
                }
            },
        )?),
        Command::Edit {
            draft_id,
            revision,
            file,
            text,
        } => {
            let text = match (text, file) {
                (Some(text), None) => text,
                (None, Some(file)) => {
                    String::from_utf8(bounded_input(&paths.resolve(&file), 65536)?)
                        .map_err(|_| StoreError::Input)?
                }
                _ => return Err(StoreError::Input.into()),
            };
            Some(review_command(
                &directory,
                draft_id,
                revision,
                crate::telegram::review::Action::Edit { text },
            )?)
        }
        Command::Regenerate { draft_id, revision } => Some(review_command(
            &directory,
            draft_id,
            revision,
            crate::telegram::review::Action::Regenerate,
        )?),
        Command::Delivery { part_id, .. } => {
            println!("Explicit resend requested: a duplicate Telegram message may appear. Confirmed parts are preserved.");
            Some(StoredCommand::Resend { part: part_id })
        }
        Command::Retry { job_id } => Some(StoredCommand::Retry { job: job_id }),
        Command::Opportunities { command } => {
            let (file, import) = match command {
                OpportunityCommand::Check { file } => (file, false),
                OpportunityCommand::Import { file } => (file, true),
            };
            let raw = bounded_input(&paths.resolve(&file), settings.opportunities.max_bytes)?;
            let catalog=crate::sources::opportunities::parse_file(&raw,chrono::Utc::now()).map_err(|_|AppError::new(ErrorCode::ConfigInvalid,"The complete opportunity file is invalid; the active catalog was not changed."))?;
            if catalog.entries().len() > settings.opportunities.max_entries {
                return Err(AppError::new(
                    ErrorCode::ConfigInvalid,
                    "Opportunity entry count exceeds the configured bound.",
                ));
            }
            if !import {
                println!(
                    "Valid opportunity catalog: {} entries, hash {}.",
                    catalog.entries().len(),
                    catalog.normalized_hash
                );
                return Ok(());
            }
            Some(StoredCommand::Import {
                raw: String::from_utf8(raw).map_err(|_| StoreError::Input)?,
            })
        }
        Command::Generation {
            command:
                GenerationCommand::Reconcile {
                    confirm_sent,
                    confirm_unsent,
                    requeue,
                    discard,
                },
        } => {
            use super::recovery::RestoreDecision;
            let decision = confirm_sent
                .map(|id| (id, RestoreDecision::ConfirmSent))
                .or_else(|| confirm_unsent.map(|id| (id, RestoreDecision::ConfirmUnsent)))
                .or_else(|| requeue.map(|id| (id, RestoreDecision::Requeue)))
                .or_else(|| discard.map(|id| (id, RestoreDecision::Discard)));
            if let Some((id, decision)) = decision {
                let mut store = Store::open(&directory, now)?;
                let result = super::recovery::resolve_restore(&mut store, id, decision, now)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).map_err(StoreError::from)?
                );
            }
            let c = sqlite::reader(&directory)?;
            let items = super::recovery::restore_items(&c)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&items).map_err(StoreError::from)?
            );
            println!("Unresolved restore items: {}. Resolve parts before packages, and packages before drafts. Confirm-unsent archives without sending; requeue explicitly requests another delivery and may duplicate a message.", items.len());
            None
        }
        Command::Generation { command } => Some(match command {
            GenerationCommand::Pause => StoredCommand::Pause,
            GenerationCommand::Resume => StoredCommand::Resume,
            GenerationCommand::Reconcile { .. } => unreachable!(),
        }),
        Command::Schedule {
            command:
                ScheduleCommand::Set {
                    id,
                    kind,
                    format,
                    lane,
                    opportunity,
                    hour,
                    minute,
                    weekdays,
                    offset_minutes,
                },
        } => {
            let weekdays = if weekdays.is_empty() {
                127
            } else {
                weekdays.into_iter().fold(0, |mask, day| {
                    mask | 1
                        << match day {
                            ScheduleWeekday::Monday => 0,
                            ScheduleWeekday::Tuesday => 1,
                            ScheduleWeekday::Wednesday => 2,
                            ScheduleWeekday::Thursday => 3,
                            ScheduleWeekday::Friday => 4,
                            ScheduleWeekday::Saturday => 5,
                            ScheduleWeekday::Sunday => 6,
                        }
                })
            };
            let definition = crate::scheduler::ScheduleDefinition {
                id,
                kind: match kind {
                    ScheduleKind::Legacy => "legacy".into(),
                    ScheduleKind::ResearchCycle => "research_cycle".into(),
                },
                format: format_name(format),
                lane: lane_name(lane),
                opportunity,
                hour,
                minute,
                weekdays,
                offset_minutes,
            };
            definition.validate()?;
            Some(StoredCommand::ScheduleSet { definition })
        }
        Command::Schedule {
            command: ScheduleCommand::Disable { id },
        } => Some(StoredCommand::ScheduleDisable { id }),
        Command::Schedule {
            command: ScheduleCommand::List,
        } => {
            let c = sqlite::reader(&directory)?;
            let rows=c.prepare("SELECT external_id,enabled,version,activation_at,cursor,definition_json FROM schedules ORDER BY id").map_err(StoreError::from)?.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"enabled":r.get::<_,bool>(1)?,"version":r.get::<_,i64>(2)?,"activation_at":r.get::<_,i64>(3)?,"cursor":r.get::<_,i64>(4)?,"definition":r.get::<_,String>(5)?}))).map_err(StoreError::from)?.collect::<Result<Vec<_>,_>>().map_err(StoreError::from)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&rows).map_err(StoreError::from)?
            );
            None
        }
        Command::Queue => {
            print_queue(&directory)?;
            None
        }
        Command::Show { draft_id } => {
            let c = sqlite::reader(&directory)?;
            let (revision, state): (Option<u32>, String) = c
                .query_row(
                    "SELECT current_revision,lifecycle FROM drafts WHERE id=?1",
                    [draft_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(StoreError::from)?;
            println!("Draft {draft_id}: {state}");
            if let Some(revision) = revision {
                if let Some(line) = persona_summary(&c, draft_id, revision)? {
                    println!("{line}");
                }
                let value = storage::export::draft(&directory, draft_id, revision)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).map_err(StoreError::from)?
                );
            }
            None
        }
        Command::Metrics => {
            print_metrics(&directory)?;
            None
        }
        Command::Audit {
            command: AuditCommand::Export { file },
        } => {
            storage::export::audit(&directory, &paths.resolve(&file))?;
            println!("Private audit JSONL exported.");
            None
        }
        Command::Export {
            draft_id,
            revision,
            file,
            editable,
            provenance_file,
        } => {
            let revision = expected_revision(&directory, draft_id, revision)?;
            let value = storage::export::draft(&directory, draft_id, revision)?;
            let bytes = if editable {
                storage::export::editable(&directory, draft_id, revision)?.into_bytes()
            } else if file
                .as_ref()
                .and_then(|file| file.extension())
                .is_some_and(|extension| extension == "json")
            {
                serde_json::to_vec_pretty(&value).map_err(StoreError::from)?
            } else {
                value["copy"]
                    .as_str()
                    .ok_or(StoreError::Input)?
                    .as_bytes()
                    .to_vec()
            };
            let written_to_file = file.is_some();
            if let Some(file) = file {
                storage::export::write(&directory, &paths.resolve(&file), &bytes)?;
            } else {
                println!(
                    "{}",
                    String::from_utf8(bytes).map_err(|_| StoreError::Input)?
                );
            }
            if let Some(path) = provenance_file {
                storage::export::write(
                    &directory,
                    &paths.resolve(&path),
                    &serde_json::to_vec_pretty(&value).map_err(StoreError::from)?,
                )?;
            }
            if written_to_file {
                println!("Private validated draft exported.");
            }
            None
        }
        Command::Backup => match Store::open(&directory, now) {
            Ok(mut store) => {
                let receipt = store.backup(now)?;
                println!(
                    "Backup verified: {} (schema {}, SHA-256 {}).",
                    receipt.file.display(),
                    receipt.schema_version,
                    receipt.checksum
                );
                None
            }
            Err(StoreError::AlreadyRunning) => Some(StoredCommand::Backup),
            Err(error) => return Err(error.into()),
        },
        Command::Restore { file } => {
            storage::backup::restore(&directory, &paths.resolve(&file), now)?;
            println!("Restore completed. Generation is paused; review namespace rotated; post-backup outcomes require reconciliation.");
            None
        }
        Command::Research { command } => match command {
            ResearchCommand::Cycle => Some(StoredCommand::ResearchCycle {
                // A request_id is an idempotency key for one exact
                // payload: a retry must reuse the stored cycle_id,
                // not mint a new timestamped one that conflicts.
                cycle_id: existing_cycle_id(&directory, request_id)
                    .unwrap_or_else(|| format!("cycle-{now}")),
            }),
            ResearchCommand::Show { cycle_id } => {
                print_cycle(&directory, &cycle_id)?;
                None
            }
            ResearchCommand::Import { file } => {
                let raw = bounded_input(&paths.resolve(&file), 256 * 1024)?;
                let count =
                    crate::research::sources::x::validate_trends_bytes(&raw).map_err(|detail| {
                        eprintln!("research import: {detail}");
                        AppError::new(
                            ErrorCode::ConfigInvalid,
                            "The trends file is invalid; the installed intake was not changed.",
                        )
                    })?;
                let target = paths.resolve(&settings.research.trends_file);
                atomic_write(&target, &raw)?;
                println!(
                    "Installed {count} attested trend(s) as {}.",
                    target.display()
                );
                None
            }
            ResearchCommand::Observe { text, observed_at } => {
                if text.trim().is_empty() || text.chars().count() > 500 {
                    return Err(AppError::new(
                        ErrorCode::ConfigInvalid,
                        "An observation must be 1 to 500 characters.",
                    ));
                }
                let target = paths.resolve(&settings.research.observations_file);
                let mut value = match fs::read(&target) {
                    Ok(raw) => {
                        crate::research::sources::observations::validate_observations_bytes(&raw)
                            .map_err(|detail| {
                            eprintln!("research observe: existing file: {detail}");
                            AppError::new(
                                ErrorCode::ConfigInvalid,
                                "The existing observations file is invalid; it was not changed.",
                            )
                        })?;
                        serde_json::from_slice::<serde_json::Value>(&raw)
                            .map_err(StoreError::from)?
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        json!({"schema_version": 1, "observations": []})
                    }
                    Err(_) => {
                        return Err(AppError::new(
                            ErrorCode::IoFailed,
                            "Cannot read the observations file.",
                        ))
                    }
                };
                let observed = observed_at
                    .map(|at| at.with_timezone(&chrono::Utc))
                    .unwrap_or_else(chrono::Utc::now);
                value["observations"]
                    .as_array_mut()
                    .ok_or(StoreError::Input)?
                    .push(json!({
                        "text": text,
                        "observed_at": observed.to_rfc3339(),
                        "attested_by": "zyel-cli",
                    }));
                let raw = serde_json::to_vec_pretty(&value).map_err(StoreError::from)?;
                crate::research::sources::observations::validate_observations_bytes(&raw).map_err(
                    |detail| {
                        eprintln!("research observe: {detail}");
                        AppError::new(
                            ErrorCode::ConfigInvalid,
                            "The observation was not recorded.",
                        )
                    },
                )?;
                atomic_write(&target, &raw)?;
                println!("Observation recorded in {}.", target.display());
                None
            }
        },
        Command::Analytics => {
            let c = sqlite::reader(&directory)?;
            print!("{}", super::analytics::render(&c)?);
            None
        }
        Command::Promote {
            draft_id,
            candidate_id,
            revision,
        } => Some(review_command(
            &directory,
            draft_id,
            revision,
            crate::telegram::review::Action::Promote { candidate_id },
        )?),
        Command::Init | Command::Doctor | Command::Run { .. } => Err(AppError::new(
            ErrorCode::NotImplemented,
            "This command requires its dedicated entry point.",
        ))?,
    };
    if let Some(command) = pending {
        let id = repository::enqueue(&directory, request_id, &command, now)?;
        let c = sqlite::reader(&directory)?;
        let (status, result): (String, Option<String>) = c
            .query_row(
                "SELECT status,result FROM command_inbox WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(StoreError::from)?;
        println!(
            "Command {id}: {status}. Request ID: {request_id}. {}",
            result
                .as_deref()
                .unwrap_or("Run the controller to process queued work.")
        );
        if status == "processed" {
            println!("Already applied: this request has a durable result.");
        }
        if status == "rejected" {
            return Err(if result.as_deref() == Some("QUEUE_FULL") {
                StoreError::QueueFull
            } else {
                StoreError::Blocked
            }
            .into());
        }
        if status == "conflict" {
            return Err(StoreError::Conflict.into());
        }
    }
    Ok(())
}
fn run(paths: &ProjectPaths, once: bool) -> Result<(), AppError> {
    let mut settings = Settings::load(&paths.settings)?;
    // Research intake files are project-relative in settings; the worker
    // reads them from whatever cwd the controller runs in, so resolve
    // them against the project directory once here.
    settings.research.trends_file = paths.resolve(&settings.research.trends_file);
    settings.research.observations_file = paths.resolve(&settings.research.observations_file);
    let directory = paths.resolve(&settings.storage.directory);
    let clock: std::sync::Arc<dyn crate::clock::Clock> =
        std::sync::Arc::new(crate::clock::SystemClock::default());
    let store = Store::open(&directory, clock.now_utc().timestamp_millis())?;
    let provider: Option<Box<dyn crate::providers::ModelProvider>> =
        match crate::config::load_provider_key(&paths.dotenv, settings.provider.name) {
            Ok(key) => Some(match settings.provider.name {
                crate::config::ProviderName::Coarena => Box::new(
                    crate::providers::coarena::Coarena::new(&settings, key, clock.clone())
                        .map_err(|_| {
                            AppError::new(
                                ErrorCode::NotReady,
                                "Cannot construct the configured provider.",
                            )
                        })?,
                )
                    as Box<dyn crate::providers::ModelProvider>,
                crate::config::ProviderName::Inferway => {
                    // Seed the adapter's local budget from the persisted
                    // count so a restart cannot reset the day's exposure.
                    let day_wib = crate::clock::wib_day(clock.now_utc().timestamp_millis())
                        .unwrap_or_default();
                    let counted =
                        store.provider_tokens_today(settings.provider.name.as_str(), &day_wib)?;
                    // Re-arm the billing block from the persisted
                    // signal so a restart cannot silently restore
                    // eligibility after FREE_TIER_INELIGIBLE / a
                    // positive reported cost.
                    let billing_blocked =
                        store.provider_billing_blocked(&settings.provider.model)?;
                    if billing_blocked {
                        println!("Provider blocked: a persisted billing signal (free-tier ineligible or positive reported cost) re-armed the fail-closed block.");
                    }
                    Box::new(crate::providers::inferway::Inferway::new_rearmed(
                        settings.clone(),
                        key,
                        clock.clone(),
                        counted,
                        billing_blocked,
                    )) as Box<dyn crate::providers::ModelProvider>
                }
            }),
            Err(_) => {
                println!("Provider blocked: integration credentials are unavailable. Queued commands and saved candidates remain processable.");
                None
            }
        };
    let market = crate::sources::binance::Binance::new(clock.clone()).map_err(|_| {
        AppError::new(
            ErrorCode::NotReady,
            "Cannot construct the public market client.",
        )
    })?;
    let shutdown = super::workers::install_shutdown_flag()?;
    let mut controller = super::controller::Controller::new(
        store,
        settings.clone(),
        clock.clone(),
        Box::new(market),
        provider,
        shutdown,
    )?;
    match (crate::config::TelegramSecrets::load(&paths.dotenv),settings.telegram.authorized_user_id){
        (Ok(secrets),Some(authorized)) if secrets.chat==authorized=>{
            let client=crate::telegram::client::TelegramClient::new(&settings,secrets,clock).map_err(|_|AppError::new(ErrorCode::NotReady,"Cannot construct Telegram client; credentials redacted."))?;
            controller=controller.with_telegram(client,authorized)?;
        },
        _=>println!("NOT_READY: Telegram requires a bot token, private chat ID, and matching authorized_user_id in settings. Stored drafts and queued commands remain processable."),
    }
    controller.run(once)?;
    if once {
        print_queue(&directory)?;
        println!("No immediately executable work remains. Future backoff and blocked delivery work remain queued.");
    }
    Ok(())
}
fn print_queue(directory: &std::path::Path) -> Result<(), AppError> {
    let c = sqlite::reader(directory)?;
    let state: (bool, bool, Option<String>, String) = c
        .query_row(
            "SELECT generation_paused,clock_blocked,pause_reason,breakers_json FROM service_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(StoreError::from)?;
    println!(
        "Generation paused: {}; clock blocked: {}; reason: {}; services: {}",
        state.0,
        state.1,
        state.2.unwrap_or_else(|| "none".into()),
        state.3
    );
    // Bounded read: queue is an operator view, not a full export.
    let mut s=c.prepare("SELECT id,format,lane,stage,not_before,expires_at,terminal_reason FROM jobs ORDER BY id DESC LIMIT 1000").map_err(StoreError::from)?;
    let rows = s
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })
        .map_err(StoreError::from)?;
    for row in rows {
        let (id, format, lane, stage, due, expires, reason) = row.map_err(StoreError::from)?;
        println!(
            "Job {id}: {format}/{lane} {stage}; due {due}; expires {expires}; {}",
            reason.unwrap_or_default()
        );
    }
    {
        let mut s = c
            .prepare("SELECT id,current_revision,lifecycle FROM drafts WHERE lifecycle IN ('awaiting_delivery','awaiting_review','ready') ORDER BY id DESC LIMIT 1000")
            .map_err(StoreError::from)?;
        let drafts = s
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<u32>>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(StoreError::from)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)?;
        for (draft, revision, lifecycle) in drafts {
            println!("Draft {draft}: {lifecycle}");
            if let Some(revision) = revision {
                if let Some(line) = persona_summary(&c, draft, revision)? {
                    println!("  {line}");
                }
            }
        }
    }
    let pending: i64 = c
        .query_row(
            "SELECT count(*) FROM command_inbox WHERE status='pending'",
            [],
            |r| r.get(0),
        )
        .map_err(StoreError::from)?;
    let deliveries: i64 = c
        .query_row(
            "SELECT count(*) FROM outbox_deliveries WHERE state!='delivered'",
            [],
            |r| r.get(0),
        )
        .map_err(StoreError::from)?;
    println!("Pending commands: {pending}; unresolved delivery packages: {deliveries}.");
    Ok(())
}
fn print_metrics(directory: &std::path::Path) -> Result<(), AppError> {
    let c = sqlite::reader(directory)?;
    let mut s = c
        .prepare("SELECT name,labels,value FROM metric_totals ORDER BY name,labels")
        .map_err(StoreError::from)?;
    for row in s
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(StoreError::from)?
    {
        let (name, labels, value) = row.map_err(StoreError::from)?;
        if labels.is_empty() {
            println!("{name} {value}");
        } else {
            println!("{name}{{{labels}}} {value}");
        }
    }
    for (name,query) in [("x_alpha_pending_jobs","SELECT count(*) FROM jobs WHERE stage IN('queued','retry_wait','evidence_ready','candidate_saved','repair_queued')"),("x_alpha_blocked_jobs","SELECT count(*) FROM jobs WHERE stage='blocked'"),("x_alpha_undecided_drafts","SELECT count(*) FROM drafts WHERE lifecycle IN('awaiting_delivery','awaiting_review','ready','delivery_uncertain')"),("x_alpha_uncertain_parts","SELECT count(*) FROM outbox_parts WHERE state='uncertain'"),("x_alpha_pending_commands","SELECT count(*) FROM command_inbox WHERE status='pending'")] {let value:i64=c.query_row(query,[],|r|r.get(0)).map_err(StoreError::from)?;println!("{name} {value}");}
    Ok(())
}

fn initialize(paths: &ProjectPaths) -> Result<(), AppError> {
    if !paths.settings.exists() {
        fs::create_dir_all(paths.settings.parent().ok_or_else(|| {
            AppError::new(
                ErrorCode::ConfigInvalid,
                "Settings need a parent directory.",
            )
        })?)
        .map_err(|_| AppError::new(ErrorCode::IoFailed, "Cannot create the settings directory."))?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&paths.settings).map_err(|_| {
            AppError::new(
                ErrorCode::IoFailed,
                "Cannot create settings without replacing an existing file.",
            )
        })?;
        // Creation mode is umask-masked; stamp exactly 0600 (mirroring
        // private_file) so init under any umask produces settings the
        // loader's private-file check accepts.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&paths.settings, fs::Permissions::from_mode(0o600)).map_err(
                |_| AppError::new(ErrorCode::IoFailed, "Cannot stamp settings permissions."),
            )?;
        }
        file.write_all(DEFAULT_SETTINGS.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| AppError::new(ErrorCode::IoFailed, "Cannot persist settings."))?;
    }
    let settings = Settings::load(&paths.settings)?;
    let now = chrono::Utc::now().timestamp_millis();
    let mut store = Store::open(&paths.resolve(&settings.storage.directory), now)?;
    store.initialize_schedules(&settings, now)?;
    println!("Initialized non-secret settings, private state, verified SQLite schema, and default schedules.");
    tracing::info!(
        event = "storage_initialized",
        binary_version = env!("CARGO_PKG_VERSION"),
        config_version = settings.schema_version
    );
    Ok(())
}

fn doctor(paths: &ProjectPaths) -> Result<(), AppError> {
    let settings = Settings::load(&paths.settings)?;
    let provider_display = match settings.provider.name {
        crate::config::ProviderName::Coarena => "Coarena",
        crate::config::ProviderName::Inferway => "Inferway",
    };
    println!(
        "Settings: valid (schema 1, {provider_display} {}, fixed WIB).",
        settings.provider.model
    );
    let secrets = Secrets::load_for(settings.provider.name, &paths.dotenv);
    match &secrets {
        Ok(_) => println!("Integration credentials: configured; values redacted."),
        Err(error) => println!("Integration credentials: {}.", error.code),
    }
    match sqlite::inspect(&paths.resolve(&settings.storage.directory)) {
        Ok(()) => println!("Storage: domain schema, migration checksums, and integrity valid."),
        Err(error) => println!(
            "Storage: {} (run init or inspect local permissions).",
            error.code
        ),
    }
    let telegram = crate::config::TelegramSecrets::load(&paths.dotenv);
    let presence =
        crate::config::TelegramSecrets::presence(&paths.dotenv).unwrap_or((false, false));
    println!("Telegram token present: {}; chat ID present: {}; authorized user configured: {}. Values redacted.",presence.0,presence.1,settings.telegram.authorized_user_id.is_some());
    let mut telegram_ready = false;
    let mut provider_ready = false;
    if let Ok(c) = sqlite::reader(&paths.resolve(&settings.storage.directory)) {
        let state = crate::telegram::deliver::state(&c)?;
        let matching = telegram.as_ref().is_ok_and(|secrets| {
            state
                .identity
                .as_ref()
                .is_some_and(|identity| identity.destination == secrets.fingerprint())
                && settings.telegram.authorized_user_id == Some(secrets.chat)
        });
        telegram_ready = matching
            && !state.setup_blocked
            && !state.poll_blocked
            && !state.send_blocked
            && (state.last_poll.as_deref() == Some("success")
                || state.last_send.as_deref() == Some("confirmed"));
        println!("Telegram private recipient setup: {}; live reachability: {}; last getUpdates result: {}; last send result: {}.",if matching{"verified"}else{"unverified"},if telegram_ready{"verified by a stored successful poll/send"}else{"unverified or blocked"},state.last_poll.as_deref().unwrap_or("unverified"),state.last_send.as_deref().unwrap_or("unverified"));
        let raw: String = c
            .query_row("SELECT metadata_json FROM service_state", [], |r| r.get(0))
            .map_err(StoreError::from)?;
        let value: serde_json::Value = serde_json::from_str(&raw).map_err(StoreError::from)?;
        provider_ready =
            serde_json::from_value::<super::controller::Metadata>(value["metadata"].clone())
                .is_ok_and(|metadata| metadata.ready(chrono::Utc::now().timestamp_millis()));
        if settings.provider.name == crate::config::ProviderName::Inferway {
            // Inferway has no metadata endpoint that can prove free status;
            // report the local budget state and the assumption plainly.
            let day_wib =
                crate::clock::wib_day(chrono::Utc::now().timestamp_millis()).unwrap_or_default();
            use rusqlite::OptionalExtension;
            let counted: Option<i64> = c
                .query_row(
                    "SELECT tokens FROM provider_token_usage WHERE day_wib=?1 AND provider='inferway'",
                    [&day_wib],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten();
            println!(
                "Inferway local token budget: {} counted today (WIB) of {} cap. The free allowance is console-observed, not API-provable; the local cap bounds worst-case exposure, and a provider-side project budget in the Inferway console is the enforceable backstop.",
                counted.unwrap_or(0),
                settings.provider.daily_token_cap()
            );
        }
    }
    if provider_ready && settings.provider.name == crate::config::ProviderName::Inferway {
        println!("Provider: stored model check passed and the local daily token budget has headroom. Free quota itself is not provider-verified.");
    } else if provider_ready {
        println!("Provider: stored fresh model/free eligibility and quota checks passed.");
    } else {
        println!("Provider: live model/free eligibility and quota unverified. Generation: paused until live provider prerequisites pass.");
    }
    println!("Stored drafts are available through queue, show, and export.");
    println!("Free allowance is account-dependent. Generation requires confirmed free eligibility without a funded credit balance; the client has no free-only charge guarantee for a paid account.");
    if telegram_ready && provider_ready && secrets.is_ok() {
        return Ok(());
    }
    Err(AppError::new(
        ErrorCode::NotReady,
        "Diagnostics found integration prerequisites that remain blocked or unverified.",
    ))
}

fn expected_revision(
    directory: &std::path::Path,
    draft: i64,
    revision: Option<u32>,
) -> Result<u32, AppError> {
    if let Some(revision) = revision {
        if revision == 0 || revision > 2147483647 {
            return Err(StoreError::Input.into());
        }
        return Ok(revision);
    }
    use rusqlite::OptionalExtension;
    sqlite::reader(directory)?
        .query_row(
            "SELECT current_revision FROM drafts WHERE id=?1",
            [draft],
            |r| r.get(0),
        )
        .optional()
        .map_err(StoreError::from)?
        .ok_or(StoreError::Input)
        .map_err(Into::into)
}
fn review_command(
    directory: &std::path::Path,
    draft: i64,
    revision: Option<u32>,
    action: crate::telegram::review::Action,
) -> Result<StoredCommand, AppError> {
    if draft <= 0
        || matches!(&action,crate::telegram::review::Action::Edit{text} if text.is_empty()||text.len()>65536)
        || matches!(&action,crate::telegram::review::Action::Reject{reason} if reason.trim().is_empty()||reason.len()>2048)
    {
        return Err(StoreError::Input.into());
    }
    let revision = expected_revision(directory, draft, revision)?;
    let namespace = sqlite::reader(directory)?
        .query_row("SELECT review_namespace FROM service_state", [], |r| {
            r.get(0)
        })
        .map_err(StoreError::from)?;
    Ok(StoredCommand::Review {
        namespace,
        draft,
        revision,
        action,
    })
}

/// Write `bytes` to `target` atomically: temp file in the same
/// directory, fsync, rename. A failure leaves the previous file intact.
fn atomic_write(target: &std::path::Path, bytes: &[u8]) -> Result<(), AppError> {
    let parent = target.parent().ok_or_else(|| {
        AppError::new(
            ErrorCode::ConfigInvalid,
            "The target path needs a parent directory.",
        )
    })?;
    fs::create_dir_all(parent)
        .map_err(|_| AppError::new(ErrorCode::IoFailed, "Cannot create the target directory."))?;
    let temp = parent.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        sqlite::random_hex(8)?
    ));
    let write = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, target)
    })();
    if write.is_err() {
        let _ = fs::remove_file(&temp);
        return Err(AppError::new(
            ErrorCode::IoFailed,
            "Cannot write the target file atomically.",
        ));
    }
    Ok(())
}

/// `research show <cycle-id>`: radar, briefs, and rejections from audit.
fn print_cycle(directory: &std::path::Path, cycle_id: &str) -> Result<(), AppError> {
    let c = sqlite::reader(directory)?;
    // Filter to this cycle in SQL and bound the read: one completed
    // event plus at most briefs_max brief events.
    let mut statement = c
        .prepare(
            "SELECT event_type,details FROM audit_events \
             WHERE event_type IN ('research.cycle_completed','research.brief_emitted') \
               AND json_extract(details,'$.data.cycle_id')=?1 \
             ORDER BY id LIMIT 100",
        )
        .map_err(StoreError::from)?;
    let rows = statement
        .query_map([cycle_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(StoreError::from)?;
    let mut summary = None;
    let mut briefs = Vec::new();
    for row in rows {
        let (kind, details) = row.map_err(StoreError::from)?;
        let value: serde_json::Value = serde_json::from_str(&details).map_err(StoreError::from)?;
        let data = &value["data"];
        if data["cycle_id"].as_str() != Some(cycle_id) {
            continue;
        }
        if kind == "research.cycle_completed" {
            summary = Some(data.clone());
        } else {
            briefs.push(data["brief"].clone());
        }
    }
    let Some(summary) = summary else {
        eprintln!("research show: no completed cycle with id {cycle_id}");
        return Err(AppError::new(
            ErrorCode::ConfigInvalid,
            "Unknown cycle id; cycles are named cycle-<milliseconds>.",
        ));
    };
    println!(
        "Cycle {cycle_id}: status {}; candidates collected {}; briefs emitted {}.",
        summary["status"].as_str().unwrap_or("?"),
        summary["candidates_collected"],
        briefs.len()
    );
    if let Some(market_error) = summary["market_error"].as_str() {
        println!("Market fetch degraded: {market_error}");
    }
    println!("Radar:");
    if let Some(radar) = summary["radar"].as_array() {
        if radar.is_empty() {
            println!("  (empty)");
        }
        for entry in radar {
            println!(
                "  - {} — angle: {}",
                entry["topic"].as_str().unwrap_or("?"),
                entry["zyel_angle"].as_str().unwrap_or("?")
            );
        }
    }
    println!("Briefs:");
    for brief in &briefs {
        println!(
            "  - [{}] {} ({}, {}) deadline {}",
            brief["brief_id"].as_str().unwrap_or("?"),
            brief["topic"].as_str().unwrap_or("?"),
            brief["source_kind"].as_str().unwrap_or("?"),
            brief["source_name"].as_str().unwrap_or("?"),
            brief["freshness_deadline"].as_str().unwrap_or("?")
        );
    }
    println!("Rejections:");
    if let Some(rejections) = summary["rejections"].as_array() {
        if rejections.is_empty() {
            println!("  (none)");
        }
        for rejection in rejections {
            println!(
                "  - {}: {} ({})",
                rejection["title"].as_str().unwrap_or("?"),
                rejection["reason_code"].as_str().unwrap_or("?"),
                rejection["detail"].as_str().unwrap_or("")
            );
        }
    }
    if let Some(errors) = summary["source_errors"].as_array() {
        for error in errors {
            println!(
                "Source error {}: {}",
                error["source"].as_str().unwrap_or("?"),
                error["message"].as_str().unwrap_or("")
            );
        }
    }
    Ok(())
}

/// One-line PersonaPlan summary for queue/show: topic, category, scores,
/// alternates, warning count. `None` for legacy drafts.
fn persona_summary(
    c: &rusqlite::Connection,
    draft: i64,
    revision: u32,
) -> Result<Option<String>, AppError> {
    let Some(persona) = super::two_engines::persona_revision(c, draft, revision)? else {
        return Ok(None);
    };
    let warnings: Option<String> = {
        use rusqlite::OptionalExtension;
        c.query_row(
            "SELECT report_json FROM validation_reports WHERE draft_id=?1 AND revision=?2 ORDER BY id DESC LIMIT 1",
            rusqlite::params![draft, revision],
            |row| row.get(0),
        )
        .optional()
        .map_err(StoreError::from)?
    };
    let warning_count = warnings
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|value| value["warnings"].as_array().map(Vec::len))
        .unwrap_or(0);
    let alternates = persona.plan.as_ref().map_or_else(String::new, |plan| {
        plan.candidates
            .iter()
            .map(|candidate| candidate.candidate_id.as_str())
            .filter(|id| *id != persona.candidate.candidate_id)
            .collect::<Vec<_>>()
            .join(", ")
    });
    Ok(Some(format!(
        "Persona: topic {:?} ({}); category {}; candidate {}; scores r{} o{} p{} e{} c{}; alternates [{}]; warnings {}",
        persona.brief.topic,
        persona.brief.source_name,
        persona.candidate.category.letter(),
        persona.candidate.candidate_id,
        persona.candidate.scores.relevance,
        persona.candidate.scores.originality,
        persona.candidate.scores.personality,
        persona.candidate.scores.entertainment,
        persona.candidate.scores.context,
        alternates,
        warning_count
    )))
}
