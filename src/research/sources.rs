//! Source-adapter contract. Each adapter returns candidates or a per-source
//! error; collection degrades per-source: one source failing never kills
//! the cycle and never fabricates a candidate.
pub mod news;
pub mod observations;
pub mod reddit;
pub mod x;

use super::brief::{SourceKind, VerificationMethod};
use crate::{domain::evidence::EvidenceSnapshot, sources::opportunities::Opportunity};
use chrono::{DateTime, Utc};
use std::{io::Read, path::PathBuf, sync::Arc, time::Duration};

/// Research configuration. Defaults match design Appendix B; Phase B wires
/// settings into this struct. No settings file is read here.
#[derive(Debug, Clone, PartialEq)]
pub struct ResearchConfig {
    /// Freshness bound for X trends and Reddit posts, hours.
    pub trend_freshness_hours: i64,
    /// Freshness bound for news articles, hours.
    pub news_freshness_hours: i64,
    /// Freshness bound for everyday observations, hours (7 days).
    pub observation_freshness_hours: i64,
    pub briefs_min: usize,
    pub briefs_max: usize,
    pub saturation_days: i64,
    /// Normalized-title Jaccard at or above which a topic is saturated.
    pub saturation_similarity: f64,
    pub reddit_subs: Vec<String>,
    /// Injectable for loopback tests; production is `https://www.reddit.com`.
    pub reddit_base_url: String,
    pub reddit_limit_per_sub: usize,
    pub news_feeds: Vec<String>,
    pub news_limit_per_feed: usize,
    pub trends_path: PathBuf,
    pub observations_path: PathBuf,
    pub user_agent: String,
}
impl Default for ResearchConfig {
    fn default() -> Self {
        Self {
            trend_freshness_hours: 48,
            news_freshness_hours: 72,
            observation_freshness_hours: 168,
            briefs_min: 3,
            briefs_max: 6,
            saturation_days: 14,
            saturation_similarity: 0.80,
            reddit_subs: ["technology", "LocalLLaMA", "CryptoCurrency", "artificial"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            reddit_base_url: "https://www.reddit.com".into(),
            reddit_limit_per_sub: 10,
            news_feeds: vec![
                "https://feeds.arstechnica.com/arstechnica/technology-lab".into(),
                "https://www.coindesk.com/arc/outboundfeeds/rss/".into(),
                "https://techcrunch.com/feed/".into(),
            ],
            news_limit_per_feed: 10,
            trends_path: PathBuf::from("inputs/trends.json"),
            observations_path: PathBuf::from("inputs/observations.json"),
            // Honest identification (W6): never a spoofed browser UA.
            user_agent: "x-alpha/1.0 (research fetcher)".into(),
        }
    }
}

/// One collected candidate topic, before verification. Adapters fill what
/// the source actually said; verification (not the adapter) decides whether
/// it may become a brief. Fields are public so tests and Phase B adapters
/// can construct candidates directly.
#[derive(Debug, Clone)]
pub struct SourceCandidate {
    pub source_kind: SourceKind,
    pub source_name: String,
    pub title: String,
    pub url: Option<String>,
    /// Date the source itself carries (feed pubDate, Reddit created_utc,
    /// market close, opportunity verified_at).
    pub published_at: Option<DateTime<Utc>>,
    /// Date claimed by whoever supplied the candidate, when that differs
    /// from the source date. A mismatch over one hour is `wrong_date`.
    pub claimed_published_at: Option<DateTime<Utc>>,
    pub observed_at: Option<DateTime<Utc>>,
    pub fetched_at: DateTime<Utc>,
    pub verification_method: VerificationMethod,
    pub attested_by: Option<String>,
    pub what_happened: String,
    pub why_it_matters: String,
    /// Source excerpt (selftext, feed description) used only for the
    /// deterministic fact/speculation split. Never crosses to Persona.
    pub excerpt: String,
    /// Reddit score / comment count when the source carries them.
    pub score: Option<i64>,
    pub comment_count: Option<i64>,
    /// Adapter scope flag (e.g. Reddit NSFW/stickied). False is rejected
    /// as `out_of_scope` at verification.
    pub in_scope: bool,
    /// Bound market evidence (market candidates only).
    pub market_snapshot: Option<Arc<EvidenceSnapshot>>,
    /// Catalog entry (opportunity candidates only).
    pub opportunity: Option<Opportunity>,
}
impl SourceCandidate {
    pub fn new(
        source_kind: SourceKind,
        source_name: impl Into<String>,
        title: impl Into<String>,
        fetched_at: DateTime<Utc>,
    ) -> Self {
        Self {
            source_kind,
            source_name: source_name.into(),
            title: title.into(),
            url: None,
            published_at: None,
            claimed_published_at: None,
            observed_at: None,
            fetched_at,
            verification_method: VerificationMethod::Fetched,
            attested_by: None,
            what_happened: String::new(),
            why_it_matters: String::new(),
            excerpt: String::new(),
            score: None,
            comment_count: None,
            in_scope: true,
            market_snapshot: None,
            opportunity: None,
        }
    }
}

/// A per-source failure. Recorded in the cycle rejection log with reason
/// `fetch_failed`; the cycle continues on the remaining sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceError {
    pub source: String,
    pub message: String,
}
impl SourceError {
    pub fn new(source: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            message: message.into(),
        }
    }
}

