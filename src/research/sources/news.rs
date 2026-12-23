//! News via RSS feeds, keyless, with a bounded hand parser (no new
//! dependencies): item title/link/pubDate/description only.
//!
//! Verification honesty: `verification_method=fetched` here means we
//! fetched the feed containing the item and parsed its title, link, and
//! publication date from that feed. The article page itself is not fetched
//! in Phase A. An item whose pubDate does not parse carries no date and is
//! rejected as unverified at verification; a feed that does not parse at
//! all is a per-source `fetch_failed` error. Nothing is guessed.
use super::{
    bounded_get, truncate_chars, CollectOutcome, SourceAdapter, SourceCandidate, SourceError,
};
use crate::research::brief::{SourceKind, VerificationMethod};
use chrono::{DateTime, Utc};

pub struct NewsAdapter {
    pub feeds: Vec<String>,
    pub limit_per_feed: usize,
    pub user_agent: String,
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix('#')
                .and_then(|n| {
                    n.strip_prefix(['x', 'X'])
                        .map(|hex| u32::from_str_radix(hex, 16).ok())
                        .unwrap_or_else(|| n.parse::<u32>().ok())
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Extract the text of the first `<tag>...</tag>` in `xml`, unwrapping
/// CDATA and decoding entities. Bounded by the caller's body cap.
fn tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let after_open = &xml[start + open.len()..];
    // The tag name must end here (attribute or `>`), not continue.
    if !after_open.starts_with(['>', ' ', '\t', '\n', '\r']) {
        return None;
    }
    let content_start = start + open.len() + after_open.find('>')? + 1;
    let close = format!("</{tag}>");
    let content_end = xml[content_start..].find(&close)? + content_start;
    let raw = xml[content_start..content_end].trim();
    let raw = raw
        .strip_prefix("<![CDATA[")
        .and_then(|r| r.strip_suffix("]]>"))
        .unwrap_or(raw);
    // Strip any inline markup from descriptions.
    let mut text = String::new();
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    Some(decode_entities(text.trim()))
}

/// Split a feed body into `<item>` blocks. Returns `None` when the body is
/// not recognizably an RSS feed at all.
fn item_blocks(body: &str) -> Option<Vec<&str>> {
    if !body.contains("<rss") && !body.contains("<channel") {
        return None;
    }
    let mut blocks = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<item") {
        let after = &rest[start..];
        let Some(end) = after.find("</item>") else {
            break;
        };
        blocks.push(&after[..end + "</item>".len()]);
        rest = &after[end + "</item>".len()..];
        if blocks.len() >= 100 {
            break;
        }
    }
    Some(blocks)
}

fn parse_feed(
    body: &[u8],
    limit: usize,
    now: DateTime<Utc>,
) -> Result<Vec<SourceCandidate>, String> {
    let text = String::from_utf8_lossy(body);
    // W6: errors and fallbacks never embed the feed URL/query.
    let blocks = item_blocks(&text).ok_or_else(|| "unparseable RSS feed".to_string())?;
    // Bounded: a huge channel title must not become an uncapped
    // source_name that blows every Persona prompt until the feed
    // changes. The fallback is a generic label, never the feed URL
    // (which may carry a query token into briefs and prompts).
    let channel_title = truncate_chars(
        &text
            .find("<channel")
            .and_then(|at| tag_text(&text[at..], "title"))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "news feed".to_string()),
        120,
    );
    let mut candidates = Vec::new();
    for block in blocks.into_iter().take(limit.clamp(1, 50)) {
        let title = truncate_chars(&tag_text(block, "title").unwrap_or_default(), 300);
        let link = tag_text(block, "link").unwrap_or_default();
        let description = tag_text(block, "description").unwrap_or_default();
        let published = tag_text(block, "pubDate")
            .and_then(|raw| DateTime::parse_from_rfc2822(raw.trim()).ok())
            .map(|t| t.with_timezone(&Utc));
        let mut candidate =
            SourceCandidate::new(SourceKind::News, channel_title.clone(), title.clone(), now);
        candidate.url = if link.is_empty() { None } else { Some(link) };
        candidate.published_at = published;
        candidate.verification_method = VerificationMethod::Fetched;
        // Attribution-shaped: the feed description is the source's
        // summary, not a verified fact, so what_happened asserts only
        // that the source reported it (claim split in classify then
        // separates any speculation sentences inside it).
        candidate.what_happened = truncate_chars(
            &if description.is_empty() {
                format!("{channel_title} published \"{title}\".")
            } else {
                format!("{channel_title} reported: {description}")
            },
            500,
        );
        candidate.why_it_matters = truncate_chars(&format!("Reported by {channel_title}."), 300);
        candidate.excerpt = truncate_chars(&description, 2000);
        candidates.push(candidate);
    }
    Ok(candidates)
}

impl SourceAdapter for NewsAdapter {
    fn name(&self) -> &str {
        "news"
    }
    fn collect(&mut self, now: DateTime<Utc>) -> Result<CollectOutcome, SourceError> {
        let mut outcome = CollectOutcome::default();
        for (index, feed) in self.feeds.iter().enumerate() {
            let fetched = bounded_get(feed, &self.user_agent)
                .and_then(|body| parse_feed(&body, self.limit_per_feed, now));
            match fetched {
                Ok(mut candidates) => outcome.candidates.append(&mut candidates),
                // W6: label by position, never by URL/query.
                Err(message) => outcome.errors.push(SourceError::new(
                    format!("news:feed-{}", index + 1),
                    message,
                )),
            }
        }
        if outcome.candidates.is_empty() && !outcome.errors.is_empty() {
            let first = outcome.errors.remove(0);
            return Err(SourceError::new(
                "news",
                format!(
                    "all {} feed fetches failed; first: {}",
                    self.feeds.len(),
                    first.message
                ),
            ));
        }
        Ok(outcome)
    }
}
