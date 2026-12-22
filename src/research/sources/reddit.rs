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
    // Option, not defaulted 0: a missing score/comment count is
    // unknown and must never be asserted as a factual 0.
    #[serde(default)]
    score: Option<i64>,
    #[serde(default)]
    num_comments: Option<i64>,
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
        // Bounded children: the requested limit is the contract, an
        // oversized listing cannot flood the cycle (1 MiB x many subs).
        for child in listing
            .data
            .children
            .into_iter()
            .take(self.limit_per_sub.clamp(1, 25))
        {
            let post = child.data;
            // Permalink validation: only a same-host absolute path is
            // concatenated onto reddit.com. A permalink like
            // "@evil.example/x" would otherwise produce a URL whose
            // host is evil.example; "//evil.example/x", backslashes,
            // whitespace/controls, and non-ASCII are likewise refused
            // by dropping the candidate, never by guessing a URL.
            if !valid_permalink(&post.permalink) {
                continue;
            }
            let published = DateTime::from_timestamp(post.created_utc as i64, 0);
            let source_name = truncate_chars(
                &if post.subreddit.is_empty() {
                    format!("r/{sub}")
                } else {
                    format!("r/{}", post.subreddit)
                },
                120,
            );
            let title = truncate_chars(&post.title, 300);
            let mut candidate =
                SourceCandidate::new(SourceKind::Reddit, source_name.clone(), title.clone(), now);
            candidate.url = Some(format!("https://www.reddit.com{}", post.permalink));
            candidate.published_at = published;
            candidate.verification_method = VerificationMethod::Fetched;
            candidate.what_happened = truncate_chars(
                &format!("A post titled \"{}\" appeared on {source_name}.", title),
                500,
            );
            candidate.why_it_matters = truncate_chars(
                &match (post.score, post.num_comments) {
                    (Some(score), Some(comments)) => format!(
                        "Discussed on {source_name} with a score of {score} and {comments} comments."
                    ),
                    (Some(score), None) => {
                        format!("Discussed on {source_name} with a score of {score}.")
                    }
                    (None, Some(comments)) => {
                        format!("Discussed on {source_name} with {comments} comments.")
                    }
                    (None, None) => format!("Discussed on {source_name}."),
                },
                300,
            );
            candidate.excerpt = truncate_chars(&post.selftext, 2000);
            candidate.score = post.score;
            candidate.comment_count = post.num_comments;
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

/// A Reddit permalink must be a same-host absolute path:
/// `/r/<sub>/comments/...` shape, ASCII, no whitespace/control/
/// backslash, no `//` authority escape, no `@` userinfo trick in the
/// first segment, bounded length.
fn valid_permalink(permalink: &str) -> bool {
    permalink.len() <= 512
        && permalink.starts_with("/r/")
        && !permalink.starts_with("//")
        && permalink.is_ascii()
        && !permalink
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
        && permalink[1..]
            .split('/')
            .next()
            .is_some_and(|segment| !segment.contains('@'))
}
