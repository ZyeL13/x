use crate::{
    domain::evidence::{EvidenceData, EvidenceSnapshot, Lane},
    editorial::primitives::text,
    sources::facts::render_frame,
};
use chrono::{DateTime, Utc};
use std::{collections::BTreeMap, sync::Arc};

pub const SHORT_POLICY: &str = "short-policy-v1;ascii-six-emoji;whole-frames;280-dual-budget;32-word-sentences;gue;phrase-v1;number-v1";
#[derive(Debug, Clone)]
pub struct ShortBrief {
    snapshot: Arc<EvidenceSnapshot>,
    frame_id: String,
    entity: String,
    pub angle: &'static str,
    pub target_budget: usize,
    pub qualifications: Vec<String>,
}
impl ShortBrief {
    pub fn market(
        snapshot: Arc<EvidenceSnapshot>,
        delivered_pairs: &BTreeMap<String, DateTime<Utc>>,
    ) -> Result<Self, String> {
        let EvidenceData::Market(observations) = snapshot.data() else {
            return Err("Expected market evidence.".into());
        };
        let selected = observations
            .iter()
            .min_by_key(|o| (delivered_pairs.get(&o.pair().symbol), &o.pair().symbol))
            .ok_or("No market pair.")?;
        let frame_id = format!("{}.price", selected.pair().symbol);
        let entity = selected.pair().label.clone();
        Self::prepare(
            snapshot,
            frame_id,
            entity,
            vec![
                "Binance".into(),
                "USDT".into(),
                "UTC observation time".into(),
            ],
        )
    }
    /// Reconstruct the market brief for an already-chosen frame, for
    /// evaluation/review/edit surfaces that must validate a stored
    /// plan against the frame it was generated with. Rotation
    /// (`market`) belongs only at generation time: re-rotating at
    /// review time would pick a different pair than the plan names
    /// and fail validation of a valid draft.
    pub fn market_with_frame(
        snapshot: Arc<EvidenceSnapshot>,
        frame_id: &str,
    ) -> Result<Self, String> {
        let EvidenceData::Market(observations) = snapshot.data() else {
            return Err("Expected market evidence.".into());
        };
        let symbol = frame_id
            .split_once('.')
            .map(|(symbol, _)| symbol)
            .ok_or("Frame ID must name a market pair.")?;
        let selected = observations
            .iter()
            .find(|o| o.pair().symbol == symbol)
            .ok_or("Frame pair is not in this market snapshot.")?;
        let entity = selected.pair().label.clone();
        Self::prepare(
            snapshot,
            frame_id.to_string(),
            entity,
            vec![
                "Binance".into(),
                "USDT".into(),
                "UTC observation time".into(),
            ],
        )
    }
    pub fn opportunity(snapshot: Arc<EvidenceSnapshot>) -> Result<Self, String> {
        let EvidenceData::Opportunity(o) = snapshot.data() else {
            return Err("Expected opportunity evidence.".into());
        };
        let entity = o.display_name().into();
        let qualifications = vec![
            o.what_is_free().into(),
            o.costs().qualifier().into(),
            "Stored deadline or explicit unknown".into(),
        ];
        Self::prepare(snapshot, "op.summary".into(), entity, qualifications)
    }
    fn prepare(
        snapshot: Arc<EvidenceSnapshot>,
        frame_id: String,
        entity: String,
        qualifications: Vec<String>,
    ) -> Result<Self, String> {
        let frame = render_frame(&snapshot, &frame_id).ok_or("Missing short factual frame.")?;
        let protected = crate::sources::facts::decimal_spans(&frame);
        if text::whitespace_words(&frame) > 32
            || !frame.ends_with('.')
            || text::sentence_spans(&frame, &protected).len() != 1
        {
            return Err("SHORT_REQUIRED_FACTS_TOO_LONG: supply a faithful shorter source description or choose Article; the frame must be one sentence of at most 32 words.".into());
        }
        let mut required = format!("{frame} Gue.");
        let mut urls = Vec::new();
        if let EvidenceData::Opportunity(o) = snapshot.data() {
            required.push('\n');
            let start = required.len();
            required.push_str(o.official_url());
            urls.push(start..required.len());
        }
        let budget = text::budget(&required, &urls);
        if budget.scalars > 280 || budget.x_units > 280 {
            return Err("SHORT_REQUIRED_FACTS_TOO_LONG: required facts, voice, and official link cannot fit; choose Article or shorten verified input faithfully.".into());
        }
        Ok(Self {
            snapshot,
            frame_id,
            entity,
            angle: "Catatan pribadi tentang fakta yang terikat sumber.",
            target_budget: 220,
            qualifications,
        })
    }
    pub fn snapshot(&self) -> &EvidenceSnapshot {
        &self.snapshot
    }
    pub fn snapshot_arc(&self) -> Arc<EvidenceSnapshot> {
        Arc::clone(&self.snapshot)
    }
    pub fn frame_id(&self) -> &str {
        &self.frame_id
    }
    pub fn entity(&self) -> &str {
        &self.entity
    }
    pub fn lane(&self) -> Lane {
        self.snapshot.lane()
    }
}
