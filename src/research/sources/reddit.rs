//! Reddit public JSON, keyless. One bounded fetch per subreddit; a failing
//! subreddit is a partial error, never a fabricated candidate. The endpoint
//! base URL is injectable for loopback tests.
use super::{
    bounded_get, truncate_chars, CollectOutcome, SourceAdapter, SourceCandidate, SourceError,
};
use crate::research::brief::{SourceKind, VerificationMethod};
use chrono::{DateTime, Utc};
use serde::Deserialize;

pub struct RedditAdapter {
    pub subs: Vec<String>,
    pub base_url: String,
    pub limit_per_sub: usize,
    pub user_agent: String,
}

#[derive(Deserialize)]
struct Listing {
    data: ListingData,
}
#[derive(Deserialize)]
struct ListingData {
    children: Vec<Child>,
}
#[derive(Deserialize)]
struct Child {
    data: Post,
}
#[derive(Deserialize)]
struct Post {
    title: String,
    permalink: String,
    created_utc: f64,
    #[serde(default)]
    selftext: String,
    #[serde(default)]
    score: i64,
    #[serde(default)]
    num_comments: i64,
    #[serde(default)]
    over_18: bool,
    #[serde(default)]
    stickied: bool,
    #[serde(default)]
    subreddit: String,
}

impl RedditAdapter {
    fn fetch_sub(&self, sub: &str, now: DateTime<Utc>) -> Result<Vec<SourceCandidate>, String> {
        let base = self.base_url.trim_end_matches('/');
        let url = format!(
            "{base}/r/{sub}/hot.json?limit={}&raw_json=1",
            self.limit_per_sub.clamp(1, 25)
        );
        let body = bounded_get(&url, &self.user_agent)?;
        let listing: Listing = serde_json::from_slice(&body)
            .map_err(|e| format!("unparseable Reddit listing for r/{sub}: {e}"))?;
        let mut candidates = Vec::new();
        for child in listing.data.children {
            let post = child.data;
            let published = DateTime::from_timestamp(post.created_utc as i64, 0);
            let source_name = if post.subreddit.is_empty() {
                format!("r/{sub}")
            } else {
                format!("r/{}", post.subreddit)
            };
            let mut candidate = SourceCandidate::new(
                SourceKind::Reddit,
                source_name.clone(),
                post.title.clone(),
                now,
            );
            candidate.url = Some(format!("https://www.reddit.com{}", post.permalink));
            candidate.published_at = published;
            candidate.verification_method = VerificationMethod::Fetched;
            candidate.what_happened = truncate_chars(
                &format!(
                    "A post titled \"{}\" appeared on {source_name}.",
                    post.title
                ),
                500,
            );
            candidate.why_it_matters = truncate_chars(
                &format!(
                    "Discussed on {source_name} with a score of {} and {} comments.",
                    post.score, post.num_comments
                ),
                300,
            );
            candidate.excerpt = truncate_chars(&post.selftext, 2000);
            candidate.score = Some(post.score);
            candidate.comment_count = Some(post.num_comments);
            candidate.in_scope = !post.over_18 && !post.stickied;
            candidates.push(candidate);
        }
        Ok(candidates)
    }
}

impl SourceAdapter for RedditAdapter {
    fn name(&self) -> &str {
        "reddit"
    }
    fn collect(&mut self, now: DateTime<Utc>) -> Result<CollectOutcome, SourceError> {
        let mut outcome = CollectOutcome::default();
        for sub in &self.subs {
            match self.fetch_sub(sub, now) {
                Ok(mut candidates) => outcome.candidates.append(&mut candidates),
                Err(message) => outcome
                    .errors
                    .push(SourceError::new(format!("reddit:r/{sub}"), message)),
            }
        }
        if outcome.candidates.is_empty() && !outcome.errors.is_empty() {
            let first = outcome.errors.remove(0);
            return Err(SourceError::new(
                "reddit",
                format!(
                    "all {} subreddit fetches failed; first: {}",
                    self.subs.len(),
                    first.message
                ),
            ));
        }
        Ok(outcome)
    }
}