/// What one adapter collected: candidates plus any partial failures (one
/// subreddit/feed failing while others succeed).
#[derive(Debug, Default)]
pub struct CollectOutcome {
    pub candidates: Vec<SourceCandidate>,
    pub errors: Vec<SourceError>,
}

pub trait SourceAdapter: Send {
    fn name(&self) -> &str;
    fn collect(&mut self, now: DateTime<Utc>) -> Result<CollectOutcome, SourceError>;
}

/// Bounded blocking GET shared by the fetch adapters: 5 s connect, 15 s
/// overall, 1 MiB body cap, one attempt (no hidden retry). Redirects are
/// never followed and proxies are never used (W6, same posture as every
/// other client): a feed that answers 3xx is a per-source error, not a
/// silent hop to a host the operator never configured. Non-2xx is an
/// error, never a candidate. Error strings are static classifications:
/// they never embed the URL or query, so a token-bearing feed URL cannot
/// leak into the cycle log through a reqwest error's Display.
pub fn bounded_get(url: &str, user_agent: &str) -> Result<Vec<u8>, String> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .user_agent(user_agent)
        .build()
        .map_err(|_| "client build failed".to_string())?;
    let response = client.get(url).send().map_err(|e| {
        if e.is_timeout() {
            "fetch failed: timeout".to_string()
        } else if e.is_connect() {
            "fetch failed: connection error".to_string()
        } else if e.is_redirect() {
            "fetch failed: redirect refused".to_string()
        } else if e.is_request() {
            "fetch failed: request error".to_string()
        } else {
            "fetch failed".to_string()
        }
    })?;
    if !response.status().is_success() {
        return Err(format!(
            "fetch returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut body = Vec::new();
    response
        .take(1024 * 1024 + 1)
        .read_to_end(&mut body)
        .map_err(|_| "body read failed".to_string())?;
    if body.len() > 1024 * 1024 {
        return Err("body exceeds the 1 MiB cap".into());
    }
    Ok(body)
}

/// Collapse whitespace and truncate to `max_chars` at a word boundary.
/// Truncation is marked with a trailing "..." inside the bound, never
/// silent: a reader (or the Persona prompt) can tell the text was cut
/// instead of treating a severed sentence as complete.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    if max_chars <= 3 {
        return collapsed.chars().take(max_chars).collect();
    }
    let budget = max_chars - 3;
    let mut out = String::new();
    for word in collapsed.split(' ') {
        let extra = if out.is_empty() {
            word.chars().count()
        } else {
            word.chars().count() + 1
        };
        if out.chars().count() + extra > budget {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        out = collapsed.chars().take(budget).collect();
    }
    out.push_str("...");
    out
}

/// True when a human-intake field carries an example-file marker:
/// an attesting actor named `EXAMPLE...` or the literal phrase
/// "EXAMPLE ONLY". Example entries must never ship as real attested
/// trends/observations/opportunities; adapters and import validation
/// refuse them whole (fail closed). A mere mention of the word
/// "example" in prose is not a marker.
pub fn is_example_marker(actor: Option<&str>, texts: &[&str]) -> bool {
    if actor.is_some_and(|actor| actor.trim().to_ascii_uppercase().starts_with("EXAMPLE")) {
        return true;
    }
    texts
        .iter()
        .any(|text| text.to_ascii_uppercase().contains("EXAMPLE ONLY"))
}

/// Normalized comparison text: lowercase alphanumeric words, single spaces.
pub fn normalize_title(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.trim().to_string()
}

/// Word-set Jaccard similarity of two normalized titles.
pub fn title_jaccard(a: &str, b: &str) -> f64 {
    let set = |text: &str| {
        normalize_title(text)
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let (a, b) = (set(a), set(b));
    if a.is_empty() || b.is_empty() {
        // Punctuation-only titles carry no topic words; absence of
        // evidence is not identity, so they never saturate each other.
        return 0.0;
    }
    let union = a.union(&b).count();
    if union == 0 {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / union as f64
}

/// Market adapter: wraps an already-fetched Binance snapshot (the existing
/// fetch/validation path is unchanged; Research only briefs it).
pub struct MarketAdapter {
    pub snapshot: Option<Arc<EvidenceSnapshot>>,
}
impl SourceAdapter for MarketAdapter {
    fn name(&self) -> &str {
        "market"
    }
    fn collect(&mut self, now: DateTime<Utc>) -> Result<CollectOutcome, SourceError> {
        let Some(snapshot) = self.snapshot.take() else {
            return Ok(CollectOutcome::default());
        };
        Ok(CollectOutcome {
            candidates: vec![super::classify::market_candidate(snapshot, now)],
            errors: Vec::new(),
        })
    }
}

/// Opportunity adapter: one candidate per catalog entry passed in.
/// Verification rejects entries that are no longer current, so only usable
/// entries (empty `current_errors`) can become briefs.
pub struct OpportunityAdapter {
    pub entries: Vec<Opportunity>,
}
impl SourceAdapter for OpportunityAdapter {
    fn name(&self) -> &str {
        "opportunity"
    }
    fn collect(&mut self, now: DateTime<Utc>) -> Result<CollectOutcome, SourceError> {
        let candidates = std::mem::take(&mut self.entries)
            .into_iter()
            .map(|entry| super::classify::opportunity_candidate(entry, now))
            .collect();
        Ok(CollectOutcome {
            candidates,
            errors: Vec::new(),
        })
    }
}
