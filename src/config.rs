use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fmt, fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::domain::errors::{AppError, ErrorCode};

pub const SETTINGS_VERSION: u32 = 1;
pub const DEFAULT_SETTINGS: &str = include_str!("../config/settings.json");
const SETTINGS_MAX_BYTES: usize = 64 * 1024;
pub const SECRET_NAMES: [&str; 4] = [
    "COARENA_API_KEY",
    "INFERWAY_API_KEY",
    "TELEGRAM_BOT_TOKEN",
    "TELEGRAM_CHAT_ID",
];
/// Local daily token budget default for providers without a metadata proof:
/// 5% of Inferway's console-observed 2,000,000-token free daily allowance.
pub const DEFAULT_DAILY_TOKEN_CAP: u64 = 100_000;
/// Adapter output ceiling default. The Inferway model is a reasoning model:
/// 700 max_tokens produced an empty (length) finish in live testing, while
/// 4000 completed with headroom.
pub const DEFAULT_PROVIDER_MAX_OUTPUT_TOKENS: u32 = 4000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub schema_version: u32,
    pub provider: ProviderSettings,
    pub market: MarketSettings,
    pub timezone: TimezoneSettings,
    pub schedule: ScheduleSettings,
    pub generation: GenerationSettings,
    pub http: HttpSettings,
    pub opportunities: OpportunitySettings,
    pub storage: StorageSettings,
    #[serde(default)]
    pub telegram: TelegramSettings,
    /// Two-engines Research settings. Absent in older settings files; every
    /// field defaults, so a pre-two-engines file still parses.
    #[serde(default)]
    pub research: ResearchSettings,
    /// Two-engines Persona settings. Absent in older settings files.
    #[serde(default)]
    pub persona: PersonaSettings,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramSettings {
    pub authorized_user_id: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderName {
    Coarena,
    Inferway,
}
impl ProviderName {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Coarena => "coarena",
            Self::Inferway => "inferway",
        }
    }
    /// Environment variable carrying this provider's API key.
    pub fn key_env(&self) -> &'static str {
        match self {
            Self::Coarena => "COARENA_API_KEY",
            Self::Inferway => "INFERWAY_API_KEY",
        }
    }
    /// The one model this provider may serve. Substitution is a failure.
    pub fn pinned_model(&self) -> &'static str {
        match self {
            Self::Coarena => "gpt-6-luna",
            Self::Inferway => "qwen/qwen4-35b-a3b-uncensored",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderSettings {
    pub name: ProviderName,
    pub model: String,
    pub metadata_cache_seconds: u64,
    /// Local daily token budget (providers without a metadata proof).
    /// Absent in older settings files; the default applies.
    #[serde(default)]
    pub daily_token_cap: Option<u64>,
    /// Adapter output-token ceiling. Absent in older settings files.
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
}
impl ProviderSettings {
    pub fn daily_token_cap(&self) -> u64 {
        self.daily_token_cap.unwrap_or(DEFAULT_DAILY_TOKEN_CAP)
    }
    pub fn max_output_tokens(&self) -> u32 {
        self.max_output_tokens
            .unwrap_or(DEFAULT_PROVIDER_MAX_OUTPUT_TOKENS)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketSettings {
    pub symbols: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimezoneSettings {
    pub offset_minutes: i32,
    pub label: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeeklySlot {
    pub weekday: Weekday,
    pub time: TimeOfDay,
}
fn default_research_cycle() -> Vec<TimeOfDay> {
    vec![TimeOfDay { hour: 9, minute: 0 }]
}

#[derive(Debug, Clone, Serialize)]
pub struct ScheduleSettings {
    /// Daily research-cycle slots (WIB). When absent in an older settings
    /// file, the operator's legacy `market_short` times carry over as the
    /// cycle times instead of being silently dropped for a default 09:00;
    /// with neither present, 09:00 applies. The weekly article slot is
    /// retired (parked) and never converts to a daily cycle.
    pub research_cycle: Vec<TimeOfDay>,
    /// Retired legacy slots: optional, parsed for backward compatibility,
    /// ignored for seeding whenever `research_cycle` is present.
    pub market_short: Vec<TimeOfDay>,
    pub market_article: Option<WeeklySlot>,
}
impl<'de> Deserialize<'de> for ScheduleSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            #[serde(default)]
            research_cycle: Option<Vec<TimeOfDay>>,
            #[serde(default)]
            market_short: Vec<TimeOfDay>,
            #[serde(default)]
            market_article: Option<WeeklySlot>,
        }
        let raw = Raw::deserialize(deserializer)?;
        let research_cycle = match raw.research_cycle {
            Some(cycle) => cycle,
            None if !raw.market_short.is_empty() => raw.market_short.clone(),
            None => default_research_cycle(),
        };
        Ok(Self {
            research_cycle,
            market_short: raw.market_short,
            market_article: raw.market_article,
        })
    }
}

fn default_trend_freshness() -> i64 {
    48
}
fn default_news_freshness() -> i64 {
    72
}
fn default_observation_freshness() -> i64 {
    168
}
fn default_briefs_min() -> usize {
    3
}
fn default_briefs_max() -> usize {
    6
}
fn default_saturation_days() -> i64 {
    14
}
fn default_reddit_subs() -> Vec<String> {
    ["technology", "LocalLLaMA", "CryptoCurrency", "artificial"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}
fn default_news_feeds() -> Vec<String> {
    vec![
        "https://feeds.arstechnica.com/arstechnica/technology-lab".into(),
        "https://www.coindesk.com/arc/outboundfeeds/rss/".into(),
        "https://techcrunch.com/feed/".into(),
    ]
}
fn default_trends_file() -> PathBuf {
    PathBuf::from("inputs/trends.json")
}
fn default_observations_file() -> PathBuf {
    PathBuf::from("inputs/observations.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FreshnessSettings {
    #[serde(default = "default_trend_freshness")]
    pub trend: i64,
    #[serde(default = "default_news_freshness")]
    pub news: i64,
    #[serde(default = "default_observation_freshness")]
    pub observation: i64,
}
impl Default for FreshnessSettings {
    fn default() -> Self {
        Self {
            trend: default_trend_freshness(),
            news: default_news_freshness(),
            observation: default_observation_freshness(),
        }
    }
}

/// Research Engine settings (design Appendix B). Every field defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResearchSettings {
    #[serde(default)]
    pub freshness_hours: FreshnessSettings,
    #[serde(default = "default_briefs_min")]
    pub briefs_min: usize,
    #[serde(default = "default_briefs_max")]
    pub briefs_max: usize,
    #[serde(default = "default_saturation_days")]
    pub saturation_days: i64,
    #[serde(default = "default_reddit_subs")]
    pub reddit_subs: Vec<String>,
    #[serde(default = "default_news_feeds")]
    pub news_feeds: Vec<String>,
    #[serde(default = "default_trends_file")]
    pub trends_file: PathBuf,
    #[serde(default = "default_observations_file")]
    pub observations_file: PathBuf,
}
impl Default for ResearchSettings {
    fn default() -> Self {
        Self {
            freshness_hours: FreshnessSettings::default(),
            briefs_min: default_briefs_min(),
            briefs_max: default_briefs_max(),
            saturation_days: default_saturation_days(),
            reddit_subs: default_reddit_subs(),
            news_feeds: default_news_feeds(),
            trends_file: default_trends_file(),
            observations_file: default_observations_file(),
        }
    }
}

fn default_candidates_min() -> usize {
    5
}
fn default_candidates_max() -> usize {
    8
}
fn default_context_gate() -> i32 {
    7
}
fn default_similarity_threshold() -> f64 {
    0.80
}
fn default_memory_posts() -> usize {
    30
}
fn default_true() -> bool {
    true
}

/// Persona Engine settings (design Appendix B). Every field defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonaSettings {
    #[serde(default = "default_candidates_min")]
    pub candidates_min: usize,
    #[serde(default = "default_candidates_max")]
    pub candidates_max: usize,
    #[serde(default = "default_context_gate")]
    pub context_gate: i32,
    #[serde(default = "default_similarity_threshold")]
    pub similarity_threshold: f64,
    #[serde(default = "default_memory_posts")]
    pub memory_posts: usize,
    #[serde(default = "default_true")]
    pub memory_enabled: bool,
}
impl Default for PersonaSettings {
    fn default() -> Self {
        Self {
            candidates_min: default_candidates_min(),
            candidates_max: default_candidates_max(),
            context_gate: default_context_gate(),
            similarity_threshold: default_similarity_threshold(),
            memory_posts: default_memory_posts(),
            memory_enabled: true,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerationSettings {
    pub model_spacing_seconds: u64,
    pub daily_attempt_cap: u32,
    pub short_output_tokens: u32,
    pub article_output_tokens: u32,
    pub input_max_bytes: usize,
    pub undecided_draft_cap: u32,
    pub unstarted_job_cap: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpSettings {
    pub connect_timeout_seconds: u64,
    pub metadata_timeout_seconds: u64,
    pub completion_timeout_seconds: u64,
    pub market_timeout_seconds: u64,
    pub telegram_send_timeout_seconds: u64,
    pub telegram_setup_timeout_seconds: u64,
    pub telegram_poll_timeout_seconds: u64,
    pub market_max_bytes: usize,
    pub completion_max_bytes: usize,
    pub telegram_updates_max_bytes: usize,
    pub model_content_max_bytes: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpportunitySettings {
    pub file: PathBuf,
    pub max_bytes: usize,
    pub max_entries: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageSettings {
    pub directory: PathBuf,
    pub soft_max_bytes: u64,
    pub pause_percent: u8,
}

fn invalid(message: &'static str) -> AppError {
    AppError::new(ErrorCode::ConfigInvalid, message)
}

impl Settings {
    pub fn parse(bytes: &[u8]) -> Result<Self, AppError> {
        if bytes.len() > SETTINGS_MAX_BYTES {
            return Err(invalid("Settings exceed 64 KiB."));
        }
        let settings: Self = serde_json::from_slice(bytes).map_err(|_| invalid("Settings must be versioned UTF-8 JSON with known, unique fields and correct types."))?;
        settings.validate()?;
        Ok(settings)
    }

    pub fn load(path: &Path) -> Result<Self, AppError> {
        use std::io::Read;
        let file =
            fs::File::open(path).map_err(|_| invalid("Cannot open the explicit settings file."))?;
        let mut bytes = Vec::new();
        file.take((SETTINGS_MAX_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid("Cannot read settings."))?;
        Self::parse(&bytes)
    }

    pub fn validate(&self) -> Result<(), AppError> {
        if self.telegram.authorized_user_id.is_some_and(|id| id <= 0) {
            return Err(invalid(
                "Telegram authorized_user_id must be a positive signed 64-bit integer.",
            ));
        }
        if self.schema_version != SETTINGS_VERSION {
            return Err(invalid("Unsupported settings schema_version."));
        }
        if self.provider.model != self.provider.name.pinned_model()
            || self.provider.metadata_cache_seconds != 900
        {
            return Err(invalid(
                "Use the provider's pinned model and a 900-second metadata cache.",
            ));
        }
        if self
            .provider
            .daily_token_cap
            .is_some_and(|cap| !(1_000..=2_000_000).contains(&cap))
            || self
                .provider
                .max_output_tokens
                .is_some_and(|cap| !(1_024..=32_768).contains(&cap))
        {
            return Err(invalid(
                "Provider daily token cap or output ceiling is out of range.",
            ));
        }
        let symbols = &self.market.symbols;
        if symbols.is_empty()
            || symbols.len() > 10
            || symbols.iter().collect::<HashSet<_>>().len() != symbols.len()
            || symbols.iter().any(|s| {
                !(5..=24).contains(&s.len())
                    || !s.ends_with("USDT")
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            })
        {
            return Err(invalid(
                "Configure 1 to 10 distinct uppercase USDT market symbols.",
            ));
        }
        if self.timezone.offset_minutes != 420 || self.timezone.label != "WIB" {
            return Err(invalid("V1 requires fixed UTC+07:00 labeled WIB."));
        }
        let cycle = &self.schedule.research_cycle;
        let legacy = &self.schedule.market_short;
        let valid_times = |slots: &[TimeOfDay]| {
            slots.len() <= 24
                && slots.iter().collect::<HashSet<_>>().len() == slots.len()
                && slots.iter().all(|t| t.hour <= 23 && t.minute <= 59)
        };
        if cycle.is_empty()
            || !valid_times(cycle)
            || !valid_times(legacy)
            || self
                .schedule
                .market_article
                .as_ref()
                .is_some_and(|slot| slot.time.hour > 23 || slot.time.minute > 59)
        {
            return Err(invalid(
                "Schedule times must be distinct valid hours/minutes.",
            ));
        }
        let r = &self.research;
        if !(1..=720).contains(&r.freshness_hours.trend)
            || !(1..=720).contains(&r.freshness_hours.news)
            || !(1..=720).contains(&r.freshness_hours.observation)
            || !(1..=12).contains(&r.briefs_min)
            || !(1..=12).contains(&r.briefs_max)
            || r.briefs_min > r.briefs_max
            || !(1..=90).contains(&r.saturation_days)
            || r.reddit_subs.len() > 20
            || r.reddit_subs.iter().any(|sub| {
                sub.is_empty()
                    || sub.len() > 50
                    || !sub.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
            || r.reddit_subs.iter().collect::<HashSet<_>>().len() != r.reddit_subs.len()
            || r.news_feeds.len() > 20
            || r.news_feeds.iter().any(|feed| {
                feed.len() > 512
                    || !feed.starts_with("https://")
                    || feed
                        .bytes()
                        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
            })
            || r.news_feeds.iter().collect::<HashSet<_>>().len() != r.news_feeds.len()
            || r.trends_file.as_os_str().is_empty()
            || r.trends_file.as_os_str().as_encoded_bytes().contains(&0)
            || r.observations_file.as_os_str().is_empty()
            || r.observations_file
                .as_os_str()
                .as_encoded_bytes()
                .contains(&0)
        {
            return Err(invalid("Research settings are out of range."));
        }
        let p = &self.persona;
        // Human-attested cap: the gate was attested at 7; a higher gate
        // would silently starve Persona and was never attested, so it
        // is rejected outright rather than clamped.
        if p.context_gate > 7 {
            return Err(invalid(
                "Persona context_gate must not exceed 7 (human-attested cap).",
            ));
        }
        if !(5..=8).contains(&p.candidates_min)
            || !(5..=8).contains(&p.candidates_max)
            || p.candidates_min > p.candidates_max
            || !(1..=7).contains(&p.context_gate)
            || !p.similarity_threshold.is_finite()
            || !(0.0..=1.0).contains(&p.similarity_threshold)
            || p.memory_posts > 200
        {
            return Err(invalid("Persona settings are out of range."));
        }
        let g = &self.generation;
        if !(6..=3600).contains(&g.model_spacing_seconds)
            || !(1..=8).contains(&g.daily_attempt_cap)
            || !(1..=65536).contains(&g.short_output_tokens)
            || !(1..=65536).contains(&g.article_output_tokens)
            || !(1..=24576).contains(&g.input_max_bytes)
            || !(1..=20).contains(&g.undecided_draft_cap)
            || !(1..=100).contains(&g.unstarted_job_cap)
        {
            return Err(invalid(
                "Generation bounds or token allowances are out of range.",
            ));
        }
        let h = &self.http;
        if !(1..=5).contains(&h.connect_timeout_seconds)
            || [
                (h.metadata_timeout_seconds, 15),
                (h.completion_timeout_seconds, 180),
                (h.market_timeout_seconds, 15),
                (h.telegram_send_timeout_seconds, 10),
                (h.telegram_setup_timeout_seconds, 15),
                (h.telegram_poll_timeout_seconds, 60),
            ]
            .iter()
            .any(|(t, max)| *t < h.connect_timeout_seconds || *t > *max)
            || !(1..=1048576).contains(&h.market_max_bytes)
            || !(1..=2097152).contains(&h.completion_max_bytes)
            || !(1..=2097152).contains(&h.telegram_updates_max_bytes)
            || !(1..=65536).contains(&h.model_content_max_bytes)
            || h.model_content_max_bytes > h.completion_max_bytes
        {
            return Err(invalid(
                "HTTP timeouts or response bounds are out of range.",
            ));
        }
        let o = &self.opportunities;
        if o.file.as_os_str().is_empty()
            || !(1..=131072).contains(&o.max_bytes)
            || !(1..=100).contains(&o.max_entries)
        {
            return Err(invalid("Opportunity file bounds are out of range."));
        }
        let s = &self.storage;
        if s.directory.as_os_str().as_encoded_bytes().contains(&0) {
            return Err(invalid("Storage directory must not contain a NUL byte."));
        }
        if s.directory.as_os_str().is_empty()
            || !(1048576..=1073741824).contains(&s.soft_max_bytes)
            || !(1..=80).contains(&s.pause_percent)
        {
            return Err(invalid("Storage settings are out of range."));
        }
        Ok(())
    }

    /// Map operator settings onto the Research Engine's config. Saturation
    /// similarity stays at the Phase A default (0.80); it is not an
    /// operator setting in v1.
    pub fn research_config(&self) -> crate::research::ResearchConfig {
        crate::research::ResearchConfig {
            trend_freshness_hours: self.research.freshness_hours.trend,
            news_freshness_hours: self.research.freshness_hours.news,
            observation_freshness_hours: self.research.freshness_hours.observation,
            briefs_min: self.research.briefs_min,
            briefs_max: self.research.briefs_max,
            saturation_days: self.research.saturation_days,
            reddit_subs: self.research.reddit_subs.clone(),
            news_feeds: self.research.news_feeds.clone(),
            trends_path: self.research.trends_file.clone(),
            observations_path: self.research.observations_file.clone(),
            ..Default::default()
        }
    }
}

const DOTENV_MAX_BYTES: usize = 64 * 1024;

/// Read the explicit environment file under secret-file discipline (S1):
/// a symlink, a non-regular file, group/other-accessible permissions, or
/// a different owner are refused; the read is bounded. A missing file is
/// `Ok(None)` (environment-only configuration stays valid). Values are
/// never echoed in errors.
fn read_dotenv(path: &Path) -> Result<Option<Vec<(String, String)>>, AppError> {
    use std::io::Read;
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(invalid("Cannot read the explicit environment file.")),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(invalid(
            "Environment file must be a regular file, not a symlink.",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 {
            return Err(invalid(
                "Environment file must not be group- or world-accessible (chmod 600).",
            ));
        }
        if let Some(uid) = effective_uid() {
            if metadata.uid() != uid {
                return Err(invalid(
                    "Environment file must be owned by the running user.",
                ));
            }
        }
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0o400000); // O_NOFOLLOW: no symlink swap after the check
    }
    let file = options
        .open(path)
        .map_err(|_| invalid("Cannot read the explicit environment file."))?;
    // Re-check the opened file itself, closing the check-then-open race.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file
            .metadata()
            .map_err(|_| invalid("Cannot read the explicit environment file."))?;
        if !opened.is_file()
            || opened.mode() & 0o077 != 0
            || effective_uid().is_some_and(|uid| opened.uid() != uid)
        {
            return Err(invalid(
                "Environment file must be a private regular file owned by the running user.",
            ));
        }
    }
    let mut bytes = Vec::new();
    file.take((DOTENV_MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("Cannot read the explicit environment file."))?;
    if bytes.len() > DOTENV_MAX_BYTES {
        return Err(invalid("Environment file exceeds 64 KiB."));
    }
    let mut entries = Vec::new();
    for entry in dotenvy::from_read_iter(std::io::Cursor::new(bytes)) {
        entries.push(entry.map_err(|_| invalid("Invalid environment file syntax."))?);
    }
    Ok(Some(entries))
}

/// Effective uid without a libc dependency, from /proc on Linux.
#[cfg(unix)]
fn effective_uid() -> Option<u32> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("Uid:"))?;
    // Uid: real, effective, saved, fs
    line.split_whitespace().nth(2)?.parse().ok()
}

/// Telegram remains independent of provider credentials. Values are never serialized.
#[derive(Clone)]
pub struct TelegramSecrets {
    pub token: SecretString,
    pub(crate) chat: i64,
}
impl fmt::Debug for TelegramSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TelegramSecrets([REDACTED])")
    }
}
impl TelegramSecrets {
    pub fn load(path: &Path) -> Result<Self, AppError> {
        Self::load_with(path, |name| env::var_os(name))
    }
    pub fn load_with(
        path: &Path,
        lookup: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self, AppError> {
        let [token, chat] = Self::values_with(path, lookup)?;
        let missing = || {
            AppError::new(ErrorCode::NotReady, "Telegram delivery blocked: configure TELEGRAM_BOT_TOKEN and TELEGRAM_CHAT_ID; stored drafts remain processable.")
        };
        let token = SecretString::new(token.ok_or_else(missing)?)?;
        if !token
            .expose()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
        {
            return Err(invalid("Telegram bot token has invalid path characters."));
        }
        let chat = chat
            .ok_or_else(missing)?
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(|| invalid("TELEGRAM_CHAT_ID must be a positive signed 64-bit integer."))?;
        Ok(Self { token, chat })
    }
    pub fn presence(path: &Path) -> Result<(bool, bool), AppError> {
        let [token, chat] = Self::values_with(path, |name| env::var_os(name))?;
        Ok((
            token.is_some_and(|v| !v.trim().is_empty()),
            chat.is_some_and(|v| !v.trim().is_empty()),
        ))
    }
    fn values_with(
        path: &Path,
        lookup: impl Fn(&str) -> Option<OsString>,
    ) -> Result<[Option<String>; 2], AppError> {
        let mut values: [Option<String>; 2] = [None, None];
        let names = ["TELEGRAM_BOT_TOKEN", "TELEGRAM_CHAT_ID"];
        if let Some(entries) = read_dotenv(path)? {
            for (name, value) in entries {
                if let Some(index) = names.iter().position(|n| *n == name) {
                    if values[index].replace(value).is_some() {
                        return Err(invalid(
                            "Duplicate required secret name in environment file.",
                        ));
                    }
                }
            }
        }
        for (index, name) in names.iter().enumerate() {
            if let Some(value) = lookup(name) {
                values[index] = Some(
                    value
                        .into_string()
                        .map_err(|_| invalid("Secret environment values must be UTF-8."))?,
                );
            }
        }
        Ok(values)
    }
    pub fn fingerprint(&self) -> String {
        crate::domain::ids::ordered_hash([self.token.expose().to_owned(), self.chat.to_string()])
    }
}

/// A secret cannot be formatted accidentally. It is never serialized.
#[derive(Clone)]
pub struct SecretString(String);
impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}
impl SecretString {
    pub fn new(value: String) -> Result<Self, AppError> {
        if value.trim().is_empty() || value.chars().any(char::is_control) {
            return Err(AppError::new(
                ErrorCode::SecretInvalid,
                "Secret values must be nonempty and contain no control characters.",
            ));
        }
        Ok(Self(value))
    }
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

/// Content generation can be configured before Telegram delivery is installed.
/// Only the configured provider's key is required.
pub fn load_provider_key(
    dotenv_path: &Path,
    provider: ProviderName,
) -> Result<SecretString, AppError> {
    let name = provider.key_env();
    let mut value = None;
    if let Some(entries) = read_dotenv(dotenv_path)? {
        for (entry_name, entry) in entries {
            if entry_name == name && value.replace(entry).is_some() {
                return Err(invalid(
                    "Duplicate required secret name in environment file.",
                ));
            }
        }
    }
    if let Some(environment) = env::var_os(name) {
        value = Some(environment.into_string().map_err(|_| {
            AppError::new(
                ErrorCode::SecretInvalid,
                "Secret environment values must be UTF-8.",
            )
        })?);
    }
    SecretString::new(value.ok_or_else(|| {
        AppError::new(
            ErrorCode::SecretMissing,
            "Configure the provider API key for content generation.",
        )
    })?)
}

#[derive(Clone)]
pub struct Secrets {
    pub provider_api_key: SecretString,
    pub telegram_bot_token: SecretString,
    telegram_chat_id: i64,
}
impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secrets([REDACTED])")
    }
}
impl Secrets {
    pub fn load_for(provider: ProviderName, dotenv_path: &Path) -> Result<Self, AppError> {
        Self::load_with(provider, dotenv_path, |name| env::var_os(name))
    }

    /// Injected environment lookup avoids mutating global environment in tests.
    /// Only the configured provider's key plus the Telegram pair are required;
    /// the other provider's key may be present or absent.
    pub fn load_with<F>(
        provider: ProviderName,
        dotenv_path: &Path,
        lookup: F,
    ) -> Result<Self, AppError>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let names = [provider.key_env(), "TELEGRAM_BOT_TOKEN", "TELEGRAM_CHAT_ID"];
        let mut values: [Option<String>; 3] = std::array::from_fn(|_| None);
        if let Some(entries) = read_dotenv(dotenv_path)? {
            for (key, value) in entries {
                if let Some(i) = names.iter().position(|name| *name == key) {
                    if values[i].is_some() {
                        return Err(invalid(
                            "Duplicate required secret name in environment file.",
                        ));
                    }
                    values[i] = Some(value);
                }
            }
        }
        for (i, name) in names.iter().enumerate() {
            if let Some(value) = lookup(name) {
                values[i] = Some(value.into_string().map_err(|_| {
                    AppError::new(
                        ErrorCode::SecretInvalid,
                        "Secret environment values must be UTF-8.",
                    )
                })?);
            }
        }
        let [key, token, chat] = values.map(|v| v.ok_or_else(|| AppError::new(ErrorCode::SecretMissing, "Set the provider API key, TELEGRAM_BOT_TOKEN, and TELEGRAM_CHAT_ID through the environment or explicit environment file.")));
        let key = SecretString::new(key?)?;
        let token = SecretString::new(token?)?;
        let chat = SecretString::new(chat?)?;
        let chat_id = chat
            .expose()
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(|| {
                AppError::new(
                    ErrorCode::SecretInvalid,
                    "TELEGRAM_CHAT_ID must be a positive signed 64-bit integer.",
                )
            })?;
        Ok(Self {
            provider_api_key: key,
            telegram_bot_token: token,
            telegram_chat_id: chat_id,
        })
    }

    pub fn destination_fingerprint(&self) -> String {
        crate::observability::fingerprint(&self.telegram_chat_id.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct ProjectPaths {
    pub project: PathBuf,
    pub settings: PathBuf,
    pub dotenv: PathBuf,
}
impl ProjectPaths {
    pub fn new(project: &Path, settings: &Path, dotenv: Option<&Path>) -> Result<Self, AppError> {
        let project = project
            .canonicalize()
            .map_err(|_| invalid("Project directory must exist."))?;
        Ok(Self {
            settings: resolve(&project, settings),
            dotenv: resolve(&project, dotenv.unwrap_or_else(|| Path::new(".env"))),
            project,
        })
    }
    pub fn resolve(&self, path: &Path) -> PathBuf {
        resolve(&self.project, path)
    }
}
fn resolve(project: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        project.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_private(path: &Path, contents: impl AsRef<[u8]>) {
        fs::write(path, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    #[test]
    fn defaults_and_strict_settings() {
        let defaults = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
        assert_eq!(defaults.generation.daily_attempt_cap, 8);
        let value: serde_json::Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
        for (pointer, replacement) in [
            ("/schema_version", serde_json::json!(2)),
            ("/provider/model", serde_json::json!("other")),
            ("/generation/model_spacing_seconds", serde_json::json!(5)),
            ("/generation/daily_attempt_cap", serde_json::json!(9)),
            ("/generation/unstarted_job_cap", serde_json::json!(101)),
            ("/timezone/offset_minutes", serde_json::json!(0)),
            ("/http/completion_timeout_seconds", serde_json::json!(181)),
            ("/opportunities/max_bytes", serde_json::json!(131073)),
            ("/market/symbols", serde_json::json!(["BTCUSDT", "BTCUSDT"])),
        ] {
            let mut invalid = value.clone();
            *invalid.pointer_mut(pointer).unwrap() = replacement;
            assert!(
                Settings::parse(&serde_json::to_vec(&invalid).unwrap()).is_err(),
                "{pointer}"
            );
        }
        let mut unknown = value;
        unknown["http"]["surprise"] = serde_json::json!(true);
        assert!(Settings::parse(&serde_json::to_vec(&unknown).unwrap()).is_err());
        let duplicate = DEFAULT_SETTINGS.replacen(
            "\"schema_version\": 1",
            "\"schema_version\": 1, \"schema_version\": 1",
            1,
        );
        assert!(Settings::parse(duplicate.as_bytes()).is_err());
        assert!(Settings::parse(&[0xff]).is_err());
    }

    #[test]
    fn environment_precedes_file_and_empty_override_is_invalid() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("synthetic.fixture");
        write_private(&file, "COARENA_API_KEY=file-sentinel\nTELEGRAM_BOT_TOKEN=bot-sentinel\nTELEGRAM_CHAT_ID=123\n");
        let secrets = Secrets::load_with(ProviderName::Coarena, &file, |name| {
            (name == "COARENA_API_KEY").then(|| OsString::from("environment-sentinel"))
        })
        .unwrap();
        assert_eq!(secrets.provider_api_key.expose(), "environment-sentinel");
        let error = Secrets::load_with(ProviderName::Coarena, &file, |name| {
            (name == "COARENA_API_KEY").then(OsString::new)
        })
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::SecretInvalid);
        let debug = format!("{secrets:?} {error}");
        for value in [
            "file-sentinel",
            "environment-sentinel",
            "bot-sentinel",
            "123",
        ] {
            assert!(!debug.contains(value));
        }
    }

    #[test]
    fn missing_file_is_allowed_with_complete_environment() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("absent.fixture");
        let load = |chat: &str| {
            Secrets::load_with(ProviderName::Coarena, &file, |name| {
                Some(OsString::from(if name == "TELEGRAM_CHAT_ID" {
                    chat
                } else {
                    "synthetic-sentinel"
                }))
            })
        };
        assert!(load("1").is_ok());
        for bad in ["", " ", "0", "-1", "9223372036854775808", "1.0"] {
            assert!(load(bad).is_err());
        }
        assert_eq!(
            Secrets::load_with(ProviderName::Coarena, &file, |_| None)
                .unwrap_err()
                .code,
            ErrorCode::SecretMissing
        );
    }

    #[test]
    fn relative_paths_use_project_directory() {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProjectPaths::new(
            directory.path(),
            Path::new("config/custom.json"),
            Some(Path::new("absent.fixture")),
        )
        .unwrap();
        assert_eq!(paths.settings, directory.path().join("config/custom.json"));
        assert_eq!(
            paths.resolve(Path::new("state")),
            directory.path().join("state")
        );
    }

    #[test]
    fn resource_schedule_and_type_errors_are_rejected_without_input_echo() {
        let value: serde_json::Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
        for (pointer, replacement) in [
            ("/provider/name", serde_json::json!("provider-sentinel")),
            ("/market/symbols", serde_json::json!([])),
            ("/market/symbols", serde_json::json!(["btcusdt"])),
            ("/market/symbols", serde_json::json!(["BTCUSD"])),
            ("/schedule/research_cycle/0/hour", serde_json::json!(24)),
            ("/persona/context_gate", serde_json::json!(11)),
            ("/persona/candidates_min", serde_json::json!(4)),
            ("/research/briefs_max", serde_json::json!(13)),
            ("/generation/input_max_bytes", serde_json::json!(24577)),
            ("/generation/undecided_draft_cap", serde_json::json!(21)),
            ("/http/model_content_max_bytes", serde_json::json!(65537)),
            ("/http/completion_max_bytes", serde_json::json!(2097153)),
            ("/http/connect_timeout_seconds", serde_json::json!(0)),
            ("/storage/soft_max_bytes", serde_json::json!(1073741825_u64)),
            ("/storage/pause_percent", serde_json::json!(81)),
            ("/opportunities/max_entries", serde_json::json!(101)),
            (
                "/generation/daily_attempt_cap",
                serde_json::json!("type-sentinel"),
            ),
        ] {
            let mut invalid = value.clone();
            *invalid.pointer_mut(pointer).unwrap() = replacement;
            let error = Settings::parse(&serde_json::to_vec(&invalid).unwrap()).unwrap_err();
            assert_eq!(error.code, ErrorCode::ConfigInvalid, "{pointer}");
            assert!(!format!("{error:?} {error}").contains("sentinel"));
        }
        assert!(Settings::parse(&vec![b' '; SETTINGS_MAX_BYTES + 1]).is_err());
        let mut missing = value;
        missing.as_object_mut().unwrap().remove("generation");
        assert!(Settings::parse(&serde_json::to_vec(&missing).unwrap()).is_err());
    }

    #[test]
    fn duplicate_and_malformed_secret_inputs_have_safe_errors() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("synthetic.fixture");
        for input in [
            "COARENA_API_KEY=first-sentinel\nCOARENA_API_KEY=second-sentinel\nTELEGRAM_BOT_TOKEN=bot-sentinel\nTELEGRAM_CHAT_ID=987654321\n",
            "COARENA_API_KEY='unterminated-sentinel\n",
        ] {
            write_private(&file, input);
            let error = Secrets::load_with(ProviderName::Coarena, &file, |_| None).unwrap_err();
            let display = format!("{error:?} {error}");
            assert_eq!(error.code, ErrorCode::ConfigInvalid);
            assert!(!display.contains("sentinel"));
            assert!(!display.contains("987654321"));
        }
        for value in ["", "   ", "line\nbreak", "control\u{0000}value"] {
            assert_eq!(
                SecretString::new(value.to_owned()).unwrap_err().code,
                ErrorCode::SecretInvalid
            );
        }
    }

    #[test]
    fn inferway_selection_pins_model_and_defaults_budget() {
        let mut value: serde_json::Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
        // Older settings files without the budget fields still parse, and
        // the defaults apply.
        let defaults = Settings::parse(DEFAULT_SETTINGS.as_bytes()).unwrap();
        assert_eq!(defaults.provider.name, ProviderName::Coarena);
        assert_eq!(defaults.provider.daily_token_cap(), DEFAULT_DAILY_TOKEN_CAP);
        assert_eq!(
            defaults.provider.max_output_tokens(),
            DEFAULT_PROVIDER_MAX_OUTPUT_TOKENS
        );
        value["provider"]["name"] = serde_json::json!("inferway");
        value["provider"]["model"] = serde_json::json!("qwen/qwen4-35b-a3b-uncensored");
        let settings = Settings::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(settings.provider.name, ProviderName::Inferway);
        assert_eq!(settings.provider.daily_token_cap(), 100_000);
        // Explicit budget fields are honored.
        value["provider"]["daily_token_cap"] = serde_json::json!(50_000);
        value["provider"]["max_output_tokens"] = serde_json::json!(6000);
        let settings = Settings::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(settings.provider.daily_token_cap(), 50_000);
        assert_eq!(settings.provider.max_output_tokens(), 6000);
        // Cross-provider model pins and out-of-range budgets are rejected.
        for (pointer, replacement) in [
            ("/provider/model", serde_json::json!("gpt-6-luna")),
            ("/provider/daily_token_cap", serde_json::json!(999)),
            ("/provider/daily_token_cap", serde_json::json!(2_000_001)),
            ("/provider/max_output_tokens", serde_json::json!(512)),
            ("/provider/max_output_tokens", serde_json::json!(32769)),
        ] {
            let mut invalid = value.clone();
            *invalid.pointer_mut(pointer).unwrap() = replacement;
            assert!(
                Settings::parse(&serde_json::to_vec(&invalid).unwrap()).is_err(),
                "{pointer}"
            );
        }
        // Only the configured provider's key is required.
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("synthetic.fixture");
        write_private(
            &file,
            "INFERWAY_API_KEY=inferway-sentinel\nTELEGRAM_BOT_TOKEN=bot-sentinel\nTELEGRAM_CHAT_ID=123\n",
        );
        let secrets = Secrets::load_with(ProviderName::Inferway, &file, |_| None).unwrap();
        assert_eq!(secrets.provider_api_key.expose(), "inferway-sentinel");
        assert_eq!(
            Secrets::load_with(ProviderName::Coarena, &file, |_| None)
                .unwrap_err()
                .code,
            ErrorCode::SecretMissing
        );
    }

    #[test]
    fn dotenv_permissions_symlink_and_size_are_enforced() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("synthetic.fixture");
        let body = "COARENA_API_KEY=file-sentinel\nTELEGRAM_BOT_TOKEN=bot-sentinel\nTELEGRAM_CHAT_ID=123\n";
        // Group/world-readable secret file: refused even though it parses.
        fs::write(&file, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            let error = Secrets::load_with(ProviderName::Coarena, &file, |_| None).unwrap_err();
            assert_eq!(error.code, ErrorCode::ConfigInvalid);
            assert!(!format!("{error}").contains("sentinel"));
            // 0600 loads; a symlink to that same private file does not.
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(Secrets::load_with(ProviderName::Coarena, &file, |_| None).is_ok());
            let link = directory.path().join("link.fixture");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert_eq!(
                Secrets::load_with(ProviderName::Coarena, &link, |_| None)
                    .unwrap_err()
                    .code,
                ErrorCode::ConfigInvalid
            );
            assert_eq!(
                TelegramSecrets::presence(&link).unwrap_err().code,
                ErrorCode::ConfigInvalid
            );
        }
        // Oversized file: bounded read refuses before parsing.
        write_private(&file, vec![b'#'; DOTENV_MAX_BYTES + 1]);
        assert_eq!(
            Secrets::load_with(ProviderName::Coarena, &file, |_| None)
                .unwrap_err()
                .code,
            ErrorCode::ConfigInvalid
        );
    }

    #[test]
    fn old_settings_legacy_times_carry_over_to_research_cycle() {
        let mut value: serde_json::Value = serde_json::from_str(DEFAULT_SETTINGS).unwrap();
        value["schedule"] = serde_json::json!({
            "market_short": [{"hour": 9, "minute": 0}, {"hour": 17, "minute": 30}],
            "market_article": {"weekday": "saturday", "time": {"hour": 10, "minute": 0}}
        });
        let settings = Settings::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
        let times: Vec<(u8, u8)> = settings
            .schedule
            .research_cycle
            .iter()
            .map(|t| (t.hour, t.minute))
            .collect();
        assert_eq!(times, vec![(9, 0), (17, 30)]);
        // Neither research_cycle nor legacy slots: the 09:00 default.
        value["schedule"] = serde_json::json!({});
        let settings = Settings::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(settings.schedule.research_cycle.len(), 1);
        assert_eq!(settings.schedule.research_cycle[0].hour, 9);
        // Explicit research_cycle wins over legacy times.
        value["schedule"] = serde_json::json!({
            "research_cycle": [{"hour": 6, "minute": 15}],
            "market_short": [{"hour": 17, "minute": 0}]
        });
        let settings = Settings::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(settings.schedule.research_cycle[0].hour, 6);
    }
}
