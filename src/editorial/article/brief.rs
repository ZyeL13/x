use crate::{
    domain::evidence::{EvidenceData, EvidenceSnapshot, Lane},
    sources::facts::FrameKind,
};
use std::sync::Arc;

pub const ARTICLE_POLICY: &str = "article-policy-v1;ascii-six-emoji;whole-blocks;300-700-words;120-paragraph;gue;phrase-v1;number-v1";
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSection {
    pub purpose: &'static str,
    pub suggested_fact_ids: Vec<String>,
}
#[derive(Debug, Clone)]
pub struct ArticleBrief {
    snapshot: Arc<EvidenceSnapshot>,
    permitted_ids: Vec<String>,
    pub outline: Vec<OutlineSection>,
    pub lead_purpose: &'static str,
    pub closing_purpose: &'static str,
    pub caveat: &'static str,
}
impl ArticleBrief {
    pub fn market(snapshot: Arc<EvidenceSnapshot>) -> Result<Self, String> {
        let EvidenceData::Market(observations) = snapshot.data() else {
            return Err("Expected market evidence.".into());
        };
        if observations.len() < 2 || snapshot.ledger().frames.len() < 3 {
            return Err("INSUFFICIENT_ARTICLE_EVIDENCE: market articles require at least two pairs and three factual blocks.".into());
        }
        let first = &observations[0].pair().symbol;
        let second = &observations[1].pair().symbol;
        let outline = vec![
            OutlineSection {
                purpose: "Observations scoped to the named pairs and exchange.",
                suggested_fact_ids: vec![format!("{first}.price"), format!("{second}.price")],
            },
            OutlineSection {
                purpose: "Rolling window observations and limits of exchange data.",
                suggested_fact_ids: vec![format!("{first}.volume")],
            },
        ];
        Ok(Self { permitted_ids:snapshot.ledger().frames.keys().cloned().collect(), snapshot, outline,
            lead_purpose:"A personal observational introduction with gue.", closing_purpose:"A personal reflection without forecasts or advice.",
            caveat:"These Binance pair observations in USDT do not represent the whole market or establish causes." })
    }
    pub fn opportunity(snapshot: Arc<EvidenceSnapshot>) -> Result<Self, String> {
        let EvidenceData::Opportunity(_) = snapshot.data() else {
            return Err("Expected opportunity evidence.".into());
        };
        for kind in [
            FrameKind::OpportunitySummary,
            FrameKind::Supply,
            FrameKind::Verification,
        ] {
            if !snapshot.ledger().frames.values().any(|f| f.kind == kind) {
                return Err("INSUFFICIENT_ARTICLE_EVIDENCE: include free item, costs, deadline, supply, and verification limits.".into());
            }
        }
        let notes = snapshot
            .ledger()
            .frames
            .keys()
            .filter(|id| id.starts_with("op.note"))
            .cloned()
            .collect::<Vec<_>>();
        let mut outline = vec![
            OutlineSection {
                purpose: "What is free, who pays costs, and deadline status.",
                suggested_fact_ids: vec!["op.summary".into()],
            },
            OutlineSection {
                purpose: "Announced total supply and limits of human source verification.",
                suggested_fact_ids: vec!["op.supply".into(), "op.verification".into()],
            },
        ];
        if !notes.is_empty() {
            for chunk in notes.chunks(3).take(2) {
                outline.push(OutlineSection {
                    purpose: "Additional sourced notes without invented claiming instructions.",
                    suggested_fact_ids: chunk.to_vec(),
                });
            }
        }
        Ok(Self {permitted_ids:snapshot.ledger().frames.keys().cloned().collect(),snapshot,outline,
            lead_purpose:"A personal source-bound introduction with gue.",closing_purpose:"Reflect on unknowns without guarantees or invented experience.",
            caveat:"Human verification is an assertion with a source and time, not a safety or allocation guarantee."})
    }
    pub fn snapshot(&self) -> &EvidenceSnapshot {
        &self.snapshot
    }
    pub fn snapshot_arc(&self) -> Arc<EvidenceSnapshot> {
        Arc::clone(&self.snapshot)
    }
    pub fn permitted_ids(&self) -> &[String] {
        &self.permitted_ids
    }
    pub fn lane(&self) -> Lane {
        self.snapshot.lane()
    }
}
